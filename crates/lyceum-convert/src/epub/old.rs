//! EPUB 2 out, for readers and shops that take nothing newer: XHTML 1.1,
//! whose rules on what may hold what are strict, and a plain package.
use super::write::{
    container, empty, href, landmarks, line, main_identifier, ncx_document, without_direction, Relative,
    XHTML,
};
use crate::book::{Blob, Book, Chapter, Document, Element, Namespace, Node, Resource, Style};
use crate::error::Error;
use crate::images::{self, Limits};
use crate::markup::{write_nodes, Output, Rewrite};
use crate::util::path;
use crate::util::zip::{self, Packed};
use std::borrow::Cow;

const PICTURES: Limits = Limits {
    formats: &["image/jpeg", "image/png", "image/gif", "image/svg+xml"],
    edge: u32::MAX,
    bytes: usize::MAX,
};

/// An id as XML wants names: no digit first, no odd signs.
fn name(id: &str) -> Cow<'_, str> {
    let start = |c: char| c.is_alphabetic() || c == '_';
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    if id.starts_with(start) && id.chars().all(part) {
        return Cow::Borrowed(id);
    }
    let mut out = String::from("x-");
    id.chars().for_each(|c| if part(c) { out.push(c) } else { out.push_str(&format!("_{:x}", c as u32)) });
    Cow::Owned(out)
}

/// A reference of the model, its id as this version writes it.
pub(super) fn link(from: &str, reference: &str) -> String {
    match reference.split_once('#') {
        Some((file, id)) if reference.starts_with('/') && !id.is_empty() => {
            let id = path::decode(id);
            href(from, &format!("{file}#{}", path::encode(&name(&id))))
        }
        _ => href(from, reference),
    }
}

/// What may stand in a place.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Blocks alone; text needs one around it.
    Blocks,
    Both,
    Text,
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "details"
            | "div"
            | "dl"
            | "figcaption"
            | "figure"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "ul"
    )
}

struct Writer<'a> {
    doc: &'a Document,
    path: &'a str,
    out: Output,
}

impl<'a> Writer<'a> {
    fn holds_blocks(&self, index: usize) -> bool {
        self.doc.descendants(index).any(|(i, e)| i != index && is_block(self.doc.name(e)))
    }

    /// Children that are elements, none lost: text between them is dropped.
    fn parts(&self, index: usize) -> Vec<(usize, &'a str)> {
        self.doc.children(index).map(|(i, e)| (i, self.doc.name(e))).collect()
    }

    /// Opens a tag with those of the attributes this version knows.
    fn open(&mut self, tag: &str, element: &Element, style: &str) {
        self.out.raw("<");
        self.out.raw(tag);
        let doc = self.doc;
        let mut own = style.to_owned();
        let mut language = None;
        for (key, value) in doc.attributes(element) {
            let known = match key {
                "id" => {
                    self.out.attribute("id", &name(value));
                    false
                }
                "class" | "title" | "dir" => true,
                "style" => {
                    own = if own.is_empty() { value.to_owned() } else { format!("{own};{value}") };
                    false
                }
                "hidden" => {
                    own.push_str(if own.is_empty() { "display:none" } else { ";display:none" });
                    false
                }
                "xml:lang" => {
                    language = Some(value);
                    false
                }
                "lang" => {
                    language = language.or(Some(value));
                    false
                }
                "href" if tag == "a" => {
                    let target =
                        if value.starts_with('/') { link(self.path, value) } else { value.to_owned() };
                    self.out.attribute(key, &target);
                    false
                }
                "src" if tag == "img" => {
                    let target =
                        if value.starts_with('/') { href(self.path, value) } else { value.to_owned() };
                    self.out.attribute(key, &target);
                    false
                }
                "alt" => tag == "img",
                "width" | "height" => tag == "img" && value.bytes().all(|b| b.is_ascii_digit() || b == b'%'),
                "colspan" | "rowspan" | "headers" | "scope" => matches!(tag, "td" | "th"),
                "span" => matches!(tag, "col" | "colgroup"),
                "summary" => tag == "table",
                "cite" => matches!(tag, "blockquote" | "q" | "ins" | "del"),
                _ => false,
            };
            if known {
                self.out.attribute(key, value);
            }
        }
        if !own.trim().is_empty() {
            self.out.attribute("style", own.trim());
        }
        if let Some(language) = language.filter(|l| !l.is_empty()) {
            self.out.attribute("xml:lang", language);
        }
    }

    fn whole(&mut self, tag: &str, index: usize, element: &Element, style: &str, place: Place) {
        self.open(tag, element, style);
        self.out.raw(">");
        self.children(index, place, &[]);
        self.close(tag);
    }

    fn close(&mut self, tag: &str) {
        self.out.raw("</");
        self.out.raw(tag);
        self.out.raw(">");
    }

    /// `around`: links that held blocks, now around the text of each.
    fn children(&mut self, parent: usize, place: Place, around: &[usize]) {
        let Some(element) = self.doc.element(parent) else { return };
        let (mut at, end) = (parent + 1, element.close as usize);
        let mut running = false;
        while at < end {
            let (inline, next) = match &self.doc.nodes()[at] {
                Node::Open(e) => {
                    let name = self.doc.name(e);
                    let block = is_block(name) || name == "a" && self.holds_blocks(at);
                    (!block, e.close as usize + 1)
                }
                Node::Text(text) => {
                    let blank = self.doc.text(text).trim_ascii().is_empty();
                    if blank && !running && (place == Place::Blocks || !around.is_empty()) {
                        at += 1;
                        continue;
                    }
                    (true, at + 1)
                }
                _ => {
                    at += 1;
                    continue;
                }
            };
            if place != Place::Text && inline != running {
                self.run(inline, place, around);
                running = inline;
            }
            match &self.doc.nodes()[at] {
                Node::Text(text) => self.out.text(self.doc.text(text)),
                _ => self.element(at, place, around),
            }
            at = next;
        }
        if running {
            self.run(false, place, around);
        }
    }

    /// Starts or ends a stretch of text among blocks.
    fn run(&mut self, start: bool, place: Place, around: &[usize]) {
        if start {
            if place == Place::Blocks {
                self.out.raw("<div>");
            }
            for &link in around {
                if let Some(element) = self.doc.element(link) {
                    let target = self.doc.attribute(element, "href").unwrap_or("");
                    let target = if target.starts_with('/') {
                        self::link(self.path, target)
                    } else {
                        target.to_owned()
                    };
                    self.out.raw("<a");
                    self.out.attribute("href", &target);
                    self.out.raw(">");
                }
            }
        } else {
            around.iter().for_each(|_| self.out.raw("</a>"));
            if place == Place::Blocks {
                self.out.raw("</div>");
            }
        }
    }

    fn element(&mut self, index: usize, place: Place, around: &[usize]) {
        let doc = self.doc;
        let Some(element) = doc.element(index) else { return };
        let name = doc.name(element);
        if element.namespace == Namespace::Svg {
            return self.drawing(index, element);
        }
        if element.namespace == Namespace::MathMl {
            self.out.text(doc.text_content(index).trim());
            return;
        }
        if place == Place::Text && is_block(name) {
            // Nothing here may be a block: its text, on a line of its own.
            return match name {
                "hr" => self.out.raw("<br/>"),
                _ => self.whole("span", index, element, "display:block", Place::Text),
            };
        }
        // Text of a block goes inside the links that were around the block.
        let filled = |w: &mut Self, tag: &str, style: &str, inner: Place| {
            if around.is_empty() {
                return w.whole(tag, index, element, style, inner);
            }
            w.open(tag, element, style);
            w.out.raw(">");
            if inner == Place::Text {
                w.run(true, inner, around);
                w.children(index, inner, &[]);
                w.run(false, inner, around);
            } else {
                w.children(index, inner, around);
            }
            w.close(tag);
        };
        match name {
            "a" if place != Place::Text && self.holds_blocks(index) => {
                let mut links = around.to_vec();
                if doc.attribute(element, "href").is_some() {
                    links = vec![index];
                }
                if let Some(id) = doc.attribute(element, "id") {
                    self.out.raw("<div");
                    self.out.attribute("id", &self::name(id));
                    self.out.raw(">");
                    self.children(index, Place::Both, &links);
                    self.out.raw("</div>");
                } else {
                    self.children(index, place, &links);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => filled(self, name, "", Place::Text),
            "p" if self.holds_blocks(index) => filled(self, "div", "", Place::Both),
            "p" => filled(self, "p", "", Place::Text),
            "pre"
                if doc.descendants(index).any(|(i, e)| {
                    i != index && matches!(doc.name(e), "img" | "big" | "small" | "sub" | "sup" | "svg")
                        || i != index && is_block(doc.name(e))
                }) =>
            {
                filled(self, "div", "white-space:pre;font-family:monospace", Place::Both)
            }
            "pre" => filled(self, "pre", "", Place::Text),
            "blockquote" => filled(self, "blockquote", "", Place::Blocks),
            "center" => filled(self, "div", "text-align:center", Place::Both),
            "ul" | "ol" => self.list(index, element, name),
            "dl" => self.definitions(index, element),
            "table" => self.table(index, element),
            block if is_block(block) && block != "hr" => filled(self, "div", "", Place::Both),
            "hr" | "br" => {
                self.open(name, element, "");
                self.out.raw("/>");
            }
            "img" => {
                self.open(name, element, "");
                if doc.attribute(element, "alt").is_none() {
                    self.out.attribute("alt", "");
                }
                self.out.raw("/>");
            }
            "a" if !around.is_empty() => self.children(index, Place::Text, &[]),
            "a" | "abbr" | "acronym" | "b" | "big" | "cite" | "code" | "del" | "dfn" | "em" | "i" | "ins"
            | "kbd" | "q" | "samp" | "small" | "span" | "strong" | "sub" | "sup" | "tt" | "var" => {
                self.whole(name, index, element, "", Place::Text)
            }
            "bdo" if doc.attribute(element, "dir").is_some() => {
                self.whole(name, index, element, "", Place::Text)
            }
            "u" => self.whole("span", index, element, "text-decoration:underline", Place::Text),
            "s" | "strike" => self.whole("span", index, element, "text-decoration:line-through", Place::Text),
            "mark" => self.whole("span", index, element, "background-color:#ff0", Place::Text),
            "rt" => {
                self.out.text("\u{ff08}");
                self.children(index, Place::Text, &[]);
                self.out.text("\u{ff09}");
            }
            "rp" | "wbr" | "source" | "track" | "param" | "script" | "style" | "template" | "embed"
            | "area" => {}
            // Sound, film and forms: what they hold for those who lack them.
            "audio" | "video" | "object" | "iframe" | "canvas" | "map" | "picture" => {
                self.children(index, Place::Text, &[])
            }
            _ => self.whole("span", index, element, "", Place::Text),
        }
    }

    fn drawing(&mut self, index: usize, element: &Element) {
        let doc = self.doc;
        let drawn =
            |e: &Element| !matches!(doc.name(e), "svg" | "g" | "title" | "desc" | "defs" | "metadata");
        let mut shapes = doc.descendants(index).filter(|(_, e)| drawn(e));
        // A picture in a drawing, as covers have it: the picture.
        if let (Some((_, image)), None) = (shapes.next(), shapes.next()) {
            let source = doc.attribute(image, "xlink:href").or_else(|| doc.attribute(image, "href"));
            if let Some(source) = source.filter(|_| doc.name(image) == "image") {
                let target =
                    if source.starts_with('/') { href(self.path, source) } else { source.to_owned() };
                self.out.raw("<img");
                self.out.attribute("src", &target);
                self.out.attribute("alt", "");
                self.out.attribute("style", "max-width:100%;max-height:100%");
                self.out.raw("/>");
                return;
            }
        }
        let end = element.close as usize + 1;
        write_nodes(doc, index..end, &mut self.out, &mut Drawing(Relative { from: self.path }));
    }

    fn list(&mut self, index: usize, element: &Element, name: &str) {
        let doc = self.doc;
        let items = self.parts(index);
        if items.is_empty() {
            return;
        }
        let number =
            |e: &Element, key: &str| doc.attribute(e, key).and_then(|v| v.trim().parse::<i32>().ok());
        let reversed = doc.attribute(element, "reversed").is_some();
        let odd = reversed
            || number(element, "start").is_some_and(|s| s != 1)
            || doc.children(index).any(|(_, e)| number(e, "value").is_some());
        // Numbers this version cannot say otherwise are written out.
        let spoken = name == "ol" && odd;
        let tag = if spoken { "ul" } else { name };
        self.open(tag, element, if spoken { "list-style-type:none" } else { "" });
        self.out.raw(">");
        let mut count = number(element, "start").unwrap_or(if reversed { items.len() as i32 } else { 1 });
        for (item, kind) in items {
            let Some(inner) = doc.element(item) else { continue };
            if kind == "li" {
                self.open("li", inner, "");
                self.out.raw(">");
                if spoken {
                    count = number(inner, "value").unwrap_or(count);
                    self.out.text(&format!("{count}. "));
                    count += if reversed { -1 } else { 1 };
                }
                self.children(item, Place::Both, &[]);
            } else {
                self.out.raw("<li>");
                self.element(item, Place::Both, &[]);
            }
            self.out.raw("</li>\n");
        }
        self.close(tag);
    }

    fn definitions(&mut self, index: usize, element: &Element) {
        let doc = self.doc;
        let entries: Vec<(usize, &Element)> =
            doc.descendants(index).filter(|(_, e)| matches!(doc.name(e), "dt" | "dd")).collect();
        // Those of lists inside are theirs.
        let mut past = 0;
        let mut open = false;
        for (at, entry) in entries {
            if at < past {
                continue;
            }
            past = entry.close as usize;
            if !std::mem::replace(&mut open, true) {
                self.open("dl", element, "");
                self.out.raw(">");
            }
            let tag = doc.name(entry);
            self.whole(tag, at, entry, "", if tag == "dt" { Place::Text } else { Place::Both });
        }
        if open {
            self.close("dl");
        }
    }

    fn table(&mut self, index: usize, element: &Element) {
        let parts = self.parts(index);
        let rows = |w: &Self, group: usize| w.parts(group).into_iter().filter(|p| p.1 == "tr").count();
        let direct = parts.iter().filter(|p| p.1 == "tr").count();
        let grouped = |p: &&(usize, &str)| matches!(p.1, "tbody" | "thead" | "tfoot") && rows(self, p.0) > 0;
        let groups: Vec<(usize, &str)> = parts.iter().filter(grouped).copied().collect();
        if direct == 0 && groups.is_empty() {
            return;
        }
        self.open("table", element, "");
        self.out.raw(">");
        for (at, _) in parts.iter().filter(|p| p.1 == "caption").take(1) {
            if let Some(caption) = self.doc.element(*at) {
                self.whole("caption", *at, caption, "", Place::Text);
            }
        }
        for (at, name) in parts.iter().filter(|p| matches!(p.1, "col" | "colgroup")) {
            let Some(columns) = self.doc.element(*at) else { continue };
            if *name == "col" {
                self.out.raw("<colgroup>");
                self.open("col", columns, "");
                self.out.raw("/></colgroup>");
                continue;
            }
            self.open("colgroup", columns, "");
            self.out.raw(">");
            for (col, _) in self.parts(*at) {
                if let Some(column) = self.doc.element(col) {
                    self.open("col", column, "");
                    self.out.raw("/>");
                }
            }
            self.close("colgroup");
        }
        // The foot goes before the body, which must be there.
        for kind in ["thead", "tfoot"] {
            for (n, (at, _)) in groups.iter().filter(|g| g.1 == kind).enumerate() {
                if n == 0 && (direct > 0 || groups.iter().any(|g| g.1 == "tbody")) {
                    self.group(kind, *at);
                }
            }
        }
        let has_body = direct > 0 || groups.iter().any(|g| g.1 == "tbody");
        if direct > 0 {
            self.out.raw("<tbody>");
            parts.iter().filter(|p| p.1 == "tr").for_each(|p| self.row(p.0));
            self.out.raw("</tbody>");
        }
        for (at, kind) in &groups {
            let again = groups.iter().find(|g| g.1 == *kind).is_some_and(|g| g.0 != *at);
            if *kind == "tbody" || !has_body || again {
                self.group("tbody", *at);
            }
        }
        self.close("table");
    }

    fn group(&mut self, tag: &str, index: usize) {
        let Some(element) = self.doc.element(index) else { return };
        self.open(tag, element, "");
        self.out.raw(">");
        self.parts(index).iter().filter(|p| p.1 == "tr").for_each(|p| self.row(p.0));
        self.close(tag);
    }

    fn row(&mut self, index: usize) {
        let Some(element) = self.doc.element(index) else { return };
        self.open("tr", element, "");
        self.out.raw(">");
        let cells = self.parts(index);
        for (at, name) in cells.iter().filter(|c| matches!(c.1, "td" | "th")) {
            if let Some(cell) = self.doc.element(*at) {
                self.whole(name, *at, cell, "", Place::Both);
            }
        }
        if !cells.iter().any(|c| matches!(c.1, "td" | "th")) {
            self.out.raw("<td></td>");
        }
        self.out.raw("</tr>\n");
    }
}

/// A drawing without the attributes of later versions.
struct Drawing<'a>(Relative<'a>);

impl<'d> Rewrite<'d> for Drawing<'_> {
    fn attribute(&mut self, element: &'d str, key: &'d str, value: &'d str, out: &mut Output) {
        let later = ["aria-", "data-", "epub:"].iter().any(|p| key.starts_with(p));
        if key == "id" {
            out.attribute(key, &name(value));
        } else if !later && !matches!(key, "role" | "tabindex") {
            self.0.attribute(element, key, value, out);
        }
    }
}

fn chapter(chapter: &Chapter, book: &Book) -> Vec<u8> {
    let doc = &chapter.document;
    let mut out = Output { bytes: Vec::with_capacity(doc.source.len() + 512) };
    let Some(root) = doc.element(0) else { return out.bytes };
    out.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.1//EN\" \"http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd\">\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\"",
    );
    let language = doc.attribute(root, "xml:lang").or_else(|| doc.attribute(root, "lang"));
    let language = language.unwrap_or(book.metadata.language());
    if language != "und" {
        out.attribute("xml:lang", language);
    }
    if let Some(direction) = doc.attribute(root, "dir") {
        out.attribute("dir", direction);
    } else if super::write::is_right_to_left(book) {
        out.attribute("dir", "rtl");
    }
    out.raw(">\n<head>\n<meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"/>\n");
    line(&mut out, "title", &[], if chapter.title.is_empty() { "—" } else { &chapter.title });
    for style in &chapter.styles {
        match style {
            Style::File(file) => {
                let target = path::relative(&chapter.path, file);
                empty(&mut out, "link", &[("rel", "stylesheet"), ("type", "text/css"), ("href", &target)]);
            }
            Style::Embedded(css) => {
                let css = without_direction(css).unwrap_or_else(|| css.clone());
                line(&mut out, "style", &[("type", "text/css")], &css);
            }
        }
    }
    out.raw("</head>\n");
    let mut writer = Writer { doc, path: &chapter.path, out };
    if let Some(body) = doc.element(doc.body()) {
        writer.open("body", body, "");
        writer.out.raw(">");
        let from = writer.out.bytes.len();
        writer.children(doc.body(), Place::Blocks, &[]);
        if writer.out.bytes[from..].trim_ascii().is_empty() {
            writer.out.raw("<div></div>");
        }
        writer.close("body");
    }
    writer.out.raw("\n</html>\n");
    writer.out.bytes
}

fn metadata(out: &mut Output, book: &Book, timestamp: u64) {
    let metadata = &book.metadata;
    let mut facts = vec![("id", "identifier")];
    if let Some(first) = metadata.identifiers.first().filter(|i| !i.scheme.is_empty()) {
        facts.push(("opf:scheme", first.scheme.as_str()));
    }
    line(out, "dc:identifier", &facts, &main_identifier(metadata));
    for other in metadata.identifiers.iter().skip(1) {
        let scheme = [("opf:scheme", other.scheme.as_str())];
        let scheme = if other.scheme.is_empty() { &[][..] } else { &scheme[..] };
        line(out, "dc:identifier", scheme, &other.value);
    }
    line(out, "dc:title", &[], if metadata.title.is_empty() { "Untitled" } else { &metadata.title });
    metadata.other_titles.iter().for_each(|title| line(out, "dc:title", &[], title));
    if metadata.languages.is_empty() {
        line(out, "dc:language", &[], "und");
    }
    metadata.languages.iter().for_each(|language| line(out, "dc:language", &[], language));
    for person in &metadata.contributors {
        let tag = if person.role == "aut" { "dc:creator" } else { "dc:contributor" };
        let mut facts = vec![("opf:role", person.role.as_str())];
        facts.extend(person.sort.as_deref().map(|sort| ("opf:file-as", sort)));
        line(out, tag, &facts, &person.name);
    }
    let facts = [
        ("dc:publisher", &metadata.publisher),
        ("dc:description", &metadata.description),
        ("dc:date", &metadata.published),
        ("dc:rights", &metadata.rights),
    ];
    for (tag, value) in facts {
        value.iter().for_each(|value| line(out, tag, &[], value));
    }
    if timestamp > 0 {
        let day = super::write::date_time(timestamp);
        line(out, "dc:date", &[("opf:event", "modification")], &day[..10]);
    }
    metadata.subjects.iter().for_each(|subject| line(out, "dc:subject", &[], subject));
    if let Some(series) = &metadata.series {
        // How the libraries that read EPUB 2 say it.
        empty(out, "meta", &[("name", "calibre:series"), ("content", &series.name)]);
        if let Some(position) = &series.position {
            empty(out, "meta", &[("name", "calibre:series_index"), ("content", position)]);
        }
    }
    if let Some(sort) = &metadata.title_sort {
        empty(out, "meta", &[("name", "calibre:title_sort"), ("content", sort)]);
    }
}

pub(crate) fn write(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let free = |stem: &str, extension: &str| {
        let taken = |name: &str| {
            let same = |path: &str| path.eq_ignore_ascii_case(name);
            book.chapters.iter().any(|c| same(&c.path)) || book.resources.iter().any(|r| same(&r.path))
        };
        let names = std::iter::once(format!("{stem}.{extension}"))
            .chain((2..).map(|n| format!("{stem}-{n}.{extension}")));
        names.into_iter().find(|name| !taken(name)).unwrap_or_default()
    };
    let (package, ncx) = (free("package", "opf"), free("toc", "ncx"));
    let lookup = |from: &Resource, href: &str| {
        let wanted = path::resolve(&from.path, href).0;
        book.resources.iter().find(|r| r.path == wanted).map(|r| r.data.bytes())
    };
    // Pictures of kinds that came later become older ones.
    let changed: Vec<Option<(Blob, &str)>> = book
        .resources
        .iter()
        .map(|r| {
            if !r.is_image() || PICTURES.formats.contains(&r.media_type.as_str()) {
                return None;
            }
            let made = images::prepare(&r.data.bytes(), &r.media_type, &PICTURES, &|href| lookup(r, href));
            made.ok().flatten().map(|(data, kind)| (Blob::from(data), kind))
        })
        .collect();
    let kinds: Vec<&str> = book
        .resources
        .iter()
        .zip(&changed)
        .map(|(r, c)| match (c, r.media_type.as_str()) {
            (Some((_, kind)), _) => kind,
            (_, "font/otf" | "application/font-sfnt") => "application/vnd.ms-opentype",
            (_, "font/ttf") => "application/x-font-truetype",
            (_, "font/woff") => "application/font-woff",
            (_, other) => other,
        })
        .collect();

    let mut opf = Output::default();
    opf.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\" unique-identifier=\"identifier\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">\n",
    );
    metadata(&mut opf, book, timestamp);
    if let Some(cover) = book.resources.iter().position(|r| book.cover.as_ref() == Some(&r.path)) {
        empty(&mut opf, "meta", &[("name", "cover"), ("content", &format!("file-{}", cover + 1))]);
    }
    opf.raw("</metadata>\n<manifest>\n");
    let mut item = |id: &str, path: &str, kind: &str| {
        empty(&mut opf, "item", &[("id", id), ("href", &path::encode(path)), ("media-type", kind)]);
    };
    item("ncx", &ncx, "application/x-dtbncx+xml");
    book.chapters.iter().enumerate().for_each(|(i, c)| item(&format!("chapter-{}", i + 1), &c.path, XHTML));
    for (i, (resource, kind)) in book.resources.iter().zip(&kinds).enumerate() {
        item(&format!("file-{}", i + 1), &resource.path, kind);
    }
    opf.raw("</manifest>\n<spine toc=\"ncx\">\n");
    for (i, chapter) in book.chapters.iter().enumerate() {
        let linear = if chapter.auxiliary { "no" } else { "" };
        empty(&mut opf, "itemref", &[("idref", &format!("chapter-{}", i + 1)), ("linear", linear)]);
    }
    opf.raw("</spine>\n");
    let marks = landmarks(book);
    let mut marks = marks.iter().filter_map(|m| Some((m, m.href.as_deref()?))).peekable();
    if marks.peek().is_some() {
        opf.raw("<guide>\n");
        for (mark, target) in marks {
            let kind = if mark.kind == "bodymatter" { "text" } else { mark.kind };
            let target = link("", target);
            empty(&mut opf, "reference", &[("type", kind), ("title", mark.title), ("href", &target)]);
        }
        opf.raw("</guide>\n");
    }
    opf.raw("</package>\n");

    let mut archive = zip::Writer::new(out);
    archive.add(&Packed::stored("mimetype", b"application/epub+zip".to_vec()))?;
    archive.add(&Packed::deflated("META-INF/container.xml", container(&package)))?;
    archive.add(&Packed::deflated(&package, opf.bytes))?;
    archive.add(&Packed::deflated(&ncx, ncx_document(book, &main_identifier(&book.metadata), link)))?;
    archive.add_all(
        &book.chapters,
        |c| c.document.source.len(),
        |c| Packed::deflated(&c.path, chapter(c, book)),
    )?;
    let files: Vec<(&Resource, &Option<(Blob, &str)>)> = book.resources.iter().zip(&changed).collect();
    archive.add_all(
        &files,
        |f| f.0.data.weight(),
        |(resource, changed)| match changed {
            Some((data, _)) => Packed::stored(&resource.path, data.clone()),
            None if resource.is_stylesheet() => {
                let css = without_direction(&resource.data.text());
                Packed::deflated(&resource.path, css.map_or(resource.data.clone(), Blob::from))
            }
            None => super::write::pack(resource),
        },
    )?;
    archive.finish()
}
