//! Stylesheet sanitising for Kindle: the same allowlists and output as the
//! TypeScript pipeline, with a small parser that keeps rules, at-rules and
//! declarations.
use regex::{Captures, Regex};
use std::sync::LazyLock;

const SAFE: &[&str] = &[
    "font-family", "font-size", "font-style", "font-weight", "font-variant", "color", "background", "background-color",
    "background-image", "background-position", "background-repeat", "background-size", "margin", "margin-top", "margin-right",
    "margin-bottom", "margin-left", "padding", "padding-top", "padding-right", "padding-bottom", "padding-left", "text-indent",
    "text-align", "text-decoration", "line-height", "letter-spacing", "word-spacing", "page-break-before", "page-break-after",
    "page-break-inside", "widows", "orphans", "border", "border-top", "border-right", "border-bottom", "border-left",
    "border-color", "border-style", "border-width", "width", "height", "max-width", "max-height", "float", "display",
    "visibility", "border-collapse", "border-spacing", "vertical-align", "text-transform", "font-stretch", "direction",
    "unicode-bidi", "writing-mode", "-webkit-writing-mode", "-epub-writing-mode",
];
const FONT_FACE: &[&str] = &["font-family", "src", "font-weight", "font-style", "font-stretch", "unicode-range"];
const DISPLAY: &[&str] = &["block", "inline", "inline-block", "none", "table", "table-row", "table-cell", "table-caption", "list-item"];

macro_rules! re {
    ($name:ident, $pattern:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).unwrap());
    };
}
re!(UNSAFE, r"(?i)(?-u:\b)(expression|javascript:|fixed|absolute|sticky|flex|grid|transform|transition|animation|filter|backdrop-filter|box-shadow|text-shadow|z-index)(?-u:\b)|[-\d.]+v[whminmax](?-u:\b)");
re!(URL, r#"(?i)url\(\s*["']?([^"')]+)["']?\s*\)"#);
re!(IMPORT, r#"(?i)^(?:url\(\s*)?["']?([^"')\s]+)["']?"#);
re!(RULE, r"([^{}]*)\{([^{}]*)\}");
re!(BODY_TEXT, r"(?i)(^|[\s,>+~])(p|div|blockquote|li|span|\*|body|html)($|[\s,>+~.#:\[])");
re!(HEADING, r"(?i)(?-u:\b)h[1-6](?-u:\b)");
re!(ROOT, r"(?i)^(?:html|body|:root)(?:[.#:\[][^,]*)?$");
re!(ABSOLUTE, r"(?i)(-?\d*\.?\d+)\s*(pt|px)(?-u:\b)");
re!(SIZE_VALUE, r"(?i)(?:^|;)\s*font-size\s*:\s*([^;!]+)");
re!(FONT_VALUE, r"(?i)((?:^|;)\s*font\s*:\s*)([^;!]+)");
re!(SIZE_DROP, r"(?i)(^|;)\s*font-size\s*:[^;]*;?");
re!(SIZE_SET, r"(?i)((?:^|;)\s*font-size\s*:\s*)([^;!]*)");
re!(SIZE, r"(?i)^(-?\d*\.?\d+)\s*(pt|px|rem)$");
re!(ANY_SIZE, r"(?i)(-?\d*\.?\d+)\s*(pt|px|rem)(?-u:\b)");

enum Node {
    /// `head` is the selector, or "@name params", with its inner spacing.
    Block { before: String, head: String, at: Option<(String, String)>, nodes: Vec<Node>, semicolon: bool, after: String },
    /// An at-rule without a block.
    Statement { before: String, head: String, name: String, params: String },
    Decl { before: String, prop: String, between: String, value: String, important: String, trailing: String },
}

pub struct Options<'a> {
    pub import: &'a dyn Fn(&str) -> Option<String>,
    pub url: &'a dyn Fn(&str) -> Option<String>,
}

struct Scanner<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Scanner<'a> {
    /// Reads up to a `;`, `{` or `}` outside strings and parentheses; comments are dropped.
    /// The first part is the whitespace before the text.
    fn chunk(&mut self) -> Option<(String, String, Option<u8>)> {
        let b = self.s.as_bytes();
        let (mut before, mut text, mut parens) = (String::new(), String::new(), 0usize);
        while self.i < b.len() {
            let c = b[self.i];
            match c {
                b'/' if b.get(self.i + 1) == Some(&b'*') => {
                    self.i += memchr::memmem::find(&b[self.i + 2..], b"*/")? + 4;
                    if text.is_empty() {
                        before.clear();
                    }
                }
                b'"' | b'\'' => {
                    let start = self.i;
                    self.i += 1;
                    while *b.get(self.i)? != c {
                        self.i += if b[self.i] == b'\\' { 2 } else { 1 };
                    }
                    self.i += 1;
                    text.push_str(self.s.get(start..self.i)?);
                }
                b'(' | b')' => {
                    parens = if c == b'(' { parens + 1 } else { parens.saturating_sub(1) };
                    text.push(c as char);
                    self.i += 1;
                }
                b';' | b'{' | b'}' if parens == 0 => {
                    self.i += 1;
                    return Some((before, text, Some(c)));
                }
                c if text.is_empty() && c.is_ascii_whitespace() => {
                    before.push(c as char);
                    self.i += 1;
                }
                _ => {
                    let n = self.s[self.i..].chars().next()?.len_utf8();
                    text.push_str(&self.s[self.i..self.i + n]);
                    self.i += n;
                }
            }
        }
        (parens == 0).then_some((before, text, None))
    }

    /// Nodes up to the closing brace; None for what a strict parser rejects.
    fn nodes(&mut self, root: bool) -> Option<(Vec<Node>, bool, String)> {
        let (mut nodes, mut semicolon) = (Vec::new(), false);
        loop {
            let (before, text, end) = self.chunk()?;
            if end == Some(b'{') {
                let at = text.strip_prefix('@').map(|t| {
                    let n = t.find(|c: char| c.is_whitespace() || "\"'(".contains(c)).unwrap_or(t.len());
                    (t[..n].to_string(), t[n..].trim().to_string())
                });
                let (inner, inner_semicolon, after) = self.nodes(false)?;
                nodes.push(Node::Block { before, head: text, at, nodes: inner, semicolon: inner_semicolon, after });
                semicolon = false;
                continue;
            }
            if text.is_empty() {
                match end {
                    Some(b';') => continue,
                    Some(_) if root => return None,
                    None if !root => return None,
                    _ => return Some((nodes, semicolon, before)),
                }
            }
            semicolon = end == Some(b';');
            let mut after = String::new();
            if let Some(t) = text.strip_prefix('@') {
                let n = t.find(|c: char| c.is_whitespace() || "\"'(".contains(c)).unwrap_or(t.len());
                nodes.push(Node::Statement { before, name: t[..n].into(), params: t[n..].trim().into(), head: text.clone() });
            } else {
                let colon = text.find(':')?;
                let prop = text[..colon].trim_end();
                if prop.is_empty() || root {
                    return None;
                }
                let value_start = colon + 1 + (text.len() - colon - 1 - text[colon + 1..].trim_start().len());
                let mut value = text[value_start..].trim_end().to_string();
                let mut trailing = text[text.trim_end().len()..].to_string();
                if !semicolon {
                    after = std::mem::take(&mut trailing);
                }
                let mut important = String::new();
                if let Some(bang) = value.rfind('!').filter(|&i| value[i + 1..].trim().eq_ignore_ascii_case("important")) {
                    let start = value[..bang].trim_end().len();
                    important = value.split_off(start);
                }
                let (hack, name) = match prop.as_bytes()[0] {
                    b'*' | b'_' => (&prop[..1], &prop[1..]),
                    _ => ("", prop),
                };
                nodes.push(Node::Decl {
                    before: before + hack,
                    prop: name.to_ascii_lowercase(),
                    between: text[prop.len()..value_start].into(),
                    value,
                    important,
                    trailing,
                });
            }
            match end {
                Some(b';') => {}
                Some(_) if root => return None,
                None if !root => return None,
                _ => return Some((nodes, semicolon, after)),
            }
        }
    }
}

fn parse(css: &str) -> Option<(Vec<Node>, bool, String)> {
    let css = css.replace("\r\n", "\n");
    Scanner { s: css.strip_prefix('\u{feff}').unwrap_or(&css), i: 0 }.nodes(true)
}

fn import_href(params: &str) -> Option<String> {
    IMPORT.captures(params).map(|c| c[1].to_string())
}

fn inline_imports(nodes: Vec<Node>, options: &Options, depth: usize) -> Vec<Node> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            Node::Statement { name, params, .. } if name == "import" => {
                let css = import_href(&params).filter(|_| depth < 8).and_then(|href| (options.import)(&href));
                if let Some((inner, ..)) = css.and_then(|css| parse(&css)) {
                    out.extend(inline_imports(inner, options, depth + 1));
                }
            }
            node => out.push(node),
        }
    }
    out
}

fn rewrite_urls(value: &str, options: &Options) -> Option<String> {
    let mut unresolved = false;
    let out = URL.replace_all(value, |m: &Captures| {
        let href = m[1].to_ascii_lowercase();
        if href.starts_with("data:") || href.starts_with("kindle:embed:") {
            return m[0].to_string();
        }
        match (options.url)(&m[1]) {
            Some(url) => format!("url(\"{url}\")"),
            None => {
                unresolved = true;
                String::new()
            }
        }
    });
    (!unresolved && !out.is_empty()).then(|| out.into_owned())
}

fn safe(prop: &str, value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    SAFE.contains(&prop)
        && !UNSAFE.is_match(value)
        && (prop != "float" || matches!(lower.as_str(), "left" | "right" | "none"))
        && (prop != "display" || DISPLAY.contains(&lower.as_str()))
}

fn clean(nodes: &mut Vec<Node>, font_face: bool, options: &Options) {
    nodes.retain_mut(|node| match node {
        Node::Statement { name, .. } => matches!(name.to_ascii_lowercase().as_str(), "media" | "page"),
        Node::Decl { prop, value, trailing, important, .. } => {
            let Some(rewritten) = rewrite_urls(value.trim(), options) else { return false };
            let keep = if font_face { FONT_FACE.contains(&prop.as_str()) } else { safe(prop, &rewritten) };
            if *value != rewritten && important.is_empty() {
                trailing.clear();
            }
            *value = rewritten;
            keep
        }
        Node::Block { at: Some((name, _)), nodes, .. } => {
            let name = name.to_ascii_lowercase();
            if !matches!(name.as_str(), "media" | "page" | "font-face") {
                return false;
            }
            clean(nodes, name == "font-face", options);
            name != "font-face" || nodes.iter().any(|n| matches!(n, Node::Decl { prop, .. } if prop == "src"))
        }
        Node::Block { at: None, nodes, .. } => {
            clean(nodes, false, options);
            nodes.iter().any(|n| matches!(n, Node::Decl { .. } | Node::Block { at: Some(_), .. }))
        }
    });
}

fn write(nodes: &[Node], semicolon: bool, out: &mut String) {
    for (i, node) in nodes.iter().enumerate() {
        let end = if i + 1 < nodes.len() || semicolon { ";" } else { "" };
        match node {
            Node::Statement { before, head, .. } => out.extend([before, head, end]),
            Node::Decl { before, prop, between, value, important, trailing } => out.extend([before, prop, between, value, important, trailing, end]),
            Node::Block { before, head, nodes, semicolon, after, .. } => {
                out.extend([before, head, "{"]);
                write(nodes, *semicolon, out);
                out.extend([after, "}"]);
            }
        }
    }
}

pub fn sanitize(css: &str, options: &Options) -> String {
    let Some((nodes, semicolon, _)) = parse(css) else { return String::new() };
    let mut nodes = inline_imports(nodes, options, 0);
    clean(&mut nodes, false, options);
    let mut out = String::with_capacity(css.len());
    write(&nodes, semicolon, &mut out);
    crate::text::collapse(&out)
}

pub const DEFAULT_CSS: &str = include_str!("default.css");

fn points(value: &str, unit: &str) -> f64 {
    value.parse::<f64>().unwrap_or(0.0) * if unit.eq_ignore_ascii_case("px") { 0.75 } else { 1.0 }
}

fn em(value: f64) -> String {
    let text = format!("{:.3}", value.clamp(0.6, 3.0));
    format!("{}em", text.trim_end_matches('0').trim_end_matches('.'))
}

fn relative(value: &str, base: f64) -> String {
    let value = value.trim();
    let keyword = match value.to_ascii_lowercase().as_str() {
        "xx-small" => 0.6,
        "x-small" => 0.75,
        "small" => 0.89,
        "medium" => 1.0,
        "large" => 1.2,
        "x-large" => 1.5,
        "xx-large" => 2.0,
        "xxx-large" => 3.0,
        _ => 0.0,
    };
    if keyword > 0.0 {
        return em(keyword);
    }
    match SIZE.captures(value) {
        Some(m) if m[2].eq_ignore_ascii_case("rem") => em(m[1].parse().unwrap_or(1.0)),
        Some(m) => em(points(&m[1], &m[2]) / base),
        None => value.to_string(),
    }
}

/// Publisher font sizes relative to the body text, so the reader's setting works.
pub fn relative_font_sizes(css: &str) -> String {
    let skip = |selector: &str| selector.starts_with("@font-face") || selector.starts_with("@page");
    let mut counts: Vec<(f64, u32)> = Vec::new();
    for m in RULE.captures_iter(css) {
        let selector = m[1].trim();
        if skip(selector) || !BODY_TEXT.is_match(selector) || HEADING.is_match(selector) {
            continue;
        }
        let body = m.get(2).unwrap().as_str();
        let values = SIZE_VALUE.captures_iter(body).map(|c| c.get(1)).chain(FONT_VALUE.captures_iter(body).map(|c| c.get(2)));
        for size in values.flatten().filter_map(|v| ABSOLUTE.captures(v.as_str())) {
            let value = (points(&size[1], &size[2]) * 10.0).round() / 10.0;
            match counts.iter_mut().find(|c| c.0 == value) {
                Some(c) => c.1 += 1,
                None if value > 0.0 => counts.push((value, 1)),
                None => {}
            }
        }
    }
    let base = counts.iter().fold((12.0, 0), |best, c| if c.1 > best.1 { *c } else { best }).0;
    RULE.replace_all(css, |m: &Captures| {
        let selector = m[1].trim();
        if skip(selector) {
            return m[0].to_string();
        }
        let body = if selector.split(',').all(|part| ROOT.is_match(part.trim())) {
            SIZE_DROP.replace_all(&m[2], "$1")
        } else {
            SIZE_SET.replace_all(&m[2], |c: &Captures| {
                let value = c[2].trim_end();
                format!("{}{}{}", &c[1], relative(value, base), &c[2][value.len()..])
            })
        };
        let body = FONT_VALUE.replace_all(&body, |c: &Captures| {
            format!("{}{}", &c[1], ANY_SIZE.replace(&c[2], |s: &Captures| relative(&s[0], base)))
        });
        format!("{}{{{}}}", &m[1], body)
    })
    .into_owned()
}
