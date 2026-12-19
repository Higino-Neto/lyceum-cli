//! Strict XML parser writing one flat token list per document.
//!
//! Tokens point into the source, so a chapter costs little more than its own
//! bytes. With `sanitize`, active content and legacy markup go during the
//! parse, and every later pass walks the same tokens.
use crate::text::{decode_entities, trim};
use memchr::{memchr, memchr2, memmem};
use std::borrow::Cow;

pub const XHTML: u16 = 1;
pub const XML: u16 = 3;
pub const XMLNS: u16 = 4;

pub const NAMESPACES: [&str; 7] = [
    "",
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/XML/1998/namespace",
    "http://www.w3.org/2000/xmlns/",
    "http://www.idpf.org/2007/ops",
    "http://www.w3.org/1999/xlink",
];

/// A range of `Doc::src`, or of `Doc::extra` when the high bit is set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span(pub u32, pub u32);
const EXTRA: u32 = 1 << 31;

#[derive(Clone, Copy, Debug)]
pub struct Attr {
    pub name: Span,
    /// Length of the prefix, without the colon.
    pub prefix: u16,
    pub ns: u16,
    pub value: Span,
}

#[derive(Clone, Copy, Debug)]
pub struct Element {
    pub name: Span,
    pub prefix: u16,
    pub ns: u16,
    pub attrs: u32,
    pub attr_count: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum Tok {
    Open(Element),
    Close,
    Text(Span),
    Cdata(Span),
    Comment(Span),
    Pi(Span),
    /// Removed by a later pass.
    Dead,
    /// An `<svg>` wrapper around one image, written as `<img>`.
    Image(Span),
}

#[derive(Default)]
pub struct Doc {
    pub src: String,
    pub extra: String,
    pub toks: Vec<Tok>,
    pub attrs: Vec<Attr>,
    pub namespaces: Vec<String>,
    /// Words in the source body, removed elements included, and words kept.
    pub words_in: usize,
    pub words_out: usize,
}

const ACTIVE: [&str; 13] = ["script", "form", "object", "embed", "iframe", "video", "audio", "source", "track", "input", "button", "select", "textarea"];

const VOID: [&str; 14] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

struct Frame {
    name: Span,
    ns_mark: usize,
    removed: bool,
    raw_text: bool,
}

impl Doc {
    pub fn s(&self, span: Span) -> &str {
        let (start, end) = ((span.0 & !EXTRA) as usize, (span.1 & !EXTRA) as usize);
        if span.0 & EXTRA != 0 { &self.extra[start..end] } else { &self.src[start..end] }
    }

    pub fn store(&mut self, s: &str) -> Span {
        let start = self.extra.len() as u32;
        self.extra.push_str(s);
        Span(start | EXTRA, self.extra.len() as u32 | EXTRA)
    }

    fn span(&self, start: usize, end: usize) -> Span {
        Span(start as u32, end as u32)
    }

    pub fn local(&self, e: &Element) -> &str {
        let name = self.s(e.name);
        if e.prefix == 0 { name } else { &name[e.prefix as usize + 1..] }
    }

    pub fn attrs(&self, e: &Element) -> &[Attr] {
        &self.attrs[e.attrs as usize..(e.attrs + e.attr_count) as usize]
    }

    pub fn attr(&self, e: &Element, name: &str) -> Option<&str> {
        self.attrs(e).iter().find(|a| self.s(a.name) == name).map(|a| self.s(a.value))
    }

    fn ns_id(&mut self, uri: &str) -> u16 {
        if let Some(i) = self.namespaces.iter().position(|n| n == uri) {
            return i as u16;
        }
        self.namespaces.push(uri.to_string());
        self.namespaces.len() as u16 - 1
    }

    /// Index after the element opened at `open`.
    pub fn end_of(&self, open: usize) -> usize {
        let mut depth = 0;
        for (i, tok) in self.toks[open..].iter().enumerate() {
            match tok {
                Tok::Open(_) => depth += 1,
                Tok::Close => {
                    depth -= 1;
                    if depth == 0 {
                        return open + i + 1;
                    }
                }
                _ => {}
            }
        }
        self.toks.len()
    }

    pub fn text_of(&self, open: usize) -> String {
        self.toks[open..self.end_of(open)]
            .iter()
            .filter_map(|t| match t {
                Tok::Text(s) | Tok::Cdata(s) => Some(self.s(*s)),
                _ => None,
            })
            .collect()
    }

    /// Open tokens below `parent` (or of the document), direct children only when asked.
    pub fn children<'a>(&'a self, parent: usize, direct: bool) -> impl Iterator<Item = (usize, &'a Element)> + 'a {
        let end = self.end_of(parent);
        let mut depth = 0;
        (parent..end).filter_map(move |i| match &self.toks[i] {
            Tok::Open(e) => {
                depth += 1;
                (depth == 2 || (!direct && depth > 2)).then_some((i, e))
            }
            Tok::Close => {
                depth -= 1;
                None
            }
            _ => None,
        })
    }

    pub fn find(&self, parent: usize, local: &str, direct: bool) -> Option<(usize, &Element)> {
        self.children(parent, direct).find(|(_, e)| self.local(e) == local)
    }

    pub fn parse(source: String, sanitize: bool) -> Result<Doc, String> {
        Self::read(&mut clean_source(source), sanitize, false)
    }

    /// A content document, sanitised. Files that are XHTML but for unclosed
    /// void tags, bare ampersands or unquoted attributes are read as HTML does.
    pub fn parse_chapter(source: String) -> Result<Doc, String> {
        let mut source = clean_source(source);
        Self::read(&mut source, true, false).or_else(|e| Self::read(&mut source, true, true).map_err(|_| e))
    }

    fn read(source: &mut String, sanitize: bool, lenient: bool) -> Result<Doc, String> {
        if source.len() > 1 << 30 {
            return Err("document too large".into());
        }
        let mut doc = Doc { namespaces: NAMESPACES.map(String::from).to_vec(), ..Doc::default() };
        doc.toks.reserve(source.len() / 40);
        // The parser reads `source` while it appends to `doc`; it moves in at the end.
        Parser { src: source, doc: &mut doc, stack: Vec::new(), scope: Vec::new(), removed: 0, sanitize, in_body: false, lenient, late_body: false }.run()?;
        doc.src = std::mem::take(source);
        Ok(doc)
    }
}

/// Line ends as XML reads them, and no characters it forbids.
fn clean_source(source: String) -> String {
    let source = match source.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => source,
    };
    let b = source.as_bytes();
    let dirty = b.iter().fold(false, |bad, &c| bad | ((c < 0x20) & (c != b'\n') & (c != b'\t')))
        || memmem::find(b, b"\xef\xbf\xbe").is_some()
        || memmem::find(b, b"\xef\xbf\xbf").is_some();
    if !dirty {
        return source;
    }
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(c),
            c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

struct Parser<'s, 'd> {
    src: &'s str,
    doc: &'d mut Doc,
    stack: Vec<Frame>,
    /// Declared prefixes in scope, innermost last.
    scope: Vec<(&'s str, u16)>,
    removed: usize,
    sanitize: bool,
    in_body: bool,
    lenient: bool,
    /// Between `</body>` and `</html>` of a lenient parse, where space still goes in the body.
    late_body: bool,
}

#[inline]
fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b >= 0x80 || matches!(b, b'_' | b':' | b'-' | b'.')
}
#[inline]
fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\t')
}

impl<'s> Parser<'s, '_> {
    /// Text of a span while the source is still owned by the caller.
    fn get(&self, span: Span) -> &str {
        if span.0 & EXTRA != 0 { self.doc.s(span) } else { &self.src[span.0 as usize..span.1 as usize] }
    }

    fn run(mut self) -> Result<(), String> {
        let src = self.src;
        let b = src.as_bytes();
        let mut i = 0;
        let mut root_seen = false;
        while i < b.len() {
            if b[i] != b'<' {
                let end = memchr(b'<', &b[i..]).map_or(b.len(), |n| n + i);
                if self.stack.is_empty() {
                    if !b[i..end].iter().all(|&c| is_ws(c)) {
                        return Err("text outside the root element".into());
                    }
                } else {
                    self.text(i, end)?;
                }
                i = end;
                continue;
            }
            let rest = &b[i..];
            let find = |from: usize, mark: &[u8]| memmem::find(&b[from..], mark).map(|n| n + from).ok_or("unclosed markup");
            if rest.starts_with(b"<!--") {
                let end = find(i + 4, b"-->")?;
                if !self.stack.is_empty() && self.removed == 0 {
                    let span = self.doc.span(i + 4, end);
                    self.doc.toks.push(Tok::Comment(span));
                }
                i = end + 3;
            } else if rest.starts_with(b"<![CDATA[") {
                let end = find(i + 9, b"]]>")?;
                if self.stack.is_empty() {
                    return Err("CDATA outside the root element".into());
                }
                if self.removed == 0 {
                    let span = self.doc.span(i + 9, end);
                    self.doc.toks.push(Tok::Cdata(span));
                }
                self.count(&src[i + 9..end]);
                i = end + 3;
            } else if rest.starts_with(b"<?") {
                let end = find(i + 2, b"?>")?;
                if !self.stack.is_empty() && self.removed == 0 {
                    let span = self.doc.span(i + 2, end);
                    self.doc.toks.push(Tok::Pi(span));
                }
                i = end + 2;
            } else if rest.starts_with(b"<!") {
                if root_seen {
                    return Err("doctype after the root element".into());
                }
                let close = memchr(b'>', rest).ok_or("unclosed doctype")?;
                i += match memchr(b'[', &rest[..close]) {
                    Some(open) => {
                        let subset = memchr(b']', &rest[open..]).ok_or("unclosed doctype")? + open;
                        memchr(b'>', &rest[subset..]).ok_or("unclosed doctype")? + subset + 1
                    }
                    None => close + 1,
                };
            } else if rest.starts_with(b"</") {
                let end = memchr(b'>', rest).ok_or("unclosed tag")? + i;
                if self.lenient && self.stack.len() == 2 && src[i + 2..end].trim_end() == "body" && !self.late_body {
                    self.late_body = true;
                    i = end + 1;
                    continue;
                }
                if std::mem::take(&mut self.late_body) {
                    let frame = self.stack.pop().unwrap();
                    self.close(frame);
                }
                let frame = self.stack.pop().ok_or("unexpected close tag")?;
                if self.get(frame.name) != src[i + 2..end].trim_end_matches([' ', '\n', '\t']) {
                    return Err(format!("unexpected close tag </{}>", &src[i + 2..end]));
                }
                self.close(frame);
                i = end + 1;
            } else {
                if self.stack.is_empty() && std::mem::replace(&mut root_seen, true) {
                    return Err("more than one root element".into());
                }
                i = self.open(i)?;
            }
        }
        if !self.stack.is_empty() || !root_seen {
            return Err("unclosed element".into());
        }
        Ok(())
    }

    fn count(&mut self, text: &str) {
        if self.sanitize && self.in_body && !self.stack.last().is_some_and(|f| f.raw_text) {
            let words = crate::text::count_words(text);
            self.doc.words_in += words;
            if self.removed == 0 {
                self.doc.words_out += words;
            }
        }
    }

    fn text(&mut self, start: usize, end: usize) -> Result<(), String> {
        let src = self.src;
        let decoded = decode_entities(&src[start..end], !self.lenient)?;
        self.count(&decoded);
        if self.removed > 0 {
            return Ok(());
        }
        let last = self.doc.toks.last().copied();
        let span = match (last, decoded) {
            // Text on both sides of a removed element is one node once written.
            (Some(Tok::Text(before)), text) => {
                let joined = format!("{}{}", self.get(before), text);
                self.doc.toks.pop();
                self.doc.store(&joined)
            }
            (_, Cow::Borrowed(_)) => self.doc.span(start, end),
            (_, Cow::Owned(text)) => self.doc.store(&text),
        };
        self.doc.toks.push(Tok::Text(span));
        Ok(())
    }

    fn close(&mut self, frame: Frame) {
        self.scope.truncate(frame.ns_mark);
        if frame.removed {
            self.removed -= 1;
        } else {
            self.doc.toks.push(Tok::Close);
        }
        if self.stack.len() == 1 {
            self.in_body = false;
        }
    }

    fn open(&mut self, at: usize) -> Result<usize, String> {
        let src = self.src;
        let b = src.as_bytes();
        let byte = |i: usize| b.get(i).copied().ok_or("unclosed tag");
        let name_end = |mut i: usize| {
            while i < b.len() && is_name_byte(b[i]) {
                i += 1;
            }
            i
        };
        let mut i = name_end(at + 1);
        if i == at + 1 || matches!(b[at + 1], b'-' | b'.' | b'0'..=b'9' | b':') {
            return Err("bad tag name".into());
        }
        let name = &src[at + 1..i];
        let first = self.doc.attrs.len();
        let ns_mark = self.scope.len();
        let mut empty;
        loop {
            let before = i;
            while is_ws(byte(i)?) {
                i += 1;
            }
            match b[i] {
                b'>' => {
                    empty = false;
                    i += 1;
                    break;
                }
                b'/' if byte(i + 1)? == b'>' => {
                    empty = true;
                    i += 2;
                    break;
                }
                _ => {}
            }
            let end = name_end(i);
            if before == i || end == i {
                return Err(format!("bad attribute in <{name}>"));
            }
            let attr = (i, end);
            i = end;
            while is_ws(byte(i)?) {
                i += 1;
            }
            let mut start = end;
            let mut close = end;
            if b[i] == b'=' {
                i += 1;
                while is_ws(byte(i)?) {
                    i += 1;
                }
                let quote = b[i];
                if quote == b'"' || quote == b'\'' {
                    start = i + 1;
                    close = memchr2(quote, b'<', &b[start..]).ok_or("unclosed attribute")? + start;
                    if b[close] == b'<' {
                        return Err("< in an attribute".into());
                    }
                    i = close + 1;
                } else if self.lenient {
                    start = i;
                    close = start + b[start..].iter().position(|&c| is_ws(c) || c == b'>').ok_or("unclosed tag")?;
                    i = close;
                } else {
                    return Err(format!("unquoted attribute in <{name}>"));
                }
            } else if self.lenient {
                i = end;
            } else {
                return Err(format!("attribute without value in <{name}>"));
            }
            let raw = &src[start..close];
            // Literal line ends and tabs in attributes read as spaces.
            let value = if memchr2(b'\n', b'\t', raw.as_bytes()).is_some() {
                let spaced = raw.replace(['\n', '\t'], " ");
                let text = decode_entities(&spaced, !self.lenient)?.into_owned();
                self.doc.store(&text)
            } else {
                match decode_entities(raw, !self.lenient)? {
                    Cow::Borrowed(_) => self.doc.span(start, close),
                    Cow::Owned(text) => self.doc.store(&text),
                }
            };
            let qname = &src[attr.0..attr.1];
            let prefix = qname.find(':').unwrap_or(0) as u16;
            let mut ns = 0;
            if qname == "xmlns" || qname.starts_with("xmlns:") {
                ns = XMLNS;
                let uri = self.get(value).to_string();
                let id = self.doc.ns_id(&uri);
                self.scope.push((if prefix == 0 { "" } else { &qname[6..] }, id));
            }
            let span = self.doc.span(attr.0, attr.1);
            if self.doc.attrs[first..].iter().any(|a| &src[a.name.0 as usize..a.name.1 as usize] == qname) {
                return Err(format!("duplicate attribute {qname}"));
            }
            self.doc.attrs.push(Attr { name: span, prefix, ns, value });
        }

        empty |= self.lenient && VOID.contains(&name);

        let lookup = |scope: &[(&str, u16)], prefix: &str| {
            if prefix == "xml" {
                return Some(XML);
            }
            scope.iter().rev().find(|(p, _)| *p == prefix).map(|(_, ns)| *ns)
        };
        for a in &mut self.doc.attrs[first..] {
            if a.prefix > 0 && a.ns != XMLNS {
                let start = a.name.0 as usize;
                a.ns = lookup(&self.scope, &src[start..start + a.prefix as usize]).ok_or("unbound namespace prefix")?;
            }
        }
        let prefix = name.find(':').unwrap_or(0);
        let ns = match lookup(&self.scope, &name[..prefix]) {
            Some(ns) => ns,
            None if prefix == 0 => 0,
            None => return Err("unbound namespace prefix".into()),
        };
        let span = self.doc.span(at + 1, at + 1 + name.len());
        let local = if prefix == 0 { name } else { &name[prefix + 1..] };
        let depth = self.stack.len();
        if depth == 1 && local == "body" {
            self.in_body = true;
        }
        let drop = self.removed > 0 || (self.sanitize && self.sanitize_tag(local, ns, first));
        if drop {
            self.doc.attrs.truncate(first);
            self.removed += 1;
        } else {
            let attr_count = (self.doc.attrs.len() - first) as u32;
            self.doc.toks.push(Tok::Open(Element { name: span, prefix: prefix as u16, ns, attrs: first as u32, attr_count }));
        }
        let frame = Frame { name: span, ns_mark, removed: drop, raw_text: local == "script" || local == "style" };
        self.stack.push(frame);
        if empty {
            let frame = self.stack.pop().unwrap();
            self.close(frame);
        }
        Ok(i)
    }

    fn value(&self, first: usize, name: &str) -> Option<&str> {
        self.doc.attrs[first..].iter().find(|a| self.get(a.name) == name).map(|a| self.get(a.value))
    }

    fn remove(&mut self, first: usize, name: &str) -> Option<String> {
        let index = self.doc.attrs[first..].iter().position(|a| self.get(a.name) == name)? + first;
        let value = self.get(self.doc.attrs[index].value).to_string();
        self.doc.attrs.remove(index);
        Some(value)
    }

    fn set(&mut self, first: usize, name: &str, value: &str) {
        let value = self.doc.store(value);
        match self.doc.attrs[first..].iter().position(|a| self.get(a.name) == name) {
            Some(i) => self.doc.attrs[first + i].value = value,
            None => {
                let name = self.doc.store(name);
                self.doc.attrs.push(Attr { name, prefix: 0, ns: 0, value });
            }
        }
    }

    /// Removes active content and presentational markup EPUB 3 dropped; true removes the element.
    fn sanitize_tag(&mut self, local: &str, ns: u16, first: usize) -> bool {
        let lower;
        let tag = if local.bytes().any(|b| b.is_ascii_uppercase()) {
            lower = local.to_ascii_lowercase();
            lower.as_str()
        } else {
            local
        };
        if ACTIVE.contains(&tag) {
            return true;
        }
        let mut i = first;
        while i < self.doc.attrs.len() {
            let name = self.get(self.doc.attrs[i].name).as_bytes();
            if name.len() > 2 && name[..2].eq_ignore_ascii_case(b"on") {
                self.doc.attrs.remove(i);
            } else {
                i += 1;
            }
        }
        if ns != XHTML || self.doc.attrs.len() == first {
            return false;
        }
        if tag == "meta" {
            if self.value(first, "http-equiv").is_some_and(|v| !trim(v).eq_ignore_ascii_case("content-security-policy")) {
                return true;
            }
            if self.value(first, "charset").is_some() {
                self.set(first, "charset", "utf-8");
            }
            return false;
        }
        if matches!(tag, "link" | "a") {
            self.remove(first, "charset");
        }
        let mut styles: Vec<String> = Vec::new();
        if matches!(tag, "img" | "canvas") {
            for name in ["width", "height"] {
                let Some(value) = self.value(first, name).map(|v| trim(v).to_string()) else { continue };
                if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                self.remove(first, name);
                match pixel_size(&value) {
                    Some(size) => self.set(first, name, size),
                    None if !value.is_empty() => styles.push(format!("{name}: {value}")),
                    None => {}
                }
            }
        }
        for &(name, property) in legacy_attributes(tag) {
            let Some(value) = self.remove(first, name) else { continue };
            let value = trim(&value);
            if property.is_empty() || value.is_empty() {
                continue;
            }
            let number = is_number(value) && !property.contains("color");
            styles.push(format!("{property}: {value}{}", if number { "px" } else { "" }));
        }
        if tag == "table" {
            if let Some(border) = self.value(first, "border").map(String::from).filter(|b| !b.is_empty() && b != "1") {
                self.remove(first, "border");
                if border != "0" && border.bytes().all(|b| b.is_ascii_digit()) {
                    styles.push(format!("border: {border}px solid"));
                }
            }
        }
        if !styles.is_empty() {
            let mut style = styles.join("; ");
            style.push(';');
            if let Some(existing) = self.value(first, "style") {
                let existing = trim(existing);
                style.push(' ');
                style.push_str(existing);
                if !existing.ends_with(';') {
                    style.push(';');
                }
            }
            self.set(first, "style", &style);
        }
        false
    }
}

fn is_number(v: &str) -> bool {
    let (int, frac) = v.split_once('.').unwrap_or((v, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(int) && digits(frac)
}

/// "12.5px" -> "12"; None for other units.
fn pixel_size(v: &str) -> Option<&str> {
    let number = if v.to_ascii_lowercase().ends_with("px") { trim(&v[..v.len() - 2]) } else { v };
    is_number(number).then(|| number.split('.').next().unwrap())
}

fn legacy_attributes(tag: &str) -> &'static [(&'static str, &'static str)] {
    const CELL: &[(&str, &str)] = &[("valign", "vertical-align"), ("width", "width"), ("height", "height"), ("align", "text-align"), ("bgcolor", "background-color"), ("nowrap", "")];
    match tag {
        "table" => &[("cellpadding", ""), ("cellspacing", "border-spacing"), ("width", "width"), ("height", "height"), ("align", ""), ("bgcolor", "background-color")],
        "td" | "th" => CELL,
        "tr" => &[("valign", "vertical-align"), ("align", "text-align"), ("bgcolor", "background-color")],
        "col" | "colgroup" => &[("width", "width"), ("valign", "vertical-align"), ("align", "text-align")],
        "thead" | "tbody" | "tfoot" => &[("valign", "vertical-align"), ("align", "text-align")],
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => &[("align", "text-align")],
        "hr" => &[("width", "width"), ("size", "height"), ("noshade", ""), ("align", "")],
        "body" => &[("bgcolor", "background-color"), ("text", "color"), ("link", ""), ("vlink", ""), ("alink", "")],
        "br" => &[("clear", "clear")],
        _ => &[],
    }
}
