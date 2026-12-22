//! Rich Text Format in: groups and control words read in one pass, text in
//! the code page of each font, headings from style names or outline
//! levels, tables, PNG and JPEG pictures, notes and links.
pub(crate) mod write;

use crate::book::build::{escape, escape_attribute, page, Builder};
use crate::book::{Book, Contents, Contributor, Metadata};
use crate::error::Error;
use crate::report::Warning;
use crate::util::text::collapse;
use crate::util::{base64, media};
use encoding_rs::Encoding;
use rustc_hash::FxHashMap;
use std::fmt::Write;

const STYLE_PATH: &str = "styles/rtf.css";
const STYLE: &str = "\
p, h1, h2, h3, h4, h5, h6 { margin: 0 0 0.4em; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; margin: 0.5em 0; }
td { vertical-align: top; padding: 0.1em 0.4em; border: 1px solid #999; }
a.noteref { text-decoration: none; }
aside.note { margin: 0 0 0.6em; }
";

pub(crate) fn is_rtf(data: &[u8]) -> bool {
    data.starts_with(b"{\\rtf")
}

#[derive(Clone, Default, PartialEq)]
struct Format {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    superscript: bool,
    subscript: bool,
    small_caps: bool,
    caps: bool,
    hidden: bool,
    font: Option<i32>,
    /// Half points.
    size: Option<i32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Destination {
    Text,
    Skip,
    FontTable,
    StyleSheet,
    Info(&'static str),
    Picture,
    FieldInstruction,
    Marker,
    Bookmark,
    /// A property of a picture: its name, its value.
    PropertyName,
    PropertyValue,
}

#[derive(Clone)]
struct Group {
    format: Format,
    destination: Destination,
    /// Characters to skip after `\u`.
    skip: i32,
    /// The group opened a note, a field result or a field.
    note: bool,
    field: bool,
    field_result: bool,
}

#[derive(Default, Clone)]
struct Paragraph {
    style: Option<i32>,
    align: Option<&'static str>,
    outline: Option<i32>,
    in_table: bool,
    page_break: bool,
    left: i32,
    first: i32,
}

struct Segment {
    format: Format,
    link: Option<String>,
    html: String,
}

#[derive(Default)]
struct Picture {
    alt: String,
    kind: Option<&'static str>,
    hex: Vec<u8>,
    width: Option<i32>,
}

struct Output {
    /// Finished blocks of the current place: the body, or a note.
    blocks: String,
    segments: Vec<Segment>,
    /// Cells of the row being read, and rows of the table.
    cells: Vec<String>,
    rows: Vec<String>,
    /// Where in `blocks` the cell being read starts.
    cell: Option<usize>,
}

impl Output {
    fn new() -> Self {
        Output {
            blocks: String::new(),
            segments: Vec::new(),
            cells: Vec::new(),
            rows: Vec::new(),
            cell: None,
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    groups: Vec<Group>,
    paragraph: Paragraph,
    code_page: &'static Encoding,
    fonts: FxHashMap<i32, (&'static Encoding, bool)>,
    styles: FxHashMap<i32, (String, Option<i32>)>,
    /// Style being read in the style sheet.
    style_number: Option<i32>,
    style_name: String,
    style_outline: Option<i32>,
    /// The first half of a letter written in two.
    high_half: u32,
    mark: String,
    property: String,
    font_number: Option<i32>,
    info: FxHashMap<&'static str, String>,
    /// The body, then notes as they open.
    outputs: Vec<Output>,
    notes: Vec<String>,
    pending_bytes: Vec<u8>,
    picture: Picture,
    pictures: Vec<(String, Vec<u8>)>,
    instruction: String,
    links: Vec<Option<String>>,
    /// Column spans of the row definition.
    merges: Vec<bool>,
    pending_merge: bool,
}

const MAX_GROUPS: usize = 512;

impl<'a> Reader<'a> {
    fn group(&self) -> &Group {
        self.groups.last().expect("the outer group stays")
    }

    fn group_mut(&mut self) -> &mut Group {
        self.groups.last_mut().expect("the outer group stays")
    }

    fn out(&mut self) -> &mut Output {
        self.outputs.last_mut().expect("the body stays")
    }

    fn run(&mut self) {
        while self.at < self.data.len() {
            let byte = self.data[self.at];
            match byte {
                b'{' => {
                    self.flush_bytes();
                    self.at += 1;
                    let mut group = self.group().clone();
                    (group.note, group.field, group.field_result) = (false, false, false);
                    if self.groups.len() < MAX_GROUPS {
                        self.groups.push(group);
                    }
                    // `{\*\name`: an optional destination, skipped unless known.
                    if self.data[self.at..].starts_with(b"\\*") {
                        self.at += 2;
                        let word = self.peek_word();
                        if !matches!(word.as_str(), "shppict" | "fldinst" | "bkmkstart" | "picprop") {
                            self.group_mut().destination = Destination::Skip;
                        }
                    }
                }
                b'}' => {
                    self.flush_bytes();
                    self.at += 1;
                    self.close_group();
                }
                b'\\' => self.control(),
                b'\r' | b'\n' => self.at += 1,
                _ => {
                    self.at += 1;
                    self.byte(byte);
                }
            }
        }
        self.flush_bytes();
        self.end_paragraph(false);
        self.end_table();
    }

    fn peek_word(&self) -> String {
        let rest = &self.data[self.at..];
        if !rest.starts_with(b"\\") {
            return String::new();
        }
        rest[1..].iter().take_while(|c| c.is_ascii_alphabetic()).map(|&c| c as char).collect()
    }

    fn close_group(&mut self) {
        if self.groups.len() <= 1 {
            return;
        }
        let closed = self.groups.pop().expect("checked above");
        match closed.destination {
            Destination::Bookmark if self.group().destination != Destination::Bookmark => {
                // Word marks where the writer was last with a name of its own.
                let name = std::mem::take(&mut self.mark);
                if !name.trim().is_empty() && name.trim() != "_GoBack" {
                    self.segment_raw(format!("<a id=\"{}\"></a>", escape_attribute(name.trim())));
                }
            }
            Destination::Picture if self.group().destination != Destination::Picture => self.finish_picture(),
            Destination::StyleSheet if self.style_number.is_some() || !self.style_name.is_empty() => {
                let name = collapse(self.style_name.trim_end_matches(';'));
                let number = self.style_number.take().unwrap_or(0);
                self.styles.insert(number, (name, self.style_outline.take()));
                self.style_name.clear();
            }
            Destination::FieldInstruction if self.group().destination != Destination::FieldInstruction => {
                let link = field_link(&self.instruction);
                self.instruction.clear();
                if let Some(last) = self.links.last_mut() {
                    *last = link;
                }
            }
            _ => {}
        }
        if closed.field {
            self.links.pop();
        }
        if closed.note {
            self.end_paragraph(false);
            let note = self.outputs.pop().expect("a note was open");
            self.notes.push(note.blocks);
        }
    }

    fn control(&mut self) {
        self.at += 1;
        let Some(&next) = self.data.get(self.at) else { return };
        if !next.is_ascii_alphabetic() {
            self.at += 1;
            match next {
                b'\'' => {
                    let hex = self.data.get(self.at..self.at + 2).and_then(|h| std::str::from_utf8(h).ok());
                    if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                        self.at += 2;
                        if self.group().skip > 0 {
                            self.group_mut().skip -= 1;
                        } else {
                            self.pending_bytes.push(value);
                        }
                    }
                }
                b'~' => self.text("\u{a0}"),
                b'-' => self.text("\u{ad}"),
                b'_' => self.text("\u{2011}"),
                b'\\' | b'{' | b'}' => self.byte(next),
                b'\n' | b'\r' => self.end_paragraph(true),
                _ => {}
            }
            return;
        }
        let start = self.at;
        while self.data.get(self.at).is_some_and(u8::is_ascii_alphabetic) {
            self.at += 1;
        }
        let word = std::str::from_utf8(&self.data[start..self.at]).unwrap_or("").to_owned();
        let number_start = self.at;
        if self.data.get(self.at) == Some(&b'-') {
            self.at += 1;
        }
        while self.data.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        let parameter: Option<i32> =
            std::str::from_utf8(&self.data[number_start..self.at]).ok().and_then(|n| n.parse().ok());
        if self.data.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        if word != "u" {
            self.flush_bytes();
        }
        self.word(&word, parameter);
    }

    fn word(&mut self, word: &str, parameter: Option<i32>) {
        let on = parameter.is_none_or(|p| p != 0);
        let destination = self.group().destination;
        match word {
            // Destinations.
            "fonttbl" => self.group_mut().destination = Destination::FontTable,
            "stylesheet" => self.group_mut().destination = Destination::StyleSheet,
            "info" => self.group_mut().destination = Destination::Info(""),
            "title" | "author" | "subject" | "keywords" | "doccomm" | "company"
                if matches!(destination, Destination::Info(_)) =>
            {
                let field: &'static str = match word {
                    "title" => "title",
                    "author" => "author",
                    "subject" => "subject",
                    "keywords" => "keywords",
                    "doccomm" => "comment",
                    _ => "company",
                };
                self.group_mut().destination = Destination::Info(field);
            }
            "colortbl" | "listtable" | "listoverridetable" | "rsidtbl" | "generator" | "xmlnstbl"
            | "header" | "footer" | "headerl" | "headerr" | "headerf" | "footerl" | "footerr" | "footerf"
            | "nonshppict" | "operator" | "creatim" | "revtim" | "printim" | "buptim" | "datastore"
            | "themedata" | "colorschememapping" | "latentstyles" | "pgdsctbl" | "object" | "pn"
            | "bkmkend" => self.group_mut().destination = Destination::Skip,
            "pict" => {
                self.group_mut().destination = Destination::Picture;
                self.picture = Picture::default();
            }
            "pngblip" => self.picture.kind = Some("image/png"),
            "jpegblip" => self.picture.kind = Some("image/jpeg"),
            "picwgoal" => self.picture.width = parameter.map(|w| w / 15),
            "field" => {
                self.group_mut().field = true;
                self.links.push(None);
            }
            "fldinst" => self.group_mut().destination = Destination::FieldInstruction,
            "fldrslt" => self.group_mut().field_result = true,
            "footnote" => {
                self.group_mut().note = true;
                self.group_mut().destination = Destination::Text;
                let number = self.notes.len() + self.outputs.len();
                let id = format!("note{number}");
                let shown = number.to_string();
                self.segment_raw(format!(
                    "<sup><a class=\"noteref\" epub:type=\"noteref\" id=\"ref-{id}\" href=\"notes.xhtml#{id}\">{shown}</a></sup>"
                ));
                self.outputs.push(Output::new());
                self.paragraph = Paragraph::default();
                self.segment_raw(format!("<a href=\"document.xhtml#ref-{id}\" id=\"{id}\">{shown}</a> "));
            }
            "chftn" => {}
            "picprop" => self.group_mut().destination = Destination::Skip,
            "sn" => {
                self.property.clear();
                self.group_mut().destination = Destination::PropertyName;
            }
            "sv" => self.group_mut().destination = Destination::PropertyValue,
            "bkmkstart" => {
                self.mark.clear();
                self.group_mut().destination = Destination::Bookmark;
            }
            "listtext" | "pntext" => self.group_mut().destination = Destination::Marker,
            _ if matches!(destination, Destination::Skip | Destination::Picture)
                || matches!(destination, Destination::Info(_)) && word != "u" => {}
            // Fonts.
            "f" if destination == Destination::FontTable => self.font_number = parameter,
            "fcharset" if destination == Destination::FontTable => {
                if let Some(font) = self.font_number {
                    let charset = parameter.unwrap_or(0);
                    self.fonts
                        .insert(font, (charset_encoding(charset).unwrap_or(self.code_page), charset == 2));
                }
            }
            "s" | "cs" | "ds" if destination == Destination::StyleSheet => self.style_number = parameter,
            "outlinelevel" if destination == Destination::StyleSheet => self.style_outline = parameter,
            "ansicpg" => {
                if let Some(encoding) = parameter.and_then(code_page_encoding) {
                    self.code_page = encoding;
                }
            }
            "mac" => self.code_page = encoding_rs::MACINTOSH,
            "uc" => {}
            "u" => {
                if let Some(code) = parameter {
                    let code = if code < 0 { code + 65536 } else { code } as u32;
                    // Letters beyond the first plane come in two halves.
                    let high = std::mem::take(&mut self.high_half);
                    let c = match code {
                        0xd800..0xdc00 => {
                            self.high_half = code;
                            None
                        }
                        0xdc00..0xe000 if high > 0 => {
                            char::from_u32(0x10000 + ((high - 0xd800) << 10) + (code - 0xdc00))
                        }
                        _ => char::from_u32(code),
                    };
                    if let Some(c) = c {
                        self.flush_bytes();
                        self.text(&c.to_string());
                    }
                    self.group_mut().skip = 1;
                }
            }
            // Character formatting.
            "b" => self.group_mut().format.bold = on,
            "i" => self.group_mut().format.italic = on,
            "ul" | "uld" | "uldb" | "ulw" | "ulth" | "uldash" => self.group_mut().format.underline = on,
            "ulnone" => self.group_mut().format.underline = false,
            "strike" | "striked" => self.group_mut().format.strike = on,
            "super" => self.group_mut().format.superscript = on,
            "sub" => self.group_mut().format.subscript = on,
            "nosupersub" => {
                self.group_mut().format.superscript = false;
                self.group_mut().format.subscript = false;
            }
            "scaps" => self.group_mut().format.small_caps = on,
            "caps" => self.group_mut().format.caps = on,
            "v" => self.group_mut().format.hidden = on,
            "f" => self.group_mut().format.font = parameter,
            "fs" => self.group_mut().format.size = parameter,
            "plain" => {
                let font = self.group().format.font;
                self.group_mut().format = Format { font, ..Format::default() };
            }
            // Paragraphs.
            "pard" => {
                let page_break = self.paragraph.page_break;
                self.paragraph = Paragraph { page_break, ..Paragraph::default() };
            }
            "s" => self.paragraph.style = parameter,
            "outlinelevel" => self.paragraph.outline = parameter,
            "qc" => self.paragraph.align = Some("center"),
            "qr" => self.paragraph.align = Some("right"),
            "qj" => self.paragraph.align = Some("justify"),
            "ql" => self.paragraph.align = None,
            "li" => self.paragraph.left = parameter.unwrap_or(0),
            "fi" => self.paragraph.first = parameter.unwrap_or(0),
            "intbl" => self.paragraph.in_table = true,
            "par" => self.end_paragraph(true),
            "sect" => self.end_paragraph(false),
            "page" | "pagebb" => {
                self.end_paragraph(false);
                self.paragraph.page_break = true;
            }
            "line" => self.segment_raw("<br/>\n".into()),
            "tab" => self.text("\u{2003}"),
            "emdash" => self.text("—"),
            "endash" => self.text("–"),
            "bullet" => self.text("•"),
            "lquote" => self.text("‘"),
            "rquote" => self.text("’"),
            "ldblquote" => self.text("“"),
            "rdblquote" => self.text("”"),
            "emspace" => self.text("\u{2003}"),
            "enspace" => self.text("\u{2002}"),
            // Tables.
            "trowd" => self.merges.clear(),
            "clmrg" => self.pending_merge = true,
            "cellx" => {
                let merged = std::mem::take(&mut self.pending_merge);
                self.merges.push(merged);
            }
            // Tables inside cells: their words, a paragraph for each cell.
            "nestcell" => self.end_paragraph(false),
            "cell" => {
                self.end_paragraph(false);
                let output = self.out();
                let from = output.cell.take().unwrap_or(output.blocks.len());
                let cell = output.blocks.split_off(from);
                output.cells.push(cell);
            }
            "row" => self.end_row(),
            _ => {}
        }
    }

    fn end_row(&mut self) {
        let merges = std::mem::take(&mut self.merges);
        let output = self.out();
        let cells = std::mem::take(&mut output.cells);
        let mut row = String::from("<tr>");
        let mut index = 0;
        while index < cells.len() {
            // Cells merged into the one before add to its span.
            let span = 1 + merges.iter().skip(index + 1).take_while(|m| **m).count();
            if span > 1 {
                let _ = write!(row, "<td colspan=\"{span}\">{}</td>", cells[index]);
            } else {
                let _ = write!(row, "<td>{}</td>", cells[index]);
            }
            index += span;
        }
        row.push_str("</tr>\n");
        output.rows.push(row);
    }

    fn end_table(&mut self) {
        let output = self.out();
        if output.rows.is_empty() {
            return;
        }
        let rows: String = std::mem::take(&mut output.rows).concat();
        let _ = writeln!(output.blocks, "<table>{rows}</table>");
    }

    fn byte(&mut self, byte: u8) {
        if self.group().skip > 0 {
            self.group_mut().skip -= 1;
            return;
        }
        match self.group().destination {
            Destination::Picture => {
                if byte.is_ascii_hexdigit() {
                    self.picture.hex.push(byte);
                }
            }
            _ => self.pending_bytes.push(byte),
        }
    }

    /// Bytes in the code page of the current font, decoded together so
    /// that characters of two bytes stay whole.
    fn flush_bytes(&mut self) {
        if self.pending_bytes.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.pending_bytes);
        let (encoding, symbol) = self
            .group()
            .format
            .font
            .and_then(|f| self.fonts.get(&f).copied())
            .unwrap_or((self.code_page, false));
        let text = if symbol {
            bytes.iter().map(|&b| symbol_char(b)).collect()
        } else {
            encoding.decode(&bytes).0.into_owned()
        };
        self.text(&text);
    }

    fn text(&mut self, text: &str) {
        match self.group().destination {
            Destination::Text | Destination::Marker => {
                if self.group().format.hidden {
                    return;
                }
                let format = self.group().format.clone();
                let link = self
                    .links
                    .iter()
                    .rev()
                    .find_map(|l| l.clone())
                    .filter(|_| self.groups.iter().any(|g| g.field_result));
                let output = self.out();
                if let Some(last) =
                    output.segments.last_mut().filter(|s| s.format == format && s.link == link)
                {
                    last.html.push_str(&escape(text));
                } else {
                    output.segments.push(Segment { format, link, html: escape(text) });
                }
            }
            Destination::StyleSheet => self.style_name.push_str(text),
            Destination::Info(field) => self.info.entry(field).or_default().push_str(text),
            Destination::FieldInstruction => self.instruction.push_str(text),
            Destination::PropertyName => self.property.push_str(text),
            Destination::PropertyValue if self.property == "wzDescription" => self.picture.alt.push_str(text),
            Destination::Bookmark => self.mark.push_str(text),
            _ => {}
        }
    }

    fn segment_raw(&mut self, html: String) {
        let output = self.out();
        output.segments.push(Segment { format: Format::default(), link: None, html });
    }

    fn finish_picture(&mut self) {
        let picture = std::mem::take(&mut self.picture);
        let Some(_kind) = picture.kind else { return };
        let Some(data) = base64::decode_hex(&picture.hex) else { return };
        let Some(kind) = media::sniff(&data).filter(|k| k.starts_with("image/")) else { return };
        let path = format!("images/picture{}.{}", self.pictures.len() + 1, media::extension(kind));
        let mut html = format!(
            "<img src=\"../{}\" alt=\"{}\"",
            escape_attribute(&path),
            escape_attribute(picture.alt.trim())
        );
        if let Some(width) = picture.width.filter(|w| *w > 0) {
            let _ = write!(html, " style=\"width: {width}px; max-width: 100%\"");
        }
        html.push_str("/>");
        self.pictures.push((path, data));
        self.segment_raw(html);
    }

    fn end_paragraph(&mut self, explicit: bool) {
        self.flush_bytes();
        let paragraph = std::mem::take(&mut self.paragraph);
        // The paragraph's properties stay until `\pard`.
        self.paragraph = Paragraph { page_break: false, ..paragraph.clone() };
        let segments = std::mem::take(&mut self.out().segments);
        if segments.is_empty() && !explicit {
            return;
        }
        if !paragraph.in_table {
            self.end_table();
        }
        let style = paragraph.style.and_then(|s| self.styles.get(&s));
        let level = paragraph
            .outline
            .or_else(|| style.and_then(|s| s.1))
            .filter(|l| (0..9).contains(l))
            .map(|l| (l + 1).min(6) as usize)
            .or_else(|| {
                let name = style?.0.to_ascii_lowercase();
                if name == "title" {
                    return Some(1);
                }
                name.strip_prefix("heading ")?
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|l| (1..=9).contains(l))
                    .map(|l| l.min(6))
            });
        let tag = level.map_or("p".to_owned(), |l| format!("h{l}"));
        let mut css = String::new();
        if let Some(align) = paragraph.align {
            let _ = write!(css, "text-align: {align}; ");
        }
        if paragraph.left != 0 {
            let _ = write!(css, "margin-left: {}em; ", paragraph.left as f32 / 240.0);
        }
        if paragraph.first != 0 {
            let _ = write!(css, "text-indent: {}em; ", paragraph.first as f32 / 240.0);
        }
        if paragraph.page_break {
            css.push_str("page-break-before: always; ");
        }
        let output = self.out();
        if paragraph.in_table {
            output.cell.get_or_insert(output.blocks.len());
        }
        let _ = write!(output.blocks, "<{tag}");
        if !css.is_empty() {
            let _ = write!(output.blocks, " style=\"{}\"", css.trim_end());
        }
        output.blocks.push('>');
        let empty = segments.iter().all(|s| s.html.trim().is_empty());
        render(&segments, &mut output.blocks);
        if empty {
            output.blocks.push('\u{a0}');
        }
        let _ = writeln!(output.blocks, "</{tag}>");
    }
}

fn render(segments: &[Segment], out: &mut String) {
    for segment in segments {
        if let Some(href) = &segment.link {
            let _ = write!(out, "<a href=\"{}\">", escape_attribute(href));
        }
        let f = &segment.format;
        let mut style = String::new();
        if f.small_caps {
            style.push_str("font-variant: small-caps; ");
        }
        if f.caps {
            style.push_str("text-transform: uppercase; ");
        }
        if !style.is_empty() {
            let _ = write!(out, "<span style=\"{}\">", style.trim_end());
        }
        let tags: Vec<&str> = [
            (f.bold, "b"),
            (f.italic, "i"),
            (f.underline, "u"),
            (f.strike, "s"),
            (f.superscript, "sup"),
            (f.subscript, "sub"),
        ]
        .into_iter()
        .filter(|t| t.0)
        .map(|t| t.1)
        .collect();
        for tag in &tags {
            let _ = write!(out, "<{tag}>");
        }
        out.push_str(&segment.html);
        for tag in tags.iter().rev() {
            let _ = write!(out, "</{tag}>");
        }
        if !style.is_empty() {
            out.push_str("</span>");
        }
        if segment.link.is_some() {
            out.push_str("</a>");
        }
    }
}

fn field_link(instruction: &str) -> Option<String> {
    let rest = instruction.trim().strip_prefix("HYPERLINK")?;
    let anchor = rest.contains("\\l");
    let target = rest.split('"').nth(1)?.to_owned();
    Some(if anchor { format!("#{target}") } else { target })
}

/// Characters of the Symbol font that books use.
fn symbol_char(byte: u8) -> char {
    match byte {
        0xB7 => '•',
        0xA7 => '▪',
        0xD8 => '➢',
        0xFC => '✓',
        0x2D => '−',
        b if b.is_ascii() => b as char,
        _ => '•',
    }
}

pub(crate) fn code_page_encoding(page: i32) -> Option<&'static Encoding> {
    let label = match page {
        437 | 850 | 1252 => "windows-1252",
        65001 => "utf-8",
        10000 => "macintosh",
        932 => "shift_jis",
        936 => "gbk",
        949 => "euc-kr",
        950 => "big5",
        874 => "windows-874",
        1250..=1258 => return Encoding::for_label(format!("windows-{page}").as_bytes()),
        866 => "ibm866",
        _ => return None,
    };
    Encoding::for_label(label.as_bytes())
}

pub(crate) fn charset_encoding(charset: i32) -> Option<&'static Encoding> {
    code_page_encoding(match charset {
        0 => 1252,
        77 => 10000,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        _ => return None,
    })
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    if !is_rtf(data) {
        return Err(Error::Damaged("this is not RTF"));
    }
    let root = Group {
        format: Format::default(),
        destination: Destination::Text,
        skip: 0,
        note: false,
        field: false,
        field_result: false,
    };
    let mut reader = Reader {
        data,
        at: 0,
        groups: vec![root],
        paragraph: Paragraph::default(),
        code_page: encoding_rs::WINDOWS_1252,
        fonts: FxHashMap::default(),
        styles: FxHashMap::default(),
        style_number: None,
        style_name: String::new(),
        style_outline: None,
        high_half: 0,
        mark: String::new(),
        property: String::new(),
        font_number: None,
        info: FxHashMap::default(),
        outputs: vec![Output::new()],
        notes: Vec::new(),
        pending_bytes: Vec::new(),
        picture: Picture::default(),
        pictures: Vec::new(),
        instruction: String::new(),
        links: Vec::new(),
        merges: Vec::new(),
        pending_merge: false,
    };
    reader.run();
    while reader.outputs.len() > 1 {
        let note = reader.outputs.pop().expect("checked");
        reader.notes.push(note.blocks);
    }
    let body = reader.outputs.pop().expect("the body").blocks;

    let mut metadata = Metadata::default();
    let info = |name: &str| reader.info.get(name).map(|v| collapse(v)).filter(|v| !v.is_empty());
    metadata.title = info("title").unwrap_or_default();
    for name in
        info("author").iter().flat_map(|a| a.split([';', '&'])).map(str::trim).filter(|n| !n.is_empty())
    {
        metadata.contributors.push(Contributor { name: name.to_owned(), sort: None, role: "aut".into() });
    }
    metadata.description = info("comment");
    metadata.subjects.extend(info("subject"));
    metadata.subjects.extend(
        info("keywords")
            .iter()
            .flat_map(|k| k.split([',', ';']))
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_owned),
    );

    let mut builder = Builder::new(Metadata::default());
    builder.resource(STYLE_PATH, STYLE.as_bytes().to_vec());
    for (path, data) in reader.pictures.drain(..) {
        builder.resource(&path, data);
    }
    let title = metadata.title.clone();
    let stylesheet = Some("../styles/rtf.css");
    builder.generated("text/document.xhtml", page(&title, None, stylesheet, &body), warnings);
    if !reader.notes.is_empty() {
        let notes: String = reader
            .notes
            .iter()
            .map(|html| format!("<aside class=\"note\" epub:type=\"footnote\">{html}</aside>\n"))
            .collect();
        builder.chapter("text/notes.xhtml", page(&title, None, stylesheet, &notes), true, warnings);
    }
    builder.book.metadata = metadata;
    builder.finish(Contents::FromTitles, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html_of(rtf: &str) -> String {
        let book = read(rtf.as_bytes(), &mut Vec::new()).unwrap();
        let doc = &book.chapters[0].document;
        doc.text_content(0)
    }

    #[test]
    fn reads_text_in_its_code_page() {
        let rtf = r"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Times;}{\f1\fcharset204 Arial;}}{\info{\title Livro}{\author Ana}}
\pard\plain\f0 Caf\'e9 \u8212? fim\par
\pard\f1 \'cf\'f0\'e8\par}";
        let book = read(rtf.as_bytes(), &mut Vec::new()).unwrap();
        assert_eq!(book.metadata.title, "Livro");
        let text = html_of(rtf);
        assert!(text.contains("Café — fim"), "{text}");
        assert!(text.contains("При"), "{text}");
    }

    #[test]
    fn finds_headings_tables_and_notes() {
        let rtf = r"{\rtf1\ansi{\stylesheet{\s0 Normal;}{\s1\outlinelevel0 heading 1;}}
\pard\s1 Um\par
\pard Texto{\footnote \pard\plain {\chftn} Nota.\par}.\par
\trowd\cellx1000\cellx2000\pard\intbl A\cell B\cell\row
\pard Depois\par}";
        let book = read(rtf.as_bytes(), &mut Vec::new()).unwrap();
        assert_eq!(book.toc.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Um"]);
        let text: String = html_of(rtf).split_whitespace().collect();
        assert!(text.contains("Texto1.") && text.contains("AB") && text.contains("Depois"), "{text}");
        assert!(book.chapters.iter().any(|c| c.document.text_content(0).contains("Nota.")));
    }
}
