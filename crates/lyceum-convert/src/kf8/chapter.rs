//! Writes a chapter the way KF8 stores it: a skeleton, and the body that goes
//! inside. Links are left blank until every position is known.
use super::base32;
use super::css::Styles;
use crate::book::{split_reference, Chapter, Document, Element, Namespace, Node};
use crate::markup::{is_void, write_nodes, Output, Rewrite, Step};
use rustc_hash::FxHashMap;
use std::ops::Range;

/// Where a link goes, to be filled in later.
const BLANK_PLACE: &str = "0000:off:0000000000";
const BLANK_FLOW: &str = "0000";

pub(super) struct Written<'a> {
    pub path: &'a str,
    pub skeleton: Vec<u8>,
    /// Where the body goes inside the skeleton.
    pub insert: usize,
    pub body: Vec<u8>,
    /// Ids, and where their elements start in the body.
    pub anchors: Vec<(&'a str, usize)>,
    /// Blanks in the body, and the reference each one is for.
    pub links: Vec<(usize, &'a str)>,
    /// Drawings (SVG) go in a file of their own; these are the blanks for them.
    pub drawings: Vec<(usize, Vec<u8>)>,
    pub characters: u64,
    /// Characters before each piece of text, and where it starts in the body.
    texts: Vec<(u64, usize)>,
    pub lost: Lost,
}

/// What a Kindle cannot show.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Lost {
    pub media: usize,
    pub embedded_pictures: usize,
    pub formulas: usize,
}

impl std::ops::AddAssign for Lost {
    fn add_assign(&mut self, other: Lost) {
        self.media += other.media;
        self.embedded_pictures += other.embedded_pictures;
        self.formulas += other.formulas;
    }
}

impl Written<'_> {
    /// Fills a blank in.
    pub fn fill(&mut self, at: usize, value: &str) {
        self.body[at..at + value.len()].copy_from_slice(value.as_bytes());
    }

    /// Where in the body a character is.
    pub fn offset_of(&self, character: u64) -> usize {
        let piece = self.texts.partition_point(|t| t.0 <= character).saturating_sub(1);
        let Some(&(before, start)) = self.texts.get(piece) else { return 0 };
        let mut left = character - before;
        let mut at = start;
        // Characters written as `&amp;` count as one.
        while left > 0 && at < self.body.len() && self.body[at] != b'<' {
            let reference = self.body[at] == b'&';
            at += 1;
            while at < self.body.len()
                && if reference { self.body[at - 1] != b';' } else { self.body[at] & 0xc0 == 0x80 }
            {
                at += 1;
            }
            left -= 1;
        }
        at
    }
}

/// How many `aid` numbers a chapter needs, at most.
pub(super) fn count_aids(chapter: &Chapter) -> u32 {
    chapter.document.nodes().iter().filter(|n| matches!(n, Node::Open(_))).count() as u32
}

struct Writer<'a> {
    doc: &'a Document,
    path: &'a str,
    styles: &'a Styles<'a>,
    /// `style` attributes already converted: books repeat a few many times.
    styled: FxHashMap<&'a str, String>,
    aid: u32,
    out: Written<'a>,
}

/// Writes a chapter; `sheets` are the flows of its stylesheets.
pub(super) fn write<'a>(
    chapter: &'a Chapter,
    sheets: &[usize],
    language: &str,
    first_aid: u32,
    styles: &'a Styles<'a>,
) -> Written<'a> {
    let doc = &chapter.document;
    let out = Written {
        path: &chapter.path,
        skeleton: Vec::new(),
        insert: 0,
        body: Vec::new(),
        anchors: Vec::new(),
        links: Vec::new(),
        drawings: Vec::new(),
        characters: 0,
        texts: Vec::new(),
        lost: Lost::default(),
    };
    let mut writer =
        Writer { doc, path: &chapter.path, styles, styled: FxHashMap::default(), aid: first_aid, out };
    writer.skeleton(chapter, sheets, language);
    let body = doc.body();
    let close = doc.element(body).map_or(body, |e| e.close as usize);
    let mut markup = Output { bytes: Vec::with_capacity(doc.source.len() * 5 / 4) };
    write_nodes(doc, body + 1..close, &mut markup, &mut writer);
    if markup.bytes.is_empty() {
        // A chapter needs a fragment for links to point into.
        markup.raw("\n");
    }
    writer.out.body = markup.bytes;
    writer.out
}

impl<'a> Writer<'a> {
    fn skeleton(&mut self, chapter: &'a Chapter, sheets: &[usize], language: &str) {
        let doc = self.doc;
        let mut out = Output::default();
        out.raw("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"");
        if let Some(root) = doc.element(0) {
            let own =
                ["lang", "xml:lang"].iter().find_map(|name| doc.attribute(root, name)).unwrap_or(language);
            if own != "und" {
                out.attribute("lang", own);
                out.attribute("xml:lang", own);
            }
            for (name, value) in doc.attributes(root).filter(|a| !matches!(a.0, "lang" | "xml:lang")) {
                self.attribute("html", name, value, &mut out);
            }
        }
        out.raw(">\n<head>\n<meta charset=\"utf-8\"/>\n<title>");
        out.text(&chapter.title);
        out.raw("</title>\n");
        if let Some(viewport) = &chapter.viewport {
            out.raw("<meta name=\"viewport\"");
            out.attribute("content", viewport);
            out.raw("/>\n");
        }
        for sheet in sheets {
            // Flow 0 is the text.
            let href = format!("kindle:flow:{}?mime=text/css", base32(*sheet as u32 + 1, 4));
            out.raw("<link rel=\"stylesheet\" type=\"text/css\"");
            out.attribute("href", &href);
            out.raw("/>\n");
        }
        out.raw("</head>\n<body");
        if let Some(body) = doc.element(doc.body()) {
            for (name, value) in doc.attributes(body) {
                self.attribute("body", name, value, &mut out);
            }
        }
        self.next_aid(&mut out);
        out.raw(">");
        self.out.insert = out.bytes.len();
        out.raw("</body>\n</html>");
        self.out.skeleton = out.bytes;
    }

    fn next_aid(&mut self, out: &mut Output) {
        out.attribute("aid", &base32(self.aid, 1));
        self.aid += 1;
    }

    fn embed(&self, href: &str) -> Option<String> {
        self.styles.embeds.url(split_reference(href)?.0)
    }

    /// Ids of what is not written as it was still lead here.
    fn keep_anchors(&mut self, nodes: Range<usize>, at: usize) {
        let doc = self.doc;
        let ids = nodes.filter_map(|i| doc.attribute(doc.element(i)?, "id"));
        self.out.anchors.extend(ids.map(|id| (id, at)));
    }

    /// The only picture of a drawing that holds nothing else, as covers do.
    fn wrapped_picture(&self, nodes: Range<usize>) -> Option<&'a str> {
        let doc = self.doc;
        let mut picture = None;
        let mut at = nodes.start + 1;
        while at < nodes.end {
            match &doc.nodes()[at] {
                Node::Open(e) if matches!(doc.name(e), "title" | "desc") => at = e.close as usize,
                Node::Open(e) if doc.name(e) == "image" && picture.is_none() => {
                    picture = Some(doc.attribute(e, "xlink:href").or(doc.attribute(e, "href"))?);
                }
                Node::Open(_) => return None,
                Node::Text(text) if !doc.text(text).trim().is_empty() => return None,
                _ => {}
            }
            at += 1;
        }
        picture
    }

    fn drawing(&mut self, index: usize, element: &'a Element, out: &mut Output) {
        let doc = self.doc;
        let nodes = index..element.close as usize + 1;
        out.raw("<img");
        if let Some(src) =
            self.wrapped_picture(index..element.close as usize).and_then(|href| self.embed(href))
        {
            out.attribute("src", &src);
            out.attribute("style", "max-width: 100%; max-height: 100%");
        } else {
            let mut drawing = Output::default();
            write_nodes(doc, nodes, &mut drawing, &mut Drawing { writer: self });
            out.raw(" src=\"kindle:flow:");
            self.out.drawings.push((out.bytes.len(), drawing.bytes));
            out.raw(BLANK_FLOW);
            out.raw("?mime=image/svg+xml\"");
            for name in ["class", "style", "width", "height"] {
                if let Some(value) = doc.attribute(element, name) {
                    self.attribute("img", name, value, out);
                }
            }
        }
        let title = doc.child(index, "title").map_or(String::new(), |t| doc.text_content(t));
        out.attribute("alt", title.trim());
        out.raw("/>");
    }
}

impl<'a> Rewrite<'a> for Writer<'a> {
    fn element(&mut self, index: usize, out: &mut Output) -> Step {
        let doc = self.doc;
        let Some(element) = doc.element(index) else { return Step::Write };
        let start = out.bytes.len();
        match (element.namespace, doc.name(element)) {
            (Namespace::Svg, "svg") => self.drawing(index, element, out),
            (Namespace::MathMl, "math") => {
                self.out.lost.formulas += 1;
                return Step::Write;
            }
            (Namespace::Html, "audio" | "video") => self.out.lost.media += 1,
            (Namespace::Html, "img") => {
                let src = doc.attribute(element, "src").unwrap_or("");
                if self.embed(src).is_some() {
                    return Step::Write;
                }
                self.out.lost.embedded_pictures += src.starts_with("data:") as usize;
                out.text(doc.attribute(element, "alt").unwrap_or(""));
            }
            _ => return Step::Write,
        }
        self.keep_anchors(index..element.close as usize, start);
        Step::Skip
    }

    fn attribute(&mut self, element: &'a str, name: &'a str, value: &'a str, out: &mut Output) {
        match name {
            "href" if matches!(element, "a" | "area") && value.starts_with('/') => {
                out.raw(" href=\"kindle:pos:fid:");
                self.out.links.push((out.bytes.len(), value));
                out.raw(BLANK_PLACE);
                out.raw("\"");
            }
            "src" => {
                if let Some(url) = self.embed(value) {
                    out.attribute(name, &url);
                }
            }
            "style" => {
                let (styles, path) = (self.styles, self.path);
                let styled = self.styled.entry(value).or_insert_with(|| styles.inline(value, path));
                if !styled.is_empty() {
                    out.attribute(name, styled);
                }
            }
            _ => out.attribute(name, value),
        }
    }

    fn tag_end(&mut self, element: &'a Element, start: usize, out: &mut Output) {
        let doc = self.doc;
        if let Some(id) = doc.attribute(element, "id") {
            self.out.anchors.push((id, start));
        }
        if element.namespace == Namespace::Html && !is_void(doc.name(element)) {
            self.next_aid(out);
        }
    }

    fn text(&mut self, text: &str, out: &mut Output) {
        if !text.trim().is_empty() {
            self.out.texts.push((self.out.characters, out.bytes.len()));
            self.out.characters += text.chars().count() as u64;
        }
        out.text(text);
    }
}

/// Writes a drawing as a file of its own.
struct Drawing<'w, 'a> {
    writer: &'w Writer<'a>,
}

impl Rewrite<'_> for Drawing<'_, '_> {
    fn attribute(&mut self, _: &str, name: &str, value: &str, out: &mut Output) {
        match name {
            "href" | "xlink:href" | "src" if value.starts_with('/') => {
                if let Some(url) = self.writer.embed(value) {
                    out.attribute(name, &url);
                }
            }
            _ if name.starts_with("epub:") => {}
            _ => out.attribute(name, value),
        }
    }
}
