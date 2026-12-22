//! Writes an EPUB 3 that older readers open too: it carries an NCX.
//!
//! Files keep the paths they have in the model, so relative references inside
//! stylesheets stay right.
use super::package::KEPT_PREFIXES;
use crate::book::{
    split_reference, Blob, Book, Chapter, Direction, Document, Element, Identifier, Metadata, Namespace,
    Node, Resource, Style, TocEntry,
};
use crate::error::Error;
use crate::markup::{write_nodes, Output, Rewrite};
use crate::util::path;
use crate::util::zip::{self, Packed};
use rustc_hash::FxHashSet;
use sha1::{Digest, Sha1};

pub(super) const XHTML: &str = "application/xhtml+xml";

/// Who the EPUB is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    Standard,
    /// Kobo readers: sentences in numbered spans, which their reading
    /// statistics, highlights and page turning rely on.
    Kobo,
    /// The same files with no archive around them.
    Loose,
}

pub(crate) fn write(
    book: &Book,
    timestamp: u64,
    flavour: Flavour,
    out: &mut dyn std::io::Write,
) -> Result<(), Error> {
    let mut names: FxHashSet<String> = book.chapters.iter().map(|c| c.path.to_lowercase()).collect();
    names.extend(book.resources.iter().map(|r| r.path.to_lowercase()));
    let mut free = |stem: &str, extension: &str| {
        let mut name = format!("{stem}.{extension}");
        let mut number = 2;
        while !names.insert(name.to_lowercase()) {
            name = format!("{stem}-{number}.{extension}");
            number += 1;
        }
        name
    };
    let (package, nav, ncx) = (free("package", "opf"), free("nav", "xhtml"), free("toc", "ncx"));
    let identifier = main_identifier(&book.metadata);
    let marks = landmarks(book);

    let mut archive = zip::Writer::new(out);
    // The format wants this one first and uncompressed.
    if flavour != Flavour::Loose {
        archive.add(&Packed::stored("mimetype", b"application/epub+zip".to_vec()))?;
        archive.add(&Packed::deflated("META-INF/container.xml", container(&package)))?;
    }
    let described = package_document(book, &nav, &ncx, &identifier, timestamp, &marks);
    archive.add(&Packed::deflated(&package, described))?;
    archive.add(&Packed::deflated(&nav, navigation(book, &marks)))?;
    archive.add(&Packed::deflated(&ncx, ncx_document(book, &identifier, href)))?;
    archive.add_all(
        &book.chapters,
        |c| c.document.source.len(),
        |c| Packed::deflated(&c.path, chapter(c, book, flavour)),
    )?;
    archive.add_all(&book.resources, |r| r.data.weight(), pack)?;
    archive.finish()
}

/// A file of the book for the archive, deflated when that helps.
pub(super) fn pack(r: &Resource) -> Packed {
    let packed = matches!(
        r.media_type.as_str(),
        "image/jpeg" | "image/gif" | "image/webp" | "font/woff" | "font/woff2"
    ) || ["audio/", "video/"].iter().any(|kind| r.media_type.starts_with(kind));
    if packed {
        Packed::stored(&r.path, r.data.clone())
    } else if r.is_stylesheet() {
        Packed::deflated(&r.path, without_direction(&r.data.text()).map_or(r.data.clone(), Blob::from))
    } else {
        Packed::deflated(&r.path, r.data.clone())
    }
}

pub(super) fn container(package: &str) -> Vec<u8> {
    let mut out = Output::default();
    out.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n<rootfiles>\n<rootfile",
    );
    out.attribute("full-path", package);
    out.raw(" media-type=\"application/oebps-package+xml\"/>\n</rootfiles>\n</container>\n");
    out.bytes
}

/// The identifier as a URN where one exists; stable for the same book.
pub(super) fn main_identifier(metadata: &Metadata) -> String {
    let Some(first) = metadata.identifiers.first() else {
        let mut seed = metadata.title.clone();
        metadata.contributors.iter().for_each(|c| seed.extend(["\0", &c.name]));
        return format!("urn:uuid:{}", name_uuid(&seed));
    };
    urn(first)
}

const URN_SCHEMES: [&str; 4] = ["isbn", "uuid", "doi", "asin"];

fn urn(identifier: &Identifier) -> String {
    let Identifier { scheme, value } = identifier;
    if URN_SCHEMES.contains(&scheme.as_str()) {
        format!("urn:{scheme}:{value}")
    } else {
        value.clone()
    }
}

/// A version 5 UUID of a text.
fn name_uuid(seed: &str) -> String {
    let mut bytes = Sha1::digest(seed.as_bytes());
    bytes[6] = bytes[6] & 0x0f | 0x50;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// `2026-12-19T10:00:00Z` from seconds since 1970.
pub(super) fn date_time(timestamp: u64) -> String {
    let (days, seconds) = ((timestamp / 86400) as i64, timestamp % 86400);
    // Days to a civil date, counting years from March.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year_of_era + era * 400 + (month <= 2) as i64;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// Writes `<tag attributes>text</tag>` on its own line.
pub(super) fn line(out: &mut Output, tag: &str, attributes: &[(&str, &str)], text: &str) {
    out.raw("<");
    out.raw(tag);
    attributes.iter().for_each(|(name, value)| out.attribute(name, value));
    out.raw(">");
    out.text(text);
    out.raw("</");
    out.raw(tag);
    out.raw(">\n");
}

/// Writes `<tag attributes/>`, leaving out empty attributes.
pub(super) fn empty(out: &mut Output, tag: &str, attributes: &[(&str, &str)]) {
    out.raw("<");
    out.raw(tag);
    attributes.iter().filter(|a| !a.1.is_empty()).for_each(|(name, value)| out.attribute(name, value));
    out.raw("/>\n");
}

fn refine(out: &mut Output, id: &str, property: &str, extra: &[(&str, &str)], value: &str) {
    let target = format!("#{id}");
    let mut attributes = vec![("refines", target.as_str()), ("property", property)];
    attributes.extend(extra);
    line(out, "meta", &attributes, value);
}

fn metadata(out: &mut Output, metadata: &Metadata, identifier: &str, timestamp: u64) {
    line(out, "dc:identifier", &[("id", "identifier")], identifier);
    for (i, other) in metadata.identifiers.iter().enumerate() {
        let id = if i == 0 { "identifier".to_owned() } else { format!("identifier-{}", i + 1) };
        if i > 0 {
            line(out, "dc:identifier", &[("id", &id)], &urn(other));
        }
        // The others already say their kind.
        if !other.scheme.is_empty() && !URN_SCHEMES.contains(&other.scheme.as_str()) {
            refine(out, &id, "identifier-type", &[], &other.scheme);
        }
    }
    let title = if metadata.title.is_empty() { "Untitled" } else { &metadata.title };
    line(out, "dc:title", &[("id", "title")], title);
    refine(out, "title", "title-type", &[], "main");
    if let Some(sort) = &metadata.title_sort {
        refine(out, "title", "file-as", &[], sort);
    }
    metadata.other_titles.iter().for_each(|title| line(out, "dc:title", &[], title));
    if metadata.languages.is_empty() {
        line(out, "dc:language", &[], "und");
    }
    metadata.languages.iter().for_each(|language| line(out, "dc:language", &[], language));
    for (i, person) in metadata.contributors.iter().enumerate() {
        let id = format!("person-{}", i + 1);
        let tag = if person.role == "aut" { "dc:creator" } else { "dc:contributor" };
        line(out, tag, &[("id", &id)], &person.name);
        refine(out, &id, "role", &[("scheme", "marc:relators")], &person.role);
        if let Some(sort) = &person.sort {
            refine(out, &id, "file-as", &[], sort);
        }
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
    metadata.subjects.iter().for_each(|subject| line(out, "dc:subject", &[], subject));
    if let Some(series) = &metadata.series {
        line(out, "meta", &[("property", "belongs-to-collection"), ("id", "series")], &series.name);
        refine(out, "series", "collection-type", &[], "series");
        if let Some(position) = &series.position {
            refine(out, "series", "group-position", &[], position);
        }
    }
    if metadata.fixed_layout && !metadata.other.iter().any(|o| o.0 == "rendition:layout") {
        line(out, "meta", &[("property", "rendition:layout")], "pre-paginated");
    }
    for (name, value) in &metadata.other {
        if name.starts_with("dc:") {
            line(out, name, &[], value);
        } else if KEPT_PREFIXES.iter().any(|p| name.starts_with(p)) {
            line(out, "meta", &[("property", name)], value);
        } else {
            empty(out, "meta", &[("name", name), ("content", value)]);
        }
    }
    line(out, "meta", &[("property", "dcterms:modified")], &date_time(timestamp));
}

/// A package document with the metadata and the cover alone, for formats
/// that carry an OPF beside their own text, like HTMLZ.
pub(crate) fn metadata_opf(book: &Book, timestamp: u64) -> String {
    let mut out = Output::default();
    out.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"identifier\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n",
    );
    metadata(&mut out, &book.metadata, &main_identifier(&book.metadata), timestamp);
    let cover = book.cover.as_deref().and_then(|c| book.resources.iter().find(|r| r.path == c));
    if cover.is_some() {
        empty(&mut out, "meta", &[("name", "cover"), ("content", "cover")]);
    }
    out.raw("</metadata>\n<manifest>\n");
    if let Some(cover) = cover {
        let href = path::encode(&cover.path);
        empty(
            &mut out,
            "item",
            &[
                ("id", "cover"),
                ("href", &href),
                ("media-type", &cover.media_type),
                ("properties", "cover-image"),
            ],
        );
    }
    out.raw("</manifest>\n<spine/>\n</package>\n");
    String::from_utf8(out.bytes).unwrap_or_default()
}

/// Pages a reader can jump to: kind, title and target, the contents being
/// the navigation document's own.
pub(super) struct Landmark {
    pub kind: &'static str,
    pub title: &'static str,
    pub href: Option<String>,
}

fn words(language: &str) -> [&'static str; 3] {
    match language.split('-').next().unwrap_or("") {
        "pt" => ["Capa", "Sumário", "Início do texto"],
        "es" => ["Cubierta", "Índice", "Comienzo del texto"],
        "fr" => ["Couverture", "Table des matières", "Début du texte"],
        "de" => ["Umschlag", "Inhalt", "Textbeginn"],
        _ => ["Cover", "Contents", "Start of text"],
    }
}

pub(super) fn landmarks(book: &Book) -> Vec<Landmark> {
    let [cover, contents, start] = words(book.metadata.language());
    let mut marks = Vec::new();
    let first = book.chapters.iter().find(|c| !c.auxiliary);
    // A page with no text that shows the book's cover picture.
    let cover_page = first.filter(|c| {
        let doc = &c.document;
        let shows = |e: &crate::book::Element| {
            let source = doc
                .attribute(e, "src")
                .or_else(|| doc.attribute(e, "xlink:href"))
                .or_else(|| doc.attribute(e, "href"));
            match (source, &book.cover) {
                (Some(source), Some(cover)) => {
                    split_reference(source).is_some_and(|(target, _)| target == cover)
                }
                _ => false,
            }
        };
        doc.text_content(doc.body()).trim().is_empty()
            && doc.descendants(doc.body()).any(|(_, e)| matches!(doc.name(e), "img" | "image") && shows(e))
    });
    if let Some(page) = cover_page {
        marks.push(Landmark { kind: "cover", title: cover, href: Some(format!("/{}", page.path)) });
    }
    marks.push(Landmark { kind: "toc", title: contents, href: None });
    let text = book.reading_start().or_else(|| {
        book.chapters
            .iter()
            .filter(|c| !c.auxiliary)
            .nth(usize::from(cover_page.is_some()))
            .map(|c| format!("/{}", c.path))
    });
    if let Some(href) = text {
        marks.push(Landmark { kind: "bodymatter", title: start, href: Some(href) });
    }
    marks
}

fn package_document(
    book: &Book,
    nav: &str,
    ncx: &str,
    identifier: &str,
    timestamp: u64,
    marks: &[Landmark],
) -> Vec<u8> {
    let mut out = Output::default();
    out.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"identifier\">\n\
         <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n",
    );
    metadata(&mut out, &book.metadata, identifier, timestamp);
    let resource_id = |i: usize| format!("file-{}", i + 1);
    let chapter_id = |i: usize| format!("chapter-{}", i + 1);
    let is_cover = |path: &str| book.cover.as_deref() == Some(path);
    if let Some(cover) = book.resources.iter().position(|r| is_cover(&r.path)) {
        // EPUB 2 readers look here.
        empty(&mut out, "meta", &[("name", "cover"), ("content", &resource_id(cover))]);
    }
    out.raw("</metadata>\n<manifest>\n");
    empty(
        &mut out,
        "item",
        &[("id", "nav"), ("href", &path::encode(nav)), ("media-type", XHTML), ("properties", "nav")],
    );
    empty(
        &mut out,
        "item",
        &[("id", "ncx"), ("href", &path::encode(ncx)), ("media-type", "application/x-dtbncx+xml")],
    );
    for (i, chapter) in book.chapters.iter().enumerate() {
        let (href, properties) = (path::encode(&chapter.path), content_properties(&chapter.document));
        empty(
            &mut out,
            "item",
            &[("id", &chapter_id(i)), ("href", &href), ("media-type", XHTML), ("properties", &properties)],
        );
    }
    for (i, resource) in book.resources.iter().enumerate() {
        let href = path::encode(&resource.path);
        let properties = if is_cover(&resource.path) { "cover-image" } else { "" };
        empty(
            &mut out,
            "item",
            &[
                ("id", &resource_id(i)),
                ("href", &href),
                ("media-type", &resource.media_type),
                ("properties", properties),
            ],
        );
    }
    out.raw("</manifest>\n<spine toc=\"ncx\"");
    match book.metadata.direction {
        Some(Direction::RightToLeft) => out.attribute("page-progression-direction", "rtl"),
        Some(Direction::LeftToRight) => out.attribute("page-progression-direction", "ltr"),
        None => {}
    }
    out.raw(">\n");
    for (i, chapter) in book.chapters.iter().enumerate() {
        let linear = if chapter.auxiliary { "no" } else { "" };
        empty(
            &mut out,
            "itemref",
            &[("idref", &chapter_id(i)), ("linear", linear), ("properties", &chapter.layout.join(" "))],
        );
    }
    out.raw("</spine>\n<guide>\n");
    // The same places, for EPUB 2 readers.
    for mark in marks {
        let kind = match mark.kind {
            "bodymatter" => "text",
            other => other,
        };
        let target = mark.href.as_deref().map_or_else(|| path::encode(nav), |h| href("", h));
        empty(&mut out, "reference", &[("type", kind), ("title", mark.title), ("href", &target)]);
    }
    out.raw("</guide>\n</package>\n");
    out.bytes
}

/// What the manifest must say about a content document.
fn content_properties(doc: &Document) -> String {
    let holds =
        |namespace| doc.nodes().iter().any(|n| matches!(n, Node::Open(e) if e.namespace == namespace));
    let mut properties = Vec::new();
    if holds(Namespace::MathMl) {
        properties.push("mathml");
    }
    if holds(Namespace::Svg) {
        properties.push("svg");
    }
    properties.join(" ")
}

/// A reference of the model as an href in the file `from`.
pub(super) fn href(from: &str, reference: &str) -> String {
    let Some((target, id)) = split_reference(reference) else { return reference.to_owned() };
    let file = if target == from && !id.is_empty() { String::new() } else { path::relative(from, target) };
    if id.is_empty() {
        file
    } else {
        format!("{file}#{}", path::encode(id))
    }
}

pub(super) struct Relative<'a> {
    pub from: &'a str,
}

impl Rewrite<'_> for Relative<'_> {
    fn attribute(&mut self, _: &str, name: &str, value: &str, out: &mut Output) {
        if value.starts_with('/') && matches!(name, "href" | "src" | "xlink:href" | "poster") {
            out.attribute(name, &href(self.from, value));
        } else {
            out.attribute(name, value);
        }
    }
}

fn open_document(out: &mut Output, attributes: &[(&str, &str)], title: &str) {
    out.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n\
         <html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"",
    );
    attributes.iter().for_each(|(name, value)| out.attribute(name, value));
    out.raw(">\n<head>\n<meta charset=\"utf-8\"/>\n");
    line(out, "title", &[], if title.is_empty() { "—" } else { title });
}

pub(super) fn is_right_to_left(book: &Book) -> bool {
    let language = book.metadata.language().split('-').next().unwrap_or("").to_ascii_lowercase();
    book.metadata.direction == Some(Direction::RightToLeft)
        || matches!(language.as_str(), "ar" | "he" | "fa" | "ur" | "yi" | "ps" | "sd" | "ug" | "dv" | "ckb")
}

/// Drops `direction` and `unicode-bidi`, which EPUB stylesheets may not hold.
struct NoDirection;

impl crate::css::Editor for NoDirection {
    fn declarations(&mut self, _: &str, list: &mut Vec<crate::css::Declaration>) {
        list.retain(|d| d.name != "direction" && d.name != "unicode-bidi");
    }
}

/// The stylesheet without them; `None` when it has none.
pub(super) fn without_direction(css: &str) -> Option<String> {
    let lower = css.to_ascii_lowercase();
    (lower.contains("direction") || lower.contains("unicode-bidi"))
        .then(|| crate::css::edit(css, &mut NoDirection))
}

/// Attributes of `<html>`, with the language of the book when it has none.
fn root_attributes<'a>(doc: &'a Document, root: &'a Element, language: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut attributes: Vec<(&str, &str)> = doc.attributes(root).collect();
    let own = attributes.iter().find(|a| matches!(a.0, "lang" | "xml:lang")).map(|a| a.1);
    let language = own.unwrap_or(language);
    for name in ["lang", "xml:lang"] {
        if language != "und" && !attributes.iter().any(|a| a.0 == name) {
            attributes.push((name, language));
        }
    }
    attributes
}

fn chapter(chapter: &Chapter, book: &Book, flavour: Flavour) -> Vec<u8> {
    let doc = &chapter.document;
    let mut out = Output { bytes: Vec::with_capacity(doc.source.len() + 512) };
    let Some(root) = doc.element(0) else { return out.bytes };
    let mut attributes = root_attributes(doc, root, book.metadata.language());
    // The direction goes in the markup: EPUB stylesheets may not set it.
    if is_right_to_left(book) && !attributes.iter().any(|a| a.0 == "dir") {
        attributes.push(("dir", "rtl"));
    }
    open_document(&mut out, &attributes, &chapter.title);
    if let Some(viewport) = &chapter.viewport {
        empty(&mut out, "meta", &[("name", "viewport"), ("content", viewport)]);
    }
    for style in &chapter.styles {
        match style {
            Style::File(file) => {
                let href = path::relative(&chapter.path, file);
                empty(&mut out, "link", &[("rel", "stylesheet"), ("type", "text/css"), ("href", &href)]);
            }
            Style::Embedded(css) => {
                line(&mut out, "style", &[], &without_direction(css).unwrap_or_else(|| css.clone()))
            }
        }
    }
    if flavour == Flavour::Kobo {
        out.raw(super::kobo::STYLE);
    }
    out.raw("</head>\n");
    let body = doc.body();
    let end = doc.element(body).map_or(body, |b| b.close as usize + 1);
    let mut relative = Relative { from: &chapter.path };
    match flavour {
        Flavour::Standard | Flavour::Loose => write_nodes(doc, body..end, &mut out, &mut relative),
        Flavour::Kobo => super::kobo::body(doc, body, &mut out, relative),
    }
    out.raw("\n</html>\n");
    out.bytes
}

/// Writes entries as nested lists, in either navigation format.
fn nest(
    out: &mut Output,
    entries: &[TocEntry],
    open: &str,
    close: &str,
    down: &str,
    up: &str,
    mut entry: impl FnMut(&mut Output, &TocEntry),
) {
    let mut level = 0;
    for item in entries {
        if item.level > level {
            out.raw(down);
        } else {
            out.raw(close);
            for _ in item.level..level {
                out.raw(up);
                out.raw(close);
            }
        }
        level = item.level;
        out.raw(open);
        entry(out, item);
    }
    for _ in 0..level {
        out.raw(close);
        out.raw(up);
    }
}

fn navigation(book: &Book, marks: &[Landmark]) -> Vec<u8> {
    let mut out = Output::default();
    let language = book.metadata.language();
    let languages = [("lang", language), ("xml:lang", language)];
    open_document(&mut out, if language == "und" { &[] } else { &languages }, &book.metadata.title);
    out.raw("</head>\n<body>\n<nav epub:type=\"toc\" id=\"toc\">\n");
    let title = if book.metadata.title.is_empty() { "—" } else { &book.metadata.title };
    line(&mut out, "h1", &[], title);
    nest(&mut out, &book.toc, "<li>", "</li>\n", "\n<ol>\n", "</ol>\n", |out, entry| {
        out.raw("<a");
        out.attribute("href", &href("", &entry.href));
        out.raw(">");
        out.text(if entry.title.trim().is_empty() { "—" } else { &entry.title });
        out.raw("</a>");
    });
    out.raw("</nav>\n");
    if !book.pages.is_empty() {
        out.raw("<nav epub:type=\"page-list\" hidden=\"hidden\">\n<ol>\n");
        for page in &book.pages {
            out.raw("<li>");
            line(&mut out, "a", &[("href", &href("", &page.href))], &page.label);
            out.raw("</li>\n");
        }
        out.raw("</ol>\n</nav>\n");
    }
    out.raw("<nav epub:type=\"landmarks\" hidden=\"hidden\">\n<ol>\n");
    // The contents are this document: a reader is already here.
    for mark in marks.iter().filter(|m| m.href.is_some()) {
        let target = mark.href.as_deref().map(|h| href("", h)).unwrap_or_default();
        out.raw("<li>");
        line(&mut out, "a", &[("epub:type", mark.kind), ("href", &target)], mark.title);
        out.raw("</li>\n");
    }
    out.raw("</ol>\n</nav>\n");
    out.raw("</body>\n</html>\n");
    out.bytes
}

pub(super) fn ncx_document(book: &Book, identifier: &str, link: fn(&str, &str) -> String) -> Vec<u8> {
    let mut out = Output::default();
    out.raw(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\">\n<head>\n",
    );
    let depth = book.toc.iter().map(|e| e.level).max().unwrap_or(1).to_string();
    let last = book.pages.iter().filter_map(|p| p.label.parse::<u32>().ok()).max().unwrap_or(0).to_string();
    let count = book.pages.len().to_string();
    for (name, content) in
        [("uid", identifier), ("depth", &depth), ("totalPageCount", &count), ("maxPageNumber", &last)]
    {
        empty(&mut out, "meta", &[("name", &format!("dtb:{name}")), ("content", content)]);
    }
    out.raw("</head>\n<docTitle><text>");
    out.text(&book.metadata.title);
    out.raw("</text></docTitle>\n<navMap>");
    let mut number = 0;
    nest(&mut out, &book.toc, "<navPoint", "</navPoint>\n", "\n", "", |out, entry| {
        number += 1;
        out.attribute("id", &format!("point-{number}"));
        out.raw("><navLabel><text>");
        out.text(&entry.title);
        out.raw("</text></navLabel><content");
        out.attribute("src", &link("", &entry.href));
        out.raw("/>");
    });
    out.raw("</navMap>\n</ncx>\n");
    out.bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_dates() {
        assert_eq!(date_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(date_time(951_782_399), "2000-02-28T23:59:59Z");
        assert_eq!(date_time(1_709_210_096), "2024-02-29T12:34:56Z");
    }

    #[test]
    fn nests_entries() {
        let entry = |title: &str, level| TocEntry { title: title.into(), href: String::new(), level };
        let mut out = Output::default();
        let entries = [entry("a", 1), entry("b", 2), entry("c", 3), entry("d", 1)];
        nest(&mut out, &entries, "(", ")", "[", "]", |out, e| out.raw(&e.title));
        assert_eq!(String::from_utf8(out.bytes).unwrap(), "[(a[(b[(c)])])(d)]");
    }
}
