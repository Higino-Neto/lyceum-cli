//! reStructuredText, the format of Python's documentation.
use super::marks::{
    address, enumerator, indent_of, inline, link, mark, open_list, picture, slug, word_before, Dialect, Mark,
};
use crate::book::build::{escape, escape_attribute};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
struct Rst {
    /// `.. _name: address` lines; an empty address is a place in the text.
    targets: FxHashMap<String, String>,
    /// `.. |name| replace:: text` and pictures, as markup.
    substitutions: FxHashMap<String, String>,
}

const MARKS: &[Mark] = &[
    Mark { sign: "``", tags: &["code"], verbatim: true, anywhere: false },
    mark("**", &["strong"]),
    mark("*", &["em"]),
];

fn key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Rst {
    fn href(&self, name: &str) -> String {
        let name = key(name);
        match self.targets.get(&name) {
            Some(target) if !target.is_empty() => match target.strip_suffix('_') {
                Some(other) if !target.contains(['/', ':']) => format!("#{}", slug(other)),
                _ => target.clone(),
            },
            _ => format!("#{}", slug(&name)),
        }
    }
}

impl Dialect for Rst {
    fn marks(&self) -> &'static [Mark] {
        MARKS
    }

    fn special(&self, text: &str, at: usize, out: &mut String, depth: usize) -> Option<usize> {
        let rest = &text[at..];
        match rest.as_bytes()[0] {
            b'\\' => {
                let next = rest[1..].chars().next()?;
                if !next.is_whitespace() {
                    out.push_str(&escape(next.encode_utf8(&mut [0; 4])));
                }
                Some(at + 1 + next.len_utf8())
            }
            b'`' if !rest.starts_with("``") && !word_before(text, at) => {
                let end = 1 + rest[1..].find('`')?;
                let inside = &rest[1..end];
                let after = &rest[end + 1..];
                if after.starts_with('_') {
                    let (label, href) =
                        match inside.rsplit_once('<').and_then(|(l, t)| Some((l, t.strip_suffix('>')?))) {
                            Some((label, target)) => {
                                let target = match target.strip_suffix('_') {
                                    Some(name) => self.href(name),
                                    None => target.split_whitespace().collect(),
                                };
                                (
                                    if label.trim().is_empty() {
                                        target.clone()
                                    } else {
                                        label.trim().to_owned()
                                    },
                                    target,
                                )
                            }
                            None => (inside.to_owned(), self.href(inside)),
                        };
                    out.push_str(&link(&href, &escape(&label)));
                    return Some(at + end + 1 + after.bytes().take_while(|&b| b == b'_').count());
                }
                // A role may come after: `x`:sub:
                let role = after.strip_prefix(':').and_then(|r| r.split_once(':')).map(|r| r.0);
                let role = role
                    .filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
                self.role(role.unwrap_or("title"), inside, out);
                Some(at + end + 1 + role.map_or(0, |r| r.len() + 2))
            }
            b':' if !word_before(text, at) => {
                let (role, after) = rest[1..].split_once(":`")?;
                if role.is_empty()
                    || !role.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_'))
                {
                    return None;
                }
                let end = after.find('`')?;
                self.role(role, &after[..end], out);
                Some(at + 1 + role.len() + 2 + end + 1)
            }
            b'|' if !word_before(text, at) => {
                let end = 1 + rest[1..].find('|')?;
                let shown = self.substitutions.get(&key(&rest[1..end]))?;
                out.push_str(shown);
                Some(at + end + 1 + usize::from(rest[end + 1..].starts_with('_')))
            }
            b'[' => {
                let end = rest.find("]_")?;
                let name = &rest[1..end];
                if name.is_empty() || name.contains(char::is_whitespace) {
                    return None;
                }
                let shown = name.trim_start_matches('#');
                let shown = if shown.is_empty() { "*" } else { shown };
                let label = escape(shown);
                out.push_str(&format!(
                    "<sup><a epub:type=\"noteref\" href=\"#fn-{}\">{label}</a></sup>",
                    slug(shown)
                ));
                Some(at + end + 2)
            }
            _ if !word_before(text, at) => {
                if let Some(length) = address(rest) {
                    out.push_str(&link(&rest[..length], &escape(&rest[..length])));
                    return Some(at + length);
                }
                // name_
                let length = rest
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
                    .count();
                let after = rest[length..].strip_prefix('_')?;
                let ends = !after.starts_with(|c: char| c.is_alphanumeric() || c == '_');
                let known = length > 0 && self.targets.contains_key(&key(&rest[..length]));
                (ends && known).then(|| {
                    out.push_str(&link(&self.href(&rest[..length]), &escape(&rest[..length])));
                    at + length + 1
                })
            }
            _ => {
                let _ = depth;
                None
            }
        }
    }
}

impl Rst {
    fn role(&self, role: &str, text: &str, out: &mut String) {
        let label = |text: &str| match text.rsplit_once('<') {
            Some((label, _)) if text.ends_with('>') && !label.trim().is_empty() => label.trim().to_owned(),
            _ => text.trim_start_matches(['~', '!']).to_owned(),
        };
        let tag = match role.rsplit(':').next().unwrap_or(role) {
            "emphasis" => "em",
            "strong" => "strong",
            "sub" | "subscript" => "sub",
            "sup" | "superscript" => "sup",
            "title" | "title-reference" | "t" => "cite",
            "ref" | "numref" | "doc" | "term" => {
                let place = text.rsplit_once('<').map_or(text, |t| t.1.trim_end_matches('>'));
                let shown = escape(&label(text));
                let known = self.targets.contains_key(&key(place));
                return out.push_str(&if known { link(&self.href(place), &shown) } else { shown });
            }
            _ => "code",
        };
        out.push_str(&format!("<{tag}>{}</{tag}>", escape(&label(text))));
    }
}

const ADORNMENTS: &str = "=-`:'\"~^_*+#<>.!$%&(),/;?@[\\]{|}";

fn adornment(line: &str) -> Option<char> {
    let line = line.trim_end();
    let first = line.chars().next()?;
    (ADORNMENTS.contains(first) && line.len() >= 2 && line.chars().all(|c| c == first)).then_some(first)
}

/// A directive, `.. name:: argument`: its name and argument.
fn directive(line: &str) -> Option<(&str, &str)> {
    let (name, argument) = line.trim_start().strip_prefix(".. ")?.split_once("::")?;
    let fits = !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'));
    fits.then(|| (name, argument.trim()))
}

pub(super) fn looks_like(head: &str) -> bool {
    let lines: Vec<&str> = head.lines().collect();
    let mut score = 0;
    for (i, line) in lines.iter().enumerate() {
        if directive(line).is_some() || line.starts_with(".. _") && line.contains(':') {
            score += 2;
        }
        if line.contains(">`_") || line.contains(":ref:`") {
            score += 2;
        }
        let above = i.checked_sub(1).map(|i| lines[i].trim_end()).unwrap_or("");
        if adornment(line).is_some()
            && !above.is_empty()
            && adornment(above).is_none()
            && line.trim_end().chars().count() >= above.chars().count()
        {
            score += 1;
        }
    }
    score >= 3
}

struct Writer {
    dialect: Rst,
    out: String,
    /// Signs of titles, in the order of their levels.
    levels: Vec<(char, bool)>,
    ids: FxHashSet<String>,
    facts: Vec<(&'static str, String)>,
    title: Option<String>,
    auto: usize,
}

/// The markup, and what the document says about the book.
pub(super) fn to_html(text: &str) -> (String, Vec<(&'static str, String)>) {
    let text = text.replace('\t', "        ");
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let mut dialect = Rst::default();
    let mut pending: Vec<String> = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let Some(rest) = line.trim_start().strip_prefix(".. ") else {
            // Names just above a title or a paragraph are places in the text.
            if !line.trim().is_empty() {
                pending.clear();
            }
            continue;
        };
        if let Some((name, target)) = rest.strip_prefix('_').and_then(split_target) {
            let mut target = target.trim().to_owned();
            let goes_on = !target.is_empty();
            for more in lines[at + 1..].iter().take_while(|l| goes_on && l.starts_with("   ")) {
                target.push_str(more.trim());
            }
            dialect.targets.insert(key(&name), target);
            pending.push(name);
        }
    }
    for line in &lines {
        let Some((name, rest)) = line.strip_prefix(".. |").and_then(|r| r.split_once('|')) else { continue };
        let Some((kind, argument)) = rest.trim().split_once("::") else { continue };
        let shown = match kind {
            "image" => picture(argument.trim(), name),
            "replace" => {
                let mut shown = String::new();
                inline(&dialect, argument.trim(), &mut shown, 0);
                shown
            }
            "unicode" => argument
                .split_whitespace()
                .filter_map(|c| {
                    let digits =
                        c.trim_start_matches("0x").trim_start_matches("U+").trim_start_matches("\\u");
                    u32::from_str_radix(digits, 16).ok().and_then(char::from_u32)
                })
                .collect(),
            _ => continue,
        };
        dialect.substitutions.insert(key(name), shown);
    }
    let mut writer = Writer {
        dialect,
        out: String::with_capacity(text.len() * 5 / 4),
        levels: Vec::new(),
        ids: FxHashSet::default(),
        facts: Vec::new(),
        title: None,
        auto: 0,
    };
    writer.blocks(&lines, 0);
    if let Some(title) = writer.title {
        writer.facts.insert(0, ("title", title));
    }
    (writer.out, writer.facts)
}

/// `name: address`, where a name with a colon stands between backquotes.
fn split_target(text: &str) -> Option<(String, &str)> {
    if let Some(quoted) = text.strip_prefix('`') {
        let (name, rest) = quoted.split_once('`')?;
        return Some((name.to_owned(), rest.strip_prefix(':')?));
    }
    let (name, target) = text.split_once(':')?;
    (target.is_empty() || target.starts_with(' ')).then(|| (name.replace('\\', ""), target))
}

fn bullet(line: &str) -> Option<usize> {
    let first = line.chars().next().filter(|c| matches!(c, '*' | '-' | '+' | '•'))?;
    let after = &line[first.len_utf8()..];
    (after.is_empty() || after.starts_with(' '))
        .then(|| first.len_utf8() + after.len() - after.trim_start().len())
}

fn field(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.strip_prefix(':')?.split_once(':')?;
    let fits = !name.is_empty() && !name.starts_with(' ') && (value.is_empty() || value.starts_with(' '));
    fits.then(|| (name, value.trim()))
}

/// Lines that belong to what starts above them: blank, or indented.
fn body(lines: &[&str], indent: usize) -> usize {
    let mut end = 0;
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        if indent_of(line) < indent {
            break;
        }
        end = i + 1;
    }
    end
}

fn dedent<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let least = lines.iter().filter(|l| !l.is_empty()).map(|l| indent_of(l)).min().unwrap_or(0);
    let mut out: Vec<&str> = lines.iter().map(|l| l.get(least..).unwrap_or("")).collect();
    while out.first().is_some_and(|l| l.is_empty()) {
        out.remove(0);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out
}

impl Writer {
    fn words(&mut self, text: &str) {
        inline(&self.dialect, text, &mut self.out, 0);
    }

    fn pre(&mut self, lines: &[&str]) {
        let text = dedent(lines).join("\n");
        self.out.push_str(&format!("<pre><code>{}</code></pre>\n", escape(&text)));
    }

    fn heading(&mut self, text: &str, sign: char, over: bool) {
        let level = self.levels.iter().position(|l| *l == (sign, over)).unwrap_or_else(|| {
            self.levels.push((sign, over));
            self.levels.len() - 1
        });
        let plain = text.replace(['*', '`'], "");
        if self.title.is_none() && level == 0 && self.out.len() < 400 {
            self.title = Some(plain.clone());
        }
        let id = slug(&plain);
        let id = if self.ids.insert(id.clone()) {
            format!(" id=\"{}\"", escape_attribute(&id))
        } else {
            String::new()
        };
        let level = (level + 1).min(6);
        self.out.push_str(&format!("<h{level}{id}>"));
        self.words(text);
        self.out.push_str(&format!("</h{level}>\n"));
    }

    fn blocks(&mut self, lines: &[&str], depth: usize) {
        if depth > 24 {
            return self.pre(lines);
        }
        let mut at = 0;
        while at < lines.len() {
            let line = lines[at];
            if line.is_empty() {
                at += 1;
                continue;
            }
            let next = lines.get(at + 1).copied().unwrap_or("");
            if indent_of(line) > 0 {
                let count = body(&lines[at..], 1);
                let inside = dedent(&lines[at..at + count]);
                self.out.push_str("<blockquote>");
                self.blocks(&inside, depth + 1);
                self.out.push_str("</blockquote>\n");
                at += count;
                continue;
            }
            // Titles: a line of signs below, and maybe one above.
            if let Some(sign) = adornment(line) {
                let below = lines.get(at + 2).copied().unwrap_or("");
                if !next.is_empty()
                    && adornment(below) == Some(sign)
                    && !next.trim().is_empty()
                    && line.len() >= 3
                    && !(sign == '=' && next.contains("  ") && line.contains(' '))
                {
                    self.heading(next.trim(), sign, true);
                    at += 3;
                    continue;
                }
                if line.len() >= 4 && next.is_empty() {
                    self.out.push_str("<hr/>\n");
                    at += 1;
                    continue;
                }
            }
            if let Some(sign) =
                adornment(next).filter(|_| next.chars().count() >= line.chars().count().min(4))
            {
                if bullet(line).is_none() || next.chars().count() >= line.chars().count() {
                    self.heading(line, sign, false);
                    at += 2;
                    continue;
                }
            }
            if line == ".." || line.starts_with(".. ") {
                let count = 1 + body(&lines[at + 1..], 1);
                self.explicit(line, &lines[at + 1..at + count], depth);
                at += count;
                continue;
            }
            if line.starts_with("__ ") {
                at += 1;
                continue;
            }
            if line.starts_with("+-") || line.starts_with("+=") {
                let count = lines[at..].iter().take_while(|l| l.starts_with(['+', '|'])).count();
                self.grid(&lines[at..at + count], depth);
                at += count;
                continue;
            }
            if line.starts_with("==") && line.contains(" =") && line.bytes().all(|b| matches!(b, b'=' | b' '))
            {
                at += self.simple(&lines[at..], depth);
                continue;
            }
            if line.starts_with("| ") || line == "|" {
                let count = lines[at..]
                    .iter()
                    .take_while(|l| l.starts_with("| ") || **l == "|" || l.starts_with("  "))
                    .count();
                self.out.push_str("<p class=\"verse\">");
                for (i, line) in lines[at..at + count].iter().enumerate() {
                    let text = line.strip_prefix('|').map(|l| l.strip_prefix(' ').unwrap_or(l));
                    if i > 0 && text.is_some() {
                        self.out.push_str("<br/>\n");
                    }
                    let text = text.unwrap_or(line);
                    self.out.push_str(&"\u{a0}".repeat(indent_of(text)));
                    self.words(text.trim());
                }
                self.out.push_str("</p>\n");
                at += count;
                continue;
            }
            if line.starts_with(">>> ") {
                let count = lines[at..].iter().take_while(|l| !l.is_empty()).count();
                self.pre(&lines[at..at + count]);
                at += count;
                continue;
            }
            if bullet(line).is_some() || enumerator(line).is_some_and(|e| e.2 < line.len()) {
                at += self.list(&lines[at..], depth);
                continue;
            }
            if field(line).is_some() {
                at += self.fields(&lines[at..], depth);
                continue;
            }
            // A term, with its meaning indented below.
            if !next.is_empty() && indent_of(next) > 0 && !line.ends_with("::") {
                self.out.push_str("<dl>");
                while at < lines.len()
                    && !lines[at].is_empty()
                    && indent_of(lines[at]) == 0
                    && lines.get(at + 1).is_some_and(|l| indent_of(l) > 0)
                {
                    let count = body(&lines[at + 1..], 1);
                    self.out.push_str("<dt>");
                    self.words(lines[at]);
                    self.out.push_str("</dt><dd>");
                    self.blocks(&dedent(&lines[at + 1..at + 1 + count]), depth + 1);
                    self.out.push_str("</dd>");
                    at += 1 + count;
                    let gap = lines[at..].iter().take_while(|l| l.is_empty()).count();
                    if lines.get(at + gap + 1).is_some_and(|l| indent_of(l) > 0) {
                        at += gap;
                    }
                }
                self.out.push_str("</dl>\n");
                continue;
            }
            let count = lines[at..].iter().take_while(|l| !l.is_empty()).count();
            let mut text = lines[at..at + count].join("\n");
            at += count;
            let literal = text.ends_with("::");
            if literal {
                text.truncate(text.len() - if text == "::" || text.ends_with(" ::") { 2 } else { 1 });
            }
            if !text.trim().is_empty() {
                self.out.push_str("<p>");
                self.words(text.trim());
                self.out.push_str("</p>\n");
            }
            if literal {
                let count = body(&lines[at..], 1);
                if count > 0 {
                    self.pre(&lines[at..at + count]);
                }
                at += count;
            }
        }
    }

    /// An item in a list or a cell: one paragraph alone goes without `<p>`.
    fn inner(&mut self, lines: &[&str], depth: usize) {
        let start = self.out.len();
        self.blocks(lines, depth + 1);
        let made = &self.out[start..];
        let alone =
            made.strip_prefix("<p>").and_then(|m| m.strip_suffix("</p>\n")).filter(|m| !m.contains("<p>"));
        if let Some(alone) = alone.map(str::to_owned) {
            self.out.truncate(start);
            self.out.push_str(&alone);
        }
    }

    fn list(&mut self, lines: &[&str], depth: usize) -> usize {
        let kind = |line: &str| match bullet(line) {
            Some(length) => Some((None, 0, length)),
            None => enumerator(line).map(|(kind, number, length)| (Some(kind), number, length)),
        };
        let Some((first, start, _)) = kind(lines[0]) else { return 1 };
        self.out.push_str(&first.map_or("<ul>".to_owned(), |k| open_list(k, start)));
        let mut at = 0;
        while let Some((own, _, length)) = lines.get(at).and_then(|l| kind(l)) {
            if own.is_some() != first.is_some() {
                break;
            }
            let count = body(&lines[at + 1..], 1.max(length.min(2)));
            let mut item = vec![lines[at].get(length..).unwrap_or("")];
            let rest = &lines[at + 1..at + 1 + count];
            // Lines under the item start below its text, or a little before it.
            let least =
                rest.iter().filter(|l| !l.is_empty()).map(|l| indent_of(l)).min().unwrap_or(0).min(length);
            item.extend(rest.iter().map(|l| l.get(least..).unwrap_or("")));
            self.out.push_str("<li>");
            self.inner(&item, depth);
            self.out.push_str("</li>");
            at += 1 + count;
            let gap = lines[at..].iter().take_while(|l| l.is_empty()).count();
            if lines.get(at + gap).is_some_and(|l| kind(l).is_some()) {
                at += gap;
            }
        }
        self.out.push_str(if first.is_some() { "</ol>\n" } else { "</ul>\n" });
        at
    }

    /// `:name: value` lines: at the top they tell about the book.
    fn fields(&mut self, lines: &[&str], depth: usize) -> usize {
        let top = depth == 0 && self.out.len() < 1000;
        let mut at = 0;
        let mut shown = String::new();
        while let Some((name, value)) = lines.get(at).and_then(|l| field(l)) {
            let count = body(&lines[at + 1..], 1);
            let mut value = value.to_owned();
            for more in lines[at + 1..at + 1 + count].iter().filter(|l| !l.is_empty()) {
                value.push(' ');
                value.push_str(more.trim());
            }
            at += 1 + count;
            let known = match name.to_ascii_lowercase().as_str() {
                "author" | "authors" => "author",
                "date" => "published",
                "language" | "lang" => "language",
                "publisher" | "organization" => "publisher",
                "keywords" | "tags" => "subjects",
                "abstract" | "summary" | "description" => "description",
                _ => "",
            };
            if top && !known.is_empty() {
                self.facts.push((known, value));
                continue;
            }
            shown.push_str(&format!("<tr><th>{}</th><td>", escape(name)));
            inline(&self.dialect, &value, &mut shown, 0);
            shown.push_str("</td></tr>");
        }
        if !shown.is_empty() {
            self.out.push_str(&format!("<table>{shown}</table>\n"));
        }
        at
    }

    fn explicit(&mut self, line: &str, under: &[&str], depth: usize) {
        let rest = line.get(3..).unwrap_or("");
        if let Some((name, text)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let mut shown = name.trim_start_matches('#').to_owned();
            if shown.is_empty() {
                self.auto += 1;
                shown = self.auto.to_string();
            }
            self.out.push_str(&format!(
                "<aside epub:type=\"footnote\" id=\"fn-{}\"><p>{} ",
                slug(&shown),
                escape(&shown)
            ));
            let mut inside = vec![text.trim()];
            let under = dedent(under);
            inside.extend(&under);
            let start = self.out.len();
            self.inner(&inside, depth);
            let block = self.out[start..].contains("<p>");
            if block {
                self.out.insert_str(start, "</p>");
            }
            self.out.push_str(if block { "</aside>\n" } else { "</p></aside>\n" });
            return;
        }
        if let Some((name, target)) = rest.strip_prefix('_').and_then(split_target) {
            let id = slug(&name);
            if target.trim().is_empty() && self.ids.insert(id.clone()) {
                self.out.push_str(&format!("<span id=\"{}\"></span>", escape_attribute(&id)));
            }
            return;
        }
        // Not a directive: a comment.
        let Some((name, argument)) = directive(line) else { return };
        let options: Vec<(&str, &str)> = under.iter().map_while(|l| field(l.trim())).collect();
        let option = |name: &str| options.iter().find(|o| o.0 == name).map(|o| o.1);
        let content = dedent(&under[options.len()..]);
        let picture_of = |argument: &str| {
            let mut shown =
                picture(&argument.split_whitespace().collect::<String>(), option("alt").unwrap_or(""));
            if let Some(width) = option("width").filter(|w| w.ends_with('%')) {
                shown = shown.replace("/>", &format!(" style=\"width: {}\"/>", escape_attribute(width)));
            }
            match option("target") {
                Some(target) => link(
                    &target.strip_suffix('_').map_or(target.to_owned(), |t| self.dialect.href(t)),
                    &shown,
                ),
                None => shown,
            }
        };
        match name.to_ascii_lowercase().rsplit(':').next().unwrap_or("") {
            "image" => {
                let shown = picture_of(argument);
                self.out.push_str(&format!("<p>{shown}</p>\n"));
            }
            "figure" => {
                let shown = picture_of(argument);
                self.out.push_str(&format!("<figure>{shown}<figcaption>"));
                self.blocks(&content, depth + 1);
                self.out.push_str("</figcaption></figure>\n");
            }
            "code" | "code-block" | "sourcecode" | "parsed-literal" | "literalinclude" | "highlight"
            | "doctest" | "testcode" | "productionlist" => {
                if !content.is_empty() {
                    self.pre(&content);
                }
            }
            "math" => {
                let mut whole = vec![argument];
                whole.extend(&content);
                self.pre(&whole);
            }
            "raw" if argument == "html" => self.out.push_str(&content.join("\n")),
            "raw" | "contents" | "toctree" | "include" | "index" | "meta" | "role" | "default-role"
            | "highlightlang" | "sectnum" | "section-numbering" | "header" | "footer" | "module"
            | "currentmodule" | "only" | "tabularcolumns" => {
                // A list of the parts to join is of no use when they are not here.
            }
            "epigraph" | "highlights" | "pull-quote" => {
                self.out.push_str("<blockquote>");
                self.blocks(&content, depth + 1);
                self.out.push_str("</blockquote>\n");
            }
            "rubric" | "centered" => {
                self.out.push_str("<p><strong>");
                self.words(argument);
                self.out.push_str("</strong></p>\n");
            }
            "table" => {
                let start = self.out.len();
                self.blocks(&content, depth + 1);
                let mut caption = String::from("<caption>");
                inline(&self.dialect, argument, &mut caption, 0);
                caption.push_str("</caption>");
                if !argument.is_empty() && self.out[start..].starts_with("<table>") {
                    self.out.insert_str(start + 7, &caption);
                }
            }
            "csv-table" | "list-table" => {
                let headers = option("header-rows").and_then(|h| h.parse().ok()).unwrap_or(0);
                self.out.push_str("<table>");
                if !argument.is_empty() {
                    self.out.push_str("<caption>");
                    self.words(argument);
                    self.out.push_str("</caption>");
                }
                if name == "csv-table" {
                    let head = option("header").map(|h| (h, true));
                    let rows =
                        content.iter().filter(|l| !l.is_empty()).enumerate().map(|(i, l)| (*l, i < headers));
                    for (row, is_head) in head.into_iter().chain(rows) {
                        let cells = csv(row);
                        self.row(&cells.iter().map(|c| vec![c.as_str()]).collect::<Vec<_>>(), is_head, depth);
                    }
                } else {
                    self.rows_of_lists(&content, headers, depth);
                }
                self.out.push_str("</table>\n");
            }
            kind => {
                let title = match kind {
                    "note" | "warning" | "tip" | "important" | "caution" | "danger" | "error" | "hint"
                    | "attention" | "seealso" | "todo" => {
                        let mut title = if kind == "seealso" { "see also" } else { kind }.to_owned();
                        title[..1].make_ascii_uppercase();
                        title
                    }
                    "versionadded" => format!("New in version {argument}"),
                    "versionchanged" => format!("Changed in version {argument}"),
                    "deprecated" => format!("Deprecated since version {argument}"),
                    "admonition" | "topic" | "sidebar" => argument.to_owned(),
                    _ => String::new(),
                };
                let told = matches!(
                    kind,
                    "admonition" | "topic" | "sidebar" | "versionadded" | "versionchanged" | "deprecated"
                );
                self.out.push_str("<div class=\"box\">");
                if !title.is_empty() {
                    self.out.push_str("<p><strong>");
                    self.words(&title);
                    self.out.push_str("</strong></p>");
                } else if !argument.is_empty() && !matches!(kind, "class" | "container") {
                    // Something described, like a function of a program.
                    self.out.push_str(&format!("<p><code>{}</code></p>", escape(argument)));
                }
                if !told && !title.is_empty() && !argument.is_empty() {
                    self.blocks(&[argument], depth + 1);
                }
                self.blocks(&content, depth + 1);
                self.out.push_str("</div>\n");
            }
        }
    }

    fn row(&mut self, cells: &[Vec<&str>], head: bool, depth: usize) {
        let tag = if head { "th" } else { "td" };
        self.out.push_str("<tr>");
        for cell in cells {
            self.out.push_str(&format!("<{tag}>"));
            self.inner(&dedent(cell), depth);
            self.out.push_str(&format!("</{tag}>"));
        }
        self.out.push_str("</tr>");
    }

    /// Rows as a list of lists.
    fn rows_of_lists(&mut self, lines: &[&str], headers: usize, depth: usize) {
        let mut rows: Vec<Vec<Vec<&str>>> = Vec::new();
        for line in lines {
            let mut text = *line;
            if text.starts_with("* ") {
                rows.push(Vec::new());
                text = &text[2..];
            } else {
                text = text.get(2..).unwrap_or("");
            }
            let Some(row) = rows.last_mut() else { continue };
            if text.starts_with("- ") || text == "-" {
                row.push(vec![text.get(2..).unwrap_or("")]);
            } else if let Some(cell) = row.last_mut() {
                cell.push(text.get(2..).unwrap_or(""));
            }
        }
        for (i, row) in rows.iter().enumerate() {
            self.row(row, i < headers, depth);
        }
    }

    /// A table drawn with `+---+`. Cells that span lines of the grid are kept
    /// in the first of them.
    fn grid(&mut self, lines: &[&str], depth: usize) {
        let columns: Vec<usize> = lines
            .iter()
            .map(|l| l.char_indices().filter(|c| c.1 == '+').map(|c| c.0).collect::<Vec<_>>())
            .max_by_key(Vec::len)
            .unwrap_or_default();
        let is_rule = |l: &str| l.starts_with('+') && l.bytes().all(|b| matches!(b, b'+' | b'-' | b'='));
        let head = lines.iter().position(|l| is_rule(l) && l.contains('=')).unwrap_or(0);
        self.out.push_str("<table>");
        let mut rows: Vec<Vec<&str>> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if !is_rule(line) {
                rows.push(slices(line, &columns));
                continue;
            }
            if !rows.is_empty() {
                let count = columns.len().saturating_sub(1);
                let cells: Vec<Vec<&str>> = (0..count)
                    .map(|c| rows.iter().map(|r| r.get(c).copied().unwrap_or("").trim_end()).collect())
                    .collect();
                self.row(&cells, i <= head, depth);
                rows.clear();
            }
        }
        self.out.push_str("</table>\n");
    }

    /// A table under lines of `====  ====`.
    fn simple(&mut self, lines: &[&str], depth: usize) -> usize {
        let is_rule = |l: &str| l.starts_with("==") && l.bytes().all(|b| matches!(b, b'=' | b' '));
        let rules: Vec<usize> = (0..lines.len())
            .take_while(|&i| i < 2 || !lines[i].is_empty() || !is_rule(lines[i - 1]))
            .filter(|&i| is_rule(lines[i]))
            .take(3)
            .collect();
        let Some(&last) = rules.last().filter(|_| rules.len() > 1) else {
            self.pre(&lines[..1]);
            return 1;
        };
        let bytes = lines[0].as_bytes();
        let starts: Vec<usize> =
            (0..bytes.len()).filter(|&i| bytes[i] == b'=' && (i == 0 || bytes[i - 1] == b' ')).collect();
        let head = if rules.len() > 2 { rules[1] } else { 0 };
        let mut rows: Vec<(bool, Vec<Vec<&str>>)> = Vec::new();
        for (i, line) in lines[..last].iter().enumerate().skip(1) {
            if is_rule(line) || line.is_empty() || line.bytes().all(|b| matches!(b, b'-' | b' ')) {
                continue;
            }
            let cells: Vec<&str> = starts
                .iter()
                .enumerate()
                .map(|(n, &start)| {
                    let end = starts.get(n + 1).copied().unwrap_or(line.len()).min(line.len());
                    line.get(start.min(end)..end).unwrap_or("").trim_end()
                })
                .collect();
            // An empty first cell goes on with the row above.
            match rows.last_mut().filter(|r| cells[0].is_empty() && r.0 == (i < head)) {
                Some((_, row)) => row.iter_mut().zip(cells).for_each(|(c, more)| c.push(more)),
                None => rows.push((i < head, cells.into_iter().map(|c| vec![c]).collect())),
            }
        }
        self.out.push_str("<table>");
        for (head, row) in rows {
            self.row(&row, head, depth);
        }
        self.out.push_str("</table>\n");
        last + 1
    }
}

/// The text between the lines of a grid. Wide letters shift what comes after
/// them, so the bars of the line itself come first.
fn slices<'a>(line: &'a str, columns: &[usize]) -> Vec<&'a str> {
    let bars: Vec<&str> = line.trim_matches('|').split('|').collect();
    if bars.len() + 1 == columns.len() {
        return bars;
    }
    columns.windows(2).map(|w| line.get(w[0] + 1..w[1].min(line.len()).max(w[0] + 1)).unwrap_or("")).collect()
}

fn csv(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        let cell = out.last_mut().expect("never empty");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(String::new()),
            _ => cell.push(c),
        }
    }
    out.iter().map(|c| c.trim().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_what_people_write() {
        let (html, facts) = to_html(
            "=====\nTitle\n=====\n\n:Author: Ana\n\n.. _place:\n\nOne\n---\n\nSome **bold** and *soft* ``x*y``, `a link <https://a.org>`_, place_ and [1]_.\n\n\
             Code::\n\n    let a;\n\n- first\n  more\n\n  - inner\n- second\n\nterm\n  meaning\n\n====  ====\nA     B\n====  ====\n1     2\n====  ====\n\n\
             +---+---+\n| a | b |\n+===+===+\n| 1 | 2 |\n+---+---+\n\n.. note:: Careful\n\n.. image:: p.png\n   :alt: Alt\n\n.. a comment\n\n.. [1] The note\n",
        );
        for piece in [
            "<h1 id=\"title\">Title</h1>",
            "<h2 id=\"one\">One</h2>",
            "<strong>bold</strong> and <em>soft</em> <code>x*y</code>, <a href=\"https://a.org\">a link</a>, <a href=\"#place\">place</a>",
            "<p>Code:</p>\n<pre><code>let a;</code></pre>",
            "<ul><li><p>first\nmore</p>\n<ul><li>inner</li></ul>\n</li><li>second</li></ul>",
            "<dl><dt>term</dt><dd><p>meaning</p>\n</dd></dl>",
            "<tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr>",
            "<tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr>",
            "<strong>Note</strong></p><p>Careful</p>",
            "<img src=\"p.png\" alt=\"Alt\"/>",
            "id=\"fn-s-1\"",
        ] {
            assert!(html.contains(piece), "{piece}\n{html}");
        }
        assert!(!html.contains("a comment"));
        assert_eq!(facts, [("title", "Title".to_owned()), ("author", "Ana".to_owned())]);
    }
}
