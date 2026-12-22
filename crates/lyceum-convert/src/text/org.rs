//! Org, the format of Emacs.
use super::marks::{
    address, enumerator, indent_of, inline, link, mark, open_list, picture, slug, word_before, Dialect, Mark,
};
use crate::book::build::{escape, escape_attribute};
use rustc_hash::FxHashSet;

struct Org;

const MARKS: &[Mark] = &[
    mark("*", &["strong"]),
    mark("/", &["em"]),
    mark("_", &["u"]),
    mark("+", &["del"]),
    Mark { sign: "=", tags: &["code"], verbatim: true, anywhere: false },
    Mark { sign: "~", tags: &["code"], verbatim: true, anywhere: false },
];

fn is_picture(path: &str) -> bool {
    crate::util::media::by_extension(path).is_some_and(|t| t.starts_with("image/"))
}

impl Dialect for Org {
    fn marks(&self) -> &'static [Mark] {
        MARKS
    }

    fn special(&self, text: &str, at: usize, out: &mut String, depth: usize) -> Option<usize> {
        let rest = &text[at..];
        if let Some(inside) = rest.strip_prefix("[[") {
            let end = inside.find("]]")?;
            let (target, label) = inside[..end].split_once("][").unwrap_or((&inside[..end], ""));
            let target = target.strip_prefix("file:").unwrap_or(target);
            let href = match target.strip_prefix(['#', '*']) {
                Some(place) => {
                    format!("#{}", if target.starts_with('*') { slug(place) } else { place.to_owned() })
                }
                None if target.contains(['/', '.', ':']) => target.to_owned(),
                None => format!("#{}", slug(target)),
            };
            if label.is_empty() && is_picture(target) {
                out.push_str(&picture(target, ""));
            } else {
                let mut shown = String::new();
                let label = label.strip_prefix("file:").unwrap_or(label);
                if is_picture(label) {
                    shown = picture(label, "");
                } else {
                    inline(
                        self,
                        if label.is_empty() { target.trim_start_matches(['#', '*']) } else { label },
                        &mut shown,
                        depth + 1,
                    );
                }
                out.push_str(&link(&href, &shown));
            }
            return Some(at + end + 4);
        }
        if let Some(inside) = rest.strip_prefix("[fn:") {
            let end = inside.find(']')?;
            let (name, note) = inside[..end].split_once(':').unwrap_or((&inside[..end], ""));
            if note.is_empty() {
                let (id, name) = (slug(name), escape(name));
                out.push_str(&format!("<sup><a epub:type=\"noteref\" href=\"#fn-{id}\">{name}</a></sup>"));
            } else {
                out.push_str(" (");
                inline(self, note.trim(), out, depth + 1);
                out.push(')');
            }
            return Some(at + end + 5);
        }
        if let Some(inside) = rest.strip_prefix("<<") {
            let end = inside.find(">>").filter(|&e| e > 0)?;
            out.push_str(&format!("<span id=\"{}\"></span>", slug(inside[..end].trim_matches('<'))));
            return Some(at + end + 4 + usize::from(inside[end + 2..].starts_with('>')));
        }
        if let Some(inside) = rest.strip_prefix(['^', '_']).filter(|_| at > 0 && !text[..at].ends_with(' ')) {
            let tag = if rest.starts_with('^') { "sup" } else { "sub" };
            let inside = inside.strip_prefix('{')?;
            let end = inside.find('}')?;
            out.push_str(&format!("<{tag}>"));
            inline(self, &inside[..end], out, depth + 1);
            out.push_str(&format!("</{tag}>"));
            return Some(at + end + 3);
        }
        if rest.starts_with("\\\\\n") {
            out.push_str("<br/>\n");
            return Some(at + 3);
        }
        for (open, close) in [("\\(", "\\)"), ("\\[", "\\]")] {
            if let Some(inside) = rest.strip_prefix(open) {
                let end = inside.find(close)?;
                out.push_str(&format!("<code>{}</code>", escape(&inside[..end])));
                return Some(at + end + 4);
            }
        }
        if rest.starts_with('<') && !word_before(text, at) {
            let end = rest.find('>')?;
            address(&rest[1..end])?;
            out.push_str(&link(&rest[1..end], &escape(&rest[1..end])));
            return Some(at + end + 1);
        }
        if !word_before(text, at) {
            let length = address(rest)?;
            out.push_str(&link(&rest[..length], &escape(&rest[..length])));
            return Some(at + length);
        }
        None
    }
}

/// What `#+NAME: value` lines say about the book, by the names books use.
pub(super) fn facts(text: &str) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for line in text.lines().take(200) {
        let Some((name, value)) = line.strip_prefix("#+").and_then(|l| l.split_once(':')) else { continue };
        let field = match name.to_ascii_lowercase().as_str() {
            "title" => "title",
            "author" => "author",
            "date" => "published",
            "language" => "language",
            "description" => "description",
            "keywords" | "filetags" => "subjects",
            _ => continue,
        };
        let value = value.trim().trim_matches(':').replace(':', if field == "subjects" { "," } else { ":" });
        if !value.is_empty() {
            out.push((field, value));
        }
    }
    out
}

pub(super) fn looks_like(head: &str) -> bool {
    head.lines().take(40).any(|l| {
        let l = l.to_ascii_lowercase();
        ["#+title:", "#+author:", "#+begin_", "#+options:", "#+startup:"].iter().any(|s| l.starts_with(s))
    })
}

struct Writer {
    out: String,
    ids: FxHashSet<String>,
    notes: String,
}

pub(super) fn to_html(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut writer = Writer {
        out: String::with_capacity(text.len() * 5 / 4),
        ids: FxHashSet::default(),
        notes: String::new(),
    };
    writer.blocks(&lines, 0);
    if !writer.notes.is_empty() {
        writer.out.push_str("<hr/>\n");
        writer.out.push_str(&writer.notes);
    }
    writer.out
}

fn words(text: &str, out: &mut String) {
    inline(&Org, text.trim(), out, 0);
}

/// A title: its level and its text without state, priority and tags.
fn title(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'*').count();
    let mut text = line[level..].strip_prefix(' ').filter(|_| level > 0)?.trim();
    for state in ["TODO ", "DONE ", "COMMENT "] {
        text = text.strip_prefix(state).unwrap_or(text);
    }
    if text.starts_with("[#") && text.as_bytes().get(3) == Some(&b']') {
        text = text[4..].trim_start();
    }
    if let Some((before, tags)) = text.rsplit_once(" :") {
        if tags.ends_with(':') && !tags.contains(' ') {
            text = before.trim_end();
        }
    }
    Some((level, text))
}

fn bullet(line: &str) -> Option<(Option<(&'static str, u32)>, usize)> {
    let indent = indent_of(line);
    let text = &line[indent..];
    let after = |n: usize| text.len() == n || text[n..].starts_with(' ');
    if (text.starts_with(['-', '+']) || text.starts_with('*') && indent > 0) && after(1) {
        return Some((None, indent + 1 + (text[1..].len() - text[1..].trim_start().len())));
    }
    let (kind, number, length) = enumerator(text).filter(|e| e.0 == "1" && !text.starts_with('('))?;
    Some((Some((kind, number)), indent + length))
}

impl Writer {
    fn blocks(&mut self, lines: &[&str], depth: usize) {
        let mut at = 0;
        let mut caption: Option<&str> = None;
        while at < lines.len() {
            let line = lines[at];
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if trimmed.is_empty() {
                at += 1;
                continue;
            }
            if let Some((level, text)) = title(line).filter(|_| depth == 0) {
                let mut id = slug(text);
                // `:CUSTOM_ID:` in the drawer below is what links use.
                let drawer = lines[at + 1..].iter().take(8).take_while(|l| !l.trim().is_empty());
                let own = drawer.filter_map(|l| l.trim().strip_prefix(":CUSTOM_ID:")).next();
                id = own.map_or(id, |o| o.trim().to_owned());
                let id = if self.ids.insert(id.clone()) {
                    format!(" id=\"{}\"", escape_attribute(&id))
                } else {
                    String::new()
                };
                let level = level.min(6);
                self.out.push_str(&format!("<h{level}{id}>"));
                words(text, &mut self.out);
                self.out.push_str(&format!("</h{level}>\n"));
                at += 1;
                continue;
            }
            if let Some(kind) = lower.strip_prefix("#+begin_") {
                let kind = kind.split_whitespace().next().unwrap_or("");
                let end = format!("#+end_{kind}");
                let close = lines[at + 1..].iter().position(|l| l.trim().eq_ignore_ascii_case(&end));
                let close = close.map_or(lines.len(), |c| at + 1 + c);
                self.block(kind, &lines[at + 1..close], depth);
                at = close + 1;
                continue;
            }
            if let Some(text) = lower.strip_prefix("#+caption:") {
                caption = Some(trimmed[trimmed.len() - text.len()..].trim());
                at += 1;
                continue;
            }
            if trimmed.starts_with("#+") || trimmed == "#" || trimmed.starts_with("# ") {
                at += 1;
                continue;
            }
            if trimmed.len() > 2
                && trimmed.starts_with(':')
                && trimmed.ends_with(':')
                && !trimmed.contains(' ')
            {
                // A drawer: properties, not text.
                let close = lines[at + 1..].iter().position(|l| l.trim().eq_ignore_ascii_case(":end:"));
                at = close.map_or(at + 1, |c| at + c + 2);
                continue;
            }
            if trimmed.len() >= 5 && trimmed.bytes().all(|b| b == b'-') {
                self.out.push_str("<hr/>\n");
                at += 1;
                continue;
            }
            if ["scheduled:", "deadline:", "closed:"].iter().any(|p| lower.starts_with(p)) {
                at += 1;
                continue;
            }
            if trimmed.starts_with(": ") || trimmed == ":" {
                let count =
                    lines[at..].iter().take_while(|l| l.trim().starts_with(": ") || l.trim() == ":").count();
                let text: Vec<&str> = lines[at..at + count]
                    .iter()
                    .map(|l| l.trim_start()[1..].strip_prefix(' ').unwrap_or(""))
                    .collect();
                self.out.push_str(&format!("<pre>{}</pre>\n", escape(&text.join("\n"))));
                at += count;
                continue;
            }
            if trimmed.starts_with('|') {
                let count = lines[at..].iter().take_while(|l| l.trim_start().starts_with('|')).count();
                self.table(&lines[at..at + count], caption.take());
                at += count;
                continue;
            }
            if let Some((name, text)) = line.strip_prefix("[fn:").and_then(|l| l.split_once(']')) {
                let count = lines[at + 1..]
                    .iter()
                    .take_while(|l| !l.trim().is_empty() && !l.starts_with("[fn:") && title(l).is_none())
                    .count();
                let mut note = text.trim().to_owned();
                for more in &lines[at + 1..at + 1 + count] {
                    note.push(' ');
                    note.push_str(more.trim());
                }
                self.notes.push_str(&format!(
                    "<aside epub:type=\"footnote\" id=\"fn-{}\"><p>{} ",
                    slug(name),
                    escape(name)
                ));
                words(&note, &mut self.notes);
                self.notes.push_str("</p></aside>\n");
                at += count + 1;
                continue;
            }
            if bullet(line).is_some() && depth < 20 {
                at += self.list(&lines[at..], depth);
                continue;
            }
            let ends = |l: &&str| {
                let t = l.trim();
                t.is_empty()
                    || title(l).is_some() && depth == 0
                    || t.starts_with("#+")
                    || t.starts_with('|')
                    || bullet(l).is_some()
            };
            let count = 1 + lines[at + 1..].iter().take_while(|l| !ends(l)).count();
            let text = lines[at..at + count].iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n");
            match caption.take() {
                Some(caption) => {
                    self.out.push_str("<figure>");
                    words(&text, &mut self.out);
                    self.out.push_str("<figcaption>");
                    words(caption, &mut self.out);
                    self.out.push_str("</figcaption></figure>\n");
                }
                None => {
                    self.out.push_str("<p>");
                    words(&text, &mut self.out);
                    self.out.push_str("</p>\n");
                }
            }
            at += count;
        }
    }

    fn block(&mut self, kind: &str, lines: &[&str], depth: usize) {
        // A comma keeps a line of an example from being read as a title.
        let raw = || {
            let least =
                lines.iter().filter(|l| !l.trim().is_empty()).map(|l| indent_of(l)).min().unwrap_or(0);
            let shown = lines.iter().map(|l| l.get(least..).unwrap_or(""));
            shown
                .map(|l| if l.starts_with(",*") || l.starts_with(",#") { &l[1..] } else { l })
                .collect::<Vec<_>>()
                .join("\n")
        };
        match kind {
            "src" | "example" => self.out.push_str(&format!("<pre><code>{}</code></pre>\n", escape(&raw()))),
            "export" | "html" => self.out.push_str(&raw()),
            "comment" => {}
            "verse" => {
                let text = raw();
                self.out.push_str("<p class=\"verse\">");
                for (i, line) in text.lines().enumerate() {
                    if i > 0 {
                        self.out.push_str("<br/>\n");
                    }
                    self.out.push_str(&"\u{a0}".repeat(indent_of(line)));
                    words(line, &mut self.out);
                }
                self.out.push_str("</p>\n");
            }
            _ if depth > 20 => self.out.push_str(&format!("<p>{}</p>", escape(&raw()))),
            _ => {
                let (open, close) = match kind {
                    "quote" => ("<blockquote>", "</blockquote>\n"),
                    "center" => ("<div style=\"text-align: center\">", "</div>\n"),
                    _ => ("<div>", "</div>\n"),
                };
                self.out.push_str(open);
                self.blocks(lines, depth + 1);
                self.out.push_str(close);
            }
        }
    }

    fn list(&mut self, lines: &[&str], depth: usize) -> usize {
        let indent = indent_of(lines[0]);
        let first = bullet(lines[0]);
        let described =
            first.is_some_and(|(kind, length)| kind.is_none() && lines[0][length..].contains(" :: "));
        let close = match first {
            _ if described => {
                self.out.push_str("<dl>");
                "</dl>\n"
            }
            Some((Some((kind, start)), _)) => {
                self.out.push_str(&open_list(kind, start));
                "</ol>\n"
            }
            _ => {
                self.out.push_str("<ul>");
                "</ul>\n"
            }
        };
        let mut at = 0;
        while at < lines.len() {
            let Some((_, length)) = bullet(lines[at]).filter(|_| indent_of(lines[at]) == indent) else {
                break;
            };
            if lines[at][length..].contains(" :: ") != described {
                break;
            }
            // The item goes on while lines lie deeper than its bullet.
            let mut end = at + 1;
            while end < lines.len() {
                if lines[end].trim().is_empty() {
                    let next = lines[end..].iter().position(|l| !l.trim().is_empty());
                    let Some(next) = next.filter(|n| *n < 2 && indent_of(lines[end + n]) > indent) else {
                        break;
                    };
                    end += next;
                } else if indent_of(lines[end]) > indent {
                    end += 1;
                } else {
                    break;
                }
            }
            let mut text = lines[at][length..].trim();
            let mut done = "";
            for (sign, shown) in [("[ ] ", "☐ "), ("[X] ", "☑ "), ("[-] ", "☐ ")] {
                if let Some(rest) = text.strip_prefix(sign) {
                    (text, done) = (rest, shown);
                }
            }
            if described {
                let (term, meaning) = text.split_once(" :: ").unwrap_or((text, ""));
                self.out.push_str("<dt>");
                words(term, &mut self.out);
                self.out.push_str("</dt><dd>");
                text = meaning;
            } else {
                self.out.push_str("<li>");
            }
            self.out.push_str(done);
            let more = lines[at + 1..end]
                .iter()
                .take_while(|l| {
                    !l.trim().is_empty()
                        && bullet(l).is_none()
                        && !l.trim().starts_with("#+")
                        && !l.trim().starts_with('|')
                })
                .count();
            let mut whole = text.to_owned();
            for line in &lines[at + 1..at + 1 + more] {
                whole.push('\n');
                whole.push_str(line.trim());
            }
            words(&whole, &mut self.out);
            if at + 1 + more < end {
                self.blocks(&lines[at + 1 + more..end], depth + 1);
            }
            self.out.push_str(if described { "</dd>" } else { "</li>" });
            at = end;
            // One blank line between items is still the same list.
            let gap = lines[at..].iter().take_while(|l| l.trim().is_empty()).count();
            if gap == 1 && lines.get(at + 1).is_some_and(|l| indent_of(l) == indent && bullet(l).is_some()) {
                at += 1;
            }
        }
        self.out.push_str(close);
        at.max(1)
    }

    fn table(&mut self, lines: &[&str], caption: Option<&str>) {
        let is_rule = |l: &&str| l.trim().starts_with("|-");
        let head = lines.iter().position(is_rule).filter(|&r| r > 0 && r + 1 < lines.len()).unwrap_or(0);
        self.out.push_str("<table>");
        if let Some(caption) = caption {
            self.out.push_str("<caption>");
            words(caption, &mut self.out);
            self.out.push_str("</caption>");
        }
        for (i, line) in lines.iter().enumerate().filter(|(_, l)| !is_rule(l)) {
            let tag = if i < head { "th" } else { "td" };
            self.out.push_str("<tr>");
            for cell in line.trim().trim_start_matches('|').trim_end_matches('|').split('|') {
                self.out.push_str(&format!("<{tag}>"));
                words(cell, &mut self.out);
                self.out.push_str(&format!("</{tag}>"));
            }
            self.out.push_str("</tr>");
        }
        self.out.push_str("</table>\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_what_people_write() {
        let html = to_html(
            "#+TITLE: Book\n* TODO One :tag:\n:PROPERTIES:\n:CUSTOM_ID: one\n:END:\nSome *bold* /soft/ a/b/c =x*y= and [[https://a.org][a link]].[fn:1]\n\n\
             - first\n  more\n  1. inner\n- second\n\n- term :: meaning\n\n| a | b |\n|---+---|\n| 1 | 2 |\n\n#+BEGIN_SRC c\n  int x;\n#+END_SRC\n** Two\n[[file:p.png]]\n\n[fn:1] The note",
        );
        for piece in [
            "<h1 id=\"one\">One</h1>",
            "<strong>bold</strong> <em>soft</em> a/b/c <code>x*y</code> and <a href=\"https://a.org\">a link</a>.",
            "<ul><li>first\nmore<ol><li>inner</li></ol>\n</li><li>second</li></ul>",
            "<dl><dt>term</dt><dd>meaning</dd></dl>",
            "<tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr>",
            "<pre><code>int x;</code></pre>",
            "<img src=\"p.png\" alt=\"\"/>",
            "id=\"fn-s-1\"",
        ] {
            assert!(html.contains(piece), "{piece}\n{html}");
        }
        assert!(!html.contains("PROPERTIES"));
    }
}
