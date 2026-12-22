//! Textile, as Redmine and older blogs write it.
use super::marks::{address, inline, link, mark, picture, word_before, Dialect, Mark};
use crate::book::build::{escape, escape_attribute};
use rustc_hash::FxHashMap;

struct Textile {
    /// `[name]https://...` lines, by name.
    links: FxHashMap<String, String>,
}

const MARKS: &[Mark] = &[
    mark("**", &["b"]),
    mark("__", &["i"]),
    mark("??", &["cite"]),
    mark("*", &["strong"]),
    mark("_", &["em"]),
    mark("-", &["del"]),
    mark("+", &["ins"]),
    mark("%", &["span"]),
    Mark { sign: "@", tags: &["code"], verbatim: true, anywhere: false },
    Mark { sign: "^", tags: &["sup"], verbatim: false, anywhere: true },
    Mark { sign: "~", tags: &["sub"], verbatim: false, anywhere: true },
];

impl Textile {
    /// Where a link ends: `url` right after the colon.
    fn target<'t>(&'t self, text: &'t str) -> Option<(&'t str, usize)> {
        let end = text
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '"' | ']' | '|'))
            .unwrap_or(text.len());
        let url = text[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'']);
        (!url.is_empty()).then(|| (self.links.get(url).map_or(url, String::as_str), url.len()))
    }
}

impl Dialect for Textile {
    fn marks(&self) -> &'static [Mark] {
        MARKS
    }

    fn special(&self, text: &str, at: usize, out: &mut String, depth: usize) -> Option<usize> {
        let rest = &text[at..];
        let bracket = usize::from(rest.starts_with("[\""));
        if rest[bracket..].starts_with('"') {
            let inside = &rest[bracket + 1..];
            let close = inside.find("\":").filter(|&c| c > 0 && !inside[..c].contains('\n'))?;
            let (href, length) = self.target(&inside[close + 2..])?;
            let label = inside[..close].trim_start_matches(|_| false);
            // `text(title)`: the title is a hint, not part of the text.
            let (label, title) = match label.strip_suffix(')').and_then(|l| l.rsplit_once('(')) {
                Some((l, t)) if !l.trim().is_empty() => (l.trim_end(), Some(t)),
                _ => (label, None),
            };
            out.push_str(&format!("<a href=\"{}\"", escape_attribute(href)));
            if let Some(title) = title {
                out.push_str(&format!(" title=\"{}\"", escape_attribute(title)));
            }
            out.push('>');
            inline(self, label, out, depth + 1);
            out.push_str("</a>");
            let end = bracket + 1 + close + 2 + length;
            return Some(at + end + usize::from(bracket == 1 && rest[end..].starts_with(']')));
        }
        if rest.starts_with('!') && !word_before(text, at) {
            let close = rest[1..].find('!').filter(|&c| {
                c > 3 && !rest[1..1 + c].contains(char::is_whitespace) || rest[1..1 + c].contains('(')
            })?;
            let source = rest[1..1 + close].trim_start_matches(['<', '>', '=']);
            let source =
                if source.starts_with(['{', '(']) { source.split_once(['}', ')'])?.1 } else { source };
            let (source, alt) = match source.split_once('(') {
                Some((s, a)) => (s, a.trim_end_matches(')')),
                None => (source, ""),
            };
            if !source.contains(['.', '/']) || source.contains(char::is_whitespace) {
                return None;
            }
            let shown = picture(source, alt);
            let end = close + 2;
            if let Some((href, length)) = rest[end..].strip_prefix(':').and_then(|r| self.target(r)) {
                out.push_str(&link(href, &shown));
                return Some(at + end + 1 + length);
            }
            out.push_str(&shown);
            return Some(at + end);
        }
        if let Some(note) = rest.strip_prefix('[') {
            let close = note.find(']')?;
            if note[..close].bytes().all(|b| b.is_ascii_digit()) && close > 0 {
                let n = &note[..close];
                out.push_str(&format!("<sup><a href=\"#fn{n}\" id=\"fnref{n}\">{n}</a></sup>"));
                return Some(at + close + 2);
            }
            return None;
        }
        if let Some(raw) = rest.strip_prefix("==") {
            let close = raw.find("==")?;
            out.push_str(&raw[..close]);
            return Some(at + close + 4);
        }
        if let Some(raw) = rest.strip_prefix("<notextile>") {
            let close = raw.find("</notextile>")?;
            out.push_str(&raw[..close]);
            return Some(at + close + 23);
        }
        if rest.starts_with('<') {
            // Markup of its own passes through.
            let next = rest.as_bytes().get(1)?;
            let close = rest.find('>').filter(|_| next.is_ascii_alphabetic() || *next == b'/')?;
            out.push_str(&rest[..=close]);
            return Some(at + close + 1);
        }
        if rest.starts_with('&') {
            let end = rest.bytes().take(12).position(|b| b == b';')?;
            let sign = crate::util::text::decode_references(&rest[..=end])?;
            out.push_str(&escape(&sign));
            return Some(at + end + 1);
        }
        if rest.starts_with('\n') {
            out.push_str("<br/>\n");
            return Some(at + 1);
        }
        if let Some(sign) =
            [("(c)", "©"), ("(C)", "©"), ("(r)", "®"), ("(R)", "®"), ("(tm)", "™"), ("(TM)", "™")]
                .iter()
                .find(|s| rest.starts_with(s.0))
        {
            out.push_str(sign.1);
            return Some(at + sign.0.len());
        }
        if !word_before(text, at) {
            if let Some(length) = address(rest) {
                out.push_str(&link(&rest[..length], &escape(&rest[..length])));
                return Some(at + length);
            }
        }
        None
    }
}

/// `(class#id){style}[lang]<>=` after the name of a block, as attributes.
fn attributes(mut text: &str) -> (String, &str) {
    let (mut class, mut id, mut style, mut lang) = (String::new(), "", String::new(), "");
    loop {
        let close = |c| text.find(c).unwrap_or(text.len() - 1);
        match text.bytes().next() {
            Some(b'(')
                if text[1..].find(')').is_some_and(|c| c > 0 && !text[1..=c].contains(['(', ' ']))
                    || text.starts_with("(#") =>
            {
                let end = close(')');
                let (c, i) = text[1..end].split_once('#').unwrap_or((&text[1..end], ""));
                (class, id) = (c.to_owned(), i);
                text = &text[end + 1..];
            }
            Some(b'{') if text.contains('}') => {
                let end = close('}');
                style.push_str(text[1..end].trim_end_matches(';'));
                style.push(';');
                text = &text[end + 1..];
            }
            Some(b'[') if text.contains(']') => {
                let end = close(']');
                lang = &text[1..end];
                text = &text[end + 1..];
            }
            Some(b'(') => {
                style.push_str("padding-left:1em;");
                text = &text[1..];
            }
            Some(b')') => {
                style.push_str("padding-right:1em;");
                text = &text[1..];
            }
            _ => {
                let align = [("<>", "justify"), ("<", "left"), (">", "right"), ("=", "center")];
                let Some((sign, value)) = align.iter().find(|a| text.starts_with(a.0)) else { break };
                style.push_str(&format!("text-align:{value};"));
                text = &text[sign.len()..];
            }
        }
    }
    let mut out = String::new();
    for (name, value) in [("class", class.as_str()), ("id", id), ("style", &style), ("lang", lang)] {
        if !value.is_empty() {
            out.push_str(&format!(" {name}=\"{}\"", escape_attribute(value)));
        }
    }
    (out, text)
}

/// The name of the block, whether it goes on past blank lines, its attributes
/// and its text.
fn signature(block: &str) -> Option<(&str, bool, String, &str)> {
    let length = block.bytes().take_while(u8::is_ascii_alphanumeric).count();
    let name = &block[..length];
    let known =
        matches!(name, "p" | "bq" | "bc" | "pre" | "notextile" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
            || name
                .strip_prefix("fn")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if !known {
        return None;
    }
    let (attributes, rest) = attributes(&block[length..]);
    let rest = rest.strip_prefix('.')?;
    let (extended, rest) = rest.strip_prefix('.').map_or((false, rest), |r| (true, r));
    let text = rest.strip_prefix(' ').or(rest.strip_prefix('\n'))?;
    Some((name, extended, attributes, text))
}

pub(super) fn to_html(text: &str) -> String {
    let mut links = FxHashMap::default();
    let mut kept = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let named = line.strip_prefix('[').and_then(|l| l.trim_end().split_once(']'));
        match named.filter(|(n, u)| !n.is_empty() && address(u) == Some(u.len())) {
            Some((name, url)) => drop(links.insert(name.to_owned(), url.to_owned())),
            None => kept.push_str(line),
        }
    }
    let dialect = Textile { links };
    let mut out = String::with_capacity(text.len() * 5 / 4);
    let words = |text: &str, out: &mut String| inline(&dialect, text, out, 0);
    // A block that goes on until the next one with a name.
    let mut open: Option<(String, String)> = None;
    for block in kept.split("\n\n") {
        let block = block.trim_matches('\n');
        if block.trim().is_empty() {
            continue;
        }
        let named = signature(block);
        if let (None, Some((name, attributes))) = (&named, &open) {
            match name.as_str() {
                "bc" | "pre" => {
                    // The end of the block before goes after this part.
                    let end = if name == "bc" { "</code></pre>\n" } else { "</pre>\n" };
                    out.truncate(out.len() - end.len());
                    out.push_str("\n\n");
                    out.push_str(&escape(block));
                    out.push_str(end);
                }
                "bq" => {
                    out.truncate(out.len() - "</blockquote>\n".len());
                    out.push_str(&format!("<p{attributes}>"));
                    words(block, &mut out);
                    out.push_str("</p></blockquote>\n");
                }
                "notextile" => out.push_str(block),
                _ => {
                    out.push_str(&format!("<p{attributes}>"));
                    words(block, &mut out);
                    out.push_str("</p>\n");
                }
            }
            continue;
        }
        open = None;
        let Some((name, extended, attributes, text)) = named else {
            unnamed(block, &dialect, &mut out);
            continue;
        };
        if extended {
            open = Some((name.to_owned(), attributes.clone()));
        }
        match name {
            "bc" => out.push_str(&format!("<pre{attributes}><code>{}</code></pre>\n", escape(text))),
            "pre" => out.push_str(&format!("<pre{attributes}>{}</pre>\n", escape(text))),
            "notextile" => out.push_str(text),
            "bq" => {
                out.push_str(&format!("<blockquote{attributes}><p{attributes}>"));
                words(text, &mut out);
                out.push_str("</p></blockquote>\n");
            }
            note if note.starts_with("fn") => {
                let n = &note[2..];
                out.push_str(&format!("<p{attributes} class=\"footnote\" id=\"fn{n}\"><sup><a href=\"#fnref{n}\">{n}</a></sup> "));
                words(text, &mut out);
                out.push_str("</p>\n");
            }
            tag => {
                out.push_str(&format!("<{tag}{attributes}>"));
                words(text, &mut out);
                out.push_str(&format!("</{tag}>\n"));
            }
        }
    }
    out
}

fn is_item(line: &str) -> Option<(usize, &str)> {
    let depth = line.bytes().take_while(|b| matches!(b, b'*' | b'#')).count();
    let text = line[depth..].strip_prefix(' ')?;
    (depth > 0 && !text.trim().is_empty()).then_some((depth.min(12), text))
}

fn unnamed(block: &str, dialect: &Textile, out: &mut String) {
    let raw = block.trim_start();
    let tag = raw.strip_prefix('<').map(|r| r.trim_start_matches('/').to_ascii_lowercase());
    if tag.is_some_and(|t| {
        let name: String = t.chars().take_while(char::is_ascii_alphanumeric).collect();
        crate::book::is_block(&name)
    }) {
        out.push_str(block);
        out.push('\n');
        return;
    }
    if raw.trim_end().bytes().all(|b| b == b'-') && raw.trim_end().len() >= 3 {
        return out.push_str("<hr/>\n");
    }
    let mut paragraph = String::new();
    let mut lists: Vec<&str> = Vec::new();
    let mut lines = block.split('\n').peekable();
    let flush = |paragraph: &mut String, out: &mut String| {
        if !paragraph.trim().is_empty() {
            out.push_str("<p>");
            inline(dialect, paragraph.trim(), out, 0);
            out.push_str("</p>\n");
        }
        paragraph.clear();
    };
    let shut = |lists: &mut Vec<&str>, depth: usize, out: &mut String| {
        while lists.len() > depth {
            out.push_str(&format!("</li></{}>", lists.pop().unwrap_or("ul")));
        }
    };
    while let Some(line) = lines.next() {
        if let Some((depth, text)) = is_item(line) {
            flush(&mut paragraph, out);
            let kind = if line.as_bytes()[depth - 1] == b'#' { "ol" } else { "ul" };
            shut(&mut lists, depth, out);
            if lists.len() == depth {
                out.push_str("</li>");
            }
            while lists.len() < depth {
                out.push_str(&format!("<{kind}>"));
                if lists.len() + 1 < depth {
                    out.push_str("<li>");
                }
                lists.push(kind);
            }
            out.push_str("<li>");
            let mut text = text.to_owned();
            while let Some(more) = lines.next_if(|l| is_item(l).is_none()) {
                text.push('\n');
                text.push_str(more);
            }
            inline(dialect, text.trim(), out, 0);
            continue;
        }
        shut(&mut lists, 0, out);
        let row = line.trim();
        if row.starts_with("table") && row.ends_with('.')
            || row.contains('|') && row.ends_with('|') && !row.starts_with('"')
        {
            flush(&mut paragraph, out);
            let (attributes, first) = match row.strip_prefix("table") {
                Some(rest) => (attributes(rest).0, None),
                None => (String::new(), Some(row)),
            };
            out.push_str(&format!("<table{attributes}>"));
            let mut next = first.map(str::to_owned);
            while let Some(mut row) = next.take().or_else(|| lines.next().map(|l| l.trim().to_owned())) {
                // A cell may hold line breaks.
                while !row.ends_with('|') {
                    let Some(more) = lines.next() else { break };
                    row.push('\n');
                    row.push_str(more.trim_end());
                }
                table_row(&row, dialect, out);
            }
            out.push_str("</table>\n");
            continue;
        }
        if !paragraph.is_empty() {
            paragraph.push('\n');
        }
        paragraph.push_str(line);
    }
    shut(&mut lists, 0, out);
    flush(&mut paragraph, out);
}

fn table_row(row: &str, dialect: &Textile, out: &mut String) {
    let start = row.find('|').unwrap_or(0);
    let head = row[..start].trim();
    let row_attributes = if head.ends_with('.') { attributes(head).0 } else { String::new() };
    out.push_str(&format!("<tr{row_attributes}>"));
    for cell in row[start..].trim_start_matches('|').trim_end_matches('|').split('|') {
        let mut tag = "td";
        let mut extra = String::new();
        let mut text = cell;
        // `_\2/3=(class). text`
        if let Some((signs, rest)) =
            cell.split_once(". ").filter(|(s, _)| !s.starts_with(' ') && !s.is_empty())
        {
            let mut signs = signs;
            let mut fits = true;
            while let Some(sign) = signs.chars().next() {
                let digits = signs[sign.len_utf8()..].bytes().take_while(u8::is_ascii_digit).count();
                match sign {
                    '_' => {
                        tag = "th";
                        signs = &signs[1..];
                    }
                    '\\' | '/' if digits > 0 => {
                        let name = if sign == '/' { "rowspan" } else { "colspan" };
                        extra.push_str(&format!(" {name}=\"{}\"", &signs[1..=digits]));
                        signs = &signs[1 + digits..];
                    }
                    '^' | '~' | '-' => signs = &signs[1..],
                    _ => {
                        let (found, left) = attributes(signs);
                        fits = left.is_empty();
                        extra.push_str(&found);
                        break;
                    }
                }
            }
            if fits {
                text = rest;
            } else {
                (tag, extra) = ("td", String::new());
            }
        }
        out.push_str(&format!("<{tag}{extra}>"));
        inline(dialect, text.trim(), out, 0);
        out.push_str(&format!("</{tag}>"));
    }
    out.push_str("</tr>");
}

/// Blocks with a name are the mark of Textile.
pub(super) fn looks_like(head: &str) -> bool {
    let mut titles = 0;
    let mut other = 0;
    for line in head.lines() {
        if let Some((name, ..)) = signature(line) {
            if name.starts_with('h') {
                titles += 1;
            } else {
                other += 1;
            }
        }
        if line.contains("\":http") {
            other += 1;
        }
    }
    titles >= 2 || titles >= 1 && other >= 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_what_people_write() {
        let html = to_html(
            "h1(big#top). A title\n\nSome *strong* and _soft_ words, 2*3*4, \"a link(hint)\":http://x.org/a_b.\n\
             Line two[1]\n\n* one\n** inner\n* two\n\n|_. A|_. B|\n|1|2|\n\nbc.. let a = 1;\n\nlet b;\n\np. After !pic.png(Alt)!\n\nfn1. The note",
        );
        for piece in [
            "<h1 class=\"big\" id=\"top\">A title</h1>",
            "<strong>strong</strong> and <em>soft</em> words, 2*3*4, <a href=\"http://x.org/a_b\" title=\"hint\">a link</a>.",
            "<ul><li>one<ul><li>inner</li></ul></li><li>two</li></ul>",
            "<tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr>",
            "<pre><code>let a = 1;\n\nlet b;</code></pre>",
            "<img src=\"pic.png\" alt=\"Alt\"/>",
            "id=\"fn1\"",
        ] {
            assert!(html.contains(piece), "{piece}\n{html}");
        }
    }
}
