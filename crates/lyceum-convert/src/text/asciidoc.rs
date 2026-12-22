//! AsciiDoc, as Asciidoctor reads it.
use super::marks::{address, inline, link, mark, picture, word_before, Dialect, Mark};
use crate::book::build::{escape, escape_attribute};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;

#[derive(Default)]
struct Adoc {
    attributes: FxHashMap<String, String>,
    /// Titles by the anchor they get, to name links that have no text.
    titles: FxHashMap<String, String>,
    /// Notes written in the middle of the text.
    notes: RefCell<Vec<String>>,
}

const MARKS: &[Mark] = &[
    Mark { sign: "**", tags: &["strong"], verbatim: false, anywhere: true },
    Mark { sign: "__", tags: &["em"], verbatim: false, anywhere: true },
    Mark { sign: "``", tags: &["code"], verbatim: false, anywhere: true },
    Mark { sign: "##", tags: &["mark"], verbatim: false, anywhere: true },
    mark("*", &["strong"]),
    mark("_", &["em"]),
    mark("`", &["code"]),
    mark("#", &["mark"]),
    Mark { sign: "^", tags: &["sup"], verbatim: false, anywhere: true },
    Mark { sign: "~", tags: &["sub"], verbatim: false, anywhere: true },
];

/// `name:target[text]` at the start: the target, the text and the length.
fn makro<'t>(text: &'t str, name: &str) -> Option<(&'t str, &'t str, usize)> {
    let rest = text.strip_prefix(name)?;
    let open = rest.find('[')?;
    if rest[..open].contains(char::is_whitespace) {
        return None;
    }
    let mut close = open + 1;
    while let Some(found) = rest[close..].find(']') {
        close += found;
        if !rest[..close].ends_with('\\') {
            return Some((&rest[..open], &rest[open + 1..close], name.len() + close + 1));
        }
        close += 1;
    }
    None
}

/// The first value of a list like `Alt text, 200, 100, link=x`, and one by name.
fn listed<'t>(list: &'t str, name: &str) -> Option<&'t str> {
    let mut parts = list.split(',').map(str::trim);
    if name.is_empty() {
        return parts.next().filter(|p| !p.contains('=')).map(|p| p.trim_matches('"'));
    }
    parts.find_map(|p| p.strip_prefix(name)?.strip_prefix('=')).map(|p| p.trim_matches('"'))
}

impl Dialect for Adoc {
    fn marks(&self) -> &'static [Mark] {
        MARKS
    }

    fn special(&self, text: &str, at: usize, out: &mut String, depth: usize) -> Option<usize> {
        let rest = &text[at..];
        let shown = |text: &str| {
            let mut out = String::new();
            inline(self, text, &mut out, depth + 1);
            out
        };
        match rest.as_bytes()[0] {
            b'\\' => {
                let next = rest[1..].chars().next().filter(|c| "*_`#^~{<+:".contains(*c))?;
                out.push_str(&escape(next.encode_utf8(&mut [0; 4])));
                Some(at + 1 + next.len_utf8())
            }
            b'+' => {
                let sign = ["+++", "++", "+"].into_iter().find(|s| rest.starts_with(s))?;
                let inside = &rest[sign.len()..];
                let end = inside.find(sign).filter(|&e| e > 0 && !inside.starts_with(' '))?;
                if sign.len() == 1 && word_before(text, at) {
                    return None;
                }
                out.push_str(&if sign.len() == 3 {
                    inside[..end].to_owned()
                } else {
                    escape(&inside[..end])
                });
                Some(at + end + 2 * sign.len())
            }
            b'{' => {
                let end = rest.find('}')?;
                let name = rest[1..end].to_ascii_lowercase();
                let value = self.attributes.get(&name).map(String::as_str).or(match name.as_str() {
                    "nbsp" => Some("\u{a0}"),
                    "zwsp" => Some("\u{200b}"),
                    "amp" => Some("&"),
                    "lt" => Some("<"),
                    "gt" => Some(">"),
                    "apos" | "rsquo" => Some("’"),
                    "lsquo" => Some("‘"),
                    "ldquo" => Some("“"),
                    "rdquo" => Some("”"),
                    "deg" => Some("°"),
                    "plus" => Some("+"),
                    "asterisk" => Some("*"),
                    "empty" | "blank" | "sp" => Some(" "),
                    _ => None,
                })?;
                if depth > 6 || value.contains(&rest[..=end]) {
                    out.push_str(&escape(value));
                } else {
                    out.push_str(&shown(value));
                }
                Some(at + end + 1)
            }
            b'<' if rest.starts_with("<<") => {
                let end = rest.find(">>")?;
                let (place, label) = rest[2..end].split_once(',').unwrap_or((&rest[2..end], ""));
                self.refer(place.trim(), label.trim(), out);
                Some(at + end + 2)
            }
            b'[' => {
                if let Some(inside) = rest.strip_prefix("[[") {
                    let end = inside.find("]]")?;
                    let name = inside[..end].split(',').next()?;
                    out.push_str(&format!("<span id=\"{}\"></span>", escape_attribute(name)));
                    return Some(at + end + 4);
                }
                // `[.role]#text#`: the role is for a stylesheet that is not here.
                let end = rest.find(']').filter(|&e| rest[1..e].starts_with(['.', '#']))?;
                rest[end + 1..].starts_with(['#', '*', '_', '`']).then_some(at + end + 1)
            }
            b'(' if rest.starts_with("((") => {
                // A word for the index; three parentheses hide it.
                let hidden = rest.starts_with("(((");
                let end = rest.find("))")?;
                if hidden {
                    return Some(at + end + 2 + usize::from(rest[end + 2..].starts_with(')')));
                }
                out.push_str(&shown(&rest[2..end]));
                Some(at + end + 2)
            }
            b'\n' if text[..at].ends_with(" +") => {
                let kept = out.trim_end_matches([' ', '+']).len();
                out.truncate(kept);
                out.push_str("<br/>\n");
                Some(at + 1)
            }
            b'"' | b'\'' if rest[1..].starts_with('`') => {
                let quote = &rest[..1];
                let end = 2 + rest[2..].find(&format!("`{quote}"))?;
                let (open, close) = if quote == "\"" { ("“", "”") } else { ("‘", "’") };
                out.push_str(&format!("{open}{}{close}", shown(&rest[2..end])));
                Some(at + end + 2)
            }
            byte if byte.is_ascii_alphabetic() && !word_before(text, at) => {
                if let Some(length) = address(rest) {
                    let url = &rest[..length];
                    let (label, end) = match makro(&rest[length..], "") {
                        Some(("", label, end)) => (listed_label(label), end),
                        _ => ("", 0),
                    };
                    let label = if label.is_empty() { escape(url) } else { shown(label) };
                    out.push_str(&link(url, &label));
                    return Some(at + length + end);
                }
                for name in [
                    "link:",
                    "xref:",
                    "image:",
                    "footnote:",
                    "footnoteref:",
                    "kbd:",
                    "btn:",
                    "menu:",
                    "pass:",
                    "stem:",
                    "latexmath:",
                    "asciimath:",
                    "icon:",
                    "anchor:",
                    "indexterm:",
                    "indexterm2:",
                ] {
                    let Some((target, inside, length)) = makro(rest, name) else { continue };
                    if target.starts_with(':') {
                        continue;
                    }
                    match name {
                        "link:" => {
                            let label = listed_label(inside);
                            let label = if label.is_empty() { escape(target) } else { shown(label) };
                            out.push_str(&link(target, &label));
                        }
                        "xref:" => self.refer(target, inside, out),
                        "image:" => {
                            let shown = picture(&self.picture_path(target), listed(inside, "").unwrap_or(""));
                            out.push_str(&match listed(inside, "link") {
                                Some(href) => link(href, &shown),
                                None => shown,
                            });
                        }
                        "footnote:" | "footnoteref:" => {
                            let note = shown(if name == "footnoteref:" {
                                inside.split_once(',').map_or(inside, |n| n.1)
                            } else {
                                inside
                            });
                            let mut notes = self.notes.borrow_mut();
                            // The same note again, by its name.
                            if inside.is_empty() && !target.is_empty() {
                                out.push_str("<sup>*</sup>");
                            } else {
                                notes.push(note);
                                let n = notes.len();
                                out.push_str(&format!(
                                    "<sup><a epub:type=\"noteref\" href=\"#note-{n}\">{n}</a></sup>"
                                ));
                            }
                        }
                        "pass:" => out.push_str(inside),
                        "anchor:" => {
                            out.push_str(&format!("<span id=\"{}\"></span>", escape_attribute(target)))
                        }
                        "icon:" | "indexterm:" => {}
                        "indexterm2:" => out.push_str(&escape(inside)),
                        "menu:" => out.push_str(&format!("<b>{} › {}</b>", escape(target), escape(inside))),
                        _ => {
                            let tag = if name == "btn:" { "b" } else { "code" };
                            out.push_str(&format!("<{tag}>{}</{tag}>", escape(inside)));
                        }
                    }
                    return Some(at + length);
                }
                None
            }
            _ => None,
        }
    }
}

fn listed_label(label: &str) -> &str {
    let label = label.split(",window").next().unwrap_or(label).split(",role").next().unwrap_or(label);
    label.trim_end_matches('^').trim_matches('"')
}

impl Adoc {
    fn refer(&self, place: &str, label: &str, out: &mut String) {
        let place = place.trim_start_matches('#');
        let href = match place.split_once(".adoc") {
            Some((file, rest)) => format!("{file}.adoc{rest}"),
            None => format!("#{place}"),
        };
        let named = self.titles.get(place).map(String::as_str).unwrap_or(place);
        out.push_str(&link(&href, &escape(if label.is_empty() { named } else { label })));
    }

    fn picture_path(&self, target: &str) -> String {
        match self.attributes.get("imagesdir").filter(|d| !d.is_empty() && !target.contains("://")) {
            Some(folder) => format!("{}/{target}", folder.trim_end_matches('/')),
            None => target.to_owned(),
        }
    }
}

fn attribute(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.strip_prefix(':')?.split_once(':')?;
    let fits = !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'!'));
    (fits && (value.is_empty() || value.starts_with(' '))).then(|| (name, value.trim()))
}

fn title(line: &str) -> Option<(usize, &str)> {
    let sign = if line.starts_with('#') { b'#' } else { b'=' };
    let level = line.bytes().take_while(|&b| b == sign).count();
    let text = line[level..].strip_prefix(' ')?.trim();
    (level > 0 && level <= 6 && !text.is_empty())
        .then(|| (level, text.trim_end_matches(char::from(sign)).trim()))
}

pub(super) fn looks_like(head: &str) -> bool {
    let mut score = 0;
    for line in head.lines() {
        if line.starts_with('=') && title(line).is_some() {
            score += 2;
        }
        if attribute(line).is_some_and(|a| {
            matches!(
                a.0,
                "toc"
                    | "doctype"
                    | "icons"
                    | "author"
                    | "imagesdir"
                    | "sectnums"
                    | "source-highlighter"
                    | "revdate"
                    | "lang"
            )
        }) {
            score += 2;
        }
        if line.starts_with("image::")
            || line.starts_with("include::")
            || line.starts_with("[source")
            || line == "|==="
        {
            score += 2;
        }
    }
    score >= 4
}

struct Writer {
    dialect: Adoc,
    out: String,
    ids: FxHashSet<String>,
    facts: Vec<(&'static str, String)>,
}

pub(super) fn to_html(text: &str) -> (String, Vec<(&'static str, String)>) {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let mut dialect = Adoc::default();
    let mut anchor = None;
    for line in &lines {
        if let Some((name, value)) = attribute(line) {
            dialect.attributes.insert(name.trim_matches('!').to_ascii_lowercase(), value.to_owned());
        }
        if let Some((_, text)) = title(line) {
            dialect.titles.insert(anchor.take().unwrap_or_else(|| anchor_of(text)), text.to_owned());
        } else {
            anchor = line
                .strip_prefix("[[")
                .and_then(|l| l.strip_suffix("]]"))
                .or(line.strip_prefix("[#").and_then(|l| l.strip_suffix(']')))
                .map(str::to_owned);
        }
    }
    let mut writer = Writer {
        dialect,
        out: String::with_capacity(text.len() * 5 / 4),
        ids: FxHashSet::default(),
        facts: Vec::new(),
    };
    let start = writer.header(&lines);
    writer.blocks(&lines[start..], 0);
    let notes = std::mem::take(&mut *writer.dialect.notes.borrow_mut());
    if !notes.is_empty() {
        writer.out.push_str("<hr/>\n");
    }
    for (i, note) in notes.iter().enumerate() {
        let n = i + 1;
        writer
            .out
            .push_str(&format!("<aside epub:type=\"footnote\" id=\"note-{n}\"><p>{n} {note}</p></aside>\n"));
    }
    (writer.out, writer.facts)
}

/// The anchor Asciidoctor gives a title.
fn anchor_of(text: &str) -> String {
    let mut out = String::from("_");
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if matches!(c, ' ' | '-' | '.' | '_') && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_owned()
}

/// What stands above a block, between brackets or after a dot.
#[derive(Default)]
struct Above<'t> {
    list: &'t str,
    title: Option<&'t str>,
    id: Option<&'t str>,
}

const FENCES: [(&str, &str); 10] = [
    ("----", "listing"),
    ("....", "literal"),
    ("====", "example"),
    ("****", "sidebar"),
    ("____", "quote"),
    ("++++", "pass"),
    ("////", "comment"),
    ("```", "listing"),
    ("|===", "table"),
    ("--", "open"),
];

fn fence(line: &str) -> Option<&'static str> {
    FENCES.iter().find_map(|(sign, kind)| {
        let exact = line == *sign
            || (*kind == "listing" && *sign == "```" && line.starts_with("```") && !line[3..].contains('`'));
        let longer = sign.len() == 4
            && *kind != "table"
            && line.starts_with(sign)
            && line.bytes().all(|b| b == sign.as_bytes()[0]);
        (exact || longer).then_some(*kind)
    })
}

/// The sign of an item, with its depth, and the text after it.
fn item(line: &str) -> Option<(char, usize, &str)> {
    let text = line.trim_start();
    let first = text.chars().next()?;
    let count = text.chars().take_while(|&c| c == first).count();
    let rest = text.get(count * first.len_utf8()..)?;
    match first {
        '*' | '.' if count <= 5 && rest.starts_with(' ') => Some((first, count, rest.trim())),
        '-' if count == 1 && rest.starts_with(' ') => Some((first, 1, rest.trim())),
        c if c.is_ascii_digit() => {
            let digits = text.bytes().take_while(u8::is_ascii_digit).count();
            let rest = text[digits..].strip_prefix(". ").filter(|_| digits < 4)?;
            Some(('1', 1, rest.trim()))
        }
        '<' => {
            // The number of a remark on the code above.
            let (n, rest) = text[1..].split_once("> ")?;
            n.bytes().all(|b| b.is_ascii_digit() || b == b'.').then(|| ('<', 1, rest.trim()))
        }
        _ => None,
    }
}

/// `term:: meaning`
fn term(line: &str) -> Option<(&str, usize, &str)> {
    let at = line.find("::")?;
    let signs = line[at..].bytes().take_while(|&b| b == b':').count();
    let rest = &line[at + signs..];
    (at > 0 && (rest.is_empty() || rest.starts_with(' ')) && signs <= 4)
        .then(|| (line[..at].trim(), signs, rest.trim()))
}

impl Writer {
    fn words(&mut self, text: &str) {
        inline(&self.dialect, text, &mut self.out, 0);
    }

    /// The title of the book, its authors and its attributes: the lines
    /// before the first blank one.
    fn header(&mut self, lines: &[&str]) -> usize {
        let mut at = lines
            .iter()
            .take_while(|l| {
                l.is_empty() || l.starts_with("//") && !l.starts_with("////") || attribute(l).is_some()
            })
            .count();
        let mut named = false;
        if let Some((1, text)) = lines.get(at).and_then(|l| title(l)) {
            self.facts.push(("title", text.to_owned()));
            self.out.push_str("<h1>");
            self.words(text);
            self.out.push_str("</h1>\n");
            at += 1;
            named = true;
        }
        while let Some(line) = lines.get(at).filter(|l| !l.is_empty() && named) {
            if attribute(line).is_none() && !line.starts_with("//") {
                if line.starts_with(|c: char| c.is_alphabetic())
                    && !self.facts.iter().any(|f| f.0 == "author")
                {
                    let names: Vec<&str> =
                        line.split(';').map(|n| n.split('<').next().unwrap_or(n).trim()).collect();
                    self.facts.push(("author", names.join(" & ")));
                } else {
                    // `v1.0, 2020-01-01: remark`
                    let date = line
                        .split([',', ':'])
                        .map(str::trim)
                        .find(|p| p.len() >= 8 && p.starts_with(|c: char| c.is_ascii_digit()));
                    self.facts.extend(date.map(|d| ("published", d.to_owned())));
                }
            }
            at += 1;
        }
        for (name, field) in [
            ("author", "author"),
            ("lang", "language"),
            ("description", "description"),
            ("keywords", "subjects"),
            ("revdate", "published"),
            ("doctitle", "title"),
            ("isbn", "isbn"),
        ] {
            if let Some(value) = self.dialect.attributes.get(name).filter(|v| !v.is_empty()) {
                if !self.facts.iter().any(|f| f.0 == field) {
                    self.facts.push((field, value.clone()));
                }
            }
        }
        at
    }

    fn blocks(&mut self, lines: &[&str], depth: usize) {
        let mut above = Above::default();
        let mut at = 0;
        while at < lines.len() {
            let line = lines[at];
            if line.is_empty() {
                at += 1;
                continue;
            }
            if line == "+" || line == "'''" || line == "<<<" || line == "***" || line == "---" {
                self.out.push_str(if line == "+" || line == "<<<" { "" } else { "<hr/>\n" });
                at += 1;
                continue;
            }
            if let Some(kind) = fence(line) {
                let close =
                    lines[at + 1..].iter().position(|l| *l == line || line.starts_with("```") && *l == "```");
                let end = close.map_or(lines.len(), |c| at + 1 + c);
                self.fenced(kind, &lines[at + 1..end], std::mem::take(&mut above), depth);
                at = end + 1;
                continue;
            }
            if line.starts_with("//")
                || attribute(line).is_some()
                || line.starts_with("include::")
                || line.starts_with("ifdef::")
                || line.starts_with("ifndef::")
                || line.starts_with("endif::")
                || line.starts_with("toc::")
            {
                at += 1;
                continue;
            }
            if let Some(inside) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                match inside.strip_prefix('[').and_then(|i| i.strip_suffix(']')).or(inside.strip_prefix('#'))
                {
                    Some(id) => above.id = id.split(',').next(),
                    None => above.list = inside,
                }
                at += 1;
                continue;
            }
            if let Some(text) = line.strip_prefix('.').filter(|t| !t.starts_with(['.', ' '])) {
                above.title = Some(text);
                at += 1;
                continue;
            }
            if let Some((level, text)) = title(line) {
                let id = above.id.map_or_else(|| anchor_of(text), str::to_owned);
                let id = if self.ids.insert(id.clone()) {
                    format!(" id=\"{}\"", escape_attribute(&id))
                } else {
                    String::new()
                };
                self.out.push_str(&format!("<h{level}{id}>"));
                self.words(text);
                self.out.push_str(&format!("</h{level}>\n"));
                above = Above::default();
                at += 1;
                continue;
            }
            if let Some(id) = above.id.take() {
                self.out.push_str(&format!("<span id=\"{}\"></span>", escape_attribute(id)));
            }
            if let Some((target, inside, _)) = makro(line, "image::") {
                let shown = picture(&self.dialect.picture_path(target), listed(inside, "").unwrap_or(""));
                self.out.push_str(&format!("<figure>{shown}"));
                if let Some(title) = above.title.take() {
                    self.out.push_str("<figcaption>");
                    self.words(title);
                    self.out.push_str("</figcaption>");
                }
                self.out.push_str("</figure>\n");
                above = Above::default();
                at += 1;
                continue;
            }
            if item(line).is_some() || term(line).is_some() {
                self.titled(above.title.take());
                at += self.list(&lines[at..], depth);
                above = Above::default();
                continue;
            }
            let count = 1 + lines[at + 1..]
                .iter()
                .take_while(|l| {
                    !l.is_empty()
                        && fence(l).is_none()
                        && **l != "+"
                        && !(l.starts_with('[') && l.ends_with(']'))
                })
                .count();
            let block = &lines[at..at + count];
            at += count;
            let kind = above.list.split([',', '%', '.']).next().unwrap_or("").trim();
            if line.starts_with(' ') && kind != "normal"
                || matches!(kind, "source" | "listing" | "literal" | "stem" | "latexmath")
            {
                self.titled(above.title.take());
                let least = block.iter().map(|l| super::marks::indent_of(l)).min().unwrap_or(0);
                let text: Vec<&str> = block.iter().map(|l| &l[least..]).collect();
                self.out.push_str(&format!("<pre><code>{}</code></pre>\n", escape(&text.join("\n"))));
            } else if matches!(kind, "quote" | "verse") {
                self.fenced(kind, block, std::mem::take(&mut above), depth);
            } else {
                self.titled(above.title.take());
                let text = block.join("\n");
                let admonition = ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"];
                let said =
                    admonition.iter().find_map(|a| Some((*a, text.strip_prefix(a)?.strip_prefix(": ")?)));
                let said =
                    said.or_else(|| admonition.iter().find(|a| **a == kind).map(|a| (*a, text.as_str())));
                match said {
                    Some((name, text)) => {
                        self.out
                            .push_str(&format!("<div class=\"box\"><p><strong>{}</strong> ", capital(name)));
                        self.words(text);
                        self.out.push_str("</p></div>\n");
                    }
                    None => {
                        self.out.push_str("<p>");
                        self.words(&text);
                        self.out.push_str("</p>\n");
                    }
                }
            }
            above = Above::default();
        }
    }

    fn titled(&mut self, title: Option<&str>) {
        if let Some(title) = title {
            self.out.push_str("<p><strong>");
            self.words(title);
            self.out.push_str("</strong></p>\n");
        }
    }

    fn fenced(&mut self, kind: &str, lines: &[&str], above: Above, depth: usize) {
        let named = above.list.split([',', '%', '.']).next().unwrap_or("").trim();
        let kind = if depth > 16 {
            "literal"
        } else if matches!(kind, "open" | "example" | "quote") && !named.is_empty() {
            named
        } else {
            kind
        };
        if kind != "table" {
            self.titled(above.title);
        }
        match kind {
            "comment" => {}
            "pass" => self.out.push_str(&lines.join("\n")),
            "listing" | "literal" | "source" => {
                self.out.push_str(&format!("<pre><code>{}</code></pre>\n", escape(&lines.join("\n"))));
            }
            "quote" | "verse" => {
                self.out.push_str("<blockquote>");
                if kind == "verse" {
                    self.out.push_str("<p class=\"verse\">");
                    for (i, line) in lines.iter().enumerate() {
                        self.out.push_str(if i > 0 { "<br/>\n" } else { "" });
                        self.words(line);
                    }
                    self.out.push_str("</p>");
                } else {
                    self.blocks(lines, depth + 1);
                }
                let by: Vec<&str> = above
                    .list
                    .split(',')
                    .skip(1)
                    .map(|p| p.trim().trim_matches('"'))
                    .filter(|p| !p.is_empty())
                    .collect();
                if !by.is_empty() {
                    self.out.push_str("<p>— ");
                    self.words(&by.join(", "));
                    self.out.push_str("</p>");
                }
                self.out.push_str("</blockquote>\n");
            }
            "table" => self.table(lines, &above, depth),
            _ => {
                self.out.push_str(if kind == "open" { "<div>" } else { "<div class=\"box\">" });
                if matches!(kind, "NOTE" | "TIP" | "IMPORTANT" | "WARNING" | "CAUTION") {
                    self.out.push_str(&format!("<p><strong>{}</strong></p>", capital(kind)));
                }
                self.blocks(lines, depth + 1);
                self.out.push_str("</div>\n");
            }
        }
    }

    fn list(&mut self, lines: &[&str], depth: usize) -> usize {
        // The lists open, from the outer one: sign, depth and closing tag.
        let mut open: Vec<(char, usize, &str)> = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            let line = lines[at];
            let (sign, level, text) = match (item(line), term(line)) {
                (Some(found), _) => found,
                (None, Some((name, signs, meaning))) => {
                    let place = open.iter().position(|o| (o.0, o.1) == (':', signs));
                    let keep = place.map_or(open.len(), |p| p + 1);
                    self.unwind(&mut open, keep);
                    match place {
                        Some(_) => self.out.push_str("</dd>"),
                        None => {
                            self.out.push_str("<dl>");
                            open.push((':', signs, "</dd></dl>"));
                        }
                    }
                    self.out.push_str("<dt>");
                    self.words(name);
                    self.out.push_str("</dt><dd>");
                    at += 1;
                    let count = lines[at..]
                        .iter()
                        .take_while(|l| {
                            !l.is_empty()
                                && item(l).is_none()
                                && term(l).is_none()
                                && **l != "+"
                                && fence(l).is_none()
                        })
                        .count();
                    let mut whole = vec![meaning];
                    whole.extend(lines[at..at + count].iter().map(|l| l.trim()));
                    self.words(whole.join("\n").trim());
                    at += count;
                    at += self.attached(&lines[at..], depth);
                    let Some(gap) = self.goes_on(&lines[at..]) else { break };
                    at += gap;
                    continue;
                }
                _ => break,
            };
            let place = open.iter().position(|o| (o.0, o.1) == (sign, level));
            let keep = place.map_or(open.len(), |p| p + 1);
            self.unwind(&mut open, keep);
            if place.is_some() {
                self.out.push_str("</li>");
            } else {
                let ordered = matches!(sign, '.' | '1' | '<');
                self.out.push_str(if ordered { "<ol>" } else { "<ul>" });
                open.push((sign, level, if ordered { "</li></ol>" } else { "</li></ul>" }));
            }
            self.out.push_str("<li>");
            at += 1;
            let count = lines[at..]
                .iter()
                .take_while(|l| {
                    !l.is_empty()
                        && item(l).is_none()
                        && term(l).is_none()
                        && **l != "+"
                        && fence(l).is_none()
                })
                .count();
            let mut whole = vec![text];
            whole.extend(lines[at..at + count].iter().map(|l| l.trim()));
            let whole = whole.join("\n");
            let done = [("[ ] ", "☐ "), ("[x] ", "☑ "), ("[*] ", "☑ ")];
            match done.iter().find_map(|(s, shown)| Some((whole.strip_prefix(s)?, shown))) {
                Some((text, shown)) => {
                    self.out.push_str(shown);
                    self.words(text);
                }
                None => self.words(&whole),
            }
            at += count;
            at += self.attached(&lines[at..], depth);
            let Some(gap) = self.goes_on(&lines[at..]) else { break };
            at += gap;
        }
        self.unwind(&mut open, 0);
        self.out.push('\n');
        at.max(1)
    }

    /// Blank lines before the next item, when there is one.
    fn goes_on(&self, lines: &[&str]) -> Option<usize> {
        let gap = lines.iter().take_while(|l| l.is_empty()).count();
        lines.get(gap).filter(|l| item(l).is_some() || term(l).is_some()).map(|_| gap)
    }

    fn unwind(&mut self, open: &mut Vec<(char, usize, &str)>, keep: usize) {
        while open.len() > keep {
            let end = open.pop().map_or("", |o| o.2);
            self.out.push_str(end);
        }
    }

    /// Blocks joined to an item by a line with a plus.
    fn attached(&mut self, lines: &[&str], depth: usize) -> usize {
        let mut at = 0;
        while lines.get(at) == Some(&"+") {
            let mut end = at + 1;
            // Its attributes come first, then the block.
            while lines.get(end).is_some_and(|l| {
                l.starts_with('[') && l.ends_with(']')
                    || l.starts_with('.') && !l.starts_with("..") && !l.starts_with(". ")
            }) {
                end += 1;
            }
            let Some(first) = lines.get(end) else { break };
            if fence(first).is_some() {
                let close = lines[end + 1..].iter().position(|l| l == first);
                end = close.map_or(lines.len(), |c| end + c + 2);
            } else {
                end += lines[end..]
                    .iter()
                    .take_while(|l| !l.is_empty() && **l != "+" && item(l).is_none())
                    .count();
            }
            self.blocks(&lines[at + 1..end], depth + 1);
            at = end.max(at + 1);
        }
        at
    }

    fn table(&mut self, lines: &[&str], above: &Above, depth: usize) {
        let mut cells: Vec<(usize, usize, char, String)> = Vec::new();
        let mut columns = 0;
        let declared = above.list.split_once("cols=").map(|c| c.1);
        if let Some(list) = declared {
            let list = list.trim_start_matches('"').split('"').next().unwrap_or("");
            let list = if declared.is_some_and(|d| d.starts_with('"')) {
                list
            } else {
                list.split(',').next().unwrap_or("")
            };
            for part in list.split([',', ';']) {
                columns += part.split_once('*').and_then(|(n, _)| n.trim().parse().ok()).unwrap_or(1);
            }
        }
        let mut first_line = 0;
        for line in lines {
            let mut rest = *line;
            let mut count = 0;
            while let Some(bar) = rest.find('|').filter(|&b| !rest[..b].ends_with('\\')) {
                // What stands right before the bar tells about the next cell.
                let before = &rest[..bar];
                let sign = before.rsplit([' ', '|']).next().unwrap_or("");
                let is_sign = !sign.is_empty()
                    && sign.chars().all(|c| c.is_ascii_digit() || "+.*<>^aehlmdsv".contains(c))
                    && (sign.contains(['+', '*', '<', '>', '^'])
                        || sign.len() == 1
                            && sign.chars().all(|c| "aehlmdsv".contains(c))
                            && (count > 0 || bar == 1));
                let text = if is_sign { &before[..before.len() - sign.len()] } else { before };
                if let Some(cell) = cells.last_mut() {
                    cell.3.push_str(text.trim_end());
                }
                let spans = sign.split_once('+').filter(|_| is_sign).map_or("", |s| s.0);
                let (across, down) = spans.split_once('.').unwrap_or((spans, ""));
                let kind =
                    sign.chars().next_back().filter(|c| is_sign && c.is_ascii_alphabetic()).unwrap_or('d');
                cells.push((across.parse().unwrap_or(1), down.parse().unwrap_or(1), kind, String::new()));
                count += 1;
                rest = rest[bar + 1..].trim_start();
            }
            if let Some(cell) = cells.last_mut() {
                cell.3.push_str(rest);
                cell.3.push('\n');
            }
            if first_line == 0 {
                first_line = count;
            }
        }
        let columns = if columns > 0 { columns } else { first_line.max(1) }.min(200);
        let blank_after_first = lines
            .iter()
            .position(|l| l.starts_with('|'))
            .is_some_and(|f| lines.get(f + 1) == Some(&"") && f == 0);
        let head = above.list.contains("header") || blank_after_first && first_line == columns;
        self.out.push_str("<table>");
        if let Some(title) = above.title {
            self.out.push_str("<caption>");
            self.words(title);
            self.out.push_str("</caption>");
        }
        // Columns still taken by cells of the rows above.
        let mut taken = vec![0usize; columns];
        let mut column = 0;
        let mut row = 0;
        for (across, down, kind, text) in &cells {
            while column < columns && taken[column] > 0 {
                taken[column] -= 1;
                column += 1;
            }
            if column >= columns {
                self.out.push_str("</tr>");
                (column, row) = (0, row + 1);
                while column < columns && taken[column] > 0 {
                    taken[column] -= 1;
                    column += 1;
                }
            }
            if column == 0
                || self.out.ends_with("</tr>")
                || self.out.ends_with("<table>")
                || self.out.ends_with("</caption>")
            {
                self.out.push_str("<tr>");
            }
            let tag = if head && row == 0 || *kind == 'h' { "th" } else { "td" };
            self.out.push_str(&format!("<{tag}"));
            for (name, n) in [("colspan", *across), ("rowspan", *down)] {
                if n > 1 {
                    self.out.push_str(&format!(" {name}=\"{}\"", n.min(1000)));
                }
            }
            self.out.push('>');
            let text = text.trim();
            if *kind == 'a' && depth < 8 {
                self.blocks(&text.lines().collect::<Vec<_>>(), depth + 1);
            } else {
                self.words(&text.replace("\\|", "|"));
            }
            self.out.push_str(&format!("</{tag}>"));
            for place in taken.iter_mut().skip(column).take(*across) {
                *place = down - 1;
            }
            column += across;
        }
        if !cells.is_empty() {
            self.out.push_str("</tr>");
        }
        self.out.push_str("</table>\n");
    }
}

fn capital(word: &str) -> String {
    let mut out = word.to_ascii_lowercase();
    out[..1].make_ascii_uppercase();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_what_people_write() {
        let (html, facts) = to_html(
            "= Book\nAna Lima <a@b.c>\n:product: Thing\n\n== One\n\nSome *bold* _soft_ `code` {product} https://a.org[a link], <<_two>>.footnote:[A *note*]\n\n\
             * first\n** inner\n* second\n+\n----\nint x;\n----\n\n//-\n\nterm:: meaning\n\n.Caption\n|===\n|A |B\n\n|1 |2\n2+|3\n|===\n\nNOTE: Careful\n\n[quote, Someone]\n____\nSaid.\n____\n\n== Two\n\nimage::p.png[Alt]\n",
        );
        for piece in [
            "<h1>Book</h1>",
            "<h2 id=\"_one\">One</h2>",
            "<strong>bold</strong> <em>soft</em> <code>code</code> Thing <a href=\"https://a.org\">a link</a>, <a href=\"#_two\">Two</a>.",
            "<ul><li>first<ul><li>inner</li></ul></li><li>second<pre><code>int x;</code></pre>\n</li></ul>",
            "<dl><dt>term</dt><dd>meaning</dd></dl>",
            "<caption>Caption</caption><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr><tr><td colspan=\"2\">3</td></tr>",
            "<strong>Note</strong> Careful",
            "<blockquote><p>Said.</p>\n<p>— Someone</p></blockquote>",
            "<figure><img src=\"p.png\" alt=\"Alt\"/></figure>",
            "<p>1 A <strong>note</strong></p></aside>",
        ] {
            assert!(html.contains(piece), "{piece}\n{html}");
        }
        assert_eq!(facts, [("title", "Book".to_owned()), ("author", "Ana Lima".to_owned())]);
    }
}
