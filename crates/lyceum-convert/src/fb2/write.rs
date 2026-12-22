//! FictionBook 2 out. Titles open sections; FB2 does not let a section
//! hold both paragraphs and sections, so a title under text starts a
//! sibling. Notes go to a body of notes, pictures to binaries.
use crate::book::{Book, Document, Node};
use crate::images;
use crate::util::text::{push_attribute, push_text};
use crate::util::{base64, path};
use rustc_hash::{FxHashMap, FxHashSet};

struct Section {
    level: usize,
    /// The id written on it, for ids met inside its title.
    id: Option<String>,
    has_text: bool,
    has_sections: bool,
}

struct Writer<'b> {
    book: &'b Book,
    out: Vec<u8>,
    /// Markup of the paragraph being read.
    paragraph: Vec<u8>,
    /// Inline tags open in the paragraph, to close and open again at a break.
    inline: Vec<&'static str>,
    sections: Vec<Section>,
    chapter: usize,
    chapter_path: String,
    /// Section numbers by path, for links.
    chapters: FxHashMap<&'b str, usize>,
    /// Pictures used: book path → binary id.
    pictures: FxHashMap<String, String>,
    /// Ids that links point at, so only those are kept.
    targets: FxHashSet<String>,
    /// An id waiting for the next paragraph or section.
    pending_id: Option<String>,
    /// The id of the paragraph being read.
    paragraph_id: Option<String>,
    /// Ids that could not be written, and the id they now stand for.
    aliases: FxHashMap<String, String>,
    titles: usize,
    title: Option<Vec<u8>>,
    heading_level: usize,
    muted: usize,
    lists: Vec<(bool, u32)>,
    in_table: usize,
    notes: bool,
}

fn heading(name: &str) -> Option<usize> {
    let bytes = name.as_bytes();
    (bytes.len() == 2 && bytes[0] == b'h' && (b'1'..=b'6').contains(&bytes[1]))
        .then(|| (bytes[1] - b'0') as usize)
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "aside"
            | "nav"
            | "figure"
            | "figcaption"
            | "main"
            | "address"
            | "dd"
            | "dt"
            | "dl"
            | "caption"
            | "center"
            | "li"
            | "blockquote"
            | "pre"
            | "ul"
            | "ol"
            | "details"
            | "summary"
    )
}

impl<'b> Writer<'b> {
    fn id(&self, id: &str) -> String {
        format!("c{}-{id}", self.chapter)
    }

    /// A link of the book as FB2 writes it: `#id` inside, the address outside.
    fn link(&self, href: &str) -> Option<String> {
        if !href.starts_with('/') {
            return Some(href.to_owned());
        }
        let (target, fragment) = href[1..].split_once('#').unwrap_or((&href[1..], ""));
        let chapter = self.chapters.get(target)?;
        Some(if fragment.is_empty() { format!("#c{chapter}") } else { format!("#c{chapter}-{fragment}") })
    }

    fn flush(&mut self) {
        for tag in self.inline.iter().rev().filter(|t| !t.is_empty()) {
            self.paragraph.extend_from_slice(format!("</{tag}>").as_bytes());
        }
        // A link cut by a paragraph break does not lead anywhere in the next one.
        for tag in &mut self.inline {
            if *tag == "a" {
                *tag = "";
            }
        }
        let text = std::mem::take(&mut self.paragraph);
        let has_text = text.iter().any(|b| !b.is_ascii_whitespace()) && !text.starts_with(b"<image");
        if has_text || text.starts_with(b"<image") {
            if let Some(title) = self.title.as_mut() {
                title.extend_from_slice(b"<p>");
                title.extend_from_slice(trim(&text));
                title.extend_from_slice(b"</p>");
            } else {
                self.ensure_section();
                if text.starts_with(b"<image") {
                    self.out.extend_from_slice(trim(&text));
                } else {
                    self.out.extend_from_slice(b"<p");
                    let id = match (self.pending_id.take(), self.paragraph_id.take()) {
                        (Some(id), Some(inner)) => {
                            self.aliases.insert(inner, id.clone());
                            Some(id)
                        }
                        (id, inner) => id.or(inner),
                    };
                    if let Some(id) = id {
                        push_attribute(&mut self.out, "id", &id);
                    }
                    self.out.push(b'>');
                    self.out.extend_from_slice(trim(&text));
                    self.out.extend_from_slice(b"</p>\n");
                }
                if let Some(section) = self.sections.last_mut() {
                    section.has_text = true;
                }
            }
        }
        for tag in self.inline.clone().into_iter().filter(|t| !t.is_empty()) {
            self.paragraph.extend_from_slice(format!("<{tag}>").as_bytes());
        }
    }

    /// A section to hold text, opened when text comes before any title.
    fn ensure_section(&mut self) {
        if self.sections.is_empty() || self.sections.last().is_some_and(|s| s.has_sections) {
            let id = self.pending_id.take();
            self.open_section(self.sections.last().map_or(1, |s| s.level + 1), id);
        }
    }

    fn open_section(&mut self, level: usize, id: Option<String>) {
        if let Some(parent) = self.sections.last_mut() {
            parent.has_sections = true;
        }
        self.out.extend_from_slice(b"<section");
        if let Some(id) = &id {
            push_attribute(&mut self.out, "id", id);
        }
        self.out.extend_from_slice(b">\n");
        self.sections.push(Section { level, id, has_text: false, has_sections: false });
    }

    /// An id that links point at, met at `inside` a paragraph or title.
    fn target(&mut self, id: String) {
        if self.title.is_some() {
            if let Some(section) = self.sections.last().and_then(|s| s.id.clone()) {
                self.aliases.insert(id, section);
            }
        } else if self.paragraph.iter().any(|b| !b.is_ascii_whitespace()) {
            match &self.paragraph_id {
                Some(own) => {
                    let own = own.clone();
                    self.aliases.insert(id, own);
                }
                None => self.paragraph_id = Some(id),
            }
        } else {
            match &self.pending_id {
                Some(pending) => {
                    let pending = pending.clone();
                    self.aliases.insert(id, pending);
                }
                None => self.pending_id = Some(id),
            }
        }
    }

    fn close_section(&mut self) {
        if let Some(section) = self.sections.pop() {
            if !section.has_text && !section.has_sections {
                self.out.extend_from_slice(b"<empty-line/>\n");
            }
            self.out.extend_from_slice(b"</section>\n");
        }
    }

    fn start_title(&mut self, level: usize) {
        self.flush();
        // Close what this title ends; a section with text cannot hold one.
        while self.sections.last().is_some_and(|s| s.level >= level || s.has_text) {
            self.close_section();
        }
        self.titles += 1;
        let id = self.pending_id.take().unwrap_or_else(|| format!("title-{}", self.titles));
        self.open_section(level, Some(id));
        self.title = Some(Vec::new());
        self.heading_level = level;
    }

    fn end_title(&mut self) {
        self.flush();
        if let Some(title) = self.title.take() {
            if !title.is_empty() {
                self.out.extend_from_slice(b"<title>");
                self.out.extend_from_slice(&title);
                self.out.extend_from_slice(b"</title>\n");
            }
        }
    }

    fn picture(&mut self, source: &str) -> Option<String> {
        let target = if let Some(inside) = source.strip_prefix('/') {
            inside.split('#').next()?.to_owned()
        } else {
            path::resolve(&self.chapter_path, source).0
        };
        if let Some(id) = self.pictures.get(&target) {
            return Some(id.clone());
        }
        self.book.resources.iter().find(|r| r.path == target)?;
        let stem: String = target
            .rsplit('/')
            .next()
            .unwrap_or("picture")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
            .collect();
        let id = format!("img{}-{stem}", self.pictures.len() + 1);
        self.pictures.insert(target, id.clone());
        Some(id)
    }

    fn chapter(&mut self, doc: &Document, index: usize) {
        self.chapter = index;
        self.chapter_path = self.book.chapters[index].path.clone();
        let body = doc.body();
        let Some(end) = doc.element(body).map(|e| e.close as usize) else { return };
        // The chapter itself is a target of links to its file.
        self.pending_id = Some(format!("c{index}"));
        let mut names: Vec<&str> = Vec::new();
        for i in body + 1..end {
            match &doc.nodes()[i] {
                Node::Open(element) => {
                    let name = doc.name(element);
                    names.push(name);
                    // A title takes the ids on it; open it first.
                    let id = doc
                        .attribute(element, "id")
                        .map(|id| self.id(id))
                        .filter(|id| self.targets.contains(id));
                    if heading(name).is_some() {
                        if let Some(id) = id.clone() {
                            self.flush();
                            self.target(id);
                        }
                        self.open(doc, i, name);
                    } else {
                        self.open(doc, i, name);
                        if let Some(id) = id {
                            self.target(id);
                        }
                    }
                }
                Node::Close => {
                    if let Some(name) = names.pop() {
                        self.close(name);
                    }
                }
                Node::Text(text) => {
                    if self.muted == 0 {
                        let text = doc.text(text);
                        let mut collapsed = String::with_capacity(text.len());
                        let mut space = self.paragraph.last().is_none_or(|b| *b == b' ' || *b == b'>');
                        for c in text.chars() {
                            if c.is_whitespace() && c != '\u{a0}' {
                                if !space {
                                    collapsed.push(' ');
                                }
                                space = true;
                            } else {
                                collapsed.push(c);
                                space = false;
                            }
                        }
                        push_text(&mut self.paragraph, &collapsed);
                    }
                }
                Node::Removed => {}
            }
        }
        self.flush();
    }

    fn open(&mut self, doc: &Document, index: usize, name: &str) {
        let element = doc.element(index).expect("an open node");
        match name {
            "head" | "script" | "style" | "template" | "rt" | "rp" => self.muted += 1,
            _ if heading(name).is_some() && self.in_table == 0 && !self.notes => {
                self.start_title(heading(name).unwrap_or(1));
            }
            "br" => {
                if self.title.is_some() {
                    self.flush();
                } else {
                    self.paragraph.push(b' ');
                }
            }
            "hr" => {
                self.flush();
                self.ensure_section();
                self.out.extend_from_slice(b"<empty-line/>\n");
            }
            "img" | "image" => {
                let source = doc
                    .attribute(element, "src")
                    .or_else(|| doc.attribute(element, "xlink:href"))
                    .unwrap_or("");
                if let Some(id) = self.picture(source) {
                    self.flush();
                    let mut image = Vec::new();
                    image.extend_from_slice(b"<image");
                    push_attribute(&mut image, "l:href", &format!("#{id}"));
                    image.extend_from_slice(b"/>\n");
                    if self.title.is_none() {
                        self.ensure_section();
                        self.out.extend_from_slice(&image);
                    }
                }
            }
            "ul" | "ol" => {
                self.flush();
                let start = doc.attribute(element, "start").and_then(|s| s.parse().ok()).unwrap_or(1);
                self.lists.push((name == "ol", start));
            }
            "li" => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some((true, next)) => {
                        let marker = format!("{next}. ");
                        *next += 1;
                        marker
                    }
                    _ => "• ".to_owned(),
                };
                push_text(&mut self.paragraph, &marker);
            }
            "a" => {
                let href = doc.attribute(element, "href").and_then(|h| self.link(h));
                let note = doc.attribute(element, "epub:type").is_some_and(|t| t.contains("noteref"));
                if let Some(href) = href {
                    self.paragraph.extend_from_slice(b"<a");
                    push_attribute(&mut self.paragraph, "l:href", &href);
                    if note {
                        push_attribute(&mut self.paragraph, "type", "note");
                    }
                    self.paragraph.push(b'>');
                    self.inline.push("a");
                } else {
                    self.inline.push("");
                }
            }
            "table" => {
                self.flush();
                self.in_table += 1;
            }
            _ => {
                let tag = match name {
                    "em" | "i" | "cite" | "var" | "dfn" => "emphasis",
                    "strong" | "b" => "strong",
                    "s" | "del" | "strike" => "strikethrough",
                    "sub" => "sub",
                    "sup" => "sup",
                    "code" | "kbd" | "samp" | "tt" => "code",
                    _ => {
                        if is_block(name) || matches!(name, "td" | "th" | "tr") {
                            self.flush();
                        }
                        return;
                    }
                };
                self.paragraph.extend_from_slice(format!("<{tag}>").as_bytes());
                self.inline.push(tag);
            }
        }
    }

    fn close(&mut self, name: &str) {
        match name {
            "head" | "script" | "style" | "template" | "rt" | "rp" => {
                self.muted = self.muted.saturating_sub(1)
            }
            _ if heading(name).is_some() && self.title.is_some() => self.end_title(),
            "ul" | "ol" => {
                self.flush();
                self.lists.pop();
            }
            "table" => {
                self.flush();
                self.in_table = self.in_table.saturating_sub(1);
            }
            "em" | "i" | "cite" | "var" | "dfn" | "strong" | "b" | "s" | "del" | "strike" | "sub" | "sup"
            | "code" | "kbd" | "samp" | "tt" | "a" => {
                if let Some(tag) = self.inline.pop() {
                    if !tag.is_empty() {
                        self.paragraph.extend_from_slice(format!("</{tag}>").as_bytes());
                    }
                }
            }
            "td" | "th" => self.flush(),
            n if is_block(n) => self.flush(),
            _ => {}
        }
    }
}

fn trim(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(start, |e| e + 1);
    &bytes[start..end.max(start)]
}

fn element(out: &mut Vec<u8>, tag: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    out.extend_from_slice(format!("<{tag}>").as_bytes());
    push_text(out, text.trim());
    out.extend_from_slice(format!("</{tag}>").as_bytes());
}

fn description(book: &Book, out: &mut Vec<u8>, cover: Option<&str>) {
    let m = &book.metadata;
    out.extend_from_slice(b"<description>\n<title-info>\n");
    let genres: Vec<&String> = m.subjects.iter().filter(|s| s.contains('_') && s.is_ascii()).collect();
    if genres.is_empty() {
        out.extend_from_slice(b"<genre>unrecognised</genre>\n");
    }
    for genre in genres {
        element(out, "genre", genre);
        out.push(b'\n');
    }
    let mut authors = m.authors().peekable();
    if authors.peek().is_none() {
        out.extend_from_slice(b"<author><nickname>Unknown</nickname></author>\n");
    }
    for author in authors {
        out.extend_from_slice(b"<author>");
        let (first, last) = match author.sort.as_deref().and_then(|s| s.split_once(", ")) {
            Some((last, first)) => (first.to_owned(), last.to_owned()),
            None => match author.name.rsplit_once(' ') {
                Some((first, last)) => (first.to_owned(), last.to_owned()),
                None => (String::new(), author.name.clone()),
            },
        };
        if first.is_empty() {
            element(out, "nickname", &last);
        } else {
            element(out, "first-name", &first);
            element(out, "last-name", &last);
        }
        out.extend_from_slice(b"</author>\n");
    }
    element(out, "book-title", if m.title.is_empty() { "Untitled" } else { &m.title });
    out.push(b'\n');
    if let Some(description) = &m.description {
        out.extend_from_slice(b"<annotation>");
        for paragraph in description.split("\n\n").filter(|p| !p.trim().is_empty()) {
            element(out, "p", paragraph);
        }
        out.extend_from_slice(b"</annotation>\n");
    }
    let keywords: Vec<&str> = m.subjects.iter().filter(|s| !s.contains('_')).map(String::as_str).collect();
    if !keywords.is_empty() {
        element(out, "keywords", &keywords.join(", "));
        out.push(b'\n');
    }
    if let Some(date) = &m.published {
        element(out, "date", date);
        out.push(b'\n');
    }
    if let Some(cover) = cover {
        out.extend_from_slice(b"<coverpage><image");
        push_attribute(out, "l:href", &format!("#{cover}"));
        out.extend_from_slice(b"/></coverpage>\n");
    }
    let language = m.language();
    element(
        out,
        "lang",
        if language == "und" { "en" } else { language.split('-').next().unwrap_or(language) },
    );
    out.push(b'\n');
    if let Some(series) = &m.series {
        out.extend_from_slice(b"<sequence");
        push_attribute(out, "name", &series.name);
        if let Some(position) = series.position.as_deref().filter(|p| p.parse::<f32>().is_ok()) {
            push_attribute(out, "number", position);
        }
        out.extend_from_slice(b"/>\n");
    }
    out.extend_from_slice(b"</title-info>\n<document-info>\n<author><nickname>lyceum</nickname></author>\n");
    out.extend_from_slice(b"<program-used>lyceum-convert</program-used>\n");
    let identifier =
        m.identifiers.first().map(|i| i.value.clone()).unwrap_or_else(|| format!("{:08x}", fnv(&m.title)));
    element(out, "id", &identifier);
    out.extend_from_slice(b"\n<version>1.0</version>\n</document-info>\n");
    if m.publisher.is_some() || m.identifier("isbn").is_some() {
        out.extend_from_slice(b"<publish-info>");
        if let Some(publisher) = &m.publisher {
            element(out, "publisher", publisher);
        }
        if let Some(isbn) = m.identifier("isbn") {
            element(out, "isbn", isbn);
        }
        out.extend_from_slice(b"</publish-info>\n");
    }
    out.extend_from_slice(b"</description>\n");
}

/// Links to ids that stand for others, pointed at those.
fn resolve_aliases(body: &[u8], aliases: &FxHashMap<String, String>) -> Vec<u8> {
    const LINK: &[u8] = b"l:href=\"#";
    let mut out = Vec::with_capacity(body.len());
    let mut at = 0;
    while let Some(found) = body[at..].windows(LINK.len()).position(|w| w == LINK) {
        let start = at + found + LINK.len();
        out.extend_from_slice(&body[at..start]);
        let end = body[start..].iter().position(|b| *b == b'"').map_or(body.len(), |e| start + e);
        let id = std::str::from_utf8(&body[start..end]).unwrap_or("");
        // Aliases may chain; at most a few steps.
        let mut target = id;
        for _ in 0..8 {
            match aliases.get(target) {
                Some(next) => target = next,
                None => break,
            }
        }
        if target == id {
            out.extend_from_slice(&body[start..end]);
        } else {
            let mut escaped = Vec::new();
            push_text(&mut escaped, target);
            out.extend_from_slice(&escaped);
        }
        at = end;
    }
    out.extend_from_slice(&body[at..]);
    out
}

fn fnv(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, b| (hash ^ b as u32).wrapping_mul(0x0100_0193))
}

pub(crate) fn write(book: &Book) -> Vec<u8> {
    let chapters: FxHashMap<&str, usize> =
        book.chapters.iter().enumerate().map(|(i, c)| (c.path.as_str(), i)).collect();
    // Ids that something links to, written as they will be.
    let mut targets = FxHashSet::default();
    for chapter in &book.chapters {
        let doc = &chapter.document;
        for (_, element) in doc.descendants(0) {
            if let Some(href) = doc.attribute(element, "href").filter(|h| h.starts_with('/')) {
                let (target, fragment) = href[1..].split_once('#').unwrap_or((&href[1..], ""));
                if let (Some(n), false) = (chapters.get(target), fragment.is_empty()) {
                    targets.insert(format!("c{n}-{fragment}"));
                }
            }
        }
    }
    let mut writer = Writer {
        book,
        out: Vec::with_capacity(256 * 1024),
        paragraph: Vec::new(),
        inline: Vec::new(),
        sections: Vec::new(),
        chapter: 0,
        chapter_path: String::new(),
        chapters,
        pictures: FxHashMap::default(),
        targets,
        pending_id: None,
        paragraph_id: None,
        aliases: FxHashMap::default(),
        titles: 0,
        title: None,
        heading_level: 0,
        muted: 0,
        lists: Vec::new(),
        in_table: 0,
        notes: false,
    };
    let cover = book.cover.as_deref().and_then(|c| writer.picture(&format!("/{c}")));
    writer.out.extend_from_slice(b"<body>\n");
    if !book.metadata.title.is_empty() {
        writer.out.extend_from_slice(b"<title>");
        element(&mut writer.out, "p", &book.metadata.title);
        writer.out.extend_from_slice(b"</title>\n");
    }
    let cover_page = |c: &crate::book::Chapter| {
        let doc = &c.document;
        let text = doc.text_content(doc.body());
        text.trim().is_empty()
            && doc.descendants(doc.body()).filter(|(_, e)| matches!(doc.name(e), "img" | "image")).count()
                == 1
    };
    for (index, chapter) in book.chapters.iter().enumerate().filter(|(_, c)| !c.auxiliary) {
        // A page that only shows the cover: the cover says it.
        if index == 0 && cover.is_some() && cover_page(chapter) {
            continue;
        }
        writer.chapter(&chapter.document, index);
        while !writer.sections.is_empty() {
            writer.close_section();
        }
    }
    writer.out.extend_from_slice(b"</body>\n");
    let notes: Vec<usize> = (0..book.chapters.len()).filter(|&i| book.chapters[i].auxiliary).collect();
    if !notes.is_empty() {
        writer.out.extend_from_slice(b"<body name=\"notes\">\n");
        writer.notes = true;
        for index in notes {
            writer.chapter(&book.chapters[index].document, index);
            while !writer.sections.is_empty() {
                writer.close_section();
            }
        }
        writer.out.extend_from_slice(b"</body>\n");
    }

    let body = resolve_aliases(&writer.out, &writer.aliases);
    let mut out = Vec::with_capacity(body.len() + 4096);
    out.extend_from_slice(
        b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\" \
          xmlns:l=\"http://www.w3.org/1999/xlink\">\n",
    );
    description(book, &mut out, cover.as_deref());
    out.extend_from_slice(&body);
    let mut pictures: Vec<(&String, &String)> = writer.pictures.iter().collect();
    pictures.sort_by(|a, b| a.1.cmp(b.1));
    for (path, id) in pictures {
        let Some(resource) = book.resources.iter().find(|r| &r.path == path) else { continue };
        // Readers of FB2 know JPEG and PNG.
        let (kind, data) = match resource.media_type.as_str() {
            "image/jpeg" | "image/png" => (resource.media_type.clone(), resource.data.clone()),
            _ => match images::open(&resource.data.bytes()).ok().and_then(|p| images::png(&p).ok()) {
                Some(png) => ("image/png".to_owned(), png.into()),
                None => continue,
            },
        };
        out.extend_from_slice(b"<binary");
        push_attribute(&mut out, "id", id);
        push_attribute(&mut out, "content-type", &kind);
        out.push(b'>');
        out.extend_from_slice(base64::encode(&data.bytes()).as_bytes());
        out.extend_from_slice(b"</binary>\n");
    }
    out.extend_from_slice(b"</FictionBook>\n");
    out
}
