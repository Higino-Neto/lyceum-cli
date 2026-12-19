//! Reads an EPUB into chapters, table of contents, pages and resources.
use crate::text::*;
use crate::xml::{Doc, Element, Tok};
use crate::zip::Zip;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use sha1::{Digest, Sha1};

#[derive(Default, Debug)]
pub struct Metadata {
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,
    pub identifier: String,
    pub isbn: String,
    pub asin: String,
    pub publisher: String,
    pub description: String,
    pub publish_date: String,
    pub subjects: Vec<String>,
    pub contributor: String,
    pub rights: String,
}

pub struct Chapter {
    pub id: String,
    pub href: String,
    pub title: String,
    pub doc: Doc,
    /// Tokens inside `<body>`.
    pub body: std::ops::Range<usize>,
}

pub struct TocItem {
    pub href: String,
    pub title: String,
    pub level: usize,
}

pub struct Page {
    pub label: String,
    pub href: String,
    pub anchor: String,
}

pub struct Resource {
    pub id: String,
    pub href: String,
    pub media_type: String,
    pub cover: bool,
    pub thumbnail: bool,
    pub data: Vec<u8>,
}

pub struct Book {
    pub metadata: Metadata,
    pub chapters: Vec<Chapter>,
    pub toc: Vec<TocItem>,
    pub pages: Vec<Page>,
    pub resources: Vec<Resource>,
    pub warnings: Vec<String>,
}

struct Item {
    id: String,
    href: String,
    media_type: String,
    properties: String,
    fallback: Option<String>,
    zip_path: String,
    package_href: String,
}

fn file_name_matches(href: &str, stems: &[&str]) -> bool {
    let path = href.split(['#', '?']).next().unwrap().to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap();
    name.rsplit_once('.').is_some_and(|(stem, ext)| matches!(ext, "xhtml" | "html" | "htm") && (stems.is_empty() || stems.contains(&stem)))
}

impl Item {
    fn has(&self, property: &str) -> bool {
        self.properties.split_whitespace().any(|p| p == property)
    }
    fn is_content(&self) -> bool {
        self.media_type.to_ascii_lowercase().contains("html") || file_name_matches(&self.href, &[])
    }
    fn is_nav(&self) -> bool {
        self.has("nav") || file_name_matches(&self.href, &["toc", "nav", "navigation"])
    }
    fn is_ncx(&self) -> bool {
        self.href.to_ascii_lowercase().ends_with(".ncx") || self.media_type.eq_ignore_ascii_case("application/x-dtbncx+xml")
    }
}

/// Path in the archive of an href found in a file of `dir`.
fn zip_path(dir: &str, href: &str) -> String {
    normalize_path(&format!("{dir}{}", percent_decode(href.split(['#', '?']).next().unwrap())).replace('%', "%25"))
}

fn package_href(base: &str, path: &str, fallback: &str) -> String {
    let relative = normalize_path(path.strip_prefix(base).unwrap_or(path));
    if relative.is_empty() { fallback.to_string() } else { relative }
}

fn safe_id(value: &str, fallback: String) -> String {
    let id: String = value.trim().encode_utf16().map(|c| char::from_u32(c as u32).filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).unwrap_or('-')).collect();
    let id = id.trim_matches('-');
    if id.is_empty() { fallback } else { id.to_string() }
}

fn infer_media_type(href: &str) -> &'static str {
    match href.rsplit('.').next().unwrap().to_ascii_lowercase().as_str() {
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "css" => "text/css",
        "otf" => "font/otf",
        "ttf" => "font/ttf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn isbn_digits(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let body = lower.strip_prefix("urn:isbn:").unwrap_or(&lower);
    let body = body.strip_prefix("isbn").map_or(body, |b| b.trim_start_matches([':', ' ']));
    let compact: String = body.chars().filter(|c| !is_space(*c) && *c != '-').collect::<String>().to_uppercase();
    let b = compact.as_bytes();
    let digits = |s: &[u8]| s.iter().all(u8::is_ascii_digit);
    ((b.len() == 13 && digits(b)) || (b.len() == 10 && digits(&b[..9]) && (b[9].is_ascii_digit() || b[9] == b'X'))).then_some(compact)
}

struct Opf {
    metadata: Metadata,
    identifiers: Vec<String>,
    items: Vec<Item>,
    spine: Vec<(String, bool)>,
    cover_id: String,
}

fn parse_opf(xml: String, base: &str) -> Result<Opf, String> {
    let doc = Doc::parse(xml, false).map_err(|e| format!("OPF: {e}"))?;
    let root = doc.toks.iter().position(|t| matches!(t, Tok::Open(_))).unwrap();
    let Tok::Open(package) = doc.toks[root] else { unreachable!() };
    if doc.local(&package) != "package" {
        return Err("OPF without a package element".into());
    }
    let mut m = Metadata::default();
    let mut identifiers = Vec::new();
    let mut cover_id = String::new();
    if let Some((meta, _)) = doc.find(root, "metadata", true) {
        let values = |name: &str| -> Vec<(&Element, String)> {
            doc.children(meta, true).filter(|(_, e)| doc.local(e) == name).map(|(i, e)| (e, metadata_text(&doc.text_of(i)))).filter(|(_, v)| !v.is_empty()).collect()
        };
        let first = |name: &str| values(name).into_iter().next().map_or(String::new(), |v| v.1);
        let metas = |names: &[&str]| {
            doc.children(meta, true)
                .filter(|(_, e)| doc.local(e) == "meta" && doc.attr(e, "refines").is_none())
                .find(|(_, e)| ["name", "property"].iter().any(|a| doc.attr(e, a).is_some_and(|v| names.iter().any(|n| n.eq_ignore_ascii_case(v)))))
                .map(|(i, e)| doc.attr(e, "content").map_or_else(|| metadata_text(&doc.text_of(i)), String::from))
                .unwrap_or_default()
        };
        let scheme = |e: &Element| doc.attr(e, "opf:scheme").or_else(|| doc.attr(e, "scheme")).unwrap_or("").to_ascii_lowercase();
        m.title = first("title");
        let role = |e| doc.attr(e, "opf:role").or_else(|| doc.attr(e, "role")).unwrap_or("aut");
        m.authors = values("creator").into_iter().filter(|(e, _)| role(e) == "aut").map(|v| v.1).collect();
        if m.authors.is_empty() {
            m.authors = values("creator").into_iter().map(|v| v.1).collect();
        }
        m.language = first("language");
        m.publisher = first("publisher");
        m.description = first("description");
        m.rights = first("rights");
        m.publish_date = first("date");
        if m.publish_date.is_empty() {
            m.publish_date = metas(&["dcterms:modified", "modified"]);
        }
        m.contributor = values("contributor").into_iter().map(|v| v.1).collect::<Vec<_>>().join("; ");
        let subjects = values("subject").into_iter().map(|v| v.1).collect::<Vec<_>>().join(", ");
        m.subjects = subjects.split(';').map(|s| trim(s).to_string()).filter(|s| !s.is_empty()).collect();
        let unique = doc.attr(&package, "unique-identifier").unwrap_or("");
        let all = values("identifier");
        let named = all.iter().find(|(e, v)| scheme(e) == "isbn" || v.to_ascii_lowercase().starts_with("urn:isbn:"));
        m.isbn = match named {
            Some((_, v)) => isbn_digits(v).unwrap_or_else(|| v.clone()),
            None => all.iter().find_map(|(_, v)| isbn_digits(v)).unwrap_or_default(),
        };
        for (e, value) in all {
            let scheme = scheme(e);
            let lower = value.to_ascii_lowercase();
            let bare = lower.strip_prefix("urn:").unwrap_or(&lower);
            let prefixed = ["amazon:", "asin:"].iter().find(|p| bare.starts_with(**p)).map_or(0, |p| p.len() + lower.len() - bare.len());
            if m.asin.is_empty() && (matches!(scheme.as_str(), "amazon" | "asin" | "mobi-asin") || prefixed > 0) {
                m.asin = value[prefixed..].to_string();
            }
            if doc.attr(e, "id") == Some(unique) && m.identifier.is_empty() {
                m.identifier = value.clone();
            }
            identifiers.push(value);
        }
        if m.identifier.is_empty() {
            m.identifier = identifiers.first().cloned().unwrap_or_default();
        }
        if m.asin.is_empty() {
            m.asin = metas(&["amazon:asin", "asin", "mobi-asin"]);
        }
        cover_id = metas(&["cover"]);
    }

    let mut items: Vec<Item> = Vec::new();
    let mut by_id: FxHashMap<String, usize> = FxHashMap::default();
    let manifest = doc.find(root, "manifest", true).map_or(root, |m| m.0);
    for (_, e) in doc.children(manifest, true).filter(|(_, e)| doc.local(e) == "item") {
        let (Some(id), Some(href)) = (doc.attr(e, "id"), doc.attr(e, "href")) else { continue };
        let text = |name| doc.attr(e, name).unwrap_or("").to_string();
        let item = Item {
            id: id.into(),
            href: href.into(),
            media_type: text("media-type"),
            properties: text("properties"),
            fallback: doc.attr(e, "fallback").map(String::from),
            zip_path: zip_path(base, href),
            package_href: String::new(),
        };
        match by_id.get(id) {
            Some(&i) => items[i] = item,
            None => {
                by_id.insert(id.into(), items.len());
                items.push(item);
            }
        }
    }
    let mut used = FxHashSet::default();
    for item in &mut items {
        let href = package_href(base, &item.zip_path, &format!("resources/{}", item.id));
        let dot = href.rfind('.').filter(|&d| d > href.rfind('/').map_or(0, |s| s + 1)).unwrap_or(href.len());
        let mut candidate = href.clone();
        let mut n = 2;
        while !used.insert(candidate.to_lowercase()) {
            candidate = format!("{}-{n}{}", &href[..dot], &href[dot..]);
            n += 1;
        }
        item.package_href = candidate;
    }
    let spine = doc.find(root, "spine", true).map_or(Vec::new(), |(spine, _)| {
        doc.children(spine, true)
            .filter(|(_, e)| doc.local(e) == "itemref")
            .filter_map(|(_, e)| Some((doc.attr(e, "idref")?.to_string(), !doc.attr(e, "linear").is_some_and(|l| l.eq_ignore_ascii_case("no")))))
            .collect()
    });
    Ok(Opf { metadata: m, identifiers, items, spine, cover_id })
}

#[derive(Default)]
struct Navigation {
    titles: FxHashMap<String, String>,
    toc: Vec<TocItem>,
    pages: Vec<Page>,
}

struct NavReader<'a> {
    doc: &'a Doc,
    dir: &'a str,
    base: &'a str,
    nav: Navigation,
}

impl NavReader<'_> {
    fn entry(&mut self, href: &str, title: String, level: usize) {
        let path = zip_path(self.dir, href);
        let suffix = href.find(['#', '?']).map_or("", |i| &href[i..]);
        let package = package_href(self.base, &path, &format!("toc-{}.xhtml", self.nav.toc.len() + 1));
        self.nav.titles.insert(path.to_lowercase(), title.clone());
        self.nav.toc.push(TocItem { href: format!("{package}{suffix}"), title, level });
    }

    fn page(&mut self, label: &str, href: &str) {
        let label = strip_html(label);
        if href.is_empty() || label.is_empty() {
            return;
        }
        let anchor = href.split_once('#').map_or("", |h| h.1);
        self.nav.pages.push(Page { label, href: package_href(self.base, &zip_path(self.dir, href), "page-target.xhtml"), anchor: percent_decode(anchor).into_owned() });
    }

    fn list(&mut self, list: usize, level: usize) {
        let doc = self.doc;
        for (li, _) in doc.children(list, true).filter(|(_, e)| doc.local(e) == "li") {
            if let Some((a, e)) = doc.find(li, "a", true) {
                let title = strip_html(&doc.text_of(a));
                if let Some(href) = doc.attr(e, "href").filter(|h| !h.is_empty() && !is_placeholder(&title)) {
                    self.entry(href, title, level);
                }
            }
            for (inner, _) in doc.children(li, true).filter(|(_, e)| doc.local(e) == "ol") {
                self.list(inner, level + 1);
            }
        }
    }

    fn nav_document(&mut self) {
        let doc = self.doc;
        let kind = |e| doc.attr(e, "epub:type").or_else(|| doc.attr(e, "type")).unwrap_or("").to_ascii_lowercase();
        let navs: Vec<_> = doc.children(0, false).filter(|(_, e)| doc.local(e) == "nav").map(|(i, e)| (i, kind(e))).collect();
        let is = |kind: &str, name: &str| kind.split_whitespace().any(|k| k == name);
        if let Some((nav, _)) = navs.iter().find(|n| is(&n.1, "toc")).or(navs.first()) {
            if let Some((ol, _)) = doc.find(*nav, "ol", false) {
                self.list(ol, 1);
            }
        }
        if let Some((nav, _)) = navs.iter().find(|n| is(&n.1, "page-list")) {
            for (a, e) in doc.children(*nav, false).filter(|(_, e)| doc.local(e) == "a") {
                self.page(&doc.text_of(a), doc.attr(e, "href").unwrap_or(""));
            }
        }
    }

    fn source(&self, parent: usize) -> &str {
        self.doc.find(parent, "content", false).and_then(|(_, e)| self.doc.attr(e, "src")).unwrap_or("")
    }

    fn nav_points(&mut self, parent: usize, level: usize) {
        let doc = self.doc;
        for (point, _) in doc.children(parent, true).filter(|(_, e)| doc.local(e) == "navPoint") {
            let text = doc.find(point, "navLabel", false).and_then(|(l, _)| doc.find(l, "text", false));
            let title = text.map_or(String::new(), |(t, _)| strip_html(&doc.text_of(t)));
            let href = self.source(point).to_string();
            if !title.is_empty() && !href.is_empty() {
                self.entry(&href, title, level);
            }
            self.nav_points(point, level + 1);
        }
    }

    fn ncx(&mut self) {
        let doc = self.doc;
        if let Some((list, _)) = doc.find(0, "pageList", false) {
            for (target, e) in doc.children(list, false).filter(|(_, e)| doc.local(e) == "pageTarget") {
                let label = doc.find(target, "text", false).map(|(t, _)| doc.text_of(t)).filter(|t| !t.is_empty());
                let label = label.or_else(|| doc.attr(e, "value").map(String::from)).unwrap_or_default();
                let href = self.source(target).to_string();
                self.page(&label, &href);
            }
        }
        if let Some((map, _)) = doc.find(0, "navMap", false) {
            self.nav_points(map, 1);
        }
    }
}

fn read_navigation(zip: &Zip, base: &str, items: &[Item], warnings: &mut Vec<String>) -> Navigation {
    let mut all = Navigation::default();
    for ncx in [false, true] {
        let had_toc = ncx && !all.toc.is_empty();
        for item in items.iter().filter(|i| if ncx { i.is_ncx() } else { i.is_nav() }) {
            let Some(text) = zip.text(&item.zip_path) else { continue };
            let doc = match Doc::parse(text, false) {
                Ok(doc) => doc,
                Err(e) => {
                    warnings.push(format!("{}: {e}", item.zip_path));
                    continue;
                }
            };
            let mut reader = NavReader { doc: &doc, dir: dir_of(&item.zip_path), base, nav: Navigation::default() };
            if ncx { reader.ncx() } else { reader.nav_document() }
            let nav = reader.nav;
            for (path, title) in nav.titles {
                if ncx { all.titles.entry(path).or_insert(title); } else { all.titles.insert(path, title); }
            }
            if !had_toc {
                all.toc.extend(nav.toc);
            }
            if all.pages.is_empty() {
                all.pages = nav.pages;
            }
        }
    }
    all
}

struct Parsed {
    doc: Doc,
    body: std::ops::Range<usize>,
    title: String,
    heading: String,
    has_heading: bool,
    empty: bool,
}

fn parse_chapter(source: String) -> Result<Parsed, String> {
    let doc = Doc::parse_chapter(source)?;
    let Some(Tok::Open(root)) = doc.toks.iter().find(|t| matches!(t, Tok::Open(_))) else { return Err("empty document".into()) };
    if doc.local(root) != "html" {
        return Err("root element is not <html>".into());
    }
    let (body, _) = doc.find(0, "body", true).ok_or("no <body>")?;
    let body = body + 1..doc.end_of(body) - 1;
    let title = doc.find(0, "head", true).and_then(|(h, _)| doc.find(h, "title", true)).map_or(String::new(), |(t, _)| strip_html(&doc.text_of(t)));
    let heading = doc.toks[body.clone()].iter().position(|t| matches!(t, Tok::Open(e) if is_heading(doc.local(e)))).map(|i| i + body.start);
    let heading_text = heading.map_or(String::new(), |i| strip_html(&doc.text_of(i)));
    let empty = doc.words_out == 0
        && !doc.toks[body.clone()].iter().any(|t| match t {
            Tok::Text(s) => !trim(doc.s(*s)).is_empty(),
            Tok::Open(e) => matches!(doc.local(e), "img" | "svg" | "math" | "table" | "figure" | "ruby" | "blockquote"),
            _ => false,
        });
    Ok(Parsed { body, title, heading: heading_text, has_heading: heading.is_some(), empty, doc })
}

fn is_heading(name: &str) -> bool {
    matches!(name.as_bytes(), [b'h', b'1'..=b'6'])
}

/// Puts the chapter title in a blank or placeholder heading that opens the body.
fn fill_heading(parsed: &mut Parsed, title: &str) {
    let doc = &parsed.doc;
    let first = doc.children(parsed.body.start - 1, true).find(|(_, e)| !matches!(doc.local(e), "style" | "link" | "meta"));
    let Some((first, e)) = first else { return };
    let heading = if is_heading(doc.local(e)) { Some(first) } else { doc.children(first, false).find(|(_, e)| is_heading(doc.local(e))).map(|h| h.0) };
    let Some(open) = heading.filter(|&h| is_placeholder(&strip_html(&doc.text_of(h)))) else { return };
    let close = doc.end_of(open) - 1;
    let before = parsed.doc.toks.len();
    let text = Tok::Text(parsed.doc.store(title));
    parsed.doc.toks.splice(open + 1..close, [text]);
    parsed.body.end = parsed.body.end + parsed.doc.toks.len() - before;
}

fn looks_like_font(d: &[u8]) -> bool {
    d.len() >= 4 && (d[..4] == [0, 1, 0, 0] || [b"OTTO", b"true", b"typ1", b"wOFF", b"wOF2", b"ttcf"].iter().any(|t| d[..4] == **t))
}

fn deobfuscate(data: &[u8], algorithm: &str, identifiers: &[String]) -> Option<Vec<u8>> {
    let xor = |key: &[u8], length: usize| {
        let mut out = data.to_vec();
        out.iter_mut().take(length).enumerate().for_each(|(i, b)| *b ^= key[i % key.len()]);
        looks_like_font(&out).then_some(out)
    };
    if looks_like_font(data) {
        return Some(data.to_vec());
    }
    identifiers.iter().find_map(|id| {
        if algorithm.ends_with("2008/embedding") {
            let key = Sha1::digest(id.replace([' ', '\t', '\r', '\n'], "").as_bytes());
            xor(&key, 1040)
        } else if algorithm.ends_with("pdf/enc#RC") {
            let hex: String = id.trim_start_matches("urn:uuid:").chars().filter(char::is_ascii_hexdigit).collect();
            let key: Vec<u8> = (hex.len() == 32).then(|| (0..16).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).collect())?;
            xor(&key, 1024)
        } else {
            None
        }
    })
}

fn read_encryption(zip: &Zip) -> FxHashMap<String, String> {
    let mut out = FxHashMap::default();
    let Some(doc) = zip.text("META-INF/encryption.xml").and_then(|t| Doc::parse(t, false).ok()) else { return out };
    for (block, _) in doc.children(0, false).filter(|(_, e)| doc.local(e) == "EncryptedData") {
        let method = doc.find(block, "EncryptionMethod", false).and_then(|(_, e)| doc.attr(e, "Algorithm"));
        let uri = doc.find(block, "CipherReference", false).and_then(|(_, e)| doc.attr(e, "URI"));
        if let (Some(method), Some(uri)) = (method, uri) {
            out.insert(percent_decode(uri).trim_start_matches('/').to_lowercase(), method.to_string());
        }
    }
    out
}

pub fn read(data: &[u8], file_stem: &str, with_resources: bool) -> Result<Book, String> {
    let zip = Zip::open(data)?;
    let container = Doc::parse(zip.text("META-INF/container.xml").ok_or("container.xml not found")?, false)?;
    let opf_path = container
        .children(0, false)
        .filter(|(_, e)| container.local(e) == "rootfile")
        .find(|(_, e)| container.attr(e, "media-type").is_none_or(|t| t == "application/oebps-package+xml"))
        .and_then(|(_, e)| container.attr(e, "full-path"))
        .map(|p| trim(p).replace('\\', "/").trim_start_matches('/').to_string())
        .ok_or("no OPF in container.xml")?;
    let base = dir_of(&opf_path);
    let Opf { mut metadata, identifiers, items, spine, cover_id } = parse_opf(zip.text(&opf_path).ok_or("OPF not found")?, base)?;
    if metadata.title.is_empty() {
        metadata.title = file_stem.to_string();
    }
    let mut warnings = Vec::new();
    let navigation = read_navigation(&zip, base, &items, &mut warnings);

    let by_id: FxHashMap<&str, usize> = items.iter().enumerate().map(|(i, item)| (item.id.as_str(), i)).collect();
    let mut seen = FxHashSet::default();
    let mut content = |index: usize| items[index].is_content() && !items[index].is_nav() && seen.insert(items[index].zip_path.to_lowercase());
    let mut order: Vec<usize> = spine.iter().filter(|s| s.1).filter_map(|s| by_id.get(s.0.as_str()).copied()).filter(|&i| content(i)).collect();
    if order.is_empty() {
        order = (0..items.len()).filter(|&i| content(i)).collect();
    }
    let parsed: Vec<_> = order.par_iter().map(|&i| zip.text(&items[i].zip_path).map(parse_chapter)).collect();

    let mut chapters: Vec<Chapter> = Vec::with_capacity(parsed.len());
    let mut chapter_items = FxHashSet::default();
    for (&i, parsed) in order.iter().zip(parsed) {
        let item = &items[i];
        let mut parsed = match parsed {
            None => {
                warnings.push(format!("chapter not found: {}", item.zip_path));
                continue;
            }
            // Recovering broken markup needs an HTML parser, out of the pilot's scope.
            Some(result) => result.map_err(|e| format!("unsupported: {} is not well-formed XHTML ({e})", item.zip_path))?,
        };
        if parsed.empty {
            warnings.push(format!("chapter without content: {}", item.zip_path));
            continue;
        }
        let number = chapters.len() + 1;
        let from_document = [&parsed.title, &parsed.heading].into_iter().find(|t| !is_placeholder(t)).cloned();
        let title = navigation.titles.get(&item.zip_path.to_lowercase()).cloned().or(from_document).unwrap_or_else(|| format!("Capitulo {number}"));
        if parsed.has_heading && is_placeholder(&parsed.heading) {
            fill_heading(&mut parsed, &title);
        }
        let (kept, had) = (parsed.doc.words_out, parsed.doc.words_in);
        if had >= 20 && (had - kept) * 100 > had {
            warnings.push(format!("TEXT LOSS: {} kept {kept} of {had} words", item.zip_path));
        }
        chapter_items.insert(i);
        chapters.push(Chapter { id: safe_id(&item.id, format!("chapter-{number:03}")), href: item.package_href.clone(), title, doc: parsed.doc, body: parsed.body });
    }
    if chapters.is_empty() {
        return Err("no readable chapters".into());
    }

    let mut resources = Vec::new();
    if with_resources {
        let encrypted = read_encryption(&zip);
        let wanted = |i: &usize| {
            let item = &items[*i];
            !chapter_items.contains(i) && !item.is_nav() && !item.is_content() && !item.is_ncx()
        };
        let indexes: Vec<usize> = (0..items.len()).filter(wanted).collect();
        let loaded: Vec<_> = indexes
            .par_iter()
            .map(|&i| {
                let (mut current, mut steps) = (i, 0);
                loop {
                    if let Some(data) = zip.read(&items[current].zip_path) {
                        return Some((current, data));
                    }
                    current = *by_id.get(items[current].fallback.as_deref()?)?;
                    steps += 1;
                    if steps > items.len() {
                        return None;
                    }
                }
            })
            .collect();
        for (&i, found) in indexes.iter().zip(loaded) {
            let Some((source, mut data)) = found else {
                warnings.push(format!("resource not found: {}", items[i].zip_path));
                continue;
            };
            if let Some(algorithm) = encrypted.get(&items[source].zip_path.to_lowercase()) {
                match deobfuscate(&data, algorithm, &identifiers) {
                    Some(plain) => data = plain,
                    None => warnings.push(format!("{} is encrypted and was kept as is", items[source].zip_path)),
                }
            }
            let declared = &items[source].media_type;
            resources.push(Resource {
                id: safe_id(&items[i].id, format!("resource-{}", resources.len() + 1)),
                href: items[i].package_href.clone(),
                media_type: if declared.is_empty() { infer_media_type(&items[source].href).into() } else { declared.clone() },
                cover: items[i].id == cover_id || items[i].has("cover-image"),
                thumbnail: false,
                data,
            });
        }
        if !resources.iter().any(|r| r.cover) {
            if let Some(first) = resources.iter_mut().find(|r| r.media_type.starts_with("image/")) {
                first.cover = true;
            }
        }
    }

    let hrefs: FxHashMap<String, &str> = chapters.iter().map(|c| (c.href.to_lowercase(), c.href.as_str())).collect();
    let toc: Vec<TocItem> = navigation.toc.into_iter().filter(|t| hrefs.contains_key(&t.href.split('#').next().unwrap().to_lowercase())).collect();
    let pages = navigation.pages.into_iter().filter_map(|p| Some(Page { href: hrefs.get(&p.href.to_lowercase())?.to_string(), ..p })).collect();
    let toc = if toc.is_empty() { chapters.iter().map(|c| TocItem { href: c.href.clone(), title: c.title.clone(), level: 1 }).collect() } else { toc };
    if matches!(metadata.language.to_lowercase().as_str(), "" | "und") {
        metadata.language = std::env::var("LYCEUM_LANGUAGE").unwrap_or("und".into());
        warnings.push("no declared language (detection is not part of the pilot)".into());
    }
    Ok(Book { metadata, chapters, toc, pages, resources, warnings })
}
