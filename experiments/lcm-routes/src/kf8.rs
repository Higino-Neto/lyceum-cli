//! KF8 (AZW3) writer. Chapters are written once, in parallel, into the final
//! text flow: page markers, aids, links and resource references are numbered
//! beforehand with prefix sums.
use crate::epub::{Book, Chapter, Resource};
use crate::text::*;
use crate::xml::{Doc, Element, Span, Tok, NAMESPACES, XHTML, XML, XMLNS};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

const RECORD: usize = 4096;
const CHUNK: usize = 8192;
const NULL: u32 = u32::MAX;
const INDX_HEADER: usize = 192;
const INDX_LIMIT: usize = 0x10000 - 0x400;
const CHARS_PER_PAGE: u64 = 1800;
const XML_DECL: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n";

const KNOWN: [(&str, &str); 10] = [
    ("epub", "http://www.idpf.org/2007/ops"),
    ("xlink", "http://www.w3.org/1999/xlink"),
    ("m", "http://www.w3.org/1998/Math/MathML"),
    ("mml", "http://www.w3.org/1998/Math/MathML"),
    ("svg", "http://www.w3.org/2000/svg"),
    ("ibooks", "http://vocabulary.itunes.apple.com/rdf/ibooks/vocabulary-extensions-1.0"),
    ("opf", "http://www.idpf.org/2007/opf"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("xsi", "http://www.w3.org/2001/XMLSchema-instance"),
    ("", ""),
];

fn known_prefix(prefix: &str) -> Option<(&'static str, &'static str)> {
    KNOWN.iter().find(|k| !k.0.is_empty() && k.0.eq_ignore_ascii_case(prefix)).copied()
}

fn has_aid(name: &str) -> bool {
    matches!(
        name,
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "ul" | "ol" | "table" | "tr" | "td" | "th" | "section" | "article" | "aside" | "nav"
            | "header" | "footer" | "figure" | "figcaption" | "blockquote" | "span" | "a" | "em" | "strong" | "b" | "i" | "body"
    )
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area" | "base" | "basefont" | "bgsound" | "br" | "col" | "embed" | "frame" | "hr" | "img" | "input" | "keygen" | "link" | "menuitem" | "meta" | "param"
            | "source" | "track" | "wbr"
    )
}

fn base32(mut value: u32, min: usize) -> String {
    let mut digits = Vec::new();
    loop {
        digits.push(b"0123456789ABCDEFGHIJKLMNOPQRSTUV"[(value & 31) as usize]);
        value >>= 5;
        if value == 0 {
            break;
        }
    }
    while digits.len() < min {
        digits.push(b'0');
    }
    digits.reverse();
    String::from_utf8(digits).unwrap()
}

// ---------------------------------------------------------------- pages

/// Text nodes pages may start in: token index and visible length.
fn text_nodes(chapter: &mut Chapter) -> Vec<(usize, u32)> {
    let mut nodes = Vec::new();
    let mut stack: Vec<bool> = Vec::new();
    let mut stale = Vec::new();
    for i in chapter.body.clone() {
        let doc = &chapter.doc;
        match &doc.toks[i] {
            Tok::Open(e) => {
                stack.push(matches!(doc.local(e), "style" | "title" | "head"));
                // Markers of an earlier conversion give way to the new ones.
                if doc.attr(e, "id").is_some_and(|id| id.starts_with("lyceum-pg-")) && doc.text_of(i).is_empty() {
                    stale.push(i..doc.end_of(i));
                }
            }
            Tok::Close => {
                stack.pop();
            }
            Tok::Text(s) if !stack.last().copied().unwrap_or(false) => nodes.push((i, visible_length(doc.s(*s)))),
            _ => {}
        }
    }
    for range in stale {
        chapter.doc.toks[range].fill(Tok::Dead);
    }
    nodes
}

/// Markers of estimated pages: per chapter, (token, visible offset, page number).
type Markers = Vec<Vec<(usize, u32, usize)>>;

fn estimate_pages(book: &mut Book) -> Markers {
    let nodes: Vec<Vec<(usize, u32)>> = book.chapters.par_iter_mut().map(text_nodes).collect();
    let lengths: Vec<u64> = nodes.iter().map(|n| n.iter().map(|x| x.1 as u64).sum()).collect();
    let total: u64 = lengths.iter().sum();
    let mut markers: Markers = vec![Vec::new(); nodes.len()];
    if total == 0 {
        return markers;
    }
    let count = total.div_ceil(CHARS_PER_PAGE).clamp(1, 65535);
    let (mut chapter, mut start, mut node, mut passed) = (0, 0u64, 0, 0u64);
    for page in 0..count {
        let target = page * total / count;
        while target >= start + lengths[chapter] {
            start += lengths[chapter];
            chapter += 1;
            (node, passed) = (0, 0);
        }
        let local = target - start;
        while node + 1 < nodes[chapter].len() && local - passed >= nodes[chapter][node].1 as u64 {
            passed += nodes[chapter][node].1 as u64;
            node += 1;
        }
        let label = page as usize + 1;
        markers[chapter].push((nodes[chapter][node].0, (local - passed) as u32, label));
        book.pages.push(crate::epub::Page { label: label.to_string(), href: book.chapters[chapter].href.clone(), anchor: format!("lyceum-pg-{label}") });
    }
    markers
}

// ---------------------------------------------------------------- chapters

fn class_has(doc: &Doc, e: &Element, word: &str) -> bool {
    doc.attr(e, "class").is_some_and(|c| c.split_whitespace().any(|w| w == word))
}

/// Kindle-specific changes to the tokens; returns how many elements take an aid.
fn prepare(chapter: &mut Chapter, markers: &[(usize, u32, usize)]) -> u32 {
    let doc = &mut chapter.doc;
    let mut aids = 2; // body and section
    let mut i = chapter.body.start;
    while i < chapter.body.end {
        if let Tok::Open(e) = doc.toks[i] {
            let name = doc.local(&e);
            // The hidden text layer under page images shows up on a Kindle.
            if name == "div" && class_has(doc, &e, "page-text") {
                let end = doc.end_of(i);
                doc.toks[i..end].fill(Tok::Dead);
                i = end;
                continue;
            }
            if name == "svg" && e.prefix == 0 {
                let end = doc.end_of(i);
                if let Some(href) = wrapped_image(doc, i, end) {
                    doc.toks[i..end].fill(Tok::Dead);
                    doc.toks[i] = Tok::Image(href);
                    i = end;
                    continue;
                }
            }
            aids += (has_aid(name) && doc.attr(&e, "aid").is_none()) as u32;
        }
        i += 1;
    }
    aids + markers.iter().filter(|m| matches!(doc.toks[m.0], Tok::Text(_))).count() as u32
}

/// The image of an `<svg>` that holds nothing else.
fn wrapped_image(doc: &Doc, open: usize, end: usize) -> Option<Span> {
    let mut image = None;
    let mut i = open + 1;
    while i < end - 1 {
        match &doc.toks[i] {
            Tok::Text(s) if trim(doc.s(*s)).is_empty() => i += 1,
            Tok::Open(e) if e.prefix == 0 => {
                let close = doc.end_of(i);
                match doc.local(e) {
                    "title" if image.is_none() && close - i <= 3 => {}
                    "image" if image.is_none() => {
                        if doc.toks[i + 1..close - 1].iter().any(|t| !matches!(t, Tok::Text(s) if trim(doc.s(*s)).is_empty())) {
                            return None;
                        }
                        image = Some(doc.attrs(e).iter().find(|a| matches!(doc.s(a.name), "xlink:href" | "href"))?.value);
                    }
                    _ => return None,
                }
                i = close;
            }
            _ => return None,
        }
    }
    image.filter(|s| !doc.s(*s).is_empty())
}

struct Context<'a> {
    /// Lower-case path -> 1-based resource number.
    embeds: &'a FxHashMap<String, u32>,
    chapters: &'a FxHashMap<String, usize>,
    language: &'a str,
}

struct Link {
    at: usize,
    chapter: usize,
    fragment: String,
}

struct Anchor {
    name: String,
    start: usize,
    end: usize,
    is_id: bool,
}

struct Written {
    skeleton: Vec<u8>,
    /// Where the body goes inside the skeleton.
    insert: usize,
    body: Vec<u8>,
    links: Vec<Link>,
    anchors: Vec<Anchor>,
    unresolved: usize,
}

struct Writer<'a> {
    doc: &'a Doc,
    context: &'a Context<'a>,
    href: &'a str,
    own: usize,
    out: Vec<u8>,
    aid: u32,
    links: Vec<Link>,
    anchors: Vec<Anchor>,
    unresolved: usize,
    prefixes: Vec<&'static str>,
    page_image: bool,
}

/// Declarations an element inherits: prefix and namespace uri.
type Scope<'a> = Vec<(&'a str, &'a str)>;

impl<'a> Writer<'a> {
    fn attr(&mut self, name: &str, value: &str) {
        self.out.push(b' ');
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(b"=\"");
        push_attr(&mut self.out, value);
        self.out.push(b'"');
    }

    fn next_aid(&mut self) {
        let aid = base32(self.aid, 0);
        self.attr("aid", &aid);
        self.aid += 1;
    }

    fn use_prefix(&mut self, prefix: &'static str) {
        if !self.prefixes.contains(&prefix) {
            self.prefixes.push(prefix);
        }
    }

    fn embed(&mut self, value: &str) -> Option<String> {
        if value.is_empty() || value.starts_with('#') || has_scheme(value) {
            return None;
        }
        let found = self.context.embeds.get(&resolve_href(self.href, value).to_lowercase());
        self.unresolved += found.is_none() as usize;
        found.map(|n| format!("kindle:embed:{}?mime=image", base32(*n, 4)))
    }

    fn marker(&mut self, page: usize) {
        let start = self.out.len();
        let id = format!("lyceum-pg-{page}");
        let label = page.to_string();
        self.use_prefix("epub");
        self.out.extend_from_slice(b"<span");
        self.attr("id", &id);
        self.out.extend_from_slice(b" epub:type=\"pagebreak\" role=\"doc-pagebreak\"");
        self.attr("aria-label", &label);
        self.attr("title", &label);
        self.next_aid();
        self.out.push(b'>');
        self.anchors.push(Anchor { name: id, start, end: self.out.len(), is_id: true });
        self.out.extend_from_slice(b"</span>");
    }

    fn body(&mut self, range: std::ops::Range<usize>, markers: &[(usize, u32, usize)]) -> Result<(), String> {
        struct Frame {
            name: (usize, usize),
            html: bool,
            void: bool,
            inherited: u16,
            scope: usize,
        }
        let doc = self.doc;
        let mut stack: Vec<Frame> = Vec::new();
        let mut names = String::new();
        let mut scope: Scope = Vec::new();
        let mut tag_open = false;
        let mut markers = markers.iter().peekable();
        for i in range {
            let tok = &doc.toks[i];
            if tag_open && !matches!(tok, Tok::Close | Tok::Dead) {
                self.out.push(b'>');
                tag_open = false;
            }
            match tok {
                Tok::Dead => {}
                Tok::Text(span) => {
                    let text = doc.s(*span);
                    let mut cursor = 0;
                    while markers.peek().is_some_and(|m| m.0 < i) {
                        markers.next();
                    }
                    while let Some(&&(_, local, page)) = markers.peek().filter(|m| m.0 == i) {
                        let offset = offset_for_visible(text, local).clamp(cursor, text.len());
                        push_text(&mut self.out, &text[cursor..offset]);
                        self.marker(page);
                        cursor = offset;
                        markers.next();
                    }
                    push_text(&mut self.out, &text[cursor..]);
                }
                Tok::Cdata(s) => self.out.extend([b"<![CDATA[", doc.s(*s).as_bytes(), b"]]>"].concat()),
                Tok::Comment(s) => self.out.extend([b"<!--", doc.s(*s).as_bytes(), b"-->"].concat()),
                Tok::Pi(s) => self.out.extend([b"<?", doc.s(*s).as_bytes(), b"?>"].concat()),
                Tok::Image(href) => {
                    let href = doc.s(*href);
                    let src = self.embed(href);
                    self.out.extend_from_slice(b"<img class=\"svg-image\"");
                    self.attr("src", src.as_deref().unwrap_or(href));
                    self.out.extend_from_slice(b" alt=\"\" />");
                }
                Tok::Close => {
                    let Some(frame) = stack.pop() else { return Err("unbalanced body".into()) };
                    if std::mem::take(&mut tag_open) {
                        if frame.void {
                            self.out.extend_from_slice(if frame.html { b" />" } else { b"/>" });
                        } else {
                            self.out.push(b'>');
                        }
                        if frame.void {
                            names.truncate(frame.name.0);
                            scope.truncate(frame.scope);
                            continue;
                        }
                    }
                    self.out.extend_from_slice(b"</");
                    self.out.extend_from_slice(&names.as_bytes()[frame.name.0..frame.name.1]);
                    self.out.push(b'>');
                    names.truncate(frame.name.0);
                    scope.truncate(frame.scope);
                }
                Tok::Open(e) => {
                    let local = doc.local(e);
                    let parent = stack.last().map_or(XHTML, |f| f.inherited);
                    let scope_mark = scope.len();
                    let name_start = names.len();
                    let mut inherited = parent;
                    let mut inject = false;
                    if e.prefix > 0 && e.ns != parent {
                        let prefix = &doc.s(e.name)[..e.prefix as usize];
                        match known_prefix(prefix) {
                            Some((known, _)) => self.use_prefix(known),
                            None => return Err(format!("unsupported namespace prefix {prefix}")),
                        }
                        names.push_str(prefix);
                        names.push(':');
                    } else if e.ns != parent {
                        if e.ns == 0 {
                            return Err("element without a namespace".into());
                        }
                        inherited = e.ns;
                        inject = true;
                    }
                    names.push_str(local);
                    let start = self.out.len();
                    self.out.push(b'<');
                    self.out.extend_from_slice(&names.as_bytes()[name_start..]);
                    let declared = inject && doc.attrs(e).iter().any(|a| a.ns == XMLNS && a.prefix == 0);
                    if inject && !declared {
                        let uri = doc.namespaces[e.ns as usize].clone();
                        self.attr("xmlns", &uri);
                    }
                    self.element(e, local, inject, &mut scope)?;
                    if has_aid(local) && doc.attr(e, "aid").is_none() {
                        self.next_aid();
                    }
                    if local == "img" && class_has(doc, e, "page-image") {
                        self.page_image = true;
                    }
                    let id = doc.attr(e, "id").filter(|v| !v.is_empty());
                    if let Some(name) = id.or_else(|| doc.attr(e, "name")).filter(|v| !v.is_empty()) {
                        self.anchors.push(Anchor { name: name.to_string(), start, end: self.out.len() + 1, is_id: id.is_some() });
                    }
                    let html = e.ns == XHTML;
                    stack.push(Frame { name: (name_start, names.len()), html, void: !html || is_void(local), inherited, scope: scope_mark });
                    tag_open = true;
                }
            }
        }
        Ok(())
    }

    fn element(&mut self, e: &Element, local: &str, own_default: bool, scope: &mut Scope<'a>) -> Result<(), String> {
        let doc = self.doc;
        let link = local == "a" && doc.attr(e, "href").is_some_and(|h| !h.is_empty() && !has_scheme(h));
        for a in doc.attrs(e) {
            let name = doc.s(a.name);
            let value = doc.s(a.value);
            if a.ns == XMLNS {
                if a.prefix == 0 {
                    if own_default {
                        self.attr("xmlns", value);
                    }
                    continue;
                }
                let prefix = &name[6..];
                let inherited = value == NAMESPACES[XML as usize]
                    || known_prefix(prefix).is_some_and(|k| k.1 == value && matches!(k.0, "epub" | "xlink"))
                    || scope.iter().any(|s| *s == (prefix, value));
                if !inherited {
                    scope.push((prefix, value));
                    self.attr(name, value);
                }
                continue;
            }
            if a.prefix > 0 && a.ns != XML {
                // Unknown prefixes would be unbound once cut out of their document.
                match known_prefix(&name[..a.prefix as usize]) {
                    Some((known, _)) => self.use_prefix(known),
                    None => continue,
                }
            }
            if local == "a" {
                if link && name == "href" {
                    let (path, fragment) = value.split_once('#').unwrap_or((value, ""));
                    let fragment = fragment.split('#').next().unwrap();
                    let target = if path.is_empty() { Some(self.own) } else { self.context.chapters.get(&resolve_href(self.href, path).to_lowercase()).copied() };
                    match target {
                        Some(chapter) => {
                            self.out.extend_from_slice(b" href=\"");
                            self.links.push(Link { at: self.out.len(), chapter, fragment: percent_decode(fragment).into_owned() });
                            self.out.extend_from_slice(b"kindle:pos:fid:0000:off:0000000000\"");
                        }
                        None => self.unresolved += 1,
                    }
                    continue;
                }
            } else if matches!(name, "src" | "href" | "xlink:href" | "poster") {
                let embedded = self.embed(value);
                self.attr(name, embedded.as_deref().unwrap_or(value));
                continue;
            }
            if name == "srcset" {
                let list: Vec<String> = value
                    .split(',')
                    .map(|c| {
                        let mut parts = c.split_whitespace();
                        let url = parts.next().unwrap_or("");
                        let url = self.embed(url).unwrap_or_else(|| url.to_string());
                        parts.next().map_or(url.clone(), |d| format!("{url} {d}"))
                    })
                    .collect();
                self.attr(name, &list.join(", "));
                continue;
            }
            self.attr(name, value);
        }
        Ok(())
    }
}

fn chapter_number(index: usize) -> String {
    format!("chapter-{:04}", index + 1)
}

fn write_chapter(chapter: &Chapter, index: usize, aid: u32, markers: &[(usize, u32, usize)], context: &Context) -> Result<Written, String> {
    let mut w = Writer {
        doc: &chapter.doc,
        context,
        href: &chapter.href,
        own: index,
        out: Vec::with_capacity(chapter.body.len() * 48 + 256),
        aid: aid + 2,
        links: Vec::new(),
        anchors: Vec::new(),
        unresolved: 0,
        prefixes: vec!["epub"],
        page_image: false,
    };
    // The section tag depends on the content, so it is put before it afterwards.
    w.body(chapter.body.clone(), markers)?;
    let content = std::mem::take(&mut w.out);
    let id = chapter_number(index);
    w.out.reserve(content.len() + 256);
    w.out.extend_from_slice(b"\n<section");
    w.attr("id", &id);
    let source: &str = if chapter.id.is_empty() { &id } else { &chapter.id };
    w.attr("data-lyceum-id", source);
    w.attr("class", if w.page_image { "chapter page" } else { "chapter" });
    w.aid = aid + 1;
    w.next_aid();
    w.out.extend_from_slice(b">\n");
    let shift = w.out.len();
    w.out.extend_from_slice(&content);
    w.out.extend_from_slice(b"\n</section>\n");
    w.links.iter_mut().for_each(|l| l.at += shift);
    w.anchors.iter_mut().for_each(|a| {
        a.start += shift;
        a.end += shift;
    });
    w.anchors.insert(0, Anchor { name: id, start: 1, end: shift - 1, is_id: true });
    let body = std::mem::take(&mut w.out);

    w.out.extend_from_slice(XML_DECL.as_bytes());
    w.out.extend_from_slice(b"<html xmlns=\"http://www.w3.org/1999/xhtml\"");
    for prefix in std::mem::take(&mut w.prefixes) {
        w.attr(&format!("xmlns:{prefix}"), known_prefix(prefix).unwrap().1);
    }
    w.attr("lang", context.language);
    w.attr("xml:lang", context.language);
    w.out.extend_from_slice(b">\n<head>\n<meta charset=\"utf-8\" />\n<title>");
    push_text(&mut w.out, &chapter.title);
    w.out.extend_from_slice(b"</title>\n<link rel=\"stylesheet\" type=\"text/css\" href=\"kindle:flow:0001?mime=text/css\" />\n</head>\n<body");
    w.aid = aid;
    w.next_aid();
    w.out.push(b'>');
    let insert = w.out.len();
    w.out.extend_from_slice(b"</body>\n</html>");
    Ok(Written { skeleton: w.out, insert, body, links: w.links, anchors: w.anchors, unresolved: w.unresolved })
}

// ---------------------------------------------------------------- PalmDoc

struct Compressor {
    heads: Box<[i16; 1 << 13]>,
    previous: Box<[i16; RECORD * 2]>,
}

impl Compressor {
    fn new() -> Self {
        Compressor { heads: Box::new([-1; 1 << 13]), previous: Box::new([-1; RECORD * 2]) }
    }

    /// LZ77 of one text record, the same matches the TypeScript writer picks.
    fn compress(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let n = input.len();
        self.heads.fill(-1);
        let hash = |i: usize| (((input[i] as usize) << 10) ^ ((input[i + 1] as usize) << 5) ^ input[i + 2] as usize) & ((1 << 13) - 1);
        let direct = |b: u8| b == 0 || (9..0x80).contains(&b);
        let pairs = |a: u8, b: Option<&u8>| a == b' ' && b.is_some_and(|b| (0x40..0x80).contains(b));
        let mut i = 0;
        while i < n {
            let (mut best, mut distance) = (2, 0);
            if i + 2 < n {
                let limit = 10.min(n - i);
                let mut candidates = 32;
                let mut at = self.heads[hash(i)];
                while at >= 0 && i - at as usize <= 2047 {
                    let p = at as usize;
                    at = self.previous[p];
                    if input[p..p + 3] != input[i..i + 3] {
                        continue;
                    }
                    let mut matched = 3;
                    while matched < limit && input[p + matched] == input[i + matched] {
                        matched += 1;
                    }
                    if matched > best {
                        (best, distance) = (matched, i - p);
                        if best == limit {
                            break;
                        }
                    }
                    candidates -= 1;
                    if candidates == 0 {
                        break;
                    }
                }
            }
            let length = if best >= 3 {
                let pair = (distance << 3) | (best - 3);
                out.extend_from_slice(&[0x80 | (pair >> 8) as u8, pair as u8]);
                best
            } else if pairs(input[i], input.get(i + 1)) {
                out.push(input[i + 1] ^ 0x80);
                2
            } else if direct(input[i]) {
                out.push(input[i]);
                1
            } else {
                let run = input[i..].iter().take(8).position(|&b| direct(b)).unwrap_or((n - i).min(8));
                out.push(run as u8);
                out.extend_from_slice(&input[i..i + run]);
                run
            };
            for p in i..i + length {
                if p + 2 < n {
                    let h = hash(p);
                    self.previous[p] = self.heads[h];
                    self.heads[h] = p as i16;
                }
            }
            i += length;
        }
    }
}

/// Checks a finished record by decompressing it.
fn verify(record: &[u8], expected: &[u8]) -> bool {
    let mut out: Vec<u8> = Vec::with_capacity(expected.len() + 16);
    let mut i = 0;
    while i < record.len() {
        let b = record[i];
        i += 1;
        match b {
            1..=8 => {
                let Some(run) = record.get(i..i + b as usize) else { return false };
                out.extend_from_slice(run);
                i += b as usize;
            }
            0x80..=0xbf => {
                let Some(&low) = record.get(i) else { return false };
                i += 1;
                let pair = (b as usize) << 8 | low as usize;
                let distance = pair >> 3 & 0x7ff;
                if distance == 0 || distance > out.len() {
                    return false;
                }
                for _ in 0..(pair & 7) + 3 {
                    out.push(out[out.len() - distance]);
                }
            }
            0xc0.. => out.extend_from_slice(&[b' ', b ^ 0x80]),
            _ => out.push(b),
        }
    }
    out == expected
}

// ---------------------------------------------------------------- indexes

fn vwi(mut value: u32, out: &mut Vec<u8>) {
    let mut digits = [0u8; 5];
    let mut at = 4;
    digits[at] = (value & 0x7f) as u8 | 0x80;
    value >>= 7;
    while value > 0 {
        at -= 1;
        digits[at] = (value & 0x7f) as u8;
        value >>= 7;
    }
    out.extend_from_slice(&digits[at..]);
}

fn put32(b: &mut [u8], at: usize, value: u32) {
    b[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn pad4(b: &mut Vec<u8>) {
    b.resize(b.len().next_multiple_of(4), 0);
}

#[derive(Default)]
struct Cncx {
    records: Vec<Vec<u8>>,
    offsets: FxHashMap<String, u32>,
}

impl Cncx {
    fn add(&mut self, value: &str) -> u32 {
        if let Some(&offset) = self.offsets.get(value) {
            return offset;
        }
        let mut chunk = Vec::new();
        vwi(value.len() as u32, &mut chunk);
        chunk.extend_from_slice(value.as_bytes());
        if self.records.last().is_none_or(|r| !r.is_empty() && r.len() + chunk.len() > INDX_LIMIT) {
            self.records.push(Vec::new());
        }
        let offset = (self.records.len() - 1) * 0x10000 + self.records.last().unwrap().len();
        self.records.last_mut().unwrap().extend(chunk);
        self.offsets.insert(value.to_string(), offset as u32);
        offset as u32
    }

    fn finish(mut self) -> Vec<Vec<u8>> {
        self.records.iter_mut().for_each(pad4);
        self.records
    }
}

/// One index entry: its label, control byte and values.
struct IndexEntry {
    label: String,
    control: u8,
    values: Vec<u32>,
}

/// An index: the primary record, then its data records.
fn index(tags: &[[u8; 3]], entries: &[IndexEntry], cncx: usize) -> Vec<Vec<u8>> {
    let mut data: Vec<Vec<u8>> = Vec::new();
    let mut geometry: Vec<(&str, u16)> = Vec::new();
    let mut at = 0;
    while at < entries.len() || data.is_empty() {
        let mut record = vec![0u8; INDX_HEADER];
        let mut offsets: Vec<u16> = Vec::new();
        let mut size = INDX_HEADER + 8;
        while let Some(entry) = entries.get(at) {
            let mut bytes = vec![entry.label.len() as u8];
            bytes.extend_from_slice(entry.label.as_bytes());
            bytes.push(entry.control);
            entry.values.iter().for_each(|&v| vwi(v, &mut bytes));
            if !offsets.is_empty() && size + bytes.len() + 2 > INDX_LIMIT {
                break;
            }
            size += bytes.len() + 2;
            offsets.push(record.len() as u16);
            record.extend(bytes);
            at += 1;
        }
        pad4(&mut record);
        let table = record.len() as u32;
        put32(&mut record, 20, table);
        put32(&mut record, 24, offsets.len() as u32);
        record[28..36].fill(0xff);
        put32(&mut record, 12, 1);
        offset_table(&mut record, &offsets);
        if !offsets.is_empty() {
            geometry.push((&entries[at - 1].label, offsets.len() as u16));
        }
        data.push(record);
        if entries.is_empty() {
            break;
        }
    }
    let mut primary = vec![0u8; INDX_HEADER];
    primary.extend_from_slice(b"TAGX");
    primary.extend_from_slice(&(16 + tags.len() as u32 * 4).to_be_bytes());
    primary.extend_from_slice(&1u32.to_be_bytes());
    tags.iter().for_each(|t| primary.extend_from_slice(&[t[0], t[1], t[2], 0]));
    primary.extend_from_slice(&[0, 0, 0, 1]);
    let mut offsets = Vec::new();
    for (label, count) in geometry {
        offsets.push(primary.len() as u16);
        primary.push(label.len() as u8);
        primary.extend_from_slice(label.as_bytes());
        primary.extend_from_slice(&count.to_be_bytes());
    }
    pad4(&mut primary);
    let table = primary.len() as u32;
    for (at, value) in [(16, 2), (20, table), (24, data.len() as u32), (28, 65001), (32, NULL), (36, entries.len() as u32), (52, cncx as u32), (180, INDX_HEADER as u32)] {
        put32(&mut primary, at, value);
    }
    offset_table(&mut primary, &offsets);
    data.insert(0, primary);
    for record in &mut data {
        record[..4].copy_from_slice(b"INDX");
        put32(record, 4, INDX_HEADER as u32);
    }
    data
}

fn offset_table(record: &mut Vec<u8>, offsets: &[u16]) {
    record.extend_from_slice(b"IDXT");
    offsets.iter().for_each(|o| record.extend_from_slice(&o.to_be_bytes()));
    pad4(record);
}

// ---------------------------------------------------------------- contents

#[derive(Clone)]
struct NcxEntry {
    id: usize,
    title: String,
    start: u32,
    length: u32,
    depth: usize,
    fid: u32,
    parent: Option<usize>,
    children: Option<(usize, usize)>,
}

fn contents(book: &Book, starts: &[(u32, u32)], text_length: u32) -> Vec<NcxEntry> {
    let chapters: FxHashMap<String, usize> = book.chapters.iter().enumerate().rev().map(|(i, c)| (normalize_path(&c.href).to_lowercase(), i)).collect();
    let mut parents: Vec<Option<usize>> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut order: Vec<NcxEntry> = Vec::new();
    for (id, item) in book.toc.iter().enumerate() {
        let depth = item.level.max(1) - 1;
        while stack.last().is_some_and(|s| s.0 >= depth) {
            stack.pop();
        }
        parents.push(stack.last().map(|s| s.1));
        stack.push((depth, id));
        let chapter = chapters.get(&normalize_path(&item.href).to_lowercase()).copied().unwrap_or(id.min(book.chapters.len() - 1));
        let title = if is_placeholder(&item.title) { &book.chapters[chapter].title } else { &item.title };
        let (start, fid) = starts[chapter];
        order.push(NcxEntry { id, title: title.clone(), start, length: 0, depth, fid, parent: None, children: None });
    }
    order.sort_by_key(|e| (e.depth, e.start, e.id));
    let mut position = vec![0; order.len()];
    order.iter().enumerate().for_each(|(i, e)| position[e.id] = i);
    // Next start among entries at most as deep: entries are sorted by depth,
    // so a sorted list of the starts seen so far answers it.
    let mut seen: Vec<u32> = Vec::with_capacity(order.len());
    let mut i = 0;
    while i < order.len() {
        let end = i + order[i..].iter().take_while(|e| e.depth == order[i].depth).count();
        seen.extend(order[i..end].iter().map(|e| e.start));
        seen.sort_unstable();
        for e in &mut order[i..end] {
            let next = seen.get(seen.partition_point(|&s| s <= e.start)).copied().unwrap_or(text_length);
            e.length = next.saturating_sub(e.start);
        }
        i = end;
    }
    for i in 0..order.len() {
        let Some(parent) = parents[order[i].id].map(|p| position[p]) else { continue };
        order[i].parent = Some(parent);
        let range = order[parent].children.get_or_insert((i, i));
        *range = (range.0.min(i), range.1.max(i));
    }
    order
}

#[derive(Clone, Copy, PartialEq)]
struct Strand {
    index: usize,
    depth: usize,
    parent: Option<usize>,
    spans: bool,
}

fn strand(parent: Strand, rest: &mut Vec<Strand>, out: &mut Vec<Strand>) {
    out.push(parent);
    if let Some(child) = rest.iter().position(|e| e.parent == Some(parent.index)) {
        let child = rest.remove(child);
        return strand(child, rest, out);
    }
    let mut current = parent.index;
    let mut i = 0;
    while i < rest.len() {
        let e = rest[i];
        if e.depth == parent.depth && e.parent == parent.parent && e.index == current + 1 {
            current += 1;
            rest.remove(i);
            if rest.iter().any(|c| c.parent == Some(e.index)) {
                return strand(e, rest, out);
            }
            out.push(e);
            continue;
        }
        i += 1;
    }
}

/// Trailing bytes telling which contents entries a text record touches;
/// None when the record needs the other encoding type.
fn tbs_record(mut entries: Vec<Strand>, kind: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut last: Option<usize> = None;
    let mut first = true;
    while !entries.is_empty() {
        let head = entries.remove(0);
        let mut flat = Vec::new();
        strand(head, &mut entries, &mut flat);
        let mut layers: Vec<Vec<Strand>> = Vec::new();
        for e in flat {
            match layers.iter_mut().find(|l| l[0].depth == e.depth) {
                Some(layer) => layer.push(e),
                None => layers.push(vec![e]),
            }
        }
        let spans: Vec<bool> = layers.iter().map(|l| l.last().unwrap().spans).collect();
        for (i, layer) in layers.iter().enumerate() {
            let mut value = (layer[0].index - layer[0].parent.unwrap_or(0)) as i64;
            let (mut flags, opening) = (0, first);
            if i == 0 {
                if let Some(last) = last {
                    value = last as i64 - layer[0].index as i64;
                    if value >= 0 {
                        flags |= 8;
                    } else if kind == 5 {
                        value = -value;
                    } else {
                        return None;
                    }
                }
            }
            let span = spans[i] && !spans.get(i + 1).copied().unwrap_or(false);
            flags |= span as u32 | (opening as u32) << 1 | ((layer.len() > 1) as u32) << 2;
            vwi(((value as u32) << if opening { 3 } else { 4 }) | flags, &mut out);
            if opening {
                vwi(kind, &mut out);
            }
            if layer.len() > 1 {
                out.push(layer.len().min(255) as u8);
            }
            if span {
                vwi(0, &mut out);
            }
            first = false;
            last = layer.last().map(|e| e.index);
        }
    }
    Some(out)
}

fn tbs(entries: &[NcxEntry], records: &[std::ops::Range<usize>]) -> Vec<Vec<u8>> {
    let mut ordered: Vec<(usize, &NcxEntry)> = entries.iter().enumerate().collect();
    ordered.sort_by_key(|(i, e)| (e.start, *i));
    let encode = |kind: u32| -> Option<Vec<Vec<u8>>> {
        records
            .par_iter()
            .map(|r| {
                let local = ordered
                    .iter()
                    .take_while(|(_, e)| (e.start as usize) < r.end)
                    .filter(|(_, e)| (e.start + e.length) as usize > r.start)
                    .map(|&(index, e)| Strand { index, depth: e.depth, parent: e.parent, spans: (e.start as usize) < r.start && (e.start + e.length) as usize > r.end })
                    .collect();
                tbs_record(local, kind)
            })
            .collect()
    };
    encode(8).or_else(|| encode(5)).unwrap()
}

// ---------------------------------------------------------------- headers

fn hash_id(value: &str) -> u32 {
    value.encode_utf16().fold(2166136261u32, |h, c| (h ^ c as u32).wrapping_mul(16777619))
}

fn locale(language: &str) -> u32 {
    match language.to_lowercase().get(..2).unwrap_or("") {
        "pt" => 0x416,
        "es" => 0xc0a,
        "fr" => 0x40c,
        "de" => 0x407,
        "it" => 0x410,
        _ => 0x409,
    }
}

fn exth(book: &Book, resources: usize, cover: Option<usize>, thumbnail: Option<usize>, css: &str, fonts: bool) -> Vec<u8> {
    let m = &book.metadata;
    let author = m.authors.join(" & ");
    let seed: Vec<&str> = [&m.identifier, &m.isbn, &m.title, &author, &m.publisher, &m.publish_date].into_iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    let stable = format!("urn:uuid:00000000-0000-4000-8000-{:012x}", hash_id(&seed.join(":")));
    let or_stable = |s: &str| if s.is_empty() { stable.clone() } else { s.to_string() };
    let identifier = if m.identifier.is_empty() { or_stable(&m.isbn) } else { m.identifier.clone() };
    let mut out = Vec::new();
    let mut count = 0u32;
    let mut raw = |kind: u32, value: &[u8]| {
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&(value.len() as u32 + 8).to_be_bytes());
        out.extend_from_slice(value);
        count += 1;
    };
    macro_rules! string {
        ($kind:expr, $value:expr) => {
            let value: &str = $value;
            let value = trim(value);
            if !value.is_empty() {
                raw($kind, value.as_bytes());
            }
        };
    }
    for name in author.split(['&', ';']) {
        string!(100, name);
    }
    string!(101, &m.publisher);
    string!(103, &m.description);
    string!(104, &m.isbn);
    for subject in &m.subjects {
        string!(105, subject);
    }
    string!(106, &m.publish_date);
    string!(108, if m.contributor.is_empty() { "Lyceum" } else { &m.contributor });
    string!(109, &m.rights);
    string!(112, &format!("lyceum:{identifier}"));
    string!(113, &or_stable(&m.asin));
    raw(125, &(resources as u32).to_be_bytes());
    if let Some(cover) = cover {
        raw(201, &(cover as u32).to_be_bytes());
        string!(129, &format!("kindle:embed:{}", base32(cover as u32 + 1, 4)));
    }
    if let Some(thumbnail) = thumbnail {
        raw(202, &(thumbnail as u32).to_be_bytes());
    }
    for (kind, value) in [(204, 201u32), (205, 2), (206, 9), (207, 0)] {
        raw(kind, &value.to_be_bytes());
    }
    string!(501, "EBOK");
    string!(503, &m.title);
    let language = m.language.split(['-', '_']).next().unwrap().to_lowercase();
    string!(524, &language);
    string!(535, "0730-890adc2");
    let vertical = regex::Regex::new(r"(?i)(?:^|[}\s,])(?:html|body|:root)(?-u:\b)[^{]*\{[^}]*writing-mode\s*:\s*(vertical-(?:rl|lr))").unwrap();
    let vertical = vertical.captures(css).map(|c| c[1].to_lowercase());
    let rtl = vertical.as_deref() == Some("vertical-rl") || matches!(language.as_str(), "ar" | "he" | "iw" | "fa" | "ur" | "yi" | "ps" | "sd" | "ug" | "dv" | "ckb");
    string!(525, vertical.as_deref().unwrap_or(if rtl { "horizontal-rl" } else { "" }));
    string!(527, if rtl { "rtl" } else { "" });
    string!(528, if fonts { "true" } else { "" });
    let mut header = b"EXTH".to_vec();
    header.extend_from_slice(&(out.len() as u32 + 12).to_be_bytes());
    header.extend_from_slice(&count.to_be_bytes());
    header.extend(out);
    pad4(&mut header);
    header
}

fn font_mime(r: &Resource) -> Option<&'static str> {
    let (kind, href) = (r.media_type.to_lowercase(), r.href.to_lowercase());
    let has = |name: &str, ext: &str| kind.contains(name) || href.ends_with(ext);
    let font = kind.starts_with("font/") || kind.contains("font") || kind.contains("opentype") || [".ttf", ".otf", ".woff", ".woff2"].iter().any(|e| href.ends_with(e));
    if !font || r.data.len() < 4 {
        return None;
    }
    Some(if has("woff2", ".woff2") {
        "font/woff2"
    } else if has("woff", ".woff") {
        "font/woff"
    } else if has("otf", ".otf") || kind.contains("opentype") {
        "font/otf"
    } else {
        "font/ttf"
    })
}

fn font_record(font: &[u8]) -> Vec<u8> {
    let mut c = libdeflater::Compressor::new(libdeflater::CompressionLvl::new(9).unwrap());
    let mut record = vec![0; 24 + c.zlib_compress_bound(font.len())];
    let n = c.zlib_compress(font, &mut record[24..]).unwrap();
    record.truncate(24 + n);
    record[..4].copy_from_slice(b"FONT");
    for (at, value) in [(4, font.len() as u32), (8, 1), (12, 24), (20, 24)] {
        put32(&mut record, at, value);
    }
    record
}

pub struct Output {
    pub azw3: Vec<u8>,
    pub apnx: Option<Vec<u8>>,
    pub warnings: Vec<String>,
}

pub fn build(mut book: Book) -> Result<Output, String> {
    let mut warnings = Vec::new();
    let markers = if book.pages.is_empty() { estimate_pages(&mut book) } else { vec![Vec::new(); book.chapters.len()] };
    let aids: Vec<u32> = book.chapters.par_iter_mut().zip(&markers).map(|(c, m)| prepare(c, m)).collect();
    let first_aids: Vec<u32> = aids.iter().scan(0, |sum, n| Some(std::mem::replace(sum, *sum + n))).collect();

    // Resource records: images in order, then fonts.
    let mut embeds: FxHashMap<String, (u32, &str)> = FxHashMap::default();
    let mut records: Vec<std::borrow::Cow<[u8]>> = Vec::new();
    let (mut cover, mut thumbnail) = (None, None);
    let is_image = |r: &Resource| matches!(r.media_type.to_lowercase().as_str(), "image/jpeg" | "image/png" | "image/gif") && !r.data.is_empty();
    for r in book.resources.iter().filter(|r| is_image(r)) {
        cover = cover.or(r.cover.then_some(records.len()));
        thumbnail = thumbnail.or(r.thumbnail.then_some(records.len()));
        records.push(r.data.as_slice().into());
        embeds.insert(normalize_path(&r.href).to_lowercase(), (records.len() as u32, "image"));
    }
    let images = records.len();
    for r in &book.resources {
        if let Some(mime) = font_mime(r) {
            records.push(font_record(&r.data).into());
            embeds.insert(normalize_path(&r.href).to_lowercase(), (records.len() as u32, mime));
        }
    }
    let numbers: FxHashMap<String, u32> = embeds.iter().map(|(k, v)| (k.clone(), v.0)).collect();
    let paths: FxHashMap<String, usize> = book.chapters.iter().enumerate().map(|(i, c)| (normalize_path(&c.href).to_lowercase(), i)).collect();

    let context = Context { embeds: &numbers, chapters: &paths, language: &book.metadata.language };
    let mut written: Vec<Written> = book
        .chapters
        .par_iter()
        .enumerate()
        .map(|(i, c)| write_chapter(c, i, first_aids[i], &markers[i], &context).map_err(|e| format!("unsupported: {}: {e}", c.href)))
        .collect::<Result<_, _>>()?;
    // The tokens and their sources are no longer needed.
    book.chapters.par_iter_mut().for_each(|c| c.doc = Doc::default());

    // Positions: where each chapter and each 8 KiB fragment starts.
    let total: usize = written.iter().map(|w| w.skeleton.len() + w.body.len()).sum();
    let mut fragments = Vec::new();
    let mut skeletons = Vec::new();
    let mut fragment_names = Cncx::default();
    let mut starts = Vec::with_capacity(written.len());
    let mut body_starts = Vec::with_capacity(written.len());
    let mut targets: Vec<FxHashMap<&str, (u32, u32)>> = Vec::with_capacity(written.len());
    let mut offset = 0usize;
    for (number, w) in written.iter().enumerate() {
        let body_start = offset + w.skeleton.len();
        body_starts.push(body_start);
        starts.push(((offset + w.insert) as u32, fragments.len() as u32));
        let first = fragments.len() as u32;
        let selector = fragment_names.add(&format!("P-//*[@aid='{}']", base32(first_aids[number], 0)));
        let mut cuts = vec![0];
        while *cuts.last().unwrap() < w.body.len() {
            let start = *cuts.last().unwrap();
            let end = char_boundary(&w.body, start, CHUNK);
            fragments.push(IndexEntry {
                label: format!("{:010}", offset + w.insert + start),
                control: 0b1111,
                values: vec![selector, number as u32, fragments.len() as u32, start as u32, (end - start) as u32],
            });
            cuts.push(end);
        }
        let mut names = FxHashMap::default();
        let mut cut = 0;
        for a in &w.anchors {
            while cuts[cut + 1] <= a.start {
                cut += 1;
            }
            // A tag cut in two by a fragment border is not a target.
            if a.end <= cuts[cut + 1] {
                names.insert(a.name.as_str(), (first + cut as u32, (a.start - cuts[cut]) as u32));
            }
        }
        names.insert("", (first, 0));
        targets.push(names);
        let chunks = cuts.len() as u32 - 1;
        let (at, length) = (offset as u32, w.skeleton.len() as u32);
        skeletons.push(IndexEntry { label: format!("SKEL{number:010}"), control: 0b1010, values: vec![chunks, chunks, at, length, at, length] });
        offset = body_start + w.body.len();
    }
    if fragments.len() > 32usize.pow(4) {
        return Err("unsupported: too many fragments".into());
    }

    // Links, then pages.
    let unresolved: usize = written.iter().map(|w| w.unresolved).sum();
    let mut patches: Vec<Vec<(usize, String)>> = written
        .par_iter()
        .map(|w| {
            w.links
                .iter()
                .map(|l| {
                    let names = &targets[l.chapter];
                    let (fid, at) = names.get(l.fragment.as_str()).or_else(|| names.get("")).copied().unwrap_or_default();
                    (l.at, format!("{}:off:{}", base32(fid, 4), base32(at, 10)))
                })
                .collect()
        })
        .collect();
    drop(targets);
    let mut page_offsets: Vec<u32> = Vec::with_capacity(book.pages.len());
    if !book.pages.is_empty() {
        let ids: Vec<FxHashMap<&str, usize>> = written
            .par_iter()
            .zip(&body_starts)
            .map(|(w, start)| {
                let mut ids = FxHashMap::default();
                w.anchors.iter().filter(|a| a.is_id).for_each(|a| {
                    ids.entry(a.name.as_str()).or_insert(start + a.start);
                });
                ids
            })
            .collect();
        for page in &book.pages {
            let chapter = paths[&normalize_path(&page.href).to_lowercase()];
            let at = ids[chapter].get(page.anchor.as_str()).copied().unwrap_or(body_starts[chapter]) as u32;
            page_offsets.push(at.max(page_offsets.last().copied().unwrap_or(0)));
        }
    }
    for (w, patches) in written.iter_mut().zip(patches.iter_mut()) {
        for (at, value) in patches.drain(..) {
            w.body[at + 15..at + 15 + value.len()].copy_from_slice(value.as_bytes());
        }
    }
    if unresolved > 0 {
        warnings.push(format!("{unresolved} references to files outside the book"));
    }

    // Stylesheet flow.
    let sheets: Vec<(&Resource, String)> = book
        .resources
        .iter()
        .filter(|r| r.media_type.eq_ignore_ascii_case("text/css"))
        .map(|r| (r, String::from_utf8_lossy(&r.data).trim_start_matches('\u{feff}').to_string()))
        .collect();
    let by_path: FxHashMap<String, &String> = sheets.iter().map(|(r, css)| (normalize_path(&r.href).to_lowercase(), css)).collect();
    let mut css = vec![crate::css::DEFAULT_CSS.to_string()];
    css.par_extend(sheets.par_iter().map(|(r, text)| {
        crate::css::sanitize(
            text,
            &crate::css::Options {
                import: &|href| by_path.get(&resolve_href(&r.href, href).to_lowercase()).map(|s| s.to_string()),
                url: &|href| {
                    let (n, mime) = embeds.get(&resolve_href(&r.href, href).to_lowercase())?;
                    Some(format!("kindle:embed:{}?mime={mime}", base32(*n, 4)))
                },
            },
        )
    }));
    css.retain(|s| !s.is_empty());
    if written.iter().any(|w| memchr::memmem::find(&w.body[..w.body.len().min(200)], b"class=\"chapter page\"").is_some()) {
        css.push("section.page { margin: 0; padding: 0; text-align: center; page-break-after: always; }\nimg.page-image { display: block; width: auto; height: auto; max-width: 100%; max-height: 100%; margin: 0 auto; }".into());
    }
    let css = crate::css::relative_font_sizes(&css.join("\n"));

    let mut text = Vec::with_capacity(total + css.len());
    for w in written {
        text.extend_from_slice(&w.skeleton);
        text.extend_from_slice(&w.body);
    }
    let html_length = text.len();
    text.extend_from_slice(css.as_bytes());
    if text.len() > u32::MAX as usize {
        return Err("unsupported: text too large".into());
    }

    // Text records.
    let mut ranges = Vec::with_capacity(text.len() / RECORD + 1);
    let mut at = 0;
    while at < text.len() {
        let end = char_boundary(&text, at, RECORD);
        ranges.push(at..end);
        at = end;
    }
    let entries = contents(&book, &starts, html_length as u32);
    let trailing = tbs(&entries, &ranges);
    let compressed: Vec<Vec<u8>> = ranges
        .par_iter()
        .zip(&trailing)
        .map_init(Compressor::new, |c, (range, tbs)| {
            let mut out = Vec::with_capacity(range.len() * 2 / 3);
            c.compress(&text[range.clone()], &mut out);
            if !verify(&out, &text[range.clone()]) {
                return Err("internal error: a text record does not decompress");
            }
            out.push(0);
            out.extend_from_slice(tbs);
            let size = tbs.len() + 1;
            if size < 0x80 { out.push(size as u8 | 0x80) } else { out.extend_from_slice(&[0x80 | ((size + 1) >> 7) as u8, ((size + 1) & 0x7f) as u8]) }
            Ok(out)
        })
        .collect::<Result<_, _>>()?;

    // Indexes.
    let width = format!("{:x}", entries.len() - 1).len().max(2);
    let mut titles = Cncx::default();
    let ncx: Vec<IndexEntry> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut values = vec![e.start, e.length, titles.add(&e.title), e.depth as u32];
            let mut control = 0b1000_1111;
            if let Some(parent) = e.parent {
                control |= 0x10;
                values.push(parent as u32);
            }
            if let Some((first, last)) = e.children {
                control |= 0x60;
                values.extend([first as u32, last as u32]);
            }
            values.extend([e.fid, 0]);
            IndexEntry { label: format!("{i:0width$X}"), control, values }
        })
        .collect();
    let fragment_names = fragment_names.finish();
    let titles = titles.finish();
    let fragment_index = index(&[[2, 1, 1], [3, 1, 2], [4, 1, 4], [6, 2, 8]], &fragments, fragment_names.len());
    let skeleton_index = index(&[[1, 1, 3], [6, 2, 12]], &skeletons, 0);
    let ncx_index = index(&[[1, 1, 1], [2, 1, 2], [3, 1, 4], [4, 1, 8], [21, 1, 16], [22, 1, 32], [23, 1, 64], [6, 2, 128]], &ncx, titles.len());

    // Record numbers.
    let text_bytes: usize = compressed.iter().map(Vec::len).sum();
    let padding = vec![0u8; (4 - text_bytes % 4) % 4];
    let fragment_at = compressed.len() + 1 + !padding.is_empty() as usize;
    let skeleton_at = fragment_at + fragment_index.len() + fragment_names.len();
    let ncx_at = skeleton_at + skeleton_index.len();
    let resource_at = ncx_at + ncx_index.len() + titles.len();
    let fdst_at = resource_at + records.len();
    let count = fdst_at + 5;
    if count > u16::MAX as usize {
        return Err("unsupported: too many records".into());
    }

    let mut fdst = b"FDST".to_vec();
    [12, 2, 0, html_length as u32, html_length as u32, text.len() as u32].iter().for_each(|v| fdst.extend_from_slice(&v.to_be_bytes()));
    let mut fcis = b"FCIS".to_vec();
    [20, 16, 2, 0, text.len() as u32, 0, 40, 0, 40, 8, 0x10001, 0].iter().for_each(|v: &u32| fcis.extend_from_slice(&v.to_be_bytes()));
    let datp = b"DATP\0\0\0\x0d\x01\x04\0\x04\x02\0\0\x06\x19\0\0\0\0\0\0\x01\x6d\x02\x46\x02\x66\0\0\0";
    let flis = b"FLIS\0\0\0\x08\0\x41\0\0\0\0\0\0\xff\xff\xff\xff\0\x01\0\x03\0\0\0\x03\0\0\0\x01\xff\xff\xff\xff";

    let raw_css: String = sheets.iter().map(|s| s.1.as_str()).collect::<Vec<_>>().join("\n");
    let exth = exth(&book, records.len(), cover, thumbnail, &raw_css, records.len() > images);
    let title = &book.metadata.title;
    let mut zero = vec![0u8; 280];
    zero[1] = 2;
    put32(&mut zero, 4, text.len() as u32);
    zero[8..10].copy_from_slice(&(compressed.len() as u16).to_be_bytes());
    zero[10..12].copy_from_slice(&(RECORD as u16).to_be_bytes());
    zero[16..20].copy_from_slice(b"MOBI");
    for at in (24..64).step_by(4).chain([148, 152, 208, 216, 220, 240, 244, 248, 256]) {
        put32(&mut zero, 16 + at, NULL);
    }
    let name_at = 280 + exth.len();
    let uid = hash_id(&format!("{title}:{}:kf8", book.metadata.authors.join(" & ")));
    for (at, value) in [
        (4, 264),
        (8, 2),
        (12, 65001),
        (16, uid),
        (20, 8),
        (64, fragment_at as u32),
        (68, name_at as u32),
        (72, title.len() as u32),
        (76, locale(&book.metadata.language)),
        (88, 8),
        (92, if records.is_empty() { NULL } else { resource_at as u32 }),
        (112, 0x50),
        (176, fdst_at as u32),
        (180, 2),
        (184, fdst_at as u32 + 3),
        (188, 1),
        (192, fdst_at as u32 + 2),
        (196, 1),
        (224, 3),
        (228, ncx_at as u32),
        (232, fragment_at as u32),
        (236, skeleton_at as u32),
    ] {
        put32(&mut zero, 16 + at, value);
    }
    zero.extend_from_slice(&exth);
    zero.extend_from_slice(title.as_bytes());
    zero.extend_from_slice(&[0, 0]);
    pad4(&mut zero);

    // The PalmDB file.
    let mut all: Vec<&[u8]> = Vec::with_capacity(count);
    all.push(&zero);
    all.extend(compressed.iter().map(Vec::as_slice));
    if !padding.is_empty() {
        all.push(&padding);
    }
    for group in [&fragment_index, &fragment_names, &skeleton_index, &ncx_index, &titles] {
        all.extend(group.iter().map(Vec::as_slice));
    }
    all.extend(records.iter().map(|r| &**r));
    all.extend([&fdst[..], datp, flis, &fcis, b"\xe9\x8e\x0d\x0a"]);
    assert_eq!(all.len(), count);
    let mut name: String = title.chars().map(|c| if c < ' ' { ' ' } else { c }).collect::<String>().trim().to_string();
    while name.len() > 31 {
        name.pop();
    }
    let mut file = Vec::with_capacity(80 + count * 8 + all.iter().map(|r| r.len()).sum::<usize>());
    file.extend_from_slice(name.as_bytes());
    file.resize(80 + count * 8, 0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32).wrapping_add(2082844800);
    put32(&mut file, 36, now);
    put32(&mut file, 40, now);
    file[60..68].copy_from_slice(b"BOOKMOBI");
    put32(&mut file, 68, hash_id(title));
    file[76..78].copy_from_slice(&(count as u16).to_be_bytes());
    for (i, record) in all.iter().enumerate() {
        let at = file.len() as u32;
        put32(&mut file, 78 + i * 8, at);
        put32(&mut file, 82 + i * 8, i as u32 + 1);
        file.extend_from_slice(record);
    }
    let asin = if book.metadata.asin.is_empty() { &book.metadata.identifier } else { &book.metadata.asin };
    let apnx = (!page_offsets.is_empty()).then(|| apnx(asin, &name, &page_offsets, &book));
    Ok(Output { azw3: file, apnx, warnings })
}

/// End of a piece of at most `max` bytes that does not cut a character.
fn char_boundary(b: &[u8], start: usize, max: usize) -> usize {
    let mut end = start + max;
    if end >= b.len() {
        return b.len();
    }
    while b[end] & 0xc0 == 0x80 {
        end -= 1;
    }
    end
}

fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.encode_utf16() {
        match c {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            0x20..=0x7e => out.push(c as u8 as char),
            _ => out.push_str(&format!("\\u{c:04x}")),
        }
    }
    out.push('"');
    out
}

fn roman(label: &str) -> Option<u32> {
    let digits: Vec<u32> = label.to_lowercase().chars().map(|c| [('i', 1), ('v', 5), ('x', 10), ('l', 50), ('c', 100), ('d', 500), ('m', 1000)].iter().find(|d| d.0 == c).map(|d| d.1)).collect::<Option<_>>()?;
    let value = digits.iter().enumerate().fold(0i64, |sum, (i, &d)| if digits.get(i + 1).is_some_and(|&n| n > d) { sum - d as i64 } else { sum + d as i64 });
    (value > 0).then_some(value as u32)
}

fn apnx(asin: &str, acr: &str, offsets: &[u32], book: &Book) -> Vec<u8> {
    // Runs of consecutive numbers: (first page, style, first value, labels).
    let mut groups: Vec<(usize, char, u32, u32, Vec<String>)> = Vec::new();
    for (i, page) in book.pages.iter().enumerate() {
        let label = page.label.trim();
        let (style, value) = match label.parse::<u32>() {
            Ok(n) if label.bytes().all(|b| b.is_ascii_digit()) => ('a', n),
            _ => roman(label).map_or(('c', 0), |n| ('r', n)),
        };
        match groups.last_mut() {
            Some(g) if g.1 == style && (style == 'c' || g.2 + g.3 == value) => {
                g.3 += 1;
                g.4.push(label.into());
            }
            _ => groups.push((i + 1, style, value, 1, vec![label.into()])),
        }
    }
    let map: Vec<String> = groups
        .iter()
        .map(|(start, style, first, _, labels)| {
            let value = if *style == 'c' { labels.iter().map(|l| l.replace(['|', ',', '(', ')'], "")).collect::<Vec<_>>().join("|") } else { first.to_string() };
            format!("({start},{style},{value})")
        })
        .collect();
    let guid = hash_id(&format!("{asin}{acr}{}", offsets.len()));
    let content = format!(
        "{{\"contentGuid\":\"{guid:08x}\",\"asin\":{},\"cdeType\":\"EBOK\",\"format\":\"MOBI_8\",\"fileRevisionId\":\"1\",\"acr\":{}}}",
        json(asin),
        json(acr)
    );
    let pages = format!("{{\"asin\":{},\"pageMap\":{}}}", json(asin), json(&map.join(",")));
    let mut out = Vec::new();
    for v in [65537, 12 + content.len() as u32, content.len() as u32] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(content.as_bytes());
    for v in [1, pages.len() as u16, offsets.len() as u16, 32] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(pages.as_bytes());
    offsets.iter().for_each(|o| out.extend_from_slice(&o.to_be_bytes()));
    out
}
