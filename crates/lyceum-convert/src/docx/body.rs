//! The body of a Word document, written as XHTML: paragraphs with their
//! style's class, runs as `b`/`i`/`u`/`s`/`sup`/`sub` and spans, lists with
//! their markers as text, tables with merged cells, pictures, notes.
use super::numbering::Numbering;
use super::styles::{ParaProps, RunProps, Styles};
use super::xml::Xml;
use super::Part;
use crate::book::build::{escape, escape_attribute};
use rustc_hash::FxHashMap;
use std::fmt::Write;

/// Notes, as they are first referenced.
#[derive(Default)]
pub(super) struct Notes {
    /// Kind (`footnote`/`endnote`), id, number shown.
    pub order: Vec<(&'static str, String, String)>,
    pub seen: FxHashMap<(&'static str, String), String>,
    footnotes: u32,
    endnotes: u32,
}

impl Notes {
    /// The number shown for a note, given when first seen.
    fn number(&mut self, kind: &'static str, id: &str) -> String {
        if let Some(number) = self.seen.get(&(kind, id.to_owned())) {
            return number.clone();
        }
        let number = if kind == "footnote" {
            self.footnotes += 1;
            self.footnotes.to_string()
        } else {
            self.endnotes += 1;
            crate::util::numbers::roman(self.endnotes).to_lowercase()
        };
        self.seen.insert((kind, id.to_owned()), number.clone());
        self.order.push((kind, id.to_owned(), number.clone()));
        number
    }
}

/// Shared by every part written: classes of the styles, pictures, notes.
pub(super) struct Shared<'a> {
    pub styles: &'a Styles,
    pub numbering: Numbering,
    pub notes: Notes,
    /// CSS rules by class.
    pub classes: FxHashMap<String, String>,
    /// Pictures asked for, by part path: book path, or None when unusable.
    pub pictures: FxHashMap<String, Option<String>>,
    pub picture_files: Vec<(String, Vec<u8>)>,
    pub unusable_pictures: usize,
    /// Reads a file of the package.
    pub read: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Format {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    vertical: Option<&'static str>,
    style: String,
}

struct Segment {
    format: Format,
    link: Option<String>,
    html: String,
}

struct Field {
    instruction: String,
    in_result: bool,
    link: Option<String>,
}

pub(super) struct Walker<'a, 'b> {
    pub x: Xml<'a>,
    pub part: &'a Part,
    pub shared: &'b mut Shared<'a>,
    /// Where links to the main text point from this part.
    pub main_file: &'static str,
    pub out: String,
    /// Ids of bookmarks found between paragraphs, for the next one.
    pending_ids: Vec<String>,
    /// Blocks met inside a paragraph, like text boxes, written after it.
    after: Vec<String>,
    fields: Vec<Field>,
    page_break: bool,
    /// Put before the first paragraph written, like a note's number.
    pub prefix: Option<String>,
}

impl<'a, 'b> Walker<'a, 'b> {
    pub fn new(x: Xml<'a>, part: &'a Part, shared: &'b mut Shared<'a>, main_file: &'static str) -> Self {
        Walker {
            x,
            part,
            shared,
            main_file,
            out: String::new(),
            pending_ids: Vec::new(),
            after: Vec::new(),
            fields: Vec::new(),
            page_break: false,
            prefix: None,
        }
    }

    pub fn blocks(&mut self, parent: usize) {
        let children: Vec<(usize, &str)> = self.x.children(parent).collect();
        for (index, name) in children {
            match name {
                "p" => self.paragraph(index),
                "tbl" => self.table(index),
                "sdt" => {
                    if let Some(content) = self.x.child(index, "sdtContent") {
                        self.blocks(content);
                    }
                }
                "customXml" | "ins" | "moveTo" | "txbxContent" => self.blocks(index),
                "bookmarkStart" => {
                    if let Some(name) = bookmark(&self.x, index) {
                        self.pending_ids.push(name);
                    }
                }
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, p: usize) {
        let x = &self.x;
        let props = x.child(p, "pPr");
        let style = props.and_then(|pr| x.child_val(pr, "pStyle"));
        let (style_para, style_run) = self.shared.styles.paragraph(style);
        let direct = props.map(|pr| ParaProps::read(x, pr)).unwrap_or_default();
        let mut para = style_para.clone();
        para.overlay(&direct);
        let heading = self.shared.styles.heading_level(style, &para);

        let mut marker = None;
        let mut list_props = ParaProps::default();
        if let Some((id, level)) = para.numbering.clone().filter(|(id, _)| id != "0") {
            if let Some(definition) = self.shared.numbering.level(&id, level) {
                list_props = definition.para.clone();
            }
            marker = self.shared.numbering.next(&id, level);
        }

        let mut segments = Vec::new();
        self.inline(p, &style_run, None, &mut segments);
        let class = self.class(style, &style_para, &style_run);
        let mut css = String::new();
        if marker.is_some() {
            // The list's indents, unless the paragraph sets its own.
            let mut indents = list_props;
            indents.overlay(&direct);
            indents.css(&mut css);
        } else {
            direct.css(&mut css);
        }
        if std::mem::take(&mut self.page_break) && !css.contains("page-break-before") {
            css.push_str("page-break-before: always; ");
        }
        let tag = heading.map_or("p".to_owned(), |level| format!("h{level}"));
        let _ = write!(self.out, "<{tag} class=\"{class}\"");
        if let Some(id) = self.pending_ids.first() {
            let _ = write!(self.out, " id=\"{}\"", escape_attribute(id));
        }
        if !css.is_empty() {
            let _ = write!(self.out, " style=\"{}\"", escape_attribute(css.trim_end()));
        }
        if para.rtl == Some(true) {
            self.out.push_str(" dir=\"rtl\"");
        }
        self.out.push('>');
        // Other ids found between paragraphs.
        for id in self.pending_ids.drain(..).skip(1) {
            let _ = write!(self.out, "<a id=\"{}\"></a>", escape_attribute(&id));
        }
        if let Some(prefix) = self.prefix.take() {
            self.out.push_str(&prefix);
        }
        if let Some(marker) = marker.filter(|m| !m.is_empty()) {
            let _ = write!(self.out, "<span class=\"marker\">{}</span> ", escape(&marker));
        }
        let empty = segments.iter().all(|s| s.html.is_empty());
        render(&segments, &mut self.out);
        if empty {
            self.out.push('\u{a0}');
        }
        let _ = writeln!(self.out, "</{tag}>");
        for block in self.after.drain(..) {
            self.out.push_str(&block);
        }
    }

    /// The class of a paragraph style, with its rule.
    fn class(&mut self, style: Option<&str>, para: &ParaProps, run: &RunProps) -> String {
        let id = style.or(self.shared.styles.default_paragraph.as_deref()).unwrap_or("Normal");
        let class: String =
            id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
        let class = format!("s-{class}");
        if !self.shared.classes.contains_key(&class) {
            let mut css = String::new();
            let mut para = para.clone();
            para.numbering = None;
            para.css(&mut css);
            run.css(&self.shared.styles.default_run, &mut css);
            self.shared.classes.insert(class.clone(), css);
        }
        class
    }

    fn skipping(&self) -> bool {
        self.fields.iter().any(|f| !f.in_result)
    }

    fn current_link(&self, link: &Option<String>) -> Option<String> {
        link.clone().or_else(|| self.fields.iter().rev().find_map(|f| f.link.clone()))
    }

    fn inline(&mut self, parent: usize, base: &RunProps, link: Option<String>, out: &mut Vec<Segment>) {
        let children: Vec<(usize, &str)> = self.x.children(parent).collect();
        for (index, name) in children {
            match name {
                "r" => self.run(index, base, &link, out),
                "hyperlink" => {
                    let target = self
                        .x
                        .attribute(index, "id")
                        .and_then(|id| self.part.rels.get(id))
                        .map(|r| r.0.clone());
                    let target = target.or_else(|| self.x.attribute(index, "anchor").map(|a| self.anchor(a)));
                    self.inline(index, base, target.or(link.clone()), out);
                }
                "fldSimple" => {
                    let instruction = self.x.attribute(index, "instr").unwrap_or("");
                    let target = field_link(instruction).map(|t| self.resolve_field_link(&t));
                    self.inline(index, base, target.or(link.clone()), out);
                }
                "ins" | "moveTo" | "smartTag" | "customXml" | "dir" | "bdo" => {
                    self.inline(index, base, link.clone(), out)
                }
                "sdt" => {
                    if let Some(content) = self.x.child(index, "sdtContent") {
                        self.inline(content, base, link.clone(), out);
                    }
                }
                "bookmarkStart" => {
                    if let Some(id) = bookmark(&self.x, index) {
                        out.push(raw(format!("<a id=\"{}\"></a>", escape_attribute(&id))));
                    }
                }
                "oMathPara" | "oMath" => {
                    let text: String =
                        self.x.find_all(index, "t").map(|t| self.x.text(t)).collect::<Vec<_>>().join("");
                    if !text.is_empty() {
                        out.push(raw(format!("<i class=\"math\">{}</i>", escape(&text))));
                    }
                }
                _ => {}
            }
        }
    }

    fn run(&mut self, r: usize, base: &RunProps, link: &Option<String>, out: &mut Vec<Segment>) {
        let x = &self.x;
        let props = x.child(r, "rPr");
        let mut effective = base.clone();
        if let Some(style) = props.and_then(|pr| x.child_val(pr, "rStyle")) {
            effective.overlay(&self.shared.styles.character(style));
        }
        if let Some(props) = props {
            effective.overlay(&RunProps::read(x, props));
        }
        if effective.hidden == Some(true) {
            return;
        }
        let mut style = String::new();
        let mut plain = effective.clone();
        let mut reference = base.clone();
        for p in [&mut plain, &mut reference] {
            // These become tags.
            (p.bold, p.italic, p.underline, p.strike, p.vertical) = (None, None, None, None, None);
        }
        plain.css(&reference, &mut style);
        let on = |v: Option<bool>, b: Option<bool>| v.unwrap_or(false) && !b.unwrap_or(false);
        let format = Format {
            bold: on(effective.bold, base.bold),
            italic: on(effective.italic, base.italic),
            underline: on(effective.underline, base.underline),
            strike: on(effective.strike, base.strike),
            vertical: match effective.vertical.as_deref() {
                Some("superscript") => Some("sup"),
                Some("subscript") => Some("sub"),
                _ => None,
            },
            style: style.trim_end().to_owned(),
        };
        let mut text = String::new();
        let children: Vec<(usize, &str)> = x.children(r).collect();
        let flush = |text: &mut String, out: &mut Vec<Segment>, walker: &Self| {
            if !text.is_empty() {
                out.push(Segment {
                    format: format.clone(),
                    link: walker.current_link(link),
                    html: escape(text),
                });
                text.clear();
            }
        };
        for (index, name) in children {
            match name {
                "fldChar" => {
                    flush(&mut text, out, self);
                    match self.x.attribute(index, "fldCharType") {
                        Some("begin") => self.fields.push(Field {
                            instruction: String::new(),
                            in_result: false,
                            link: None,
                        }),
                        Some("separate") => {
                            let target = self.fields.last().and_then(|f| field_link(&f.instruction));
                            let target = target.map(|t| self.resolve_field_link(&t));
                            if let Some(field) = self.fields.last_mut() {
                                field.in_result = true;
                                field.link = target;
                            }
                        }
                        Some("end") => {
                            self.fields.pop();
                        }
                        _ => {}
                    }
                }
                "instrText" => {
                    if let Some(field) = self.fields.last_mut() {
                        field.instruction.push_str(&self.x.text(index));
                    }
                }
                _ if self.skipping() => {}
                "t" => text.push_str(&self.x.text(index)),
                "tab" | "ptab" => text.push('\u{2003}'),
                "noBreakHyphen" => text.push('\u{2011}'),
                "softHyphen" => text.push('\u{ad}'),
                "sym" => {
                    let code = self.x.attribute(index, "char").and_then(|c| u32::from_str_radix(c, 16).ok());
                    let font = self.x.attribute(index, "font").unwrap_or("");
                    let letter = code.and_then(|c| match c {
                        // Signs have places of their own.
                        0xF000..=0xF0FF => Some(crate::util::symbols::letter(font, c as u8)),
                        c => char::from_u32(c),
                    });
                    if let Some(c) = letter.filter(|c| !c.is_control()) {
                        text.push(c);
                    }
                }
                "br" | "cr" => {
                    if self.x.attribute(index, "type") == Some("page") {
                        if out.is_empty() && text.is_empty() {
                            self.page_break = true;
                        }
                    } else {
                        flush(&mut text, out, self);
                        out.push(raw("<br/>".into()));
                    }
                }
                "ruby" => {
                    flush(&mut text, out, self);
                    let words = |part: &str| -> String {
                        let part = self.x.child(index, part);
                        part.map(|p| self.x.find_all(p, "t").map(|t| self.x.text(t)).collect())
                            .unwrap_or_default()
                    };
                    let (base, reading) = (words("rubyBase"), words("rt"));
                    out.push(raw(format!("<ruby>{}<rt>{}</rt></ruby>", escape(&base), escape(&reading))));
                }
                "footnoteReference" | "endnoteReference" => {
                    flush(&mut text, out, self);
                    let kind = if name == "footnoteReference" { "footnote" } else { "endnote" };
                    if let Some(id) = self.x.attribute(index, "id") {
                        let number = self.shared.notes.number(kind, id);
                        let prefix = if kind == "footnote" { "fn" } else { "en" };
                        out.push(raw(format!(
                            "<sup><a class=\"noteref\" epub:type=\"noteref\" id=\"ref-{prefix}{id}\" href=\"notes.xhtml#{prefix}{id}\">{number}</a></sup>",
                            id = escape_attribute(id),
                        )));
                    }
                }
                "drawing" | "pict" | "object" => {
                    flush(&mut text, out, self);
                    self.drawing(index, out);
                }
                "AlternateContent" => {
                    flush(&mut text, out, self);
                    let choice = self.x.child(index, "Choice");
                    let fallback = self.x.child(index, "Fallback");
                    let has_drawing = choice.is_some_and(|c| self.x.find_all(c, "drawing").next().is_some());
                    if let Some(branch) = if has_drawing { choice } else { fallback.or(choice) } {
                        for (child, child_name) in self.x.children(branch).collect::<Vec<_>>() {
                            if matches!(child_name, "drawing" | "pict" | "object") {
                                self.drawing(child, out);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        flush(&mut text, out, self);
    }

    fn anchor(&self, name: &str) -> String {
        if self.main_file.is_empty() {
            format!("#{name}")
        } else {
            format!("{}#{name}", self.main_file)
        }
    }

    fn resolve_field_link(&self, target: &FieldLink) -> String {
        match target {
            FieldLink::Url(url) => url.clone(),
            FieldLink::Anchor(name) => self.anchor(name),
        }
    }

    /// Pictures and text boxes of a drawing.
    fn drawing(&mut self, drawing: usize, out: &mut Vec<Segment>) {
        let x = &self.x;
        let blip = x.find_all(drawing, "blip").find_map(|b| x.attribute(b, "embed"));
        let vml = x.find_all(drawing, "imagedata").find_map(|i| x.attribute(i, "id"));
        if let Some(id) = blip.or(vml) {
            let width = x.find_all(drawing, "extent").find_map(|e| x.number(e, "cx")).map(|cx| cx / 9525);
            let alt = x
                .find_all(drawing, "docPr")
                .find_map(|d| {
                    x.attribute(d, "descr").filter(|s| !s.is_empty()).or_else(|| x.attribute(d, "title"))
                })
                .unwrap_or("");
            if let Some(path) = self.picture(id) {
                let mut html =
                    format!("<img src=\"../{}\" alt=\"{}\"", escape_attribute(&path), escape_attribute(alt));
                if let Some(width) = width.filter(|w| *w > 0) {
                    let _ = write!(html, " style=\"width: {width}px; max-width: 100%\"");
                }
                html.push_str("/>");
                out.push(raw(html));
            }
        }
        // Text boxes, after the paragraph.
        let boxes: Vec<usize> = self.x.find_all(drawing, "txbxContent").collect();
        for content in boxes {
            let saved = std::mem::take(&mut self.out);
            self.out.push_str("<div class=\"text-box\">");
            self.blocks(content);
            self.out.push_str("</div>\n");
            let block = std::mem::replace(&mut self.out, saved);
            self.after.push(block);
        }
    }

    /// The book path of a picture of this part, added when first used.
    fn picture(&mut self, id: &str) -> Option<String> {
        let (target, external) = self.part.rels.get(id)?;
        if *external {
            return None;
        }
        let path = super::resolve(&self.part.folder, target);
        if let Some(known) = self.shared.pictures.get(&path) {
            return known.clone();
        }
        let data = (self.shared.read)(&path);
        let kind = data.as_deref().and_then(crate::util::media::sniff).filter(|k| k.starts_with("image/"));
        let book_path = match (data, kind) {
            (Some(data), Some(kind)) => {
                let stem = path.rsplit('/').next().unwrap_or("picture");
                let stem = stem.rsplit_once('.').map_or(stem, |s| s.0);
                let stem: String = stem
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
                    .collect();
                let book_path = format!(
                    "images/{stem}-{}.{}",
                    self.shared.picture_files.len() + 1,
                    crate::util::media::extension(kind)
                );
                self.shared.picture_files.push((book_path.clone(), data));
                Some(book_path)
            }
            _ => {
                self.shared.unusable_pictures += 1;
                None
            }
        };
        self.shared.pictures.insert(path, book_path.clone());
        book_path
    }

    fn table(&mut self, table: usize) {
        let x = &self.x;
        let props = x.child(table, "tblPr");
        let bordered = props.and_then(|p| x.child(p, "tblBorders")).is_some_and(|borders| {
            x.children(borders).any(|(b, _)| !matches!(x.val(b), Some("nil" | "none") | None))
        }) || props.and_then(|p| x.child_val(p, "tblStyle")).is_some_and(|s| {
            let name = self.shared.styles.styles.get(s).map_or(s, |st| st.name.as_str()).to_ascii_lowercase();
            name.contains("grid") || name.contains("table")
        });
        // Cells, with how many columns each spans and how it merges down.
        let rows: Vec<Vec<(usize, usize, Option<bool>)>> = x
            .children(table)
            .filter(|c| c.1 == "tr")
            .map(|(tr, _)| {
                x.children(tr)
                    .filter(|c| c.1 == "tc")
                    .map(|(tc, _)| {
                        let props = x.child(tc, "tcPr");
                        let span = props
                            .and_then(|p| x.child_val(p, "gridSpan"))
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(1usize);
                        // Some(true): starts a merge; Some(false): continues one.
                        let merge =
                            props.and_then(|p| x.child(p, "vMerge")).map(|m| x.val(m) == Some("restart"));
                        (tc, span.max(1), merge)
                    })
                    .collect()
            })
            .collect();
        // Rows each starting cell spans: count the continuations below it.
        let mut row_spans: FxHashMap<usize, usize> = FxHashMap::default();
        let mut open: FxHashMap<usize, usize> = FxHashMap::default();
        for row in &rows {
            let mut column = 0;
            for &(tc, span, merge) in row {
                match merge {
                    Some(true) => {
                        open.insert(column, tc);
                        row_spans.insert(tc, 1);
                    }
                    Some(false) => {
                        if let Some(start) = open.get(&column) {
                            *row_spans.entry(*start).or_insert(1) += 1;
                        }
                    }
                    None => {
                        open.remove(&column);
                    }
                }
                column += span;
            }
        }
        let _ = write!(self.out, "<table{}>", if bordered { " class=\"grid\"" } else { "" });
        for row in rows {
            self.out.push_str("<tr>");
            for (tc, span, merge) in row {
                if merge == Some(false) && !row_spans.is_empty() {
                    continue;
                }
                self.out.push_str("<td");
                if span > 1 {
                    let _ = write!(self.out, " colspan=\"{span}\"");
                }
                if let Some(rows) = row_spans.get(&tc).filter(|r| **r > 1) {
                    let _ = write!(self.out, " rowspan=\"{rows}\"");
                }
                let fill = self
                    .x
                    .child(tc, "tcPr")
                    .and_then(|p| self.x.child(p, "shd"))
                    .and_then(|s| self.x.attribute(s, "fill"))
                    .filter(|f| {
                        f.len() == 6
                            && f.bytes().all(|b| b.is_ascii_hexdigit())
                            && !f.eq_ignore_ascii_case("FFFFFF")
                    });
                if let Some(fill) = fill {
                    let _ = write!(self.out, " style=\"background-color: #{fill}\"");
                }
                self.out.push('>');
                self.blocks(tc);
                self.out.push_str("</td>");
            }
            self.out.push_str("</tr>\n");
        }
        self.out.push_str("</table>\n");
    }
}

fn raw(html: String) -> Segment {
    Segment { format: Format::default(), link: None, html }
}

fn bookmark(x: &Xml, index: usize) -> Option<String> {
    let name = x.attribute(index, "name")?;
    (!name.starts_with("_GoBack") && !name.is_empty()).then(|| name.to_owned())
}

enum FieldLink {
    Url(String),
    Anchor(String),
}

/// `HYPERLINK "url"` or `HYPERLINK \l "anchor"`.
fn field_link(instruction: &str) -> Option<FieldLink> {
    let rest = instruction.trim().strip_prefix("HYPERLINK")?;
    let anchor = rest.contains("\\l");
    let quoted = rest
        .split('"')
        .nth(1)
        .map(str::to_owned)
        .or_else(|| rest.split_whitespace().find(|w| !w.starts_with('\\')).map(str::to_owned))?;
    Some(if anchor { FieldLink::Anchor(quoted) } else { FieldLink::Url(quoted) })
}

/// Writes segments, joining neighbours of the same link and format.
fn render(segments: &[Segment], out: &mut String) {
    let mut i = 0;
    while i < segments.len() {
        let link = &segments[i].link;
        let end = i + segments[i..].iter().take_while(|s| &s.link == link).count();
        if let Some(href) = link {
            let _ = write!(out, "<a href=\"{}\">", escape_attribute(href));
        }
        let mut j = i;
        while j < end {
            let format = &segments[j].format;
            let run_end = j + segments[j..end].iter().take_while(|s| &s.format == format).count();
            let mut closing: Vec<&str> = Vec::new();
            if !format.style.is_empty() {
                let _ = write!(out, "<span style=\"{}\">", escape_attribute(&format.style));
                closing.push("span");
            }
            let tags =
                [(format.bold, "b"), (format.italic, "i"), (format.underline, "u"), (format.strike, "s")];
            let tags = tags.into_iter().filter(|t| t.0).map(|t| t.1).chain(format.vertical);
            for tag in tags {
                let _ = write!(out, "<{tag}>");
                closing.push(tag);
            }
            for segment in &segments[j..run_end] {
                out.push_str(&segment.html);
            }
            for tag in closing.iter().rev() {
                let _ = write!(out, "</{tag}>");
            }
            j = run_end;
        }
        if link.is_some() {
            out.push_str("</a>");
        }
        i = end;
    }
}
