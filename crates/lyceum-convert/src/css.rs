//! Reads stylesheets the forgiving way CSS asks for, and lets an [`Editor`]
//! change them. Broken parts are skipped; what surrounds them survives.
use std::borrow::Cow;

pub(crate) struct Declaration {
    /// Lower case.
    pub name: String,
    pub value: String,
}

pub(crate) trait Editor {
    /// An at-rule without a block, like `@import`: what to write in its place.
    fn statement(&mut self, name: &str, prelude: &str) -> Option<String> {
        Some(format!("@{name} {prelude};"))
    }

    /// Whether to keep an at-rule with a block, like `@media`.
    fn keeps(&self, _name: &str, _prelude: &str) -> bool {
        true
    }

    /// The declarations of a rule. `selector` starts with `@` for `@font-face`
    /// and its like. A rule left empty disappears.
    fn declarations(&mut self, selector: &str, list: &mut Vec<Declaration>);
}

pub(crate) fn edit(css: &str, editor: &mut impl Editor) -> String {
    let css = without_comments(css);
    let mut parser = Parser { css: &css, at: 0, out: String::with_capacity(css.len()), editor };
    parser.rules(false);
    parser.out
}

/// Whether each block of a sheet ends; after one that does not, browsers and
/// checkers part ways.
pub(crate) fn is_closed(css: &str) -> bool {
    let css = without_comments(css);
    let (mut at, mut depth) = (0, 0usize);
    while let Some(b) = css.as_bytes().get(at) {
        match b {
            b'"' | b'\'' => at += string_end(&css[at..]) - 1,
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    depth == 0
}

/// Edits the value of a `style` attribute.
pub(crate) fn edit_inline(style: &str, editor: &mut impl Editor) -> String {
    let css = without_comments(style);
    let mut parser = Parser { css: &css, at: 0, out: String::new(), editor };
    let mut list = parser.list();
    parser.editor.declarations("", &mut list);
    list.iter().map(|d| format!("{}: {}", d.name, d.value)).collect::<Vec<_>>().join("; ")
}

/// The href of an `@import`.
pub(crate) fn import_href(prelude: &str) -> Option<&str> {
    let target = prelude.trim_start();
    let target = match target.get(..4).filter(|t| t.eq_ignore_ascii_case("url(")) {
        Some(_) => target[4..].split(')').next()?.trim(),
        None => target,
    };
    let quote = target.chars().next().filter(|c| matches!(c, '"' | '\''));
    let href = match quote {
        Some(quote) => target[1..].split(quote).next()?,
        None => target.split_whitespace().next()?,
    };
    Some(href.trim()).filter(|h| !h.is_empty())
}

/// Replaces each `url(...)` of a declaration. A picture without replacement
/// becomes `none`; a font source without one leaves the list. Returns false
/// when nothing is left.
/// Every file a sheet or a declaration names, as it names it.
pub(crate) fn urls(css: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = css;
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        let raw = &rest[..rest.find(')').unwrap_or(rest.len())];
        out.push(raw.trim().trim_matches(['"', '\'']).to_owned());
    }
    for (at, _) in css.match_indices("@import") {
        let after = css[at + 7..].trim_start();
        if let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            out.extend(after[1..].split(quote).next().map(str::to_owned));
        }
    }
    out.retain(|u| !u.is_empty() && !u.starts_with("data:") && !u.starts_with('#'));
    out
}

pub(crate) fn replace_urls(
    declaration: &mut Declaration,
    mut replace: impl FnMut(&str) -> Option<String>,
) -> bool {
    if !declaration.value.to_ascii_lowercase().contains("url(") {
        return true;
    }
    let source = declaration.name == "src";
    let mut kept: Vec<String> = Vec::new();
    for part in split_commas(&declaration.value) {
        let mut out = String::new();
        let mut rest = part;
        let mut broken = false;
        while let Some(at) = rest.to_ascii_lowercase().find("url(") {
            let inside = &rest[at + 4..];
            let end = url_end(inside);
            let href = unquote(inside[..end].trim());
            out.push_str(&rest[..at]);
            match replace(&unescape(href)) {
                Some(url) => out.push_str(&format!("url(\"{}\")", url.replace('"', "%22"))),
                None => {
                    broken = true;
                    out.push_str("none");
                }
            }
            rest = inside.get(end + 1..).unwrap_or("");
        }
        out.push_str(rest);
        if !(source && broken) {
            kept.push(out.trim().to_owned());
        }
    }
    declaration.value = kept.join(", ");
    !kept.is_empty()
}

fn url_end(inside: &str) -> usize {
    let body = inside.trim_start();
    let skipped = inside.len() - body.len();
    let quoted = body.chars().next().filter(|c| matches!(c, '"' | '\''));
    let from = quoted.and_then(|q| body[1..].find(q)).map_or(0, |n| skipped + n + 2);
    inside[from..].find(')').map_or(inside.len(), |n| from + n)
}

fn unquote(s: &str) -> &str {
    ['"', '\''].iter().find_map(|&q| s.strip_prefix(q)?.strip_suffix(q)).unwrap_or(s)
}

fn unescape(s: &str) -> Cow<'_, str> {
    if s.contains('\\') {
        Cow::Owned(s.replace('\\', ""))
    } else {
        Cow::Borrowed(s)
    }
}

/// Splits at commas outside parentheses and strings.
pub(crate) fn split_commas(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0usize, None);
    for (i, c) in value.char_indices() {
        match (quote, c) {
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                parts.push(&value[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&value[start..]);
    parts
}

fn without_comments(css: &str) -> Cow<'_, str> {
    if !css.contains("/*") && !css.contains("<!--") && !css.starts_with('\u{feff}') {
        return Cow::Borrowed(css);
    }
    let mut out = String::with_capacity(css.len());
    let mut rest = css.trim_start_matches('\u{feff}');
    while let Some(at) = rest.find(['/', '"', '\'', '<', '-']) {
        let tail = &rest[at..];
        out.push_str(&rest[..at]);
        let taken = if let Some(comment) = tail.strip_prefix("/*") {
            comment.find("*/").map_or(tail.len(), |n| n + 4)
        } else if tail.starts_with("<!--") {
            4
        } else if tail.starts_with("-->") {
            3
        } else if tail.starts_with(['"', '\'']) {
            let end = string_end(tail);
            out.push_str(&tail[..end]);
            end
        } else {
            out.push_str(&tail[..1]);
            1
        };
        rest = &tail[taken..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Length of the string that starts `s`. A line end closes a bad one.
fn string_end(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'\n' => return i,
            b if b == bytes[0] => return i + 1,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

struct Parser<'a, E> {
    css: &'a str,
    at: usize,
    out: String,
    editor: &'a mut E,
}

impl<'a, E: Editor> Parser<'a, E> {
    fn peek(&self) -> Option<u8> {
        self.css.as_bytes().get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    /// Reads up to one of `stops`, outside strings and brackets, and over it.
    fn until(&mut self, stops: &[u8]) -> (&'a str, Option<u8>) {
        let (css, start) = (self.css, self.at);
        let mut closers: Vec<u8> = Vec::new();
        while let Some(b) = self.peek() {
            if closers.is_empty() && stops.contains(&b) {
                let text = &css[start..self.at];
                self.at += 1;
                return (text.trim(), Some(b));
            }
            match b {
                b'"' | b'\'' => self.at += string_end(&css[self.at..]) - 1,
                b'\\' => self.at += 1,
                b'(' => closers.push(b')'),
                b'[' => closers.push(b']'),
                b'{' => closers.push(b'}'),
                // An unclosed parenthesis must not eat the rest of the sheet.
                b'}' => match closers.iter().rposition(|&c| c == b'}') {
                    Some(open) => closers.truncate(open),
                    None if closers.is_empty() => {}
                    None => {
                        closers.clear();
                        continue;
                    }
                },
                b if closers.last() == Some(&b) => drop(closers.pop()),
                _ => {}
            }
            self.at += 1;
        }
        self.at = css.len();
        (css[start..].trim(), None)
    }

    fn skip_block(&mut self) {
        self.until(b"}");
    }

    /// Rules up to the end of the block, or of the stylesheet.
    fn rules(&mut self, nested: bool) {
        loop {
            self.skip_space();
            match self.peek() {
                None => return,
                Some(b'}') => {
                    self.at += 1;
                    if nested {
                        return;
                    }
                }
                Some(b';') => self.at += 1,
                Some(b'@') => self.at_rule(),
                Some(_) => {
                    let (selector, stop) = self.until(b"{}");
                    match stop {
                        Some(b'{') => self.block(selector),
                        Some(_) if nested => return,
                        _ => {}
                    }
                }
            }
        }
    }

    fn at_rule(&mut self) {
        let (text, stop) = self.until(b";{}");
        let name_length =
            text[1..].find(|c: char| !(c.is_alphanumeric() || c == '-')).unwrap_or(text.len() - 1);
        let (name, prelude) = (text[1..=name_length].to_ascii_lowercase(), text[1 + name_length..].trim());
        match stop {
            Some(b'{') if !self.editor.keeps(&name, prelude) => self.skip_block(),
            Some(b'{') if matches!(name.as_str(), "media" | "supports" | "layer" | "document") => {
                let start = self.out.len();
                self.out.push_str(&format!("@{name} {prelude}{{\n"));
                let opened = self.out.len();
                self.rules(true);
                if self.out.len() == opened {
                    self.out.truncate(start)
                } else {
                    self.out.push_str("}\n")
                }
            }
            Some(b'{') if name.ends_with("keyframes") => {
                let (body, _) = self.until(b"}");
                self.out.push_str(&format!("@{name} {prelude}{{{body}}}\n"));
            }
            Some(b'{') => self.block(format!("@{name} {prelude}").trim_end()),
            _ => {
                if let Some(text) = self.editor.statement(&name, prelude) {
                    self.out.push_str(&text);
                    self.out.push('\n');
                }
            }
        }
    }

    fn block(&mut self, selector: &str) {
        let mut list = self.list();
        self.editor.declarations(selector, &mut list);
        if list.is_empty() || selector.is_empty() {
            return;
        }
        self.out.push_str(selector);
        self.out.push_str(" {");
        for d in &list {
            for part in [" ", &d.name, ": ", &d.value, ";"] {
                self.out.push_str(part);
            }
        }
        self.out.push_str(" }\n");
    }

    fn list(&mut self) -> Vec<Declaration> {
        let mut list = Vec::new();
        loop {
            self.skip_space();
            if self.peek() == Some(b'@') {
                // Page margin boxes and other nested rules.
                if self.until(b"{};").1 == Some(b'{') {
                    self.skip_block();
                }
                continue;
            }
            let (text, stop) = self.until(b";}");
            if let Some((name, value)) = text.split_once(':') {
                let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
                let valid = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                if valid && !value.is_empty() {
                    list.push(Declaration { name, value: value.to_owned() });
                }
            }
            if stop != Some(b';') {
                return list;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Keep;
    impl Editor for Keep {
        fn declarations(&mut self, _: &str, _: &mut Vec<Declaration>) {}
    }

    fn keep(css: &str) -> String {
        edit(css, &mut Keep).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn keeps_good_rules() {
        assert_eq!(keep("p{a:b;c : d}"), "p { a: b; c: d; }");
        assert_eq!(keep("@media x { p{a:b} }q{}"), "@media x{ p { a: b; } }");
        assert_eq!(
            keep("@import 'a;b.css';@font-face{src:url(data:x;y)}"),
            "@import 'a;b.css'; @font-face { src: url(data:x;y); }"
        );
    }

    #[test]
    fn survives_broken_css() {
        assert_eq!(keep("p{a:b"), "p { a: b; }");
        assert_eq!(keep("p{nonsense;a:b}}q{c:d}"), "p { a: b; } q { c: d; }");
        assert_eq!(keep("p{a:(b}q{c:d}"), "p { a: (b; } q { c: d; }");
        assert_eq!(keep("<!-- /* { */ p{content:'/*'} -->"), "p { content: '/*'; }");
        assert_eq!(keep("p{*zoom:1;a:b}\\"), "p { a: b; }");
        for css in ["@", "@;", "{", "}", "'", "p{'", "@media{", "\\", "p{a:\\", "é{é:é}", "p{a:url("] {
            keep(css);
        }
    }

    #[test]
    fn replaces_urls() {
        let run = |name: &str, value: &str| {
            let mut d = Declaration { name: name.into(), value: value.into() };
            let kept = replace_urls(&mut d, |url| url.strip_suffix(".ok").map(str::to_owned));
            (kept, d.value)
        };
        assert_eq!(run("background", "URL( 'a)b.ok' ) red"), (true, "url(\"a)b\") red".into()));
        assert_eq!(run("background", "url(gone) red"), (true, "none red".into()));
        assert_eq!(run("src", "url(a.ok) format('x'), url(gone)"), (true, "url(\"a\") format('x')".into()));
        assert!(!run("src", "url(gone)").0);
    }

    #[test]
    fn reads_imports() {
        for prelude in ["'a.css'", "url(a.css) screen", "url( \"a.css\" )", "\"a.css\" print"] {
            assert_eq!(import_href(prelude), Some("a.css"), "{prelude}");
        }
    }
}
