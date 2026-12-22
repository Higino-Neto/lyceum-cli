//! OpenDocument text (ODT) in: headings by outline level, styles as tags
//! and classes, lists with their markers, tables, pictures and notes.
pub(crate) mod write;

use crate::book::build::{escape, escape_attribute, page, Builder};
use crate::book::{Book, Contents, Contributor, Document, Metadata, Node};
use crate::error::Error;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::numbers::{letters, roman};
use crate::util::text::collapse;
use crate::util::{encoding, input::Input, media, zip::Archive};
use rustc_hash::FxHashMap;
use std::fmt::Write;

const STYLE_PATH: &str = "styles/odt.css";
const BASE_STYLE: &str = "\
p, h1, h2, h3, h4, h5, h6 { margin: 0 0 0.4em; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; margin: 0.5em 0; }
td { vertical-align: top; padding: 0.1em 0.4em; border: 1px solid #999; }
.marker { display: inline-block; min-width: 1.2em; }
a.noteref { text-decoration: none; }
aside.note { margin: 0 0 0.6em; }
";

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

pub(crate) fn is_odt(archive: &Archive) -> bool {
    archive.read("mimetype").is_some_and(|m| m.data.starts_with(b"application/vnd.oasis.opendocument.text"))
}

/// What a style says, resolved through its parents.
#[derive(Clone, Default)]
struct Props {
    text: FxHashMap<String, String>,
    paragraph: FxHashMap<String, String>,
    parent: Option<String>,
}

#[derive(Default)]
struct Styles {
    by_name: FxHashMap<(String, String), Props>,
    /// List style name → levels (1-based): (bullet or format, prefix, suffix, levels shown, start).
    lists: FxHashMap<String, FxHashMap<usize, ListLevel>>,
}

#[derive(Clone, Default)]
struct ListLevel {
    bullet: Option<String>,
    format: String,
    prefix: String,
    suffix: String,
    shown: usize,
    start: u32,
}

impl Styles {
    fn read(&mut self, doc: &Document) {
        for (index, element) in doc.descendants(0) {
            match local(doc.name(element)) {
                "style" | "default-style" => {
                    let family = doc.attribute(element, "family").unwrap_or("").to_owned();
                    let name = doc.attribute(element, "name").unwrap_or("").to_owned();
                    let mut props = Props {
                        parent: doc.attribute(element, "parent-style-name").map(str::to_owned),
                        ..Props::default()
                    };
                    for (child, e) in doc.children(index) {
                        let target = match local(doc.name(e)) {
                            "text-properties" => &mut props.text,
                            "paragraph-properties" => &mut props.paragraph,
                            _ => continue,
                        };
                        let _ = child;
                        for (name, value) in doc.attributes(e) {
                            target.insert(local(name).to_owned(), value.to_owned());
                        }
                    }
                    self.by_name.insert((family, name), props);
                }
                "list-style" => {
                    let Some(name) = doc.attribute(element, "name") else { continue };
                    let mut levels = FxHashMap::default();
                    for (_, e) in doc.children(index) {
                        let kind = local(doc.name(e));
                        let level: usize =
                            doc.attribute(e, "level").and_then(|l| l.parse().ok()).unwrap_or(1);
                        let attribute = |n: &str| doc.attribute(e, n).unwrap_or("").to_owned();
                        let entry = ListLevel {
                            bullet: (kind == "list-level-style-bullet").then(|| {
                                let bullet = attribute("bullet-char");
                                if bullet.is_empty()
                                    || bullet.chars().all(|c| ('\u{e000}'..='\u{f8ff}').contains(&c))
                                {
                                    "•".to_owned()
                                } else {
                                    bullet
                                }
                            }),
                            format: attribute("num-format"),
                            prefix: attribute("num-prefix"),
                            suffix: attribute("num-suffix"),
                            shown: doc
                                .attribute(e, "display-levels")
                                .and_then(|l| l.parse().ok())
                                .unwrap_or(1),
                            start: doc.attribute(e, "start-value").and_then(|l| l.parse().ok()).unwrap_or(1),
                        };
                        if matches!(kind, "list-level-style-bullet" | "list-level-style-number") {
                            levels.insert(level, entry);
                        }
                    }
                    self.lists.insert(name.to_owned(), levels);
                }
                _ => {}
            }
        }
    }

    /// Properties of a style with its parents', nearest last.
    fn resolve(&self, family: &str, name: Option<&str>) -> Props {
        let mut chain = Vec::new();
        let mut next = name.map(str::to_owned);
        while let Some(name) = next {
            let Some(props) = self.by_name.get(&(family.to_owned(), name.clone())) else { break };
            if chain.len() > 32 {
                break;
            }
            chain.push(props);
            next = props.parent.clone();
        }
        let mut out = self.by_name.get(&(family.to_owned(), String::new())).cloned().unwrap_or_default();
        for props in chain.into_iter().rev() {
            out.text.extend(props.text.iter().map(|(k, v)| (k.clone(), v.clone())));
            out.paragraph.extend(props.paragraph.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        out
    }
}

/// Tags and CSS for text properties.
fn text_format(props: &FxHashMap<String, String>, tags: &mut Vec<&'static str>, css: &mut String) {
    let get = |name: &str| props.get(name).map(String::as_str);
    if get("font-weight").is_some_and(|w| w == "bold" || w.parse::<u32>().is_ok_and(|n| n >= 600)) {
        tags.push("b");
    }
    if get("font-style").is_some_and(|s| s == "italic" || s == "oblique") {
        tags.push("i");
    }
    if get("text-underline-style").is_some_and(|s| s != "none") {
        tags.push("u");
    }
    if get("text-line-through-style").is_some_and(|s| s != "none") {
        tags.push("s");
    }
    match get("text-position").map(|p| p.split_whitespace().next().unwrap_or("")) {
        Some("super") => tags.push("sup"),
        Some("sub") => tags.push("sub"),
        Some(p) if p.ends_with('%') && !p.starts_with('0') && !p.starts_with('-') => tags.push("sup"),
        Some(p) if p.starts_with('-') => tags.push("sub"),
        _ => {}
    }
    if get("font-variant") == Some("small-caps") {
        css.push_str("font-variant: small-caps; ");
    }
    if let Some(transform) = get("text-transform").filter(|t| *t != "none") {
        let _ = write!(css, "text-transform: {transform}; ");
    }
    if let Some(color) = get("color").filter(|c| c.starts_with('#') && *c != "#000000") {
        let _ = write!(css, "color: {color}; ");
    }
    if let Some(size) = get("font-size").filter(|s| s.ends_with('%')) {
        let _ = write!(css, "font-size: {size}; ");
    }
}

fn paragraph_format(props: &FxHashMap<String, String>, css: &mut String) {
    let get = |name: &str| props.get(name).map(String::as_str);
    match get("text-align") {
        Some("center") => css.push_str("text-align: center; "),
        Some("end" | "right") => css.push_str("text-align: right; "),
        Some("justify") => css.push_str("text-align: justify; "),
        _ => {}
    }
    for (name, css_name) in [
        ("margin-left", "margin-left"),
        ("text-indent", "text-indent"),
        ("margin-top", "margin-top"),
        ("margin-bottom", "margin-bottom"),
    ] {
        if let Some(value) = get(name)
            .filter(|v| v.ends_with("in") || v.ends_with("cm") || v.ends_with("mm") || v.ends_with("pt"))
        {
            if !value.starts_with('0')
                || value.trim_start_matches(['0', '.']).starts_with(|c: char| c.is_ascii_digit())
            {
                let _ = write!(css, "{css_name}: {value}; ");
            }
        }
    }
    if get("break-before") == Some("page") {
        css.push_str("page-break-before: always; ");
    }
}

struct Reader<'a> {
    doc: &'a Document,
    styles: &'a Styles,
    archive: &'a Archive,
    out: String,
    classes: FxHashMap<String, String>,
    pictures: FxHashMap<String, Option<String>>,
    picture_files: Vec<(String, Vec<u8>)>,
    notes: Vec<(String, String, String)>,
    /// List style and counters of the lists being read, outermost first.
    lists: Vec<(Option<String>, Vec<u32>)>,
    in_note: bool,
}

impl<'a> Reader<'a> {
    fn name(&self, index: usize) -> &'a str {
        self.doc.element(index).map_or("", |e| local(self.doc.name(e)))
    }

    fn attribute(&self, index: usize, name: &str) -> Option<&'a str> {
        self.doc.element(index).and_then(|e| self.doc.attribute(e, name))
    }

    fn href(&self, index: usize) -> Option<&'a str> {
        self.attribute(index, "xlink:href").or_else(|| self.attribute(index, "href"))
    }

    fn element_children(&self, index: usize) -> Vec<usize> {
        self.doc.children(index).map(|(i, _)| i).collect()
    }

    fn blocks(&mut self, parent: usize) {
        for child in self.element_children(parent) {
            match self.name(child) {
                "p" | "h" => self.paragraph(child, None),
                "list" => self.list(child),
                "table" => self.table(child),
                "section" | "index-body" | "table-of-content" | "alphabetical-index"
                | "illustration-index" | "bibliography" | "user-index" | "object-index" | "table-index"
                | "deletion"
                    if self.name(child) != "deletion" =>
                {
                    self.blocks(child);
                }
                _ => {}
            }
        }
    }

    fn class(&mut self, style: Option<&str>) -> String {
        let props = self.styles.resolve("paragraph", style);
        let class: String = style
            .unwrap_or("Standard")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
            .collect();
        let class = format!("s-{class}");
        if !self.classes.contains_key(&class) {
            let mut css = String::new();
            paragraph_format(&props.paragraph, &mut css);
            let mut tags = Vec::new();
            text_format(&props.text, &mut tags, &mut css);
            for tag in tags {
                css.push_str(match tag {
                    "b" => "font-weight: bold; ",
                    "i" => "font-style: italic; ",
                    "u" => "text-decoration: underline; ",
                    _ => "",
                });
            }
            self.classes.insert(class.clone(), css);
        }
        class
    }

    fn paragraph(&mut self, p: usize, marker: Option<String>) {
        let heading = (self.name(p) == "h").then(|| {
            self.attribute(p, "outline-level").and_then(|l| l.parse::<usize>().ok()).unwrap_or(1).clamp(1, 6)
        });
        let style = self.attribute(p, "style-name");
        let class = self.class(style);
        let tag = heading.map_or("p".to_owned(), |l| format!("h{l}"));
        let _ = write!(self.out, "<{tag} class=\"{class}\">");
        if let Some(marker) = marker.filter(|m| !m.is_empty()) {
            let _ = write!(self.out, "<span class=\"marker\">{}</span> ", escape(&marker));
        }
        let before = self.out.len();
        let mut after = String::new();
        self.inline(p, &mut after);
        if self.out.len() == before {
            self.out.push('\u{a0}');
        }
        let _ = writeln!(self.out, "</{tag}>");
        self.out.push_str(&after);
    }

    /// Text and inline elements; blocks found inside, like a frame's text,
    /// go to `after`.
    fn inline(&mut self, parent: usize, after: &mut String) {
        let Some(element) = self.doc.element(parent) else { return };
        let end = element.close as usize;
        let mut i = parent + 1;
        while i < end {
            match self.doc.nodes()[i] {
                Node::Text(text) => {
                    let text = self.doc.text(&text);
                    // Runs of white space count as one, as in XML text of ODF.
                    let mut collapsed = String::with_capacity(text.len());
                    let mut space = false;
                    for c in text.chars() {
                        if c.is_whitespace() {
                            if !space {
                                collapsed.push(' ');
                            }
                            space = true;
                        } else {
                            collapsed.push(c);
                            space = false;
                        }
                    }
                    self.out.push_str(&escape(&collapsed));
                    i += 1;
                }
                Node::Open(e) => {
                    self.element(i, after);
                    i = e.close as usize + 1;
                }
                _ => i += 1,
            }
        }
    }

    fn element(&mut self, index: usize, after: &mut String) {
        match self.name(index) {
            "s" => {
                let count = self.attribute(index, "c").and_then(|c| c.parse().ok()).unwrap_or(1usize).min(64);
                self.out.extend(std::iter::repeat_n('\u{a0}', count));
            }
            "tab" => self.out.push('\u{2003}'),
            "line-break" => self.out.push_str("<br/>"),
            "span" => {
                let props = self.styles.resolve("text", self.attribute(index, "style-name"));
                let (mut tags, mut css) = (Vec::new(), String::new());
                text_format(&props.text, &mut tags, &mut css);
                if !css.is_empty() {
                    let _ = write!(self.out, "<span style=\"{}\">", escape_attribute(css.trim_end()));
                }
                for tag in &tags {
                    let _ = write!(self.out, "<{tag}>");
                }
                self.inline(index, after);
                for tag in tags.iter().rev() {
                    let _ = write!(self.out, "</{tag}>");
                }
                if !css.is_empty() {
                    self.out.push_str("</span>");
                }
            }
            "a" => {
                let href = self.href(index).unwrap_or("");
                if href.is_empty() {
                    self.inline(index, after);
                } else {
                    let _ = write!(self.out, "<a href=\"{}\">", escape_attribute(href));
                    self.inline(index, after);
                    self.out.push_str("</a>");
                }
            }
            "bookmark" | "bookmark-start" => {
                if let Some(name) = self.attribute(index, "name") {
                    let _ = write!(self.out, "<a id=\"{}\"></a>", escape_attribute(name));
                }
            }
            "note" if !self.in_note => self.note(index),
            "frame" => self.frame(index, after),
            "ruby" => {
                let base = self
                    .doc
                    .children(index)
                    .find(|(_, e)| local(self.doc.name(e)) == "ruby-base")
                    .map(|c| c.0);
                let text = self
                    .doc
                    .children(index)
                    .find(|(_, e)| local(self.doc.name(e)) == "ruby-text")
                    .map(|c| c.0);
                self.out.push_str("<ruby>");
                if let Some(base) = base {
                    self.inline(base, after);
                }
                if let Some(text) = text {
                    let _ = write!(self.out, "<rt>{}</rt>", escape(&self.doc.text_content(text)));
                }
                self.out.push_str("</ruby>");
            }
            "soft-page-break" | "bookmark-end" | "change-start" | "change-end" | "change" | "annotation" => {}
            "meta" | "text-input" | "date" | "time" | "page-number" | "chapter" | "title" | "sequence"
            | "reference-ref" | "bookmark-ref" | "note-ref" | "sequence-ref" | "author-name"
            | "file-name" => self.inline(index, after),
            _ => self.inline(index, after),
        }
    }

    fn note(&mut self, index: usize) {
        let class = self.attribute(index, "note-class").unwrap_or("footnote");
        let kind = if class == "endnote" { "endnote" } else { "footnote" };
        let citation = self
            .doc
            .children(index)
            .find(|(_, e)| local(self.doc.name(e)) == "note-citation")
            .map(|c| collapse(&self.doc.text_content(c.0)))
            .unwrap_or_else(|| (self.notes.len() + 1).to_string());
        let id = format!("note{}", self.notes.len() + 1);
        let _ = write!(
            self.out,
            "<sup><a class=\"noteref\" epub:type=\"noteref\" id=\"ref-{id}\" href=\"notes.xhtml#{id}\">{}</a></sup>",
            escape(&citation)
        );
        let Some(body) =
            self.doc.children(index).find(|(_, e)| local(self.doc.name(e)) == "note-body").map(|c| c.0)
        else {
            return;
        };
        let saved = std::mem::take(&mut self.out);
        let saved_lists = std::mem::take(&mut self.lists);
        self.in_note = true;
        let _ = write!(self.out, "<aside class=\"note\" epub:type=\"{kind}\" id=\"{id}\">");
        let start = self.out.len();
        self.blocks(body);
        // The number opens the first paragraph.
        let back = format!("<a href=\"document.xhtml#ref-{id}\">{}</a> ", escape(&citation));
        match self.out[start..].find('>').filter(|_| self.out[start..].starts_with("<p")) {
            Some(end) => self.out.insert_str(start + end + 1, &back),
            None => self.out.insert_str(start, &format!("<p>{back}</p>")),
        }
        self.out.push_str("</aside>\n");
        self.in_note = false;
        self.lists = saved_lists;
        let html = std::mem::replace(&mut self.out, saved);
        self.notes.push((id, citation, html));
    }

    fn frame(&mut self, frame: usize, after: &mut String) {
        let width = self.attribute(frame, "width").and_then(css_length);
        for (child, e) in self.doc.children(frame).collect::<Vec<_>>() {
            match local(self.doc.name(e)) {
                "image" => {
                    let Some(href) = self.href(child) else { continue };
                    if let Some(path) = self.picture(href) {
                        let alt = self
                            .doc
                            .children(frame)
                            .find(|(_, e)| matches!(local(self.doc.name(e)), "desc" | "title"))
                            .map(|d| collapse(&self.doc.text_content(d.0)))
                            .unwrap_or_default();
                        let _ = write!(
                            self.out,
                            "<img src=\"../{}\" alt=\"{}\"",
                            escape_attribute(&path),
                            escape_attribute(&alt)
                        );
                        if let Some(width) = &width {
                            let _ = write!(self.out, " style=\"width: {width}; max-width: 100%\"");
                        }
                        self.out.push_str("/>");
                        // One picture per frame; the others are fallbacks.
                        return;
                    }
                }
                "text-box" => {
                    let saved = std::mem::take(&mut self.out);
                    self.out.push_str("<div class=\"text-box\">");
                    self.blocks(child);
                    self.out.push_str("</div>\n");
                    let block = std::mem::replace(&mut self.out, saved);
                    after.push_str(&block);
                }
                _ => {}
            }
        }
    }

    fn picture(&mut self, href: &str) -> Option<String> {
        let path = href.trim_start_matches("./").to_owned();
        if let Some(known) = self.pictures.get(&path) {
            return known.clone();
        }
        let data = self.archive.read(&path).map(|f| f.data);
        let kind = data.as_deref().and_then(media::sniff).filter(|k| k.starts_with("image/"));
        let result = match (data, kind) {
            (Some(data), Some(kind)) => {
                let path =
                    format!("images/picture{}.{}", self.picture_files.len() + 1, media::extension(kind));
                self.picture_files.push((path.clone(), data));
                Some(path)
            }
            _ => None,
        };
        self.pictures.insert(path, result.clone());
        result
    }

    fn list(&mut self, list: usize) {
        let style = self.attribute(list, "style-name").map(str::to_owned);
        let style = style.or_else(|| self.lists.last().and_then(|l| l.0.clone()));
        self.lists.push((style, Vec::new()));
        for item in self.element_children(list) {
            if !matches!(self.name(item), "list-item" | "list-header") {
                continue;
            }
            let header = self.name(item) == "list-header";
            let mut first = true;
            let from = self.attribute(item, "start-value").and_then(|v| v.parse::<u32>().ok());
            if let (Some(from), Some(list)) = (from, self.lists.last_mut()) {
                list.1 = vec![from.saturating_sub(1)];
            }
            for child in self.element_children(item) {
                match self.name(child) {
                    "p" | "h" => {
                        let marker = if first && !header { Some(self.marker()) } else { None };
                        first = false;
                        self.paragraph(child, marker);
                    }
                    "list" => self.list(child),
                    "table" => self.table(child),
                    _ => {}
                }
            }
        }
        self.lists.pop();
    }

    /// The marker of the next item of the innermost list, counting it.
    fn marker(&mut self) -> String {
        let depth = self.lists.len();
        let style = self.lists.last().and_then(|l| l.0.clone());
        let levels = style.as_ref().and_then(|s| self.styles.lists.get(s));
        let level = levels
            .and_then(|l| l.get(&depth))
            .cloned()
            .unwrap_or(ListLevel { bullet: Some("•".into()), ..ListLevel::default() });
        if let Some(bullet) = level.bullet {
            return bullet;
        }
        if level.format.is_empty() {
            return String::new();
        }
        let last = self.lists.last_mut().expect("a list is open");
        let value = last.1.first().map_or(level.start, |v| v + 1);
        last.1 = vec![value];
        let mut numbers = Vec::new();
        for (d, list) in self.lists.iter().enumerate().rev().take(level.shown.max(1)) {
            let format = levels.and_then(|l| l.get(&(d + 1))).map_or("1", |l| l.format.as_str());
            let value = list.1.first().copied().unwrap_or(1);
            numbers.push(format_number(value, format));
        }
        numbers.reverse();
        format!("{}{}{}", level.prefix, numbers.join("."), level.suffix)
    }

    fn table(&mut self, table: usize) {
        self.out.push_str("<table>");
        self.rows(table);
        self.out.push_str("</table>\n");
    }

    fn rows(&mut self, parent: usize) {
        for child in self.element_children(parent) {
            match self.name(child) {
                "table-row" => {
                    self.out.push_str("<tr>");
                    for cell in self.element_children(child) {
                        if self.name(cell) != "table-cell" {
                            continue;
                        }
                        let repeat = self
                            .attribute(cell, "number-columns-repeated")
                            .and_then(|r| r.parse().ok())
                            .unwrap_or(1usize)
                            .min(64);
                        for _ in 0..repeat {
                            self.out.push_str("<td");
                            for (attribute, html) in
                                [("number-columns-spanned", "colspan"), ("number-rows-spanned", "rowspan")]
                            {
                                if let Some(span) = self.attribute(cell, attribute).filter(|s| *s != "1") {
                                    let _ = write!(self.out, " {html}=\"{}\"", escape_attribute(span));
                                }
                            }
                            self.out.push('>');
                            self.blocks(cell);
                            self.out.push_str("</td>");
                        }
                    }
                    self.out.push_str("</tr>\n");
                }
                "table-header-rows" | "table-rows" | "table-row-group" => self.rows(child),
                _ => {}
            }
        }
    }
}

/// An ODF length as CSS, when it is one CSS knows.
fn css_length(value: &str) -> Option<String> {
    let units = ["in", "cm", "mm", "pt", "pc", "px"];
    units.iter().any(|u| value.ends_with(u)).then(|| value.to_owned())
}

fn format_number(value: u32, format: &str) -> String {
    match format {
        "a" => letters(value, false),
        "A" => letters(value, true),
        "i" => roman(value).to_lowercase(),
        "I" => roman(value),
        _ => value.to_string(),
    }
}

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let archive = Archive::open(input)?;
    let parse =
        |path: &str| -> Option<Document> { parse_xml(&encoding::decode(&archive.read(path)?.data)).ok() };
    let content = parse("content.xml").ok_or(Error::Damaged("the text of the document is unreadable"))?;
    let mut styles = Styles::default();
    if let Some(doc) = parse("styles.xml") {
        styles.read(&doc);
    }
    styles.read(&content);
    let body = content.children(0).find(|(_, e)| local(content.name(e)) == "body").map(|c| c.0);
    let text = body
        .and_then(|b| content.children(b).find(|(_, e)| local(content.name(e)) == "text"))
        .map(|c| c.0)
        .ok_or(Error::Damaged("the document has no text"))?;
    let mut reader = Reader {
        doc: &content,
        styles: &styles,
        archive: &archive,
        out: String::new(),
        classes: FxHashMap::default(),
        pictures: FxHashMap::default(),
        picture_files: Vec::new(),
        notes: Vec::new(),
        lists: Vec::new(),
        in_note: false,
    };
    reader.blocks(text);

    let metadata = parse("meta.xml").map(|d| facts(&d)).unwrap_or_default();
    let language = metadata.languages.first().cloned().or_else(|| {
        let props = styles.resolve("paragraph", None);
        let language = props.text.get("language")?;
        Some(match props.text.get("country").filter(|c| *c != "none") {
            Some(country) => format!("{language}-{country}"),
            None => language.clone(),
        })
    });
    let mut css = String::from(BASE_STYLE);
    let mut classes: Vec<_> = reader.classes.iter().filter(|c| !c.1.is_empty()).collect();
    classes.sort();
    for (class, rule) in classes {
        let _ = writeln!(css, ".{class} {{ {} }}", rule.trim_end());
    }
    let mut builder = Builder::new(Metadata::default());
    builder.resource(STYLE_PATH, css.into_bytes());
    for (path, data) in reader.picture_files.drain(..) {
        builder.resource(&path, data);
    }
    let title = metadata.title.clone();
    let stylesheet = Some("../styles/odt.css");
    builder.generated(
        "text/document.xhtml",
        page(&title, language.as_deref(), stylesheet, &reader.out),
        warnings,
    );
    if !reader.notes.is_empty() {
        let notes: String = reader.notes.iter().map(|n| n.2.as_str()).collect();
        builder.chapter(
            "text/notes.xhtml",
            page(&title, language.as_deref(), stylesheet, &notes),
            true,
            warnings,
        );
    }
    builder.book.metadata = metadata;
    if builder.book.metadata.languages.is_empty() {
        builder.book.metadata.languages.extend(language);
    }
    builder.finish(Contents::FromTitles, warnings)
}

fn facts(doc: &Document) -> Metadata {
    let mut metadata = Metadata::default();
    let all = |name: &str| -> Vec<String> {
        doc.descendants(0)
            .filter(|(_, e)| local(doc.name(e)) == name)
            .map(|(i, _)| collapse(&doc.text_content(i)))
            .filter(|t| !t.is_empty())
            .collect()
    };
    let first = |name: &str| all(name).into_iter().next();
    metadata.title = first("title").unwrap_or_default();
    let author = first("creator").or_else(|| first("initial-creator"));
    for name in author.iter().flat_map(|a| a.split([';', '&'])).map(str::trim).filter(|n| !n.is_empty()) {
        metadata.contributors.push(Contributor { name: name.to_owned(), sort: None, role: "aut".into() });
    }
    metadata.description = first("description");
    metadata.subjects = all("subject");
    metadata.subjects.extend(all("keyword"));
    metadata.languages = all("language");
    metadata.published = first("creation-date").map(|d| d.chars().take(10).collect());
    metadata
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_lists_as_their_style_says() {
        assert_eq!(format_number(4, "i"), "iv");
        assert_eq!(format_number(27, "a"), "aa");
        assert_eq!(css_length("2.5cm").as_deref(), Some("2.5cm"));
        assert_eq!(css_length("50%"), None);
    }
}
