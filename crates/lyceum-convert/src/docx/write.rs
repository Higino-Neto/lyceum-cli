//! Word documents out. Every element is read with its computed style, so a
//! class that makes text bold or centred does so in Word too. Titles take
//! the heading styles, lists real numbering, notes become footnotes, and
//! links inside the book point at bookmarks.
use super::parts;
pub(crate) use super::parts::date;
use crate::book::Blob;
use crate::book::{Book, Document, Node, Resource};
use crate::error::Error;
use crate::images::{self, Limits};
use crate::layout::style::Sheets;
use crate::layout::style::{
    Align, Capitals, Display, Family, Kept, Length, Marker, Style, Styled, Transform, Vertical,
};
use crate::util::path;
use crate::util::text::{push_attribute, push_text};
use crate::util::zip::{write as zip, Packed};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

/// The text block of an A4 page with margins of an inch, in points.
pub(super) const TEXT_WIDTH: f32 = 451.0;
const TEXT_HEIGHT: f32 = 698.0;
const EMU_PER_POINT: f32 = 12700.0;
const PICTURES: Limits =
    Limits { formats: &["image/jpeg", "image/png", "image/gif"], edge: 4096, bytes: 20 << 20 };

fn twips(points: f32) -> i32 {
    (points * 20.0).round() as i32
}

/// What CSS collapses; a no-break space stays.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Font {
    #[default]
    Usual,
    Sans,
    Mono,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct RunProps {
    style: Option<&'static str>,
    font: Font,
    bold: bool,
    italic: bool,
    caps: bool,
    small_caps: bool,
    strike: bool,
    color: Option<[u8; 3]>,
    /// Half points; 0 for the paragraph's own.
    size: u16,
    underline: bool,
    /// 1 above the line, -1 below.
    raised: i8,
}

impl RunProps {
    fn write(&self, out: &mut Vec<u8>) {
        if *self == RunProps::default() {
            return;
        }
        out.extend_from_slice(b"<w:rPr>");
        if let Some(style) = self.style {
            out.extend_from_slice(format!("<w:rStyle w:val=\"{style}\"/>").as_bytes());
        }
        match self.font {
            Font::Usual => {}
            Font::Sans => {
                out.extend_from_slice(b"<w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\" w:cs=\"Arial\"/>")
            }
            Font::Mono => out.extend_from_slice(
                b"<w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\" w:cs=\"Courier New\"/>",
            ),
        }
        let flags = [
            (self.bold, "<w:b/>"),
            (self.italic, "<w:i/>"),
            (self.caps, "<w:caps/>"),
            (self.small_caps, "<w:smallCaps/>"),
            (self.strike, "<w:strike/>"),
        ];
        for (on, tag) in flags {
            if on {
                out.extend_from_slice(tag.as_bytes());
            }
        }
        if let Some([r, g, b]) = self.color {
            out.extend_from_slice(format!("<w:color w:val=\"{r:02X}{g:02X}{b:02X}\"/>").as_bytes());
        }
        if self.size > 0 {
            out.extend_from_slice(
                format!("<w:sz w:val=\"{0}\"/><w:szCs w:val=\"{0}\"/>", self.size).as_bytes(),
            );
        }
        if self.underline {
            out.extend_from_slice(b"<w:u w:val=\"single\"/>");
        }
        match self.raised {
            1 => out.extend_from_slice(b"<w:vertAlign w:val=\"superscript\"/>"),
            -1 => out.extend_from_slice(b"<w:vertAlign w:val=\"subscript\"/>"),
            _ => {}
        }
        out.extend_from_slice(b"</w:rPr>");
    }
}

enum Piece {
    Text(RunProps, String),
    /// Markup that goes as it is: pictures, breaks, links, bookmarks.
    Raw(Vec<u8>),
}

#[derive(Clone, Default)]
struct ParaProps {
    style: Option<String>,
    keep_next: bool,
    page_break: bool,
    numbering: Option<(u32, u8)>,
    rule_below: bool,
    rtl: bool,
    before: i32,
    left: i32,
    right: i32,
    /// Negative hangs.
    first_line: i32,
    align: Option<&'static str>,
}

impl ParaProps {
    fn write(&self, out: &mut Vec<u8>) {
        let mut inner = Vec::new();
        if let Some(style) = &self.style {
            inner.extend_from_slice(b"<w:pStyle");
            push_attribute(&mut inner, "w:val", style);
            inner.extend_from_slice(b"/>");
        }
        if self.keep_next {
            inner.extend_from_slice(b"<w:keepNext/>");
        }
        if self.page_break {
            inner.extend_from_slice(b"<w:pageBreakBefore/>");
        }
        if let Some((id, level)) = self.numbering {
            inner.extend_from_slice(
                format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{id}\"/></w:numPr>").as_bytes(),
            );
        }
        if self.rule_below {
            inner.extend_from_slice(
                b"<w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"auto\"/></w:pBdr>",
            );
        }
        if self.rtl {
            inner.extend_from_slice(b"<w:bidi/>");
        }
        if self.before > 0 {
            inner.extend_from_slice(format!("<w:spacing w:before=\"{}\"/>", self.before).as_bytes());
        }
        if self.left != 0 || self.right != 0 || self.first_line != 0 {
            inner.extend_from_slice(
                format!("<w:ind w:left=\"{}\" w:right=\"{}\"", self.left, self.right).as_bytes(),
            );
            if self.first_line > 0 {
                inner.extend_from_slice(format!(" w:firstLine=\"{}\"", self.first_line).as_bytes());
            } else if self.first_line < 0 {
                inner.extend_from_slice(format!(" w:hanging=\"{}\"", -self.first_line).as_bytes());
            }
            inner.extend_from_slice(b"/>");
        }
        if let Some(align) = self.align {
            inner.extend_from_slice(format!("<w:jc w:val=\"{align}\"/>").as_bytes());
        }
        if !inner.is_empty() {
            out.extend_from_slice(b"<w:pPr>");
            out.extend_from_slice(&inner);
            out.extend_from_slice(b"</w:pPr>");
        }
    }
}

struct Paragraph {
    props: ParaProps,
    pieces: Vec<Piece>,
    /// The last thing written ends in a space or a break.
    after_space: bool,
    link_open: bool,
}

impl Paragraph {
    fn has_content(&self) -> bool {
        self.pieces.iter().any(|p| match p {
            Piece::Text(_, text) => text.chars().any(|c| !is_space(c)),
            Piece::Raw(raw) => raw.starts_with(b"<w:r>"),
        })
    }
}

/// Where paragraphs go: the document, or a footnote.
#[derive(Default)]
struct Body {
    out: Vec<u8>,
    paragraph: Option<Paragraph>,
    /// Space above the next paragraph, in points: margins collapse.
    space: f32,
    page_break: bool,
    bookmarks: Vec<Vec<u8>>,
    /// Hyperlinks open around the text, innermost last.
    links: Vec<Option<Vec<u8>>>,
    /// Paragraphs written, to know whether a cell holds one.
    written: usize,
    last_was_table: bool,
    note: bool,
    note_mark: bool,
}

#[derive(Clone, Default)]
struct Block {
    left: f32,
    right: f32,
    indent: f32,
    align: Option<&'static str>,
    rtl: bool,
    style: Option<String>,
    keep_next: bool,
    list_item: bool,
    number: Option<(u32, u8)>,
}

struct Media {
    rel: String,
    width: f32,
    height: f32,
}

/// One table cell, or the lower part of a cell that spans rows.
enum Slot {
    Cell { index: usize, columns: usize, first_of_rows: bool },
    Below { columns: usize },
}

struct Cx<'b> {
    doc: &'b Document,
    styled: &'b Styled,
    chapter: usize,
    path: &'b str,
}

struct Writer<'b> {
    /// Pictures ready to go, until they are used.
    pictures: FxHashMap<&'b str, (Blob, String)>,
    book: &'b Book,
    styled: &'b [Styled],
    chapters: FxHashMap<&'b str, usize>,
    /// Elements by id, per chapter.
    ids: Vec<FxHashMap<&'b str, usize>>,
    bookmarks: FxHashMap<(usize, String), String>,
    bookmark_ids: u32,
    /// Notes: anchor (chapter, element) → note (chapter, element).
    notes: FxHashMap<(usize, usize), (usize, usize)>,
    /// Elements written as footnotes, so not where they stand.
    taken: FxHashSet<(usize, usize)>,
    /// Ids that lead back to note anchors, for the links notes end with.
    anchors: FxHashSet<(usize, String)>,
    rels: Vec<u8>,
    rel_count: usize,
    hyperlinks: FxHashMap<String, String>,
    media: FxHashMap<String, Option<Media>>,
    files: Vec<(String, Blob)>,
    drawings: u32,
    /// Numbering instances: list kind and first number.
    numbering: Vec<(u32, Option<u32>, u8)>,
    footnotes: Vec<Vec<u8>>,
    blocks: Vec<Block>,
    lists: Vec<Option<u32>>,
    raised: Vec<i8>,
    in_note: bool,
}

fn heading(name: &str) -> Option<u8> {
    let bytes = name.as_bytes();
    (bytes.len() == 2 && bytes[0] == b'h' && (b'1'..=b'6').contains(&bytes[1])).then(|| bytes[1] - b'0')
}

fn length(value: Length, whole: f32) -> f32 {
    value.or_zero(whole)
}

fn align(style: &Style) -> Option<&'static str> {
    let rtl = style.inherited.rtl;
    match style.inherited.align {
        Align::Center => Some("center"),
        Align::Justify => Some("both"),
        Align::Right => Some("right"),
        Align::Left => rtl.then_some("left"),
        Align::End => Some(if rtl { "left" } else { "right" }),
        Align::Start => None,
    }
}

fn is_block(display: Display) -> bool {
    !matches!(
        display,
        Display::Inline | Display::InlineBlock | Display::Ruby | Display::RubyText | Display::None
    )
}

impl<'b> Writer<'b> {
    fn rel(&mut self, kind: &str, target: &str, external: bool) -> String {
        self.rel_count += 1;
        let id = format!("rId{}", self.rel_count + 10);
        self.rels.extend_from_slice(b"<Relationship");
        push_attribute(&mut self.rels, "Id", &id);
        push_attribute(
            &mut self.rels,
            "Type",
            &format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}"),
        );
        push_attribute(&mut self.rels, "Target", target);
        if external {
            push_attribute(&mut self.rels, "TargetMode", "External");
        }
        self.rels.extend_from_slice(b"/>");
        id
    }

    fn bookmark(&mut self, name: &str) -> Vec<u8> {
        self.bookmark_ids += 1;
        let id = self.bookmark_ids;
        let mut out = Vec::new();
        out.extend_from_slice(format!("<w:bookmarkStart w:id=\"{id}\"").as_bytes());
        push_attribute(&mut out, "w:name", name);
        out.extend_from_slice(format!("/><w:bookmarkEnd w:id=\"{id}\"/>").as_bytes());
        out
    }

    /// The paragraph text goes to, opened when needed.
    fn paragraph<'p>(&mut self, body: &'p mut Body) -> &'p mut Paragraph {
        if body.paragraph.is_none() {
            let top = self.blocks.last().cloned().unwrap_or_default();
            // The first paragraph of a list item carries its number.
            let mut numbering = None;
            for block in self.blocks.iter_mut().rev() {
                if block.list_item {
                    numbering = block.number.take();
                    break;
                }
            }
            let in_list = self.blocks.iter().any(|b| b.list_item);
            let mut props = ParaProps {
                style: if body.note { Some("FootnoteText".into()) } else { top.style.clone() },
                keep_next: top.keep_next,
                page_break: std::mem::take(&mut body.page_break),
                numbering,
                rtl: top.rtl,
                before: if body.note { 0 } else { twips(body.space.clamp(0.0, 200.0)) },
                left: twips(top.left.clamp(0.0, TEXT_WIDTH / 2.0)),
                right: twips(top.right.clamp(0.0, TEXT_WIDTH / 2.0)),
                first_line: twips(top.indent.clamp(-TEXT_WIDTH / 4.0, TEXT_WIDTH / 4.0)),
                align: top.align,
                ..ParaProps::default()
            };
            if props.numbering.is_some() || in_list {
                props.first_line = if props.numbering.is_some() { -360 } else { 0 };
                props.left = props.left.max(360);
            }
            body.space = 0.0;
            let mut pieces: Vec<Piece> = body.bookmarks.drain(..).map(Piece::Raw).collect();
            if std::mem::take(&mut body.note_mark) {
                pieces.push(Piece::Raw(
                    b"<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r>"
                        .to_vec(),
                ));
                pieces.push(Piece::Text(RunProps::default(), " ".into()));
            }
            let mut link_open = false;
            if let Some(Some(start)) = body.links.last() {
                pieces.push(Piece::Raw(start.clone()));
                link_open = true;
            }
            body.paragraph = Some(Paragraph { props, pieces, after_space: true, link_open });
        }
        body.paragraph.as_mut().expect("just opened")
    }

    fn flush(&mut self, body: &mut Body) {
        let Some(mut paragraph) = body.paragraph.take() else { return };
        if paragraph.link_open {
            paragraph.pieces.push(Piece::Raw(b"</w:hyperlink>".to_vec()));
        }
        if !paragraph.has_content() {
            // Keep its bookmarks for the next one; its break and number too.
            for piece in paragraph.pieces {
                if let Piece::Raw(raw) = piece {
                    if raw.starts_with(b"<w:bookmarkStart") {
                        body.bookmarks.push(raw);
                    }
                }
            }
            body.page_break |= paragraph.props.page_break;
            if let Some(number) = paragraph.props.numbering {
                if let Some(block) = self.blocks.iter_mut().rev().find(|b| b.list_item) {
                    block.number = Some(number);
                }
            }
            return;
        }
        // No space at the end of a line.
        for piece in paragraph.pieces.iter_mut().rev() {
            match piece {
                Piece::Text(_, text) => {
                    let kept = text.trim_end_matches(is_space).len();
                    text.truncate(kept);
                    if kept > 0 {
                        break;
                    }
                }
                Piece::Raw(raw) if raw.starts_with(b"<w:r>") => break,
                Piece::Raw(_) => {}
            }
        }
        let out = &mut body.out;
        out.extend_from_slice(b"<w:p>");
        paragraph.props.write(out);
        let mut pieces = paragraph.pieces.into_iter().peekable();
        while let Some(piece) = pieces.next() {
            match piece {
                Piece::Raw(raw) => out.extend_from_slice(&raw),
                Piece::Text(props, mut text) => {
                    // Neighbours alike become one run.
                    while let Some(Piece::Text(next, more)) = pieces.peek() {
                        if *next != props {
                            break;
                        }
                        text.push_str(more);
                        pieces.next();
                    }
                    if text.is_empty() {
                        continue;
                    }
                    out.extend_from_slice(b"<w:r>");
                    props.write(out);
                    let mut first = true;
                    for part in text.split('\t') {
                        if !first {
                            out.extend_from_slice(b"<w:tab/>");
                        }
                        first = false;
                        if part.is_empty() {
                            continue;
                        }
                        let keep = part.starts_with(' ') || part.ends_with(' ') || part.contains("  ");
                        out.extend_from_slice(if keep {
                            b"<w:t xml:space=\"preserve\">" as &[u8]
                        } else {
                            b"<w:t>"
                        });
                        push_text(out, part);
                        out.extend_from_slice(b"</w:t>");
                    }
                    out.extend_from_slice(b"</w:r>");
                }
            }
        }
        out.extend_from_slice(b"</w:p>");
        body.written += 1;
        body.last_was_table = false;
    }

    fn run_props(&self, style: &Style, body: &Body) -> RunProps {
        let inherited = &style.inherited;
        let raised = self.raised.last().copied().unwrap_or(0);
        let in_link = matches!(body.links.last(), Some(Some(_)));
        let font = match inherited.families.first() {
            Some(Family::Mono) => Font::Mono,
            Some(Family::Sans) => Font::Sans,
            Some(Family::Named(name)) if name.contains("mono") || name.contains("courier") => Font::Mono,
            _ => Font::Usual,
        };
        let half_points = (inherited.size * 2.0).round().clamp(2.0, 3276.0) as u16;
        let color = inherited.color;
        RunProps {
            style: in_link.then_some("Hyperlink"),
            font,
            bold: inherited.weight >= 600,
            italic: inherited.italic,
            caps: inherited.transform == Transform::Upper,
            small_caps: inherited.capitals != Capitals::Normal,
            strike: inherited.strike,
            color: (!in_link && color.3 > 0 && (color.0, color.1, color.2) != (0, 0, 0))
                .then_some([color.0, color.1, color.2]),
            size: if body.note || raised != 0 || half_points == 24 { 0 } else { half_points },
            underline: inherited.underline && !in_link,
            raised,
        }
    }

    fn text(&mut self, cx: &Cx, body: &mut Body, text: &str, parent: usize) {
        let style = cx.styled.get(parent).clone();
        let kept = style.inherited.spaces.kept;
        if kept == Kept::Nothing && text.chars().all(is_space) && body.paragraph.is_none() {
            return;
        }
        let props = self.run_props(&style, body);
        let transform = style.inherited.transform;
        let paragraph = self.paragraph(body);
        match kept {
            Kept::Nothing => {
                let mut collapsed = String::with_capacity(text.len());
                let mut space = paragraph.after_space;
                for c in text.chars() {
                    if is_space(c) {
                        if !space {
                            collapsed.push(' ');
                        }
                        space = true;
                    } else {
                        collapsed.push(c);
                        space = false;
                    }
                }
                if !collapsed.is_empty() {
                    paragraph.after_space = space;
                    let collapsed =
                        if transform == Transform::Lower { collapsed.to_lowercase() } else { collapsed };
                    paragraph.pieces.push(Piece::Text(props, collapsed));
                }
            }
            Kept::Lines | Kept::All => {
                let mut lines = text.split('\n').peekable();
                while let Some(line) = lines.next() {
                    let line = line.trim_end_matches('\r');
                    let line = if kept == Kept::Lines {
                        line.split(is_space).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
                    } else {
                        line.to_owned()
                    };
                    if !line.is_empty() {
                        paragraph.pieces.push(Piece::Text(props.clone(), line));
                        paragraph.after_space = false;
                    }
                    if lines.peek().is_some() {
                        paragraph.pieces.push(Piece::Raw(b"<w:r><w:br/></w:r>".to_vec()));
                        paragraph.after_space = true;
                    }
                }
            }
        }
    }

    /// Characters with their reading above them.
    fn ruby(&mut self, cx: &Cx, body: &mut Body, index: usize, style: &Style) {
        let props = self.run_props(style, body);
        let size = (style.inherited.size * 2.0).round().clamp(4.0, 200.0) as u32;
        let end = cx.doc.element(index).map_or(index, |e| e.close as usize);
        let (mut base, mut at) = (String::new(), index + 1);
        let paragraph = self.paragraph(body);
        while at < end {
            match &cx.doc.nodes()[at] {
                Node::Open(element) => {
                    let text = cx.doc.text_content(at);
                    match cx.doc.name(element) {
                        "rp" => {}
                        "rt" if !base.trim().is_empty() => {
                            let mut out = format!(
                                "<w:r><w:ruby><w:rubyPr><w:rubyAlign w:val=\"distributeSpace\"/><w:hps w:val=\"{}\"/>\
                                 <w:hpsRaise w:val=\"{}\"/><w:hpsBaseText w:val=\"{size}\"/><w:lid w:val=\"ja-JP\"/></w:rubyPr>\
                                 <w:rt><w:r><w:rPr><w:sz w:val=\"{0}\"/></w:rPr><w:t>",
                                size / 2,
                                size - 2
                            )
                            .into_bytes();
                            push_text(&mut out, text.trim());
                            out.extend_from_slice(b"</w:t></w:r></w:rt><w:rubyBase><w:r>");
                            props.write(&mut out);
                            out.extend_from_slice(b"<w:t>");
                            push_text(&mut out, base.trim());
                            out.extend_from_slice(b"</w:t></w:r></w:rubyBase></w:ruby></w:r>");
                            paragraph.pieces.push(Piece::Raw(out));
                            paragraph.after_space = false;
                            base.clear();
                        }
                        // A reading without characters is all there is.
                        "rt" => base.push_str(&format!("\u{ff08}{}\u{ff09}", text.trim())),
                        _ => base.push_str(&text),
                    }
                    at = element.close as usize;
                }
                Node::Text(text) => base.push_str(cx.doc.text(text)),
                _ => {}
            }
            at += 1;
        }
        if !base.trim().is_empty() {
            paragraph.pieces.push(Piece::Text(props, base.trim().to_owned()));
            paragraph.after_space = false;
        }
    }

    fn children(&mut self, cx: &Cx, body: &mut Body, index: usize) {
        let end = cx.doc.element(index).map_or(index, |e| e.close as usize);
        let mut at = index + 1;
        while at < end {
            match &cx.doc.nodes()[at] {
                Node::Open(element) => {
                    let close = element.close as usize;
                    self.node(cx, body, at);
                    at = close + 1;
                }
                Node::Text(text) => {
                    self.text(cx, body, cx.doc.text(text), index);
                    at += 1;
                }
                _ => at += 1,
            }
        }
    }

    fn node(&mut self, cx: &Cx, body: &mut Body, index: usize) {
        let Some(element) = cx.doc.element(index) else { return };
        let name = cx.doc.name(element);
        if matches!(name, "head" | "script" | "style" | "template" | "title" | "rt" | "rp" | "noscript") {
            return;
        }
        if !self.in_note && self.taken.contains(&(cx.chapter, index)) {
            return;
        }
        let style = cx.styled.get(index).clone();
        if style.is_hidden() || style.clipped {
            return;
        }
        if let Some(id) = cx.doc.attribute(element, "id") {
            if let Some(name) = self.bookmarks.get(&(cx.chapter, id.to_owned())).cloned() {
                let mark = self.bookmark(&name);
                match body.paragraph.as_mut() {
                    Some(paragraph) => paragraph.pieces.push(Piece::Raw(mark)),
                    None => body.bookmarks.push(mark),
                }
            }
        }
        match name {
            "br" => {
                let paragraph = self.paragraph(body);
                paragraph.pieces.push(Piece::Raw(b"<w:r><w:br/></w:r>".to_vec()));
                paragraph.after_space = true;
                return;
            }
            "hr" => {
                self.flush(body);
                let space = twips(body.space.clamp(0.0, 200.0));
                body.space = 0.0;
                let props = ParaProps { rule_below: true, before: space, ..ParaProps::default() };
                body.out.extend_from_slice(b"<w:p>");
                props.write(&mut body.out);
                body.out.extend_from_slice(b"</w:p>");
                body.written += 1;
                body.last_was_table = false;
                return;
            }
            "img" => {
                let source = cx.doc.attribute(element, "src").unwrap_or("");
                let alt = cx.doc.attribute(element, "alt").unwrap_or("");
                self.picture(cx, body, source, alt, &style);
                return;
            }
            "svg" => {
                // Pictures drawn in an SVG, like most covers.
                for (child, image) in cx.doc.descendants(index) {
                    if cx.doc.name(image) == "image" {
                        let source =
                            cx.doc.attribute(image, "xlink:href").or_else(|| cx.doc.attribute(image, "href"));
                        let child_style = cx.styled.get(child).clone();
                        self.picture(cx, body, source.unwrap_or(""), "", &child_style);
                    }
                }
                return;
            }
            "ruby" if !cx.doc.descendants(index).any(|(_, e)| cx.doc.name(e) == "img") => {
                self.ruby(cx, body, index, &style);
                return;
            }
            "a" => {
                self.link(cx, body, index);
                return;
            }
            _ => {}
        }
        if name == "table" || style.display == Display::Table {
            self.table(cx, body, index, &style);
            return;
        }
        if name == "ul" || name == "ol" {
            self.list(cx, body, index, &style);
            return;
        }
        let raised = match style.vertical {
            Vertical::Super => 1,
            Vertical::Sub => -1,
            Vertical::Raised(Length::Points(p)) if p > 0.0 => 1,
            Vertical::Raised(Length::Points(p)) if p < 0.0 => -1,
            _ => 0,
        };
        if raised != 0 {
            self.raised.push(raised);
        }
        if is_block(style.display) {
            self.block(cx, body, index, name, &style);
        } else {
            self.children(cx, body, index);
        }
        if raised != 0 {
            self.raised.pop();
        }
    }

    fn enter(&mut self, body: &mut Body, style: &Style, name: &str) {
        self.flush(body);
        let parent = self.blocks.last().cloned().unwrap_or_default();
        let edge = |side: usize| {
            length(style.margin[side], TEXT_WIDTH)
                + length(style.padding[side], TEXT_WIDTH)
                + style.border[side].size()
        };
        body.space = body.space.max(edge(0));
        if style.break_before == crate::layout::style::Break::Always {
            body.page_break = true;
        }
        let level = heading(name);
        let list_item = style.display == Display::ListItem || name == "li";
        let block = Block {
            left: parent.left + edge(3),
            right: parent.right + edge(1),
            indent: length(style.inherited.indent, TEXT_WIDTH),
            align: align(style),
            rtl: style.inherited.rtl,
            style: level.map(|l| format!("Heading{l}")),
            keep_next: level.is_some(),
            list_item,
            number: if list_item {
                let depth = self.lists.len().saturating_sub(1).min(8) as u8;
                self.lists.last().copied().flatten().map(|id| (id, depth))
            } else {
                None
            },
        };
        self.blocks.push(block);
    }

    fn leave(&mut self, body: &mut Body, style: &Style) {
        self.flush(body);
        self.blocks.pop();
        let bottom = length(style.margin[2], TEXT_WIDTH)
            + length(style.padding[2], TEXT_WIDTH)
            + style.border[2].size();
        body.space = body.space.max(bottom);
        if style.break_after == crate::layout::style::Break::Always {
            body.page_break = true;
        }
    }

    fn block(&mut self, cx: &Cx, body: &mut Body, index: usize, name: &str, style: &Style) {
        self.enter(body, style, name);
        self.children(cx, body, index);
        self.leave(body, style);
    }

    fn list(&mut self, cx: &Cx, body: &mut Body, index: usize, style: &Style) {
        let kind = match style.inherited.marker {
            Marker::None => None,
            Marker::Disc | Marker::Circle | Marker::Square => Some(0),
            Marker::Decimal | Marker::LeadingZero | Marker::LowerGreek => Some(1),
            Marker::LowerAlpha => Some(2),
            Marker::UpperAlpha => Some(3),
            Marker::LowerRoman => Some(4),
            Marker::UpperRoman => Some(5),
        };
        let element = cx.doc.element(index).expect("an element");
        let level = self.lists.len().min(8) as u8;
        let id = kind.map(|kind| {
            let start = (kind > 0)
                .then(|| cx.doc.attribute(element, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1));
            self.numbering.push((kind, start, level));
            self.numbering.len() as u32
        });
        self.lists.push(id);
        self.block(cx, body, index, "ul", style);
        self.lists.pop();
    }

    fn link(&mut self, cx: &Cx, body: &mut Body, index: usize) {
        let element = cx.doc.element(index).expect("an element");
        let href = cx.doc.attribute(element, "href").unwrap_or("");
        if let Some(&(chapter, note)) = self.notes.get(&(cx.chapter, index)) {
            if !self.in_note {
                self.footnote(body, chapter, note);
                return;
            }
        }
        let mut start = None;
        if let Some(inside) = href.strip_prefix('/') {
            let (target, fragment) = inside.split_once('#').unwrap_or((inside, ""));
            if let Some(&chapter) = self.chapters.get(target) {
                // The way back from a note to where it was called.
                if self.in_note && self.anchors.contains(&(chapter, fragment.to_owned())) {
                    return;
                }
                if let Some(name) = self.bookmarks.get(&(chapter, fragment.to_owned())) {
                    let mut tag = b"<w:hyperlink".to_vec();
                    push_attribute(&mut tag, "w:anchor", name);
                    tag.extend_from_slice(b">");
                    start = Some(tag);
                }
            }
        } else if path::scheme(href).is_some() {
            let id = match self.hyperlinks.get(href) {
                Some(id) => id.clone(),
                None => {
                    let id = self.rel("hyperlink", href, true);
                    self.hyperlinks.insert(href.to_owned(), id.clone());
                    id
                }
            };
            let mut tag = b"<w:hyperlink".to_vec();
            push_attribute(&mut tag, "r:id", &id);
            tag.extend_from_slice(b">");
            start = Some(tag);
        }
        // Links do not nest.
        if matches!(body.links.last(), Some(Some(_))) {
            start = None;
        }
        if let (Some(tag), Some(paragraph)) = (&start, body.paragraph.as_mut()) {
            if !paragraph.link_open {
                paragraph.pieces.push(Piece::Raw(tag.clone()));
                paragraph.link_open = true;
            }
        }
        let opened = start.is_some();
        body.links.push(start);
        let style = cx.styled.get(index).clone();
        if is_block(style.display) {
            self.block(cx, body, index, "a", &style);
        } else {
            self.children(cx, body, index);
        }
        body.links.pop();
        if opened {
            if let Some(paragraph) = body.paragraph.as_mut() {
                if paragraph.link_open {
                    paragraph.pieces.push(Piece::Raw(b"</w:hyperlink>".to_vec()));
                    paragraph.link_open = false;
                }
            }
        }
    }

    fn footnote(&mut self, body: &mut Body, chapter: usize, note: usize) {
        let book = self.book;
        let styled = self.styled;
        let cx = Cx {
            doc: &book.chapters[chapter].document,
            styled: &styled[chapter],
            chapter,
            path: &book.chapters[chapter].path,
        };
        let mut inside = Body { note: true, note_mark: true, ..Body::default() };
        let blocks = std::mem::take(&mut self.blocks);
        let lists = std::mem::take(&mut self.lists);
        let raised = std::mem::take(&mut self.raised);
        self.in_note = true;
        self.children(&cx, &mut inside, note);
        self.flush(&mut inside);
        if inside.note_mark {
            // A note with nothing in it still shows its number.
            self.paragraph(&mut inside).pieces.push(Piece::Text(RunProps::default(), "\u{a0}".into()));
            self.flush(&mut inside);
        }
        self.in_note = false;
        self.blocks = blocks;
        self.lists = lists;
        self.raised = raised;
        self.footnotes.push(inside.out);
        let id = self.footnotes.len();
        let paragraph = self.paragraph(body);
        paragraph.pieces.push(Piece::Raw(
            format!("<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"{id}\"/></w:r>")
                .into_bytes(),
        ));
        paragraph.after_space = false;
    }

    fn media(&mut self, target: &str) -> Option<(String, f32, f32)> {
        if !self.media.contains_key(target) {
            let made = self.pictures.remove(target).and_then(|(data, kind)| {
                let (width, height) = images::dimensions(&data.bytes(), &kind)?;
                let extension = match kind.as_str() {
                    "image/jpeg" => "jpeg",
                    "image/gif" => "gif",
                    _ => "png",
                };
                let name = format!("media/image{}.{extension}", self.files.len() + 1);
                self.files.push((format!("word/{name}"), data));
                let rel = self.rel("image", &name, false);
                Some(Media { rel, width, height })
            });
            self.media.insert(target.to_owned(), made);
        }
        self.media[target].as_ref().map(|m| (m.rel.clone(), m.width, m.height))
    }

    fn picture(&mut self, cx: &Cx, body: &mut Body, source: &str, alt: &str, style: &Style) {
        let target = match source.strip_prefix('/') {
            Some(inside) => inside.split('#').next().unwrap_or("").to_owned(),
            None if source.starts_with("data:") || path::scheme(source).is_some() => return,
            None => path::resolve(cx.path, source).0,
        };
        let Some((rel, pixels_wide, pixels_high)) = self.media(&target) else { return };
        // CSS pixels are three quarters of a point.
        let natural = (pixels_wide * 0.75, pixels_high * 0.75);
        let ratio = if natural.0 > 0.0 { natural.1 / natural.0 } else { 1.0 };
        let (mut width, mut height) = match (style.width.of(TEXT_WIDTH), style.height.of(TEXT_HEIGHT)) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => (w, h),
            (Some(w), _) if w > 0.0 => (w, w * ratio),
            (_, Some(h)) if h > 0.0 => (h / ratio.max(0.001), h),
            _ => natural,
        };
        let scale = (TEXT_WIDTH / width).min(TEXT_HEIGHT / height).min(1.0);
        width = (width * scale).max(1.0);
        height = (height * scale).max(1.0);
        let (cx_emu, cy_emu) = ((width * EMU_PER_POINT) as u64, (height * EMU_PER_POINT) as u64);
        self.drawings += 1;
        let n = self.drawings;
        let mut out = Vec::with_capacity(1024);
        out.extend_from_slice(
            format!(
                "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx_emu}\" cy=\"{cy_emu}\"/><wp:docPr id=\"{n}\" name=\"Picture {n}\""
            )
            .as_bytes(),
        );
        if !alt.is_empty() {
            push_attribute(&mut out, "descr", alt);
        }
        out.extend_from_slice(
            format!(
                "/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
                 <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
                 <pic:pic><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"Picture {n}\"/><pic:cNvPicPr/></pic:nvPicPr>\
                 <pic:blipFill><a:blip r:embed=\"{rel}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
                 <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx_emu}\" cy=\"{cy_emu}\"/></a:xfrm>\
                 <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>\
                 </wp:inline></w:drawing></w:r>"
            )
            .as_bytes(),
        );
        let paragraph = self.paragraph(body);
        paragraph.pieces.push(Piece::Raw(out));
        paragraph.after_space = false;
    }

    /// The rows of a table, not those of tables inside it.
    fn rows(&self, cx: &Cx, index: usize, rows: &mut Vec<usize>, captions: &mut Vec<usize>) {
        for (child, element) in cx.doc.children(index) {
            let display = cx.styled.get(child).display;
            let name = cx.doc.name(element);
            if name == "tr" || display == Display::Row {
                rows.push(child);
            } else if name == "caption" || display == Display::Caption {
                captions.push(child);
            } else if matches!(name, "thead" | "tbody" | "tfoot")
                || matches!(display, Display::HeaderGroup | Display::RowGroup | Display::FooterGroup)
            {
                self.rows(cx, child, rows, captions);
            }
        }
    }

    fn table(&mut self, cx: &Cx, body: &mut Body, index: usize, style: &Style) {
        self.flush(body);
        let mut rows = Vec::new();
        let mut captions = Vec::new();
        self.rows(cx, index, &mut rows, &mut captions);
        for caption in captions {
            let caption_style = cx.styled.get(caption).clone();
            self.block(cx, body, caption, "caption", &caption_style);
        }
        if rows.is_empty() {
            self.block(cx, body, index, "div", style);
            return;
        }
        // Lay the cells on a grid, as the spans say.
        let mut grid: Vec<Vec<Slot>> = Vec::with_capacity(rows.len());
        let mut below: Vec<(usize, usize, usize)> = Vec::new(); // column, columns, rows left
        let mut columns = 0;
        for &row in &rows {
            let mut slots = Vec::new();
            let mut column = 0;
            let mut cells = cx
                .doc
                .children(row)
                .filter(|(child, element)| {
                    matches!(cx.doc.name(element), "td" | "th")
                        || cx.styled.get(*child).display == Display::Cell
                })
                .peekable();
            loop {
                if let Some(span) = below.iter_mut().find(|b| b.0 == column && b.2 > 0) {
                    span.2 -= 1;
                    slots.push(Slot::Below { columns: span.1 });
                    column += span.1;
                    continue;
                }
                let Some((cell, element)) = cells.next() else { break };
                let number = |name: &str| {
                    cx.doc.attribute(element, name).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1)
                };
                let (wide, high) = (number("colspan").clamp(1, 63), number("rowspan").clamp(1, 1000));
                if high > 1 {
                    below.retain(|b| b.2 > 0);
                    below.push((column, wide, high - 1));
                }
                slots.push(Slot::Cell { index: cell, columns: wide, first_of_rows: high > 1 });
                column += wide;
            }
            // Spans from above that end the row.
            while let Some(span) = below.iter_mut().find(|b| b.0 == column && b.2 > 0) {
                span.2 -= 1;
                slots.push(Slot::Below { columns: span.1 });
                column += span.1;
            }
            columns = columns.max(column);
            grid.push(slots);
        }
        let columns = columns.clamp(1, 63);
        let width = twips(TEXT_WIDTH) / columns as i32;
        let element = cx.doc.element(index).expect("an element");
        let bordered = cx.doc.attribute(element, "border").is_some_and(|b| b.trim() != "0")
            || style.border.iter().any(|b| b.size() > 0.0)
            || rows.iter().any(|&row| {
                cx.doc
                    .children(row)
                    .any(|(cell, _)| cx.styled.get(cell).border.iter().any(|b| b.size() > 0.0))
            });
        let out = &mut body.out;
        out.extend_from_slice(b"<w:tbl><w:tblPr>");
        out.extend_from_slice(if bordered {
            b"<w:tblStyle w:val=\"TableGrid\"/>" as &[u8]
        } else {
            b"<w:tblStyle w:val=\"TablePlain\"/>"
        });
        out.extend_from_slice(
            b"<w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblLook w:val=\"04A0\"/></w:tblPr><w:tblGrid>",
        );
        for _ in 0..columns {
            out.extend_from_slice(format!("<w:gridCol w:w=\"{width}\"/>").as_bytes());
        }
        out.extend_from_slice(b"</w:tblGrid>");
        let blocks = std::mem::take(&mut self.blocks);
        let lists = std::mem::take(&mut self.lists);
        for (row, slots) in rows.iter().zip(grid) {
            let header = cx.doc.children(*row).all(|(_, e)| cx.doc.name(e) == "th")
                && cx.doc.children(*row).next().is_some();
            body.out.extend_from_slice(b"<w:tr>");
            if header {
                body.out.extend_from_slice(b"<w:trPr><w:tblHeader/></w:trPr>");
            }
            let mut used = 0;
            for slot in slots {
                let (wide, cell) = match slot {
                    Slot::Cell { index, columns, first_of_rows } => ((columns, first_of_rows), Some(index)),
                    Slot::Below { columns } => ((columns, false), None),
                };
                used += wide.0;
                body.out.extend_from_slice(
                    format!("<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/>", width * wide.0 as i32)
                        .as_bytes(),
                );
                if wide.0 > 1 {
                    body.out.extend_from_slice(format!("<w:gridSpan w:val=\"{}\"/>", wide.0).as_bytes());
                }
                if wide.1 {
                    body.out.extend_from_slice(b"<w:vMerge w:val=\"restart\"/>");
                } else if cell.is_none() {
                    body.out.extend_from_slice(b"<w:vMerge/>");
                }
                if let Some(cell) = cell {
                    if let Some(color) = cx.styled.get(cell).background.filter(|c| c.3 > 0) {
                        body.out.extend_from_slice(
                            format!(
                                "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{:02X}{:02X}{:02X}\"/>",
                                color.0, color.1, color.2
                            )
                            .as_bytes(),
                        );
                    }
                }
                body.out.extend_from_slice(b"</w:tcPr>");
                let before = body.written;
                if let Some(cell) = cell {
                    self.blocks = vec![Block::default()];
                    body.space = 0.0;
                    let cell_style = cx.styled.get(cell).clone();
                    let name = cx.doc.element(cell).map(|e| cx.doc.name(e)).unwrap_or("td");
                    let raised = std::mem::take(&mut self.raised);
                    self.enter(body, &cell_style, name);
                    // A cell's own padding is the table's business.
                    if let Some(block) = self.blocks.last_mut() {
                        block.left = 0.0;
                        block.right = 0.0;
                    }
                    body.space = 0.0;
                    self.children(cx, body, cell);
                    self.flush(body);
                    self.blocks.clear();
                    self.raised = raised;
                    body.space = 0.0;
                    body.page_break = false;
                }
                if body.written == before || body.last_was_table {
                    let marks: Vec<u8> = body.bookmarks.drain(..).flatten().collect();
                    body.out.extend_from_slice(b"<w:p>");
                    body.out.extend_from_slice(&marks);
                    body.out.extend_from_slice(b"</w:p>");
                    body.written += 1;
                    body.last_was_table = false;
                }
                body.out.extend_from_slice(b"</w:tc>");
            }
            for _ in used..columns {
                body.out.extend_from_slice(
                    format!("<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/></w:tcPr><w:p/></w:tc>")
                        .as_bytes(),
                );
            }
            body.out.extend_from_slice(b"</w:tr>");
        }
        body.out.extend_from_slice(b"</w:tbl>");
        self.blocks = blocks;
        self.lists = lists;
        body.last_was_table = true;
        body.space = body.space.max(6.0);
    }
}

/// Elements a link points at as a note: marked as one, or an aside, a list
/// item or a paragraph that the link's own markup calls a note.
fn note_target(doc: &Document, styled: &Styled, called_a_note: bool, target: usize) -> bool {
    let Some(element) = doc.element(target) else { return false };
    if heading(doc.name(element)).is_some() || !is_block(styled.get(target).display) {
        return false;
    }
    called_a_note || says(doc, element, &["footnote", "endnote", "rearnote", "note"])
}

/// Whether an element's `epub:type` or `role` has one of these words.
fn says(doc: &Document, element: &crate::book::Element, words: &[&str]) -> bool {
    let kind = doc.attribute(element, "epub:type").unwrap_or("");
    let role = doc.attribute(element, "role").unwrap_or("");
    words.iter().any(|w| kind.split_whitespace().any(|k| k == *w) || role.strip_prefix("doc-") == Some(w))
}

/// Whether nothing but titles is left of a chapter once its notes are taken.
fn only_titles_left(doc: &Document, chapter: usize, taken: &FxHashSet<(usize, usize)>) -> bool {
    let body = doc.body();
    let end = doc.element(body).map_or(body, |e| e.close as usize);
    let mut at = body + 1;
    while at < end {
        match &doc.nodes()[at] {
            Node::Open(element) => {
                if taken.contains(&(chapter, at)) || heading(doc.name(element)).is_some() {
                    at = element.close as usize;
                } else if matches!(doc.name(element), "img" | "svg") {
                    return false;
                }
            }
            Node::Text(text) if !doc.text(text).trim().is_empty() => return false,
            _ => {}
        }
        at += 1;
    }
    true
}

fn contents_title(language: &str) -> &'static str {
    match language.split('-').next().unwrap_or("") {
        "pt" => "Sumário",
        "es" => "Índice",
        "fr" => "Table des matières",
        "de" => "Inhalt",
        "it" => "Indice",
        _ => "Contents",
    }
}

pub(crate) fn write(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let Parts { document, notes, rels, media, numbering } = parts(book);
    let mut footnotes = Vec::new();
    footnotes.extend_from_slice(parts::FOOTNOTES_START.as_bytes());
    for (n, note) in notes.iter().enumerate() {
        footnotes.extend_from_slice(format!("<w:footnote w:id=\"{}\">", n + 1).as_bytes());
        footnotes.extend_from_slice(note);
        footnotes.extend_from_slice(b"</w:footnote>");
    }
    footnotes.extend_from_slice(b"</w:footnotes>");
    let styles = parts::styles(book.metadata.language());
    let mut files = vec![
        Packed::deflated("[Content_Types].xml", parts::content_types().into_bytes()),
        Packed::deflated("_rels/.rels", parts::ROOT_RELS.as_bytes().to_vec()),
        Packed::deflated("docProps/core.xml", parts::core(&book.metadata, timestamp).into_bytes()),
        Packed::deflated("docProps/app.xml", parts::APP.as_bytes().to_vec()),
        Packed::deflated("word/document.xml", document),
        Packed::deflated("word/styles.xml", styles.into_bytes()),
        Packed::deflated("word/numbering.xml", parts::numbering(&numbering).into_bytes()),
        Packed::deflated("word/footnotes.xml", footnotes),
        Packed::deflated("word/settings.xml", parts::SETTINGS.as_bytes().to_vec()),
        Packed::deflated("word/_rels/document.xml.rels", parts::document_rels(&rels).into_bytes()),
    ];
    files.extend(media.into_iter().map(|(name, data)| Packed::stored(name, data)));
    zip(&files, out)
}

/// The same document, for formats that say it in other words.
pub(crate) fn made(book: &Book) -> super::made::Made {
    let Parts { document, notes, rels, media, numbering } = parts(book);
    let (document, rels) = (String::from_utf8_lossy(&document), String::from_utf8_lossy(&rels));
    super::made::read(&document, &notes, &rels, media, numbering)
}

struct Parts {
    document: Vec<u8>,
    notes: Vec<Vec<u8>>,
    rels: Vec<u8>,
    media: Vec<(String, Blob)>,
    numbering: Vec<(u32, Option<u32>, u8)>,
}

/// The pictures of a book as Word takes them, made all at the same time.
fn pictures(book: &Book) -> FxHashMap<&str, (Blob, String)> {
    let by_path: FxHashMap<&str, &Resource> = book.resources.iter().map(|r| (r.path.as_str(), r)).collect();
    let prepare = |resource: &'_ &Resource| {
        let lookup = |href: &str| {
            let wanted = path::resolve(&resource.path, href).0;
            by_path.get(wanted.as_str()).map(|r| r.data.bytes())
        };
        match images::prepare(&resource.data.bytes(), &resource.media_type, &PICTURES, &lookup) {
            Ok(Some((data, kind))) => Some((Blob::from(data), kind.to_owned())),
            Ok(None) => Some((resource.data.clone(), resource.media_type.clone())),
            Err(_) => None,
        }
    };
    let found: Vec<&Resource> = book.resources.iter().filter(|r| r.is_image()).collect();
    let made: Vec<_> = found.par_iter().map(prepare).collect();
    found.into_iter().zip(made).filter_map(|(r, made)| Some((r.path.as_str(), made?))).collect()
}

fn parts(book: &Book) -> Parts {
    let sheets = Sheets::new(book, (TEXT_WIDTH, TEXT_HEIGHT));
    let styled: Vec<Styled> = book.chapters.par_iter().map(|c| sheets.apply(c)).collect();
    let chapters: FxHashMap<&str, usize> =
        book.chapters.iter().enumerate().map(|(i, c)| (c.path.as_str(), i)).collect();
    let ids: Vec<FxHashMap<&str, usize>> = book
        .chapters
        .iter()
        .map(|c| {
            let doc = &c.document;
            doc.descendants(0).filter_map(|(i, e)| doc.attribute(e, "id").map(|id| (id, i))).collect()
        })
        .collect();

    // What links point at: bookmarks, or notes.
    let mut targets: FxHashSet<(usize, String)> = FxHashSet::default();
    let mut notes = FxHashMap::default();
    let mut taken = FxHashSet::default();
    let mut anchors = FxHashSet::default();
    let split = |href: &str| -> Option<(usize, String)> {
        let inside = href.strip_prefix('/')?;
        let (target, fragment) = inside.split_once('#').unwrap_or((inside, ""));
        Some((*chapters.get(target)?, fragment.to_owned()))
    };
    for entry in &book.toc {
        if let Some(target) = split(&entry.href) {
            targets.insert(target);
        }
    }
    for (chapter, c) in book.chapters.iter().enumerate() {
        let doc = &c.document;
        for (index, element) in doc.descendants(0) {
            let Some((target, fragment)) = doc.attribute(element, "href").and_then(split) else { continue };
            if doc.name(element) == "a" && !fragment.is_empty() {
                if let Some(&note) = ids[target].get(fragment.as_str()) {
                    let inside_note = taken.contains(&(chapter, index));
                    let contains_anchor = note <= index
                        && book.chapters[target]
                            .document
                            .element(note)
                            .is_some_and(|e| e.close as usize > index)
                        && target == chapter;
                    if !inside_note
                        && !contains_anchor
                        && note_target(
                            &book.chapters[target].document,
                            &styled[target],
                            says(doc, element, &["noteref"]),
                            note,
                        )
                    {
                        notes.insert((chapter, index), (target, note));
                        taken.insert((target, note));
                        if let Some(id) = doc.attribute(element, "id") {
                            anchors.insert((chapter, id.to_owned()));
                        }
                        // `<sup id="r1"><a href="#n1">` comes back to the sup.
                        if let Some(parent) = (0..index)
                            .rev()
                            .find(|&p| doc.element(p).is_some_and(|e| e.close as usize > index))
                        {
                            if let Some(id) = doc.element(parent).and_then(|e| doc.attribute(e, "id")) {
                                anchors.insert((chapter, id.to_owned()));
                            }
                        }
                        continue;
                    }
                }
            }
            targets.insert((target, fragment));
        }
    }
    let mut bookmarks = FxHashMap::default();
    let mut names: Vec<&(usize, String)> = targets.iter().collect();
    names.sort();
    for (n, target) in names.into_iter().enumerate() {
        bookmarks.insert(target.clone(), format!("_L{}", n + 1));
    }

    let mut writer = Writer {
        pictures: pictures(book),
        book,
        styled: &styled,
        chapters: chapters.clone(),
        ids,
        bookmarks,
        bookmark_ids: 0,
        notes,
        taken,
        anchors,
        rels: Vec::new(),
        rel_count: 0,
        hyperlinks: FxHashMap::default(),
        media: FxHashMap::default(),
        files: Vec::new(),
        drawings: 0,
        numbering: Vec::new(),
        footnotes: Vec::new(),
        blocks: Vec::new(),
        lists: Vec::new(),
        raised: Vec::new(),
        in_note: false,
    };
    let _ = &writer.ids;

    let order: Vec<usize> = (0..book.chapters.len())
        .filter(|&i| !book.chapters[i].auxiliary)
        .chain((0..book.chapters.len()).filter(|&i| book.chapters[i].auxiliary))
        .filter(|&i| {
            let doc = &book.chapters[i].document;
            let has_notes = writer.taken.iter().any(|t| t.0 == i);
            !(has_notes && only_titles_left(doc, i, &writer.taken))
        })
        .collect();
    let is_cover_page = |i: usize| {
        let doc = &book.chapters[i].document;
        doc.text_content(doc.body()).trim().is_empty()
            && doc.descendants(doc.body()).any(|(_, e)| matches!(doc.name(e), "img" | "image"))
    };
    let mut body = Body::default();
    let cover_first = order.first().is_some_and(|&i| is_cover_page(i));
    if !cover_first {
        if let Some(cover) = &book.cover {
            let cx = Cx { doc: &book.chapters[0].document, styled: &styled[0], chapter: 0, path: "" };
            writer.blocks = vec![Block { align: Some("center"), ..Block::default() }];
            writer.picture(&cx, &mut body, &format!("/{cover}"), "", &Style::default());
            writer.flush(&mut body);
            body.page_break = true;
        }
    }

    let language = book.metadata.language().to_owned();
    for (n, &i) in order.iter().enumerate() {
        let chapter = &book.chapters[i];
        let cx = Cx { doc: &chapter.document, styled: &styled[i], chapter: i, path: &chapter.path };
        if n > 0 || (!cover_first && book.cover.is_some()) {
            body.page_break = true;
        }
        // The contents, after the cover.
        let contents_here = book.toc.len() >= 2 && (n == 0 && !cover_first || n == 1 && cover_first);
        if contents_here {
            contents(&mut writer, &mut body, &language);
            body.page_break = true;
        }
        if let Some(name) = writer.bookmarks.get(&(i, String::new())).cloned() {
            let mark = writer.bookmark(&name);
            body.bookmarks.push(mark);
        }
        writer.blocks = vec![Block::default()];
        writer.lists.clear();
        writer.raised.clear();
        body.space = 0.0;
        writer.children(&cx, &mut body, chapter.document.body());
        writer.flush(&mut body);
    }
    if order.len() == 1 && cover_first && book.toc.len() >= 2 {
        contents(&mut writer, &mut body, &language);
    }
    if body.last_was_table || body.written == 0 || !body.bookmarks.is_empty() {
        let marks: Vec<u8> = body.bookmarks.drain(..).flatten().collect();
        body.out.extend_from_slice(b"<w:p>");
        body.out.extend_from_slice(&marks);
        body.out.extend_from_slice(b"</w:p>");
    }

    let mut document = Vec::with_capacity(body.out.len() + 2048);
    document.extend_from_slice(parts::DOCUMENT_START.as_bytes());
    document.extend_from_slice(&body.out);
    document.extend_from_slice(parts::SECTION.as_bytes());
    document.extend_from_slice(b"</w:body></w:document>");

    Parts {
        document,
        notes: writer.footnotes,
        rels: writer.rels,
        media: writer.files,
        numbering: writer.numbering,
    }
}

/// A table of contents as Word makes one: a field it can bring up to date,
/// already holding the entries.
fn contents(writer: &mut Writer, body: &mut Body, language: &str) {
    writer.flush(body);
    let out = &mut body.out;
    out.extend_from_slice(b"<w:p><w:pPr><w:pStyle w:val=\"TOCHeading\"/></w:pPr><w:r><w:t>");
    push_text(out, contents_title(language));
    out.extend_from_slice(b"</w:t></w:r></w:p>");
    let count = writer.book.toc.len();
    for (n, entry) in writer.book.toc.iter().enumerate() {
        let level = entry.level.clamp(1, 9);
        out.extend_from_slice(format!("<w:p><w:pPr><w:pStyle w:val=\"TOC{level}\"/></w:pPr>").as_bytes());
        if n == 0 {
            out.extend_from_slice(
                b"<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"1-3\" \\h \\z \\u </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>",
            );
        }
        let target = entry.href.strip_prefix('/').map(|inside| {
            let (path, fragment) = inside.split_once('#').unwrap_or((inside, ""));
            (path.to_owned(), fragment.to_owned())
        });
        let name = target
            .and_then(|(path, fragment)| writer.chapters.get(path.as_str()).map(|&c| (c, fragment)))
            .and_then(|key| writer.bookmarks.get(&key).cloned());
        if let Some(name) = &name {
            out.extend_from_slice(b"<w:hyperlink");
            push_attribute(out, "w:anchor", name);
            out.extend_from_slice(b" w:history=\"1\">");
        }
        out.extend_from_slice(b"<w:r><w:t>");
        push_text(out, &entry.title);
        out.extend_from_slice(b"</w:t></w:r>");
        if name.is_some() {
            out.extend_from_slice(b"</w:hyperlink>");
        }
        if n + 1 == count {
            out.extend_from_slice(b"<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>");
        }
        out.extend_from_slice(b"</w:p>");
        body.written += 1;
    }
    body.last_was_table = false;
}
