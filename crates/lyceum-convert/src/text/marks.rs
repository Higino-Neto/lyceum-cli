//! What light markup languages share: signs around words, like `*this*`.
use crate::book::build::{escape, escape_attribute};

/// A sign that opens and closes some text.
pub(super) struct Mark {
    pub sign: &'static str,
    /// Elements put around the text, the outer one first.
    pub tags: &'static [&'static str],
    /// The text inside is shown as it is.
    pub verbatim: bool,
    /// Works in the middle of a word too.
    pub anywhere: bool,
}

pub(super) const fn mark(sign: &'static str, tags: &'static [&'static str]) -> Mark {
    Mark { sign, tags, verbatim: false, anywhere: false }
}

pub(super) trait Dialect {
    /// Longer signs first.
    fn marks(&self) -> &'static [Mark];

    /// What starts at `at` and is not a mark: a link, a picture, an escape.
    /// Writes it and gives the place after it.
    fn special(&self, text: &str, at: usize, out: &mut String, depth: usize) -> Option<usize>;
}

/// Where a mark may close, so that a lone sign does not cost a walk to the end.
const REACH: usize = 6000;
const DEEPEST: usize = 12;

pub(super) fn inline(dialect: &dyn Dialect, text: &str, out: &mut String, depth: usize) {
    if depth > DEEPEST {
        out.push_str(&escape(text));
        return;
    }
    let mut at = 0;
    let mut plain = 0;
    while at < text.len() {
        // Letters and spaces start nothing, save for addresses.
        let byte = text.as_bytes()[at];
        if byte >= 0x80 || byte == b' ' {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let length = out.len();
        out.push_str(&escape(&text[plain..at]));
        if let Some(next) =
            dialect.special(text, at, out, depth).or_else(|| marked(dialect, text, at, out, depth))
        {
            at = next.max(at + 1);
            plain = at;
            continue;
        }
        out.truncate(length);
        at += 1;
    }
    out.push_str(&escape(&text[plain..]));
}

pub(super) fn word_before(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(char::is_alphanumeric)
}

fn marked(dialect: &dyn Dialect, text: &str, at: usize, out: &mut String, depth: usize) -> Option<usize> {
    let rest = &text[at..];
    for mark in dialect.marks() {
        let Some(inside) = rest.strip_prefix(mark.sign) else { continue };
        if !mark.anywhere && word_before(text, at) {
            continue;
        }
        let Some(first) = inside.chars().next() else { continue };
        if first.is_whitespace() && !(mark.anywhere && mark.verbatim) || inside.starts_with(mark.sign) {
            continue;
        }
        let Some(end) = closing(inside, mark) else { continue };
        for tag in mark.tags {
            out.push_str(&format!("<{tag}>"));
        }
        if mark.verbatim {
            out.push_str(&escape(&inside[..end]));
        } else {
            inline(dialect, &inside[..end], out, depth + 1);
        }
        for tag in mark.tags.iter().rev() {
            let name = tag.split(' ').next().unwrap_or(tag);
            out.push_str(&format!("</{name}>"));
        }
        return Some(at + mark.sign.len() * 2 + end);
    }
    None
}

fn closing(inside: &str, mark: &Mark) -> Option<usize> {
    let mut reach = inside.len().min(REACH);
    while !inside.is_char_boundary(reach) {
        reach -= 1;
    }
    let mut from = 1;
    while !inside.is_char_boundary(from) {
        from += 1;
    }
    while let Some(found) = inside.get(from..reach)?.find(mark.sign) {
        let end = from + found;
        let after = inside[end + mark.sign.len()..].chars().next();
        let tight = !inside[..end].ends_with(char::is_whitespace);
        if tight && (mark.anywhere || !after.is_some_and(char::is_alphanumeric)) {
            return Some(end);
        }
        from = end + mark.sign.len();
    }
    None
}

/// The length of a web address at the start of the text, without the
/// punctuation that ends the sentence.
pub(super) fn address(text: &str) -> Option<usize> {
    if !["http://", "https://", "ftp://", "mailto:"].iter().any(|s| text.starts_with(s)) {
        return None;
    }
    let mut end = text
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '[' | ']'))
        .unwrap_or(text.len());
    while let Some(c) = text[..end].chars().next_back() {
        let opened = c == ')' && text[..end].matches('(').count() >= text[..end].matches(')').count();
        if !matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '\'') || opened {
            break;
        }
        end -= c.len_utf8();
    }
    (end > 8).then_some(end)
}

pub(super) fn link(href: &str, label: &str) -> String {
    format!("<a href=\"{}\">{label}</a>", escape_attribute(href))
}

pub(super) fn picture(source: &str, alt: &str) -> String {
    format!("<img src=\"{}\" alt=\"{}\"/>", escape_attribute(source), escape_attribute(alt))
}

/// A name for an anchor from a title or a label.
pub(super) fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.starts_with(|c: char| c.is_ascii_digit()) || out.is_empty() {
        format!("s-{out}")
    } else {
        out.to_owned()
    }
}

pub(super) fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// A number or a letter that marks an item of a list, `1.` `a)` `(iv)`, with
/// the kind of list and the length of the marker with its space.
pub(super) fn enumerator(line: &str) -> Option<(&'static str, u32, usize)> {
    let open = line.starts_with('(');
    let rest = &line[usize::from(open)..];
    let end = rest.find(['.', ')']).filter(|&e| e > 0 && e <= 6)?;
    if open && rest.as_bytes()[end] != b')' {
        return None;
    }
    let after = &rest[end + 1..];
    if !after.is_empty() && !after.starts_with(' ') {
        return None;
    }
    let name = &rest[..end];
    let length = usize::from(open) + end + 1 + (after.len() - after.trim_start().len());
    let letter = name.bytes().next()?;
    if let Ok(number) = name.parse() {
        return Some(("1", number, length));
    }
    if name == "#" {
        return Some(("1", 1, length));
    }
    if name.len() == 1 && letter.is_ascii_alphabetic() && !matches!(letter, b'i' | b'I') {
        let kind = if letter.is_ascii_lowercase() { "a" } else { "A" };
        return Some((kind, u32::from(letter.to_ascii_lowercase() - b'a') + 1, length));
    }
    for kind in ["i", "I"] {
        let lower = name.to_ascii_lowercase();
        let fits = if kind == "i" {
            name.bytes().all(|b| b.is_ascii_lowercase())
        } else {
            name.bytes().all(|b| b.is_ascii_uppercase())
        };
        let found = (1..50).find(|&n| crate::util::numbers::roman(n).to_ascii_lowercase() == lower);
        if let Some(number) = found.filter(|_| fits) {
            return Some((kind, number, length));
        }
    }
    None
}

pub(super) fn open_list(kind: &str, start: u32) -> String {
    let mut out = "<ol".to_owned();
    if kind != "1" {
        out.push_str(&format!(" type=\"{kind}\""));
    }
    if start != 1 {
        out.push_str(&format!(" start=\"{start}\""));
    }
    out.push('>');
    out
}
