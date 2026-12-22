//! OpenDocument text out.
use crate::book::Book;
use crate::docx::made::{Block, Look, Made, Merge, Paragraph, Piece, Shape, Table};
use crate::error::Error;
use crate::util::text::{push_attribute, push_text};
use crate::util::zip::{write as zip, Packed};
use rustc_hash::FxHashMap;
use std::fmt::Write as _;

const SPACES: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" \
xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" \
xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" \
xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" \
xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" office:version=\"1.3\"";
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const MIMETYPE: &str = "application/vnd.oasis.opendocument.text";

struct Writer<'m> {
    made: &'m Made,
    out: Vec<u8>,
    /// Paragraphs by the style they come from and what they change.
    shapes: FxHashMap<(String, Shape), usize>,
    looks: FxHashMap<Look, usize>,
    /// Automatic styles, as they come up.
    styles: Vec<u8>,
    counts: Vec<u32>,
    tables: usize,
    frames: usize,
}

/// The style of the document a paragraph follows.
fn parent(style: &str) -> String {
    match style {
        "" => "Standard".into(),
        "FootnoteText" => "Footnote".into(),
        "TOCHeading" => "Contents_20_Heading".into(),
        _ => match (style.strip_prefix("Heading"), style.strip_prefix("TOC")) {
            (Some(level), _) => format!("Heading_20_{level}"),
            (_, Some(level)) => format!("Contents_20_{level}"),
            _ => "Standard".into(),
        },
    }
}

impl Writer<'_> {
    fn raw(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    fn shape(&mut self, style: &str, shape: &Shape) -> String {
        let parent = parent(style);
        if *shape == Shape::default() {
            return parent;
        }
        let next = self.shapes.len() + 1;
        let key = (parent.clone(), shape.clone());
        if let Some(n) = self.shapes.get(&key) {
            return format!("P{n}");
        }
        self.shapes.insert(key, next);
        let mut s = format!(
            "<style:style style:name=\"P{next}\" style:family=\"paragraph\" style:parent-style-name=\"{parent}\"><style:paragraph-properties"
        );
        let points = |v: i32| f64::from(v) / 20.0;
        let lengths = [
            ("fo:margin-top", shape.before),
            ("fo:margin-left", shape.left),
            ("fo:margin-right", shape.right),
            ("fo:text-indent", shape.first_line),
        ];
        for (name, value) in lengths.iter().filter(|l| l.1 != 0) {
            let _ = write!(s, " {name}=\"{}pt\"", points(*value));
        }
        let align = match shape.align.as_str() {
            "" => "",
            "both" => " fo:text-align=\"justify\"",
            "center" => " fo:text-align=\"center\"",
            "right" | "end" => " fo:text-align=\"end\"",
            _ => " fo:text-align=\"start\"",
        };
        s.push_str(align);
        let flags = [
            (shape.keep_next, " fo:keep-with-next=\"always\""),
            (shape.page_break, " fo:break-before=\"page\""),
            (shape.rule_below, " fo:border-bottom=\"0.75pt solid #808080\""),
            (shape.rtl, " style:writing-mode=\"rl-tb\""),
        ];
        flags.iter().filter(|f| f.0).for_each(|f| s.push_str(f.1));
        s.push_str("/></style:style>\n");
        self.styles.extend_from_slice(s.as_bytes());
        format!("P{next}")
    }

    fn look(&mut self, look: &Look) -> usize {
        if let Some(n) = self.looks.get(look) {
            return *n;
        }
        let next = self.looks.len() + 1;
        self.looks.insert(look.clone(), next);
        let mut s =
            format!("<style:style style:name=\"T{next}\" style:family=\"text\"><style:text-properties");
        let flags = [
            (look.font == 1, " style:font-name=\"Arial\""),
            (look.font == 2, " style:font-name=\"Courier New\""),
            (look.bold, " fo:font-weight=\"bold\" style:font-weight-complex=\"bold\""),
            (look.italic, " fo:font-style=\"italic\" style:font-style-complex=\"italic\""),
            (look.caps, " fo:text-transform=\"uppercase\""),
            (look.small_caps, " fo:font-variant=\"small-caps\""),
            (look.strike, " style:text-line-through-style=\"solid\""),
            (look.underline, " style:text-underline-style=\"solid\" style:text-underline-width=\"auto\""),
            (look.raised > 0, " style:text-position=\"super 60%\""),
            (look.raised < 0, " style:text-position=\"sub 60%\""),
        ];
        flags.iter().filter(|f| f.0).for_each(|f| s.push_str(f.1));
        if let Some([r, g, b]) = look.color {
            let _ = write!(s, " fo:color=\"#{r:02x}{g:02x}{b:02x}\"");
        }
        if look.size > 0 {
            let _ = write!(s, " fo:font-size=\"{}pt\"", f32::from(look.size) / 2.0);
        }
        s.push_str("/></style:style>\n");
        self.styles.extend_from_slice(s.as_bytes());
        next
    }

    fn blocks(&mut self, blocks: &[Block]) {
        // The lists open, outermost first.
        let mut open: Vec<usize> = Vec::new();
        for block in blocks {
            let list = match block {
                Block::Paragraph(p) => p.list.filter(|l| (1..=self.made.lists.len()).contains(&l.0)),
                Block::Table(_) => None,
            };
            let Some((list, level)) = list else {
                self.close(&mut open, 0);
                match block {
                    Block::Paragraph(p) => self.paragraph(p, false),
                    Block::Table(t) => self.table(t),
                }
                continue;
            };
            let depth = usize::from(level) + 1;
            self.close(&mut open, depth);
            let mut fresh = false;
            if open.len() == depth {
                if open[depth - 1] == list {
                    self.raw("</text:list-item>");
                } else {
                    self.close(&mut open, depth - 1);
                }
            }
            let kind = self.made.lists[list - 1].0;
            while open.len() < depth {
                let own = open.len() + 1 == depth;
                self.raw(&format!("<text:list text:style-name=\"L{kind}\">"));
                if !own {
                    self.raw("<text:list-item>");
                }
                open.push(if own { list } else { 0 });
                fresh = true;
            }
            let count = self.counts[list - 1];
            self.counts[list - 1] += 1;
            // Where a list goes on after something else, so do its numbers.
            if fresh && kind > 0 && count != 1 {
                self.raw(&format!("<text:list-item text:start-value=\"{count}\">"));
            } else {
                self.raw("<text:list-item>");
            }
            if let Block::Paragraph(p) = block {
                self.paragraph(p, true);
            }
        }
        self.close(&mut open, 0);
    }

    fn close(&mut self, open: &mut Vec<usize>, depth: usize) {
        while open.len() > depth {
            open.pop();
            self.raw("</text:list-item></text:list>\n");
        }
    }

    fn paragraph(&mut self, p: &Paragraph, item: bool) {
        // The list places its items.
        let mut shape = p.shape.clone();
        if item {
            (shape.left, shape.first_line) = (0, 0);
        }
        let style = self.shape(&p.style, &shape);
        let tag = if p.title().is_some() { "text:h" } else { "text:p" };
        self.raw(&format!("<{tag} text:style-name=\"{style}\""));
        if let Some(level) = p.title() {
            self.raw(&format!(" text:outline-level=\"{level}\""));
        }
        self.raw(">");
        self.pieces(&p.pieces);
        self.raw(&format!("</{tag}>\n"));
    }

    /// Text whose spaces all count.
    fn text(&mut self, text: &str, space: &mut bool) {
        let mut waiting = 0;
        let mut from = 0;
        for (at, c) in text.char_indices() {
            if c == ' ' {
                if waiting == 0 {
                    push_text(&mut self.out, &text[from..at]);
                }
                waiting += 1;
                continue;
            }
            if waiting > 0 {
                self.spaces(waiting, *space);
                waiting = 0;
                from = at;
            }
            *space = false;
        }
        if waiting > 0 {
            self.spaces(waiting, *space);
            *space = true;
        } else {
            push_text(&mut self.out, &text[from..]);
        }
    }

    fn spaces(&mut self, count: usize, after_space: bool) {
        let kept = count - usize::from(!after_space);
        if !after_space {
            self.raw(" ");
        }
        if kept > 0 {
            self.raw(&format!("<text:s text:c=\"{kept}\"/>"));
        }
    }

    fn pieces(&mut self, pieces: &[Piece]) {
        let made = self.made;
        let mut link = false;
        // Spaces at the start of a line are dropped unless marked.
        let mut space = true;
        for piece in pieces {
            match piece {
                Piece::Text(look, text) if *look == Look::default() => self.text(text, &mut space),
                Piece::Text(look, text) => {
                    let style = self.look(look);
                    self.raw(&format!("<text:span text:style-name=\"T{style}\">"));
                    self.text(text, &mut space);
                    self.raw("</text:span>");
                }
                Piece::Ruby(look, base, reading) => {
                    self.raw("<text:ruby><text:ruby-base>");
                    if *look != Look::default() {
                        let style = self.look(look);
                        self.raw(&format!("<text:span text:style-name=\"T{style}\">"));
                    }
                    push_text(&mut self.out, base);
                    self.raw(if *look == Look::default() { "" } else { "</text:span>" });
                    self.raw("</text:ruby-base><text:ruby-text>");
                    push_text(&mut self.out, reading);
                    self.raw("</text:ruby-text></text:ruby>");
                    space = false;
                }
                Piece::Tab => self.raw("<text:tab/>"),
                Piece::Break => {
                    self.raw("<text:line-break/>");
                    space = true;
                }
                Piece::Mark(name) => {
                    self.raw("<text:bookmark");
                    push_attribute(&mut self.out, "text:name", name);
                    self.raw("/>");
                }
                Piece::Link(target) => {
                    self.raw("<text:a xlink:type=\"simple\"");
                    push_attribute(&mut self.out, "xlink:href", target);
                    self.raw(">");
                    link = true;
                }
                Piece::LinkEnd => {
                    if std::mem::take(&mut link) {
                        self.raw("</text:a>");
                    }
                }
                Piece::Picture(file, width, height, alt) => {
                    self.frames += 1;
                    self.raw(&format!(
                        "<draw:frame draw:name=\"Picture {}\" draw:style-name=\"Picture\" text:anchor-type=\"as-char\" \
                         svg:width=\"{width:.2}pt\" svg:height=\"{height:.2}pt\"><draw:image xlink:href=\"{}\" \
                         xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>",
                        self.frames,
                        picture_path(&made.files[*file].0)
                    ));
                    if !alt.is_empty() {
                        self.raw("<svg:desc>");
                        push_text(&mut self.out, alt);
                        self.raw("</svg:desc>");
                    }
                    self.raw("</draw:frame>");
                    space = false;
                }
                Piece::Note(n) => {
                    self.raw(&format!(
                        "<text:note text:id=\"ftn{0}\" text:note-class=\"footnote\"><text:note-citation>{0}</text:note-citation><text:note-body>",
                        n + 1
                    ));
                    if let Some(note) = made.notes.get(*n) {
                        self.blocks(note);
                    }
                    self.raw("</text:note-body></text:note>");
                    space = false;
                }
            }
        }
        if link {
            self.raw("</text:a>");
        }
    }

    fn table(&mut self, table: &Table) {
        if table.rows.is_empty() {
            return;
        }
        self.tables += 1;
        let name = format!("Table{}", self.tables);
        let border = if table.bordered { "0.5pt solid #000000" } else { "none" };
        let mut styles = format!(
            "<style:style style:name=\"{name}\" style:family=\"table\"><style:table-properties style:width=\"{0}pt\" \
             table:align=\"left\" fo:margin-bottom=\"6pt\"/></style:style>\n\
             <style:style style:name=\"{name}.A\" style:family=\"table-column\"><style:table-column-properties style:column-width=\"{1}pt\"/></style:style>\n\
             <style:style style:name=\"{name}.C\" style:family=\"table-cell\"><style:table-cell-properties fo:padding=\"3pt\" fo:border=\"{border}\"/></style:style>\n",
            f64::from(table.width) * table.columns as f64 / 20.0,
            f64::from(table.width) / 20.0
        );
        let mut fills: Vec<[u8; 3]> = Vec::new();
        for fill in table.rows.iter().flat_map(|r| &r.cells).filter_map(|c| c.fill) {
            if !fills.contains(&fill) {
                let [r, g, b] = fill;
                let _ = writeln!(
                    styles,
                    "<style:style style:name=\"{name}.C{}\" style:family=\"table-cell\"><style:table-cell-properties \
                     fo:padding=\"3pt\" fo:border=\"{border}\" fo:background-color=\"#{r:02x}{g:02x}{b:02x}\"/></style:style>",
                    fills.len()
                );
                fills.push(fill);
            }
        }
        self.styles.extend_from_slice(styles.as_bytes());
        self.raw(&format!(
            "<table:table table:name=\"{name}\" table:style-name=\"{name}\"><table:table-column table:style-name=\"{name}.A\" \
             table:number-columns-repeated=\"{}\"/>\n",
            table.columns.max(1)
        ));
        // The column each cell starts at.
        let starts = |row: usize| {
            table.rows[row].cells.iter().scan(0, |at, cell| {
                let start = *at;
                *at += cell.columns;
                Some((start, cell))
            })
        };
        let headers = table.rows.iter().take_while(|r| r.header).count();
        for (n, row) in table.rows.iter().enumerate() {
            if n == 0 && headers > 0 {
                self.raw("<table:table-header-rows>");
            }
            self.raw("<table:table-row>");
            for (start, cell) in starts(n).collect::<Vec<_>>() {
                if cell.merge == Merge::Below {
                    self.raw(&"<table:covered-table-cell/>".repeat(cell.columns));
                    continue;
                }
                let style = cell.fill.and_then(|c| fills.iter().position(|f| *f == c));
                let style = style.map_or(format!("{name}.C"), |s| format!("{name}.C{s}"));
                self.raw(&format!(
                    "<table:table-cell table:style-name=\"{style}\" office:value-type=\"string\""
                ));
                let below = |r: &usize| starts(*r).any(|(at, c)| at == start && c.merge == Merge::Below);
                let high = match cell.merge {
                    Merge::First => 1 + (n + 1..table.rows.len()).take_while(below).count(),
                    _ => 1,
                };
                if cell.columns > 1 || high > 1 {
                    self.raw(&format!(
                        " table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{high}\"",
                        cell.columns
                    ));
                }
                self.raw(">");
                self.blocks(&cell.blocks);
                self.raw("</table:table-cell>");
                self.raw(&"<table:covered-table-cell/>".repeat(cell.columns - 1));
            }
            if row.cells.is_empty() {
                self.raw("<table:table-cell/>");
            }
            self.raw("</table:table-row>\n");
            if n + 1 == headers {
                self.raw("</table:table-header-rows>");
            }
        }
        self.raw("</table:table>\n");
    }
}

fn picture_path(name: &str) -> String {
    format!("Pictures/{}", name.rsplit('/').next().unwrap_or(name))
}

const FONTS: &str = "<office:font-face-decls>\
<style:font-face style:name=\"Times New Roman\" svg:font-family=\"'Times New Roman'\" style:font-family-generic=\"roman\"/>\
<style:font-face style:name=\"Arial\" svg:font-family=\"Arial\" style:font-family-generic=\"swiss\"/>\
<style:font-face style:name=\"Courier New\" svg:font-family=\"'Courier New'\" style:font-family-generic=\"modern\"/>\
</office:font-face-decls>";

fn styles(language: &str) -> Vec<u8> {
    let mut parts = language.split('-');
    let (tongue, rest) = (parts.next().unwrap_or("en"), parts.next_back());
    let country = rest.filter(|r| r.len() == 2).unwrap_or("none");
    let tongue = if tongue == "und" || !(2..=3).contains(&tongue.len()) { "zxx" } else { tongue };
    let mut s = format!(
        "{XML}<office:document-styles {SPACES}>{FONTS}<office:styles>\
<style:default-style style:family=\"paragraph\"><style:paragraph-properties fo:line-height=\"110%\" fo:orphans=\"2\" fo:widows=\"2\"/>\
<style:text-properties style:font-name=\"Times New Roman\" fo:font-size=\"12pt\" fo:language=\"{tongue}\" fo:country=\"{country}\"/></style:default-style>\
<style:default-style style:family=\"graphic\"/>\
<style:style style:name=\"Standard\" style:family=\"paragraph\" style:class=\"text\"/>"
    );
    for (level, size) in [18, 16, 14, 13, 12, 12].iter().enumerate() {
        let level = level + 1;
        let _ = write!(
            s,
            "<style:style style:name=\"Heading_20_{level}\" style:display-name=\"Heading {level}\" style:family=\"paragraph\" \
             style:parent-style-name=\"Standard\" style:next-style-name=\"Standard\" style:default-outline-level=\"{level}\" style:class=\"text\">\
             <style:paragraph-properties fo:margin-top=\"14pt\" fo:margin-bottom=\"6pt\" fo:keep-with-next=\"always\"/>\
             <style:text-properties fo:font-size=\"{size}pt\" fo:font-weight=\"bold\"/></style:style>"
        );
    }
    for level in 1..=9 {
        let _ = write!(
            s,
            "<style:style style:name=\"Contents_20_{level}\" style:display-name=\"Contents {level}\" style:family=\"paragraph\" \
             style:parent-style-name=\"Standard\" style:class=\"index\"><style:paragraph-properties fo:margin-left=\"{}pt\" fo:margin-bottom=\"3pt\"/></style:style>",
            (level - 1) * 12
        );
    }
    s.push_str(
        "<style:style style:name=\"Contents_20_Heading\" style:display-name=\"Contents Heading\" style:family=\"paragraph\" \
style:parent-style-name=\"Standard\" style:class=\"index\"><style:paragraph-properties fo:margin-top=\"24pt\" fo:margin-bottom=\"6pt\" fo:keep-with-next=\"always\"/>\
<style:text-properties fo:font-size=\"18pt\" fo:font-weight=\"bold\"/></style:style>\
<style:style style:name=\"Footnote\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\">\
<style:paragraph-properties fo:margin-bottom=\"2pt\"/><style:text-properties fo:font-size=\"10pt\"/></style:style>\
<text:notes-configuration text:note-class=\"footnote\" style:num-format=\"1\" text:start-value=\"0\" text:footnotes-position=\"page\" text:start-numbering-at=\"document\"/>\
</office:styles><office:automatic-styles><style:page-layout style:name=\"pm1\"><style:page-layout-properties fo:page-width=\"21cm\" fo:page-height=\"29.7cm\" \
fo:margin-top=\"2.54cm\" fo:margin-bottom=\"2.54cm\" fo:margin-left=\"2.54cm\" fo:margin-right=\"2.54cm\"/></style:page-layout></office:automatic-styles>\
<office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"pm1\"/></office:master-styles></office:document-styles>",
    );
    s.into_bytes()
}

fn list_styles(out: &mut Vec<u8>) {
    for (kind, format) in ["", "1", "a", "A", "i", "I"].iter().enumerate() {
        let mut s = format!("<text:list-style style:name=\"L{kind}\">");
        for level in 1..=10 {
            let place = format!(
                "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\">\
                 <style:list-level-label-alignment text:label-followed-by=\"listtab\" fo:text-indent=\"-18pt\" fo:margin-left=\"{}pt\"/>\
                 </style:list-level-properties>",
                36 * level
            );
            let _ = if kind == 0 {
                let sign = ["\u{2022}", "\u{25e6}", "\u{25aa}"][(level - 1) % 3];
                write!(s, "<text:list-level-style-bullet text:level=\"{level}\" text:bullet-char=\"{sign}\">{place}</text:list-level-style-bullet>")
            } else {
                write!(s, "<text:list-level-style-number text:level=\"{level}\" style:num-format=\"{format}\" style:num-suffix=\".\">{place}</text:list-level-style-number>")
            };
        }
        s.push_str("</text:list-style>\n");
        out.extend_from_slice(s.as_bytes());
    }
}

fn meta(book: &Book, timestamp: u64) -> Vec<u8> {
    let mut out = format!("{XML}<office:document-meta {SPACES}><office:meta>").into_bytes();
    let mut fact = |tag: &str, value: &str| {
        if !value.trim().is_empty() {
            out.extend_from_slice(format!("<{tag}>").as_bytes());
            push_text(&mut out, value.trim());
            out.extend_from_slice(format!("</{tag}>").as_bytes());
        }
    };
    let m = &book.metadata;
    let authors: Vec<&str> = m.authors().map(|a| a.name.as_str()).collect();
    fact("meta:generator", "lyceum-convert");
    fact("dc:title", &m.title);
    fact("dc:description", m.description.as_deref().unwrap_or(""));
    m.subjects.iter().for_each(|s| fact("meta:keyword", s));
    fact("meta:initial-creator", &authors.join("; "));
    fact("dc:creator", &authors.join("; "));
    if m.language() != "und" {
        fact("dc:language", m.language());
    }
    if timestamp > 0 {
        let when = crate::docx::write::date(timestamp);
        fact("meta:creation-date", when.trim_end_matches('Z'));
        fact("dc:date", when.trim_end_matches('Z'));
    }
    out.extend_from_slice(b"</office:meta></office:document-meta>");
    out
}

pub(crate) fn write(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let mut writer = Writer {
        made: &made,
        out: Vec::new(),
        shapes: FxHashMap::default(),
        looks: FxHashMap::default(),
        styles: Vec::new(),
        counts: made.lists.iter().map(|l| l.1.unwrap_or(1)).collect(),
        tables: 0,
        frames: 0,
    };
    writer.blocks(&made.blocks);
    let mut content =
        format!("{XML}<office:document-content {SPACES}>{FONTS}<office:automatic-styles>").into_bytes();
    content.extend_from_slice(
        b"<style:style style:name=\"Picture\" style:family=\"graphic\"><style:graphic-properties style:vertical-pos=\"bottom\" style:vertical-rel=\"baseline\"/></style:style>\n",
    );
    content.append(&mut writer.styles);
    list_styles(&mut content);
    content.extend_from_slice(b"</office:automatic-styles><office:body><office:text>\n");
    content.append(&mut writer.out);
    content.extend_from_slice(b"</office:text></office:body></office:document-content>");

    let mut manifest = format!(
        "{XML}<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\">\n\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\" manifest:media-type=\"{MIMETYPE}\"/>\n"
    );
    for name in ["content.xml", "styles.xml", "meta.xml"] {
        let _ = writeln!(
            manifest,
            "<manifest:file-entry manifest:full-path=\"{name}\" manifest:media-type=\"text/xml\"/>"
        );
    }
    for (name, _) in &made.files {
        let kind = name.rsplit('.').next().unwrap_or("png");
        let path = picture_path(name);
        let _ = writeln!(
            manifest,
            "<manifest:file-entry manifest:full-path=\"{path}\" manifest:media-type=\"image/{kind}\"/>"
        );
    }
    manifest.push_str("</manifest:manifest>");
    let mut files = vec![
        Packed::stored("mimetype", MIMETYPE.as_bytes().to_vec()),
        Packed::deflated("META-INF/manifest.xml", manifest.into_bytes()),
        Packed::deflated("content.xml", content),
        Packed::deflated("styles.xml", styles(book.metadata.language())),
        Packed::deflated("meta.xml", meta(book, timestamp)),
    ];
    files.extend(made.files.iter().map(|(name, data)| Packed::stored(picture_path(name), data.clone())));
    zip(&files, out)
}
