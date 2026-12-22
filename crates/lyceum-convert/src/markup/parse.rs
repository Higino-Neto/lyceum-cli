//! Strict XML parser that writes straight into a [`Document`].
//!
//! Content documents are sanitised while they are parsed. Being strict keeps it
//! fast and simple: whatever it refuses goes to the HTML parser in `repair`.
use super::repair;
use super::sanitize::{self, Tag, Verdict};
use crate::book::{Attribute, Document, Element, Namespace, Node, Span, Text};
use crate::util::text::{collapse, decode_references, is_xml_char};
use memchr::{memchr, memchr2, memmem};
use std::borrow::Cow;

/// Browsers stop nesting here too.
pub(super) const MAX_DEPTH: usize = 512;

/// Offsets are 31 bits.
const MAX_SOURCE: usize = 1 << 30;

type Malformed = &'static str;

/// A content document and what its `<head>` said.
pub(crate) struct Content {
    pub document: Document,
    pub title: String,
    pub styles: Vec<RawStyle>,
    pub viewport: Option<String>,
    /// Elements taken out, by name.
    pub removed: Vec<(String, usize)>,
    pub repaired: bool,
}

pub(crate) enum RawStyle {
    /// An href as written in the document.
    Link(String),
    Embedded(String),
}

#[derive(Default)]
struct Harvest {
    title: String,
    styles: Vec<RawStyle>,
    viewport: Option<String>,
    removed: Vec<(String, usize)>,
    mended: bool,
}

/// Parses a package file. Names lose their prefix. A bare `&`, the usual
/// mistake in titles, is forgiven.
pub(crate) fn parse_xml(source: &str) -> Result<Document, Malformed> {
    let source = clean(source.into());
    let result = run(source.clone(), None).or_else(|error| {
        let escaped = escape_ampersands(&source);
        if escaped == source {
            Err(error)
        } else {
            run(escaped, None)
        }
    });
    result.map(|r| r.0)
}

fn escape_ampersands(source: &str) -> String {
    let mut parts = source.split('&');
    let mut out = parts.next().unwrap_or("").to_owned();
    for part in parts {
        let name = part.split(';').next().unwrap_or("");
        let reference = name.len() < part.len() && decode_references(&format!("&{name};")).is_some();
        out.push_str(if reference { "&" } else { "&amp;" });
        out.push_str(part);
    }
    out
}

/// Parses a content document of any quality; `None` when it holds no elements.
pub(crate) fn parse_content(source: String) -> Option<Content> {
    let source = clean(source);
    let (result, repaired) = match run(source.clone(), Some(Harvest::default())) {
        Ok(result) => (result, false),
        Err(_) => (run(repair::to_xhtml(&source), Some(Harvest::default())).ok()?, true),
    };
    let (mut document, harvest) = result;
    document.lift_blocks();
    document.mend_lists();
    let Harvest { title, styles, viewport, removed, mended } = harvest.unwrap_or_default();
    Some(Content {
        document,
        title: collapse(&title),
        styles,
        viewport,
        removed,
        repaired: repaired || mended,
    })
}

/// Line ends as XML reads them, without the characters it forbids.
fn clean(source: String) -> String {
    let bytes = source.as_bytes();
    let dirty = bytes.iter().any(|&b| b < 0x20 && b != b'\n' && b != b'\t')
        || source.starts_with('\u{feff}')
        || memmem::find(bytes, b"\xef\xbf\xbe").is_some()
        || memmem::find(bytes, b"\xef\xbf\xbf").is_some();
    if !dirty {
        return source;
    }
    let source = source.replace("\r\n", "\n").replace('\r', "\n");
    source.trim_start_matches('\u{feff}').chars().filter(|&c| is_xml_char(c)).collect()
}

fn run(source: String, harvest: Option<Harvest>) -> Result<(Document, Option<Harvest>), Malformed> {
    if source.len() > MAX_SOURCE {
        return Err("the file is too large");
    }
    let mut parser = Parser {
        source: &source,
        doc: Document::with_capacity(source.len() / 40),
        stack: Vec::new(),
        scope: Vec::new(),
        muted: 0,
        mended: false,
        bodied: false,
        harvest,
    };
    parser.document()?;
    let Parser { mut doc, mut harvest, mended, .. } = parser;
    if let Some(harvest) = &mut harvest {
        harvest.mended = mended;
    }
    doc.source = source;
    Ok((doc, harvest))
}

/// What a namespace prefix stands for.
#[derive(Clone, Copy, PartialEq)]
enum Meaning {
    Elements(Namespace),
    Epub,
    XLink,
    Xml,
    Unknown,
}

impl Meaning {
    fn of_uri(uri: &str) -> Meaning {
        match uri.trim() {
            "http://www.w3.org/1999/xhtml" => Meaning::Elements(Namespace::Html),
            "http://www.w3.org/2000/svg" => Meaning::Elements(Namespace::Svg),
            "http://www.w3.org/1998/Math/MathML" => Meaning::Elements(Namespace::MathMl),
            "http://www.idpf.org/2007/ops" => Meaning::Epub,
            "http://www.w3.org/1999/xlink" => Meaning::XLink,
            "http://www.w3.org/XML/1998/namespace" => Meaning::Xml,
            _ => Meaning::Unknown,
        }
    }

    /// For prefixes nobody declared, the meaning everybody gives them.
    fn of_prefix(prefix: &str) -> Meaning {
        match prefix {
            "" => Meaning::Elements(Namespace::Html),
            "xml" => Meaning::Xml,
            "epub" => Meaning::Epub,
            "xlink" => Meaning::XLink,
            "svg" => Meaning::Elements(Namespace::Svg),
            "m" | "mml" | "math" => Meaning::Elements(Namespace::MathMl),
            _ => Meaning::Unknown,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// In the document, at this index.
    Kept(usize),
    /// Only its children are in the document.
    Unwrapped,
    /// Gone with all it holds.
    Removed,
    Head,
    Title,
    Style,
}

struct Frame<'s> {
    name: &'s str,
    scope: usize,
    kind: Kind,
}

struct Parser<'s> {
    source: &'s str,
    doc: Document,
    stack: Vec<Frame<'s>>,
    /// Declared prefixes, innermost last.
    scope: Vec<(&'s str, Meaning)>,
    /// Removed elements around this point.
    muted: usize,
    /// Whether something had to be closed for the author.
    mended: bool,
    /// Whether the body has begun.
    bodied: bool,
    /// Present for content documents.
    harvest: Option<Harvest>,
}

/// Whether a viewport gives the page a width and a height in pixels.
fn is_fixed_size(content: &str) -> bool {
    let numeric = |name: &str| {
        content
            .split([',', ';'])
            .filter_map(|p| p.split_once('='))
            .any(|(n, v)| n.trim() == name && v.trim().trim_end_matches("px").parse::<f32>().is_ok())
    };
    numeric("width") && numeric("height")
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\t')
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b >= 0x80 || matches!(b, b'_' | b':' | b'-' | b'.')
}

fn is_formatting(name: &str) -> bool {
    matches!(
        name,
        "b" | "i" | "em" | "strong" | "span" | "font" | "u" | "s" | "small" | "big" | "sub" | "sup" | "tt"
    )
}

impl<'s> Parser<'s> {
    fn document(&mut self) -> Result<(), Malformed> {
        let source = self.source;
        let bytes = source.as_bytes();
        let after = |from: usize, mark: &str| {
            memmem::find(&bytes[from..], mark.as_bytes()).map(|n| from + n).ok_or("unclosed markup")
        };
        let mut at = 0;
        let mut rooted = false;
        while at < bytes.len() {
            let rest = &bytes[at..];
            if rest[0] != b'<' {
                let end = memchr(b'<', rest).map_or(bytes.len(), |n| at + n);
                self.text(at, end)?;
                at = end;
            } else if rest.starts_with(b"<!--") {
                at = after(at + 4, "-->")? + 3;
            } else if rest.starts_with(b"<![CDATA[") {
                let end = after(at + 9, "]]>")?;
                self.characters(Cow::Borrowed(&source[at + 9..end]), at + 9)?;
                at = end + 3;
            } else if rest.starts_with(b"<?") {
                at = after(at + 2, "?>")? + 2;
            } else if rest.starts_with(b"<!") {
                if rooted {
                    return Err("declaration inside the document");
                }
                at = self.skip_doctype(at)?;
            } else if rest.starts_with(b"</") {
                let end = at + memchr(b'>', rest).ok_or("unclosed tag")?;
                self.close_named(source[at + 2..end].trim_end())?;
                at = end + 1;
            } else {
                if self.stack.is_empty() && std::mem::replace(&mut rooted, true) {
                    return Err("more than one root element");
                }
                at = self.open(at)?;
            }
        }
        let complete = rooted && self.stack.is_empty();
        let bodied = self.harvest.is_none() || self.bodied;
        if complete && bodied {
            Ok(())
        } else {
            Err("incomplete document")
        }
    }

    fn skip_doctype(&self, at: usize) -> Result<usize, Malformed> {
        let rest = &self.source.as_bytes()[at..];
        let close = memchr(b'>', rest).ok_or("unclosed doctype")?;
        let Some(open) = memchr(b'[', &rest[..close]) else { return Ok(at + close + 1) };
        let subset = open + memchr(b']', &rest[open..]).ok_or("unclosed doctype")?;
        let close = subset + memchr(b'>', &rest[subset..]).ok_or("unclosed doctype")?;
        Ok(at + close + 1)
    }

    fn text(&mut self, start: usize, end: usize) -> Result<(), Malformed> {
        let text = decode_references(&self.source[start..end]).ok_or("bad character reference")?;
        self.characters(text, start)
    }

    fn characters(&mut self, text: Cow<str>, start: usize) -> Result<(), Malformed> {
        if self.muted > 0 {
            return Ok(());
        }
        let kind = self.stack.last().map(|f| f.kind);
        if let (Some(harvest), Some(kind)) = (&mut self.harvest, kind) {
            match kind {
                Kind::Title => harvest.title.push_str(&text),
                Kind::Style => {
                    if let Some(RawStyle::Embedded(css)) = harvest.styles.last_mut() {
                        css.push_str(&text);
                    }
                }
                _ => {}
            }
        }
        // Text has no place outside the root, nor between <html> and <body>.
        let outside = self.stack.is_empty() || (self.harvest.is_some() && self.stack.len() == 1);
        if outside || kind == Some(Kind::Head) {
            return if text.trim().is_empty() { Ok(()) } else { Err("text outside the body") };
        }
        if text.is_empty() || matches!(kind, Some(Kind::Title | Kind::Style)) {
            return Ok(());
        }
        let span = match text {
            Cow::Borrowed(text) => self.doc.span(start..start + text.len()),
            Cow::Owned(text) => self.doc.add(&text),
        };
        self.doc.push(Node::Text(Text(span)));
        Ok(())
    }

    /// Formatting left open ends with the block it is in. The HTML parser would
    /// carry it on to the end of the chapter; anything worse is left to it.
    fn close_named(&mut self, name: &str) -> Result<(), Malformed> {
        while let Some(frame) = self.stack.pop() {
            let found = frame.name == name;
            if !found && (self.harvest.is_none() || !is_formatting(frame.name) || is_formatting(name)) {
                return Err("closing tag of another element");
            }
            self.mended |= !found;
            self.close(frame);
            if found {
                return Ok(());
            }
        }
        Err("unexpected closing tag")
    }

    fn close(&mut self, frame: Frame) {
        self.scope.truncate(frame.scope);
        match frame.kind {
            Kind::Kept(index) => self.doc.close(index),
            Kind::Removed => self.muted -= 1,
            _ => {}
        }
    }

    fn open(&mut self, at: usize) -> Result<usize, Malformed> {
        if self.stack.len() >= MAX_DEPTH {
            return Err("nested too deep");
        }
        let source = self.source;
        let name_end = at + 1 + source.as_bytes()[at + 1..].iter().take_while(|&&b| is_name_byte(b)).count();
        let name = &source[at + 1..name_end];
        if name.is_empty() || matches!(name.as_bytes()[0], b'-' | b'.' | b':' | b'0'..=b'9') {
            return Err("bad tag name");
        }
        let (first, scope) = (self.doc.attributes.len(), self.scope.len());
        let (end, empty) = self.attributes(name_end, first)?;

        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        let meaning = self.meaning(prefix);
        self.canonical_attributes(first);
        let start = name_end - local.len();
        let kind = self.place(local, self.doc.span(start..name_end), meaning, first)?;
        if !matches!(kind, Kind::Kept(_)) {
            self.doc.attributes.truncate(first);
        }
        self.muted += (kind == Kind::Removed) as usize;
        let frame = Frame { name, scope, kind };
        if empty {
            self.close(frame);
        } else {
            self.stack.push(frame);
        }
        Ok(end)
    }

    /// Reads attributes up to the end of the tag; also says whether it is `<empty/>`.
    fn attributes(&mut self, mut at: usize, first: usize) -> Result<(usize, bool), Malformed> {
        let source = self.source;
        let bytes = source.as_bytes();
        let byte = |i: usize| bytes.get(i).copied().ok_or("unclosed tag");
        let skip_space = |mut i: usize| {
            while bytes.get(i).is_some_and(|&b| is_space(b)) {
                i += 1;
            }
            i
        };
        loop {
            let before = at;
            at = skip_space(at);
            match byte(at)? {
                b'>' => return Ok((at + 1, false)),
                b'/' if byte(at + 1)? == b'>' => return Ok((at + 2, true)),
                _ => {}
            }
            let end = at + bytes[at..].iter().take_while(|&&b| is_name_byte(b)).count();
            let name = &source[at..end];
            if before == at || name.is_empty() {
                return Err("bad attribute");
            }
            let equals = skip_space(end);
            if byte(equals)? != b'=' {
                return Err("attribute without a value");
            }
            let open = skip_space(equals + 1);
            let quote = byte(open)?;
            if !matches!(quote, b'"' | b'\'') {
                return Err("attribute without quotes");
            }
            let close = open + 1 + memchr2(quote, b'<', &bytes[open + 1..]).ok_or("unclosed attribute")?;
            if bytes[close] == b'<' {
                return Err("markup inside an attribute");
            }
            let raw = &source[open + 1..close];
            let value = if memchr2(b'\n', b'\t', raw.as_bytes()).is_some() {
                let spaced = raw.replace(['\n', '\t'], " ");
                let value = decode_references(&spaced).ok_or("bad character reference")?;
                self.doc.add(&value)
            } else {
                match decode_references(raw).ok_or("bad character reference")? {
                    Cow::Borrowed(_) => self.doc.span(open + 1..close),
                    Cow::Owned(value) => self.doc.add(&value),
                }
            };
            if self.doc.attributes[first..].iter().any(|a| self.doc.get_in(source, a.name) == name) {
                return Err("repeated attribute");
            }
            if name == "xmlns" || name.starts_with("xmlns:") {
                let meaning = Meaning::of_uri(self.doc.get_in(source, value));
                self.scope.push((name.strip_prefix("xmlns:").unwrap_or(""), meaning));
            }
            self.doc.attributes.push(Attribute { name: self.doc.span(at..end), value });
            at = close + 1;
        }
    }

    fn meaning(&self, prefix: &str) -> Meaning {
        let declared = self.scope.iter().rev().find(|s| s.0 == prefix);
        declared.map_or_else(|| Meaning::of_prefix(prefix), |s| s.1)
    }

    /// Drops namespace declarations and gives each prefix its usual name.
    fn canonical_attributes(&mut self, first: usize) {
        let mut kept = first;
        for i in first..self.doc.attributes.len() {
            let Attribute { mut name, value } = self.doc.attributes[i];
            let written = self.doc.get_in(self.source, name);
            if written == "xmlns" || written.starts_with("xmlns:") {
                continue;
            }
            if let Some((prefix, local)) = written.split_once(':') {
                let canonical = match self.meaning(prefix) {
                    Meaning::Epub => format!("epub:{local}"),
                    Meaning::XLink => format!("xlink:{local}"),
                    Meaning::Xml => format!("xml:{local}"),
                    _ if self.harvest.is_some() => continue,
                    _ => local.to_owned(),
                };
                if canonical != written {
                    name = self.doc.add(&canonical);
                }
            }
            self.doc.attributes[kept] = Attribute { name, value };
            kept += 1;
        }
        self.doc.attributes.truncate(kept);
    }

    fn keep(&mut self, namespace: Namespace, name: Span, first: usize) -> Kind {
        let attribute_count = (self.doc.attributes.len() - first) as u32;
        let element = Element { namespace, name, first_attribute: first as u32, attribute_count, close: 0 };
        Kind::Kept(self.doc.push(Node::Open(element)))
    }

    /// Decides where an element goes, if anywhere.
    fn place(&mut self, name: &str, span: Span, meaning: Meaning, first: usize) -> Result<Kind, Malformed> {
        if self.harvest.is_none() {
            return Ok(self.keep(Namespace::Xml, span, first));
        }
        if self.muted > 0 {
            return Ok(Kind::Removed);
        }
        let html = meaning == Meaning::Elements(Namespace::Html);
        match self.stack.len() {
            0 if html && name == "html" => {
                sanitize::element("html", "", &mut self.tag(first));
                return Ok(self.keep(Namespace::Html, span, first));
            }
            0 => return Err("the root is not <html>"),
            1 if html && name == "head" => return Ok(Kind::Head),
            1 if html && name == "body" && !self.bodied => {
                self.bodied = true;
                sanitize::element("body", "html", &mut self.tag(first));
                return Ok(self.keep(Namespace::Html, span, first));
            }
            1 => return Err("content outside the body"),
            _ => {}
        }
        let parent = self.stack.last().map_or(Kind::Removed, |f| f.kind);
        if html && matches!(name, "style" | "link") {
            return Ok(self.style(name, first));
        }
        if parent == Kind::Head {
            if name == "meta" && self.tag(first).get("name") == Some("viewport") {
                // Only a page of fixed size; `width=device-width` is a web habit.
                let viewport = self.tag(first).get("content").filter(|c| is_fixed_size(c)).map(str::to_owned);
                if let Some(harvest) = &mut self.harvest {
                    harvest.viewport = viewport;
                }
            }
            return Ok(if html && name == "title" { Kind::Title } else { Kind::Removed });
        }
        if matches!(parent, Kind::Title | Kind::Style) {
            return Err("markup inside plain text");
        }
        let namespace = match meaning {
            Meaning::Elements(namespace) => namespace,
            Meaning::Epub if name == "case" => return Ok(Kind::Removed),
            // Drawing programs leave their own data inside SVG.
            _ if self.enclosing() == Namespace::Svg => return Ok(Kind::Removed),
            _ => return Ok(Kind::Unwrapped),
        };
        let parent = self.enclosing_name().to_owned();
        let verdict = match namespace {
            Namespace::Html => sanitize::element(name, &parent, &mut self.tag(first)),
            _ => sanitize::foreign(name, &mut self.tag(first)),
        };
        Ok(match verdict {
            Verdict::Keep => self.keep(namespace, span, first),
            Verdict::Rename(name) => {
                let name = self.doc.add(&name);
                self.keep(namespace, name, first)
            }
            Verdict::Unwrap => Kind::Unwrapped,
            Verdict::Remove => {
                self.count_removed(name);
                Kind::Removed
            }
        })
    }

    fn tag(&mut self, first: usize) -> Tag<'_> {
        Tag { source: self.source, doc: &mut self.doc, first }
    }

    fn style(&mut self, name: &str, first: usize) -> Kind {
        let tag = self.tag(first);
        let get = |name| tag.get(name).unwrap_or("").to_ascii_lowercase();
        let relation = get("rel");
        let sheet = relation.split_whitespace().any(|r| r == "stylesheet") && !relation.contains("alternate");
        let css = matches!(get("type").trim(), "" | "text/css");
        let href = tag.get("href").unwrap_or("").trim().to_owned();
        let Some(harvest) = &mut self.harvest else { return Kind::Removed };
        if name == "style" && css {
            harvest.styles.push(RawStyle::Embedded(String::new()));
            return Kind::Style;
        }
        if sheet && css && !href.is_empty() {
            harvest.styles.push(RawStyle::Link(href));
        }
        Kind::Removed
    }

    fn enclosing_element(&self) -> Option<&Element> {
        self.stack.iter().rev().find_map(|f| match f.kind {
            Kind::Kept(index) => self.doc.element(index),
            _ => None,
        })
    }

    fn enclosing(&self) -> Namespace {
        self.enclosing_element().map_or(Namespace::Html, |e| e.namespace)
    }

    fn enclosing_name(&self) -> &str {
        self.enclosing_element().map_or("", |e| self.doc.get_in(self.source, e.name))
    }

    fn count_removed(&mut self, name: &str) {
        let Some(harvest) = &mut self.harvest else { return };
        match harvest.removed.iter_mut().find(|r| r.0 == name) {
            Some(entry) => entry.1 += 1,
            None => harvest.removed.push((name.to_owned(), 1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::{write_nodes, Output, Plain};

    fn body(source: &str) -> (String, Content) {
        let content = parse_content(source.to_owned()).unwrap();
        let mut out = Output::default();
        let doc = &content.document;
        let body = doc.body();
        let end = doc.element(body).unwrap().close as usize;
        write_nodes(doc, body + 1..end, &mut out, &mut Plain);
        (String::from_utf8(out.bytes).unwrap(), content)
    }

    fn html(inner: &str) -> String {
        format!("<html xmlns='http://www.w3.org/1999/xhtml'><head><title> A  b </title></head><body>{inner}</body></html>")
    }

    #[test]
    fn keeps_good_markup_as_it_is() {
        let inner = "<p class=\"a\">One &amp; <i>two</i><br/>três</p><td></td>";
        let (out, content) = body(&html(inner));
        assert_eq!(out, inner);
        assert_eq!(content.title, "A b");
        assert!(!content.repaired && content.removed.is_empty());
    }

    #[test]
    fn repairs_bad_markup_without_losing_text() {
        let (out, content) = body("<html><body><p>a & b<p id=x>c<br>d <a/>e</body>");
        assert!(content.repaired);
        assert_eq!(out, "<p>a &amp; b</p><p id=\"x\">c<br/>d <a></a>e</p>");
    }

    #[test]
    fn open_formatting_ends_with_its_paragraph() {
        let (out, content) = body(&html("<p>a <i>b <b>c</p><p>d</p>"));
        assert!(content.repaired);
        assert_eq!(out, "<p>a <i>b <b>c</b></i></p><p>d</p>");
    }

    #[test]
    fn removes_active_content_and_keeps_the_text_of_forms() {
        let (out, content) =
            body(&html("<script>x()</script><form><p onclick='y()'>Name <input/></p></form>"));
        assert_eq!(out, "<p>Name </p>");
        assert_eq!(content.removed, [("script".to_owned(), 1), ("input".to_owned(), 1)]);
    }

    #[test]
    fn gathers_styles_in_order() {
        let source = "<html><head><style>a{}</style><link rel='stylesheet' href='b.css'/></head><body><style>c{}</style></body></html>";
        let (out, content) = body(source);
        let styles: Vec<_> = content
            .styles
            .iter()
            .map(|s| match s {
                RawStyle::Link(s) | RawStyle::Embedded(s) => s.as_str(),
            })
            .collect();
        assert_eq!(styles, ["a{}", "b.css", "c{}"]);
        assert_eq!(out, "");
    }

    #[test]
    fn gives_prefixes_their_usual_names() {
        let source = html("<e:switch xmlns:e='http://www.idpf.org/2007/ops'><e:case>no</e:case><e:default>yes</e:default></e:switch>\
            <aside xmlns:e='http://www.idpf.org/2007/ops' e:type='footnote' z:q='1'/>\
            <m:math xmlns:m='http://www.w3.org/1998/Math/MathML'><m:mi>x</m:mi></m:math>");
        let (out, _) = body(&source);
        assert_eq!(out, "yes<aside epub:type=\"footnote\"></aside><math xmlns=\"http://www.w3.org/1998/Math/MathML\"><mi>x</mi></math>");
    }

    #[test]
    fn survives_absurd_nesting() {
        let source = html(&format!("{}deep{}", "<div>".repeat(5000), "</div>".repeat(5000)));
        assert!(body(&source).0.contains("deep"));
    }
}
