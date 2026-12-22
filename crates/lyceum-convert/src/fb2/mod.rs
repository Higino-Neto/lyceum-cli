//! FictionBook 2 in, also zipped (FBZ). Sections become chapters with
//! titles at their depth, note bodies a file of notes, pictures files.
pub(crate) mod write;

use crate::book::build::{escape, escape_attribute, page, Builder};
use crate::book::{Book, Contents, Contributor, Document, Identifier, Metadata, Node, Series};
use crate::error::Error;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::text::collapse;
use crate::util::{base64, encoding, input::Input, media, zip::Archive};
use rustc_hash::FxHashMap;

const STYLE_PATH: &str = "styles/fb2.css";
const STYLE: &str = "\
p { margin: 0; text-indent: 1.4em; text-align: justify; }
h1, h2, h3, h4, h5, h6 { text-align: center; margin: 1.5em 0 1em; line-height: 1.25; }
h1, h2 { page-break-before: always; }
h1 + p, h2 + p, h3 + p, h4 + p, .subtitle + p, .empty + p { text-indent: 0; }
.subtitle { display: block; text-align: center; text-indent: 0; font-weight: bold; margin: 1em 0; }
.book-title { text-align: center; font-size: 1.4em; margin: 2em 0; text-indent: 0; }
.empty { margin: 0; height: 1em; }
blockquote { margin: 1em 2em; }
.epigraph { margin: 1em 0 1em 30%; font-style: italic; }
.text-author { text-align: right; font-style: normal; text-indent: 0; }
.poem { margin: 1em 0 1em 2em; }
.stanza { margin: 0 0 1em; }
.verse, .date { text-indent: 0; text-align: left; }
.image { text-align: center; margin: 1em 0; text-indent: 0; }
.image img { max-width: 100%; }
a.note { vertical-align: super; font-size: 0.75em; text-decoration: none; }
table { border-collapse: collapse; margin: 1em auto; }
th, td { border: 1px solid #999; padding: 0.2em 0.5em; }
";

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let unzipped;
    let data = if input.head().starts_with(b"PK") {
        let archive = Archive::open(input)?;
        let name = archive.names().find(|n| n.to_ascii_lowercase().ends_with(".fb2")).map(str::to_owned);
        let name = name.ok_or(Error::Damaged("the archive holds no FictionBook"))?;
        unzipped =
            archive.read(&name).ok_or(Error::Damaged("the FictionBook in the archive is unreadable"))?.data;
        &unzipped[..]
    } else {
        input.bytes()
    };
    let source = encoding::decode(data);
    let doc = parse_xml(&source).map_err(|_| Error::Damaged("the FictionBook is not well-formed"))?;
    let root = 0;
    let description = doc.child(root, "description");
    let mut metadata = description.map(|d| facts(&doc, d)).unwrap_or_default();

    // Pictures, by id.
    let mut pictures: FxHashMap<String, String> = FxHashMap::default();
    let mut builder = Builder::new(Metadata::default());
    builder.resource(STYLE_PATH, STYLE.as_bytes().to_vec());
    for (index, element) in doc.children(root).filter(|(_, e)| doc.name(e) == "binary") {
        let Some(id) = doc.attribute(element, "id") else { continue };
        let Some(data) = base64::decode(&doc.text_content(index)) else {
            warnings.push(Warning::DamagedFile { path: id.into() });
            continue;
        };
        let kind =
            media::sniff(&data).or_else(|| doc.attribute(element, "content-type").and_then(known_picture));
        let Some(kind) = kind else { continue };
        let stem: String =
            id.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).collect();
        let stem = stem.trim_end_matches(&format!("_{}", media::extension(kind))).to_owned();
        let path = format!("images/{stem}.{}", media::extension(kind));
        pictures.insert(id.to_owned(), path.clone());
        builder.resource(&path, data);
    }

    // Main text first, notes after, each in a file of its own.
    let bodies: Vec<usize> =
        doc.children(root).filter(|(_, e)| doc.name(e) == "body").map(|(i, _)| i).collect();
    if bodies.is_empty() {
        return Err(Error::Damaged("the FictionBook has no text"));
    }
    let file_of =
        |n: usize| if n == 0 { "text/book.xhtml".to_owned() } else { format!("text/notes-{n}.xhtml") };
    let mut ids: FxHashMap<&str, usize> = FxHashMap::default();
    for (n, &body) in bodies.iter().enumerate() {
        for (_, e) in doc.descendants(body) {
            if let Some(id) = doc.attribute(e, "id") {
                ids.entry(id).or_insert(n);
            }
        }
    }
    let language = metadata.languages.first().cloned();
    for (n, &body) in bodies.iter().enumerate() {
        let mut writer = Writer {
            doc: &doc,
            out: String::new(),
            pictures: &pictures,
            ids: &ids,
            file_of: &file_of,
            current: n,
        };
        writer.body(body);
        let source = page("", language.as_deref(), Some("../styles/fb2.css"), &writer.out);
        if n == 0 {
            builder.generated(&file_of(n), source, warnings);
        } else {
            builder.chapter(&file_of(n), source, true, warnings);
        }
    }
    if let Some(cover) = description.and_then(|d| cover(&doc, d)) {
        builder.book.cover = pictures.get(cover).cloned();
    }
    std::mem::swap(&mut builder.book.metadata, &mut metadata);
    let mut book = builder.finish(Contents::FromTitles, warnings)?;
    book.show_cover();
    Ok(book)
}

fn known_picture(kind: &str) -> Option<&'static str> {
    ["image/jpeg", "image/png", "image/gif", "image/webp", "image/svg+xml"]
        .into_iter()
        .find(|k| *k == kind.trim())
}

fn href<'d>(doc: &'d Document, element: &crate::book::Element) -> Option<&'d str> {
    doc.attribute(element, "href")
        .or_else(|| doc.attribute(element, "xlink:href"))
        .or_else(|| doc.attribute(element, "l:href"))
}

fn cover(doc: &Document, description: usize) -> Option<&str> {
    let info = doc.child(description, "title-info")?;
    let page = doc.child(info, "coverpage")?;
    let (_, image) = doc.children(page).find(|(_, e)| doc.name(e) == "image")?;
    href(doc, image)?.strip_prefix('#')
}

fn text_of(doc: &Document, parent: usize, name: &str) -> Option<String> {
    let text = collapse(&doc.text_content(doc.child(parent, name)?));
    Some(text).filter(|t| !t.is_empty())
}

fn facts(doc: &Document, description: usize) -> Metadata {
    let mut metadata = Metadata::default();
    if let Some(info) = doc.child(description, "title-info") {
        metadata.title = text_of(doc, info, "book-title").unwrap_or_default();
        for (index, element) in doc.children(info) {
            match doc.name(element) {
                "author" => {
                    let part = |name| text_of(doc, index, name);
                    let (first, middle, last) = (part("first-name"), part("middle-name"), part("last-name"));
                    let given: Vec<String> = [first, middle].into_iter().flatten().collect();
                    let name =
                        [given.join(" "), last.clone().unwrap_or_default()].join(" ").trim().to_owned();
                    let name = if name.is_empty() { part("nickname").unwrap_or_default() } else { name };
                    if !name.is_empty() {
                        let sort = last
                            .filter(|_| !given.is_empty())
                            .map(|last| format!("{last}, {}", given.join(" ")));
                        metadata.contributors.push(Contributor { name, sort, role: "aut".into() });
                    }
                }
                "genre" => metadata
                    .subjects
                    .extend(Some(collapse(&doc.text_content(index))).filter(|g| !g.is_empty())),
                "keywords" => {
                    let words = doc.text_content(index);
                    metadata.subjects.extend(
                        words.split([',', ';']).map(str::trim).filter(|w| !w.is_empty()).map(str::to_owned),
                    );
                }
                "annotation" => {
                    metadata.description = Some(collapse(&doc.text_content(index))).filter(|d| !d.is_empty())
                }
                "date" => {
                    let value = doc.attribute(element, "value").map(str::to_owned);
                    metadata.published =
                        value.or_else(|| Some(collapse(&doc.text_content(index)))).filter(|d| !d.is_empty());
                }
                "lang" => metadata
                    .languages
                    .extend(Some(collapse(&doc.text_content(index))).filter(|l| !l.is_empty())),
                "sequence" => {
                    if let Some(name) = doc.attribute(element, "name").filter(|n| !n.trim().is_empty()) {
                        let position = doc.attribute(element, "number").map(str::to_owned);
                        metadata.series.get_or_insert(Series { name: name.trim().to_owned(), position });
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(info) = doc.child(description, "publish-info") {
        metadata.publisher = text_of(doc, info, "publisher");
        if metadata.published.is_none() {
            metadata.published = text_of(doc, info, "year");
        }
        if let Some(isbn) = text_of(doc, info, "isbn") {
            metadata.identifiers.push(Identifier { scheme: "isbn".into(), value: isbn });
        }
    }
    metadata
}

struct Writer<'a> {
    doc: &'a Document,
    out: String,
    pictures: &'a FxHashMap<String, String>,
    /// Body each id is in.
    ids: &'a FxHashMap<&'a str, usize>,
    file_of: &'a dyn Fn(usize) -> String,
    current: usize,
}

impl Writer<'_> {
    fn body(&mut self, body: usize) {
        self.children(body, 0);
    }

    /// Everything inside an element; `depth` is the number of sections around.
    fn children(&mut self, parent: usize, depth: usize) {
        let doc = self.doc;
        let end = doc.element(parent).map_or(parent, |e| e.close as usize);
        let mut at = parent + 1;
        while at < end {
            match &doc.nodes()[at] {
                Node::Text(text) => {
                    let text = doc.text(text);
                    if !text.trim().is_empty() {
                        self.out.push_str(&escape(text));
                    }
                    at += 1;
                }
                Node::Open(element) => {
                    self.element(at, depth);
                    at = element.close as usize + 1;
                }
                _ => at += 1,
            }
        }
    }

    fn id(&self, index: usize) -> String {
        let doc = self.doc;
        doc.element(index)
            .and_then(|e| doc.attribute(e, "id"))
            .map(|id| format!(" id=\"{}\"", escape_attribute(id)))
            .unwrap_or_default()
    }

    fn wrap(&mut self, index: usize, depth: usize, open: &str, close: &str) {
        let id = self.id(index);
        let (name, rest) = open.split_once(' ').map_or((open, ""), |(n, r)| (n, r));
        let rest = if rest.is_empty() { String::new() } else { format!(" {rest}") };
        self.out.push_str(&format!("<{name}{id}{rest}>"));
        self.children(index, depth);
        self.out.push_str(close);
    }

    fn element(&mut self, index: usize, depth: usize) {
        let doc = self.doc;
        let Some(element) = doc.element(index) else { return };
        match doc.name(element) {
            "section" => {
                self.wrap(index, depth + 1, "section", "</section>\n");
            }
            "title" if depth == 0 => self.title_block(index, "div class=\"book-title\"", "</div>\n"),
            "title" => {
                let level = depth.min(6);
                self.title_block(index, &format!("h{level}"), &format!("</h{level}>\n"));
            }
            "p" => self.wrap(index, depth, "p", "</p>\n"),
            "subtitle" => self.wrap(index, depth, "p class=\"subtitle\"", "</p>\n"),
            "empty-line" => self.out.push_str("<p class=\"empty\"> </p>\n"),
            "epigraph" => self.wrap(index, depth, "blockquote class=\"epigraph\"", "</blockquote>\n"),
            "cite" => self.wrap(index, depth, "blockquote", "</blockquote>\n"),
            "text-author" => self.wrap(index, depth, "p class=\"text-author\"", "</p>\n"),
            "poem" => self.wrap(index, depth, "div class=\"poem\"", "</div>\n"),
            "stanza" => self.wrap(index, depth, "div class=\"stanza\"", "</div>\n"),
            "v" => self.wrap(index, depth, "p class=\"verse\"", "</p>\n"),
            "date" => self.wrap(index, depth, "p class=\"date\"", "</p>\n"),
            "emphasis" => self.wrap(index, depth, "em", "</em>"),
            "strong" => self.wrap(index, depth, "strong", "</strong>"),
            "strikethrough" => self.wrap(index, depth, "s", "</s>"),
            "sub" => self.wrap(index, depth, "sub", "</sub>"),
            "sup" => self.wrap(index, depth, "sup", "</sup>"),
            "code" => self.wrap(index, depth, "code", "</code>"),
            "style" => self.wrap(index, depth, "span", "</span>"),
            "table" => self.wrap(index, depth, "table", "</table>\n"),
            "tr" => self.wrap(index, depth, "tr", "</tr>\n"),
            name @ ("td" | "th") => {
                let span = ["colspan", "rowspan"]
                    .iter()
                    .filter_map(|a| {
                        doc.attribute(element, a).map(|v| format!(" {a}=\"{}\"", escape_attribute(v)))
                    })
                    .collect::<String>();
                self.out.push_str(&format!("<{name}{span}>"));
                self.children(index, depth);
                self.out.push_str(&format!("</{name}>"));
            }
            "a" => {
                let target = href(doc, element).unwrap_or("");
                let note = doc.attribute(element, "type") == Some("note");
                let link = match target.strip_prefix('#') {
                    Some(id) => {
                        let body = self.ids.get(id).copied().unwrap_or(self.current);
                        let file = (self.file_of)(body);
                        let name = file.rsplit('/').next().unwrap_or(&file).to_owned();
                        format!("{name}#{id}")
                    }
                    None => target.to_owned(),
                };
                let class = if note { " class=\"note\" epub:type=\"noteref\"" } else { "" };
                self.out.push_str(&format!("<a href=\"{}\"{class}>", escape_attribute(&link)));
                self.children(index, depth);
                self.out.push_str("</a>");
            }
            "image" => {
                let picture =
                    href(doc, element).and_then(|h| h.strip_prefix('#')).and_then(|id| self.pictures.get(id));
                if let Some(path) = picture {
                    let alt = doc
                        .attribute(element, "alt")
                        .or_else(|| doc.attribute(element, "title"))
                        .unwrap_or("");
                    let img = format!(
                        "<img src=\"../{}\" alt=\"{}\"/>",
                        escape_attribute(path),
                        escape_attribute(alt)
                    );
                    // Inside a paragraph a picture is a letter; between paragraphs, a block.
                    let inline = self.out.rfind(['<', '>']).is_some_and(|at| {
                        let open = self.out[..at].rfind("<p").unwrap_or(0);
                        let closed = self.out[..at].rfind("</p>").unwrap_or(0);
                        open > closed
                    });
                    if inline {
                        self.out.push_str(&img);
                    } else {
                        self.out.push_str(&format!("<div class=\"image\"{}>{img}</div>\n", self.id(index)));
                    }
                }
            }
            // Comments of the book's makers and anything unknown: their text, plainly.
            "annotation" => self.wrap(index, depth, "div class=\"annotation\"", "</div>\n"),
            _ => self.children(index, depth),
        }
    }

    /// A title: its first line the heading, the rest a subtitle under it.
    fn title_block(&mut self, index: usize, open: &str, close: &str) {
        let doc = self.doc;
        let lines: Vec<usize> =
            doc.children(index).filter(|(_, e)| doc.name(e) == "p").map(|(i, _)| i).collect();
        let id = self.id(index);
        let (name, rest) = open.split_once(' ').map_or((open, ""), |(n, r)| (n, r));
        let rest = if rest.is_empty() { String::new() } else { format!(" {rest}") };
        self.out.push_str(&format!("<{name}{id}{rest}>"));
        if lines.is_empty() {
            self.children(index, 0);
        }
        for (k, line) in lines.iter().enumerate() {
            if k == 1 {
                self.out.push_str(" <span class=\"subtitle\">");
            } else if k > 1 {
                self.out.push_str("<br/>");
            }
            self.children(*line, 0);
        }
        if lines.len() > 1 {
            self.out.push_str("</span>");
        }
        self.out.push_str(close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: &str = r##"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info><genre>sf</genre><author><first-name>Ivan</first-name><last-name>Petrov</last-name></author>
<book-title>Stars</book-title><lang>ru</lang><sequence name="Space" number="2"/>
<coverpage><image l:href="#c.png"/></coverpage></title-info></description>
<body><title><p>Stars</p></title>
<section><title><p>Part One</p></title>
 <section id="s1"><title><p>Chapter 1</p><p>Launch</p></title><p>Text with a note<a l:href="#n1" type="note">1</a> and <emphasis>stress</emphasis>.</p>
 <empty-line/><poem><stanza><v>line one</v><v>line two</v></stanza></poem></section>
 <section><title><p>Chapter 2</p></title><p>More.</p></section>
</section></body>
<body name="notes"><section id="n1"><title><p>1</p></title><p>The note.</p></section></body>
<binary id="c.png" content-type="image/png">iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==</binary>
</FictionBook>"##;

    #[test]
    fn reads_sections_notes_and_facts() {
        let mut warnings = Vec::new();
        let book = read(&Input::memory(BOOK.as_bytes()), &mut warnings).unwrap();
        assert_eq!(book.metadata.title, "Stars");
        assert_eq!(book.metadata.contributors[0].sort.as_deref(), Some("Petrov, Ivan"));
        assert_eq!(book.metadata.series.as_ref().unwrap().position.as_deref(), Some("2"));
        assert_eq!(book.metadata.language(), "ru");
        let titles: Vec<(&str, usize)> = book.toc.iter().map(|e| (e.title.as_str(), e.level)).collect();
        assert_eq!(titles, [("Part One", 1), ("Chapter 1 Launch", 2), ("Chapter 2", 2)]);
        assert!(book.cover.is_some());
        assert!(book.chapters.iter().any(|c| c.auxiliary));
    }
}
