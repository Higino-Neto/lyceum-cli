//! PML, the markup of eReader: marks that begin with a backslash, most of
//! them the same to open and to close.
pub(super) mod write;

use crate::book::build::{escape, escape_attribute, page};
use crate::book::pack::Pages;
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{encoding, path, text::collapse};
use encoding_rs::WINDOWS_1252;
use rustc_hash::FxHashMap;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Facts {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub isbn: String,
}

/// What stands around a name, until it is known on what page that is.
const BLANK: char = '\u{1}';

#[derive(Default)]
struct Writer {
    /// The body of each page.
    pages: Vec<String>,
    line: String,
    /// Marks that are open, as the character of each and its tag.
    open: Vec<(char, String)>,
    /// Level of the title being read, and where its text starts.
    title: Option<(usize, String)>,
    align: &'static str,
    indented: bool,
    indent: Option<String>,
    hidden: bool,
    /// Page of each name.
    names: FxHashMap<String, usize>,
    contents: Vec<(usize, String, String)>,
    marks: usize,
}

impl Writer {
    fn toggle(&mut self, mark: char, tag: &str) {
        match self.open.iter().rposition(|o| o.0 == mark) {
            Some(at) => {
                // Those opened inside go on after it.
                let inner = self.open.split_off(at + 1);
                inner.iter().rev().for_each(|t| self.shut(&t.1));
                if let Some((_, tag)) = self.open.pop() {
                    self.shut(&tag);
                }
                inner.iter().for_each(|t| self.line.push_str(&format!("<{}>", t.1)));
                self.open.extend(inner);
            }
            None => {
                let _ = write!(self.line, "<{tag}>");
                self.open.push((mark, tag.to_owned()));
            }
        }
    }

    fn shut(&mut self, tag: &str) {
        let _ = write!(self.line, "</{}>", tag.split(' ').next().unwrap_or(tag));
    }

    fn end_line(&mut self) {
        for (_, tag) in std::mem::take(&mut self.open).into_iter().rev() {
            self.shut(&tag);
        }
    }

    /// Ends a paragraph; what is open goes on in the next.
    fn paragraph(&mut self) {
        let open = self.open.clone();
        self.end_line();
        let line = std::mem::take(&mut self.line);
        self.open = open;
        self.open.iter().for_each(|t| self.line.push_str(&format!("<{}>", t.1)));
        let says = line.contains("<img") || line.contains("<hr") || line.contains(" id=");
        if !says && crate::util::text::plain(&line).trim().is_empty() {
            return;
        }
        let mut style = String::new();
        if !self.align.is_empty() {
            let _ = write!(style, "text-align: {}", self.align);
        }
        let indent = self.indent.take().or(self.indented.then(|| "5%".to_owned()));
        if let Some(indent) = indent {
            let _ = write!(style, "{}margin-left: {indent}", if style.is_empty() { "" } else { "; " });
        }
        let style = if style.is_empty() { style } else { format!(" style=\"{}\"", escape_attribute(&style)) };
        let tag = match self.title {
            Some((level, _)) => format!("h{}", (level + 1).min(6)),
            None => "p".into(),
        };
        if let Some(page) = self.pages.last_mut() {
            let _ = writeln!(page, "<{tag}{style}>{}</{tag}>", line.trim());
        }
    }

    fn page(&mut self) {
        self.paragraph();
        if self.pages.last().is_none_or(|p| !p.trim().is_empty()) {
            self.pages.push(String::new());
        }
    }

    fn name(&mut self, name: &str) {
        self.names.entry(name.to_owned()).or_insert(self.pages.len() - 1);
        let _ = write!(self.line, "<span id=\"{}\"></span>", escape_attribute(name));
    }

    /// A name of our own for an entry of the contents.
    fn mark(&mut self) -> String {
        self.marks += 1;
        let name = format!("lyceum-c{}", self.marks);
        self.name(&name);
        name
    }

    fn push(&mut self, c: char) {
        if let Some((_, title)) = &mut self.title {
            title.push(c);
        }
        match c {
            _ if self.hidden => {}
            '&' => self.line.push_str("&amp;"),
            '<' => self.line.push_str("&lt;"),
            '>' => self.line.push_str("&gt;"),
            BLANK => {}
            _ => self.line.push(c),
        }
    }
}

/// The value in `="…"` at the start of the text, and what comes after.
fn value(text: &str) -> Option<(&str, &str)> {
    text.strip_prefix("=\"")?.split_once('"')
}

pub(super) fn read(
    data: &[u8],
    facts: Option<Facts>,
    pictures: Vec<(String, Vec<u8>)>,
    warnings: &mut Vec<Warning>,
) -> Result<Book, Error> {
    let text = encoding::decode_or(data, Some(WINDOWS_1252)).replace("\r\n", "\n").replace('\r', "\n");
    let mut w = Writer { pages: vec![String::new()], ..Writer::default() };
    let mut facts = facts.unwrap_or_default();
    let mut rest = text.as_str();
    let mut unknown = 0;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        if c == '<' {
            // Notes and sidebars lie between tags of their own.
            let ends = ["</footnote>", "</sidebar>"].into_iter().find(|t| rest.starts_with(t));
            if let Some(tag) = ends {
                w.paragraph();
                w.open.clear();
                w.line.clear();
                w.pages.last_mut().into_iter().for_each(|p| p.push_str("</aside>\n"));
                rest = &rest[tag.len()..];
                continue;
            }
            let starts = ["<footnote id", "<sidebar id"].into_iter().find(|t| rest.starts_with(t));
            if let Some((id, left)) = starts.and_then(|t| value(&rest[t.len()..])) {
                if starts == Some("<footnote id") && !w.names.contains_key("\u{1}notes") {
                    w.page();
                    w.names.insert("\u{1}notes".into(), w.pages.len() - 1);
                }
                w.paragraph();
                let page = w.pages.len() - 1;
                w.names.entry(id.to_owned()).or_insert(page);
                let _ =
                    write!(w.pages[page], "<aside epub:type=\"footnote\" id=\"{}\">", escape_attribute(id));
                rest = left.strip_prefix('>').unwrap_or(left);
                continue;
            }
        }
        if c == '\n' {
            w.paragraph();
            rest = after;
            continue;
        }
        if c != '\\' {
            w.push(c);
            rest = after;
            continue;
        }
        let Some(mark) = after.chars().next() else { break };
        rest = &after[mark.len_utf8()..];
        let quoted = value(rest);
        match mark {
            '\\' => w.push('\\'),
            'p' => w.page(),
            'x' | 'X' => {
                let mut level = 0;
                if mark == 'X' {
                    let digit = rest.chars().next().and_then(|d| d.to_digit(10));
                    level = digit.unwrap_or(0) as usize;
                    rest = &rest[usize::from(digit.is_some())..];
                }
                match w.title.take() {
                    None => {
                        if mark == 'x' {
                            w.page();
                        } else {
                            w.paragraph();
                        }
                        w.title = Some((level, String::new()));
                        let name = w.mark();
                        w.contents.push((level, String::new(), name));
                    }
                    Some((level, title)) => {
                        if let Some(entry) = w.contents.last_mut().filter(|e| e.0 == level) {
                            entry.1 = collapse(&title);
                        }
                        w.title = Some((level, String::new()));
                        w.paragraph();
                        w.title = None;
                    }
                }
            }
            'C' => {
                let level = rest.chars().next().and_then(|d| d.to_digit(10));
                let left = &rest[usize::from(level.is_some())..];
                if let Some((title, left)) = value(left) {
                    let name = w.mark();
                    w.contents.push((level.unwrap_or(0) as usize, plain(title), name));
                    rest = left;
                }
            }
            'c' | 'r' => {
                let align = if mark == 'c' { "center" } else { "right" };
                let ends = w.align == align;
                // The line it ends on is still of its kind.
                if !w.line.trim().is_empty() || ends {
                    w.paragraph();
                }
                w.align = if ends { "" } else { align };
            }
            't' => {
                if w.indented || !w.line.trim().is_empty() {
                    w.paragraph();
                }
                w.indented = !w.indented;
            }
            'T' => {
                if let Some((share, left)) = quoted {
                    let known = share.trim_end_matches('%').parse::<f32>().is_ok();
                    w.indent = known.then(|| share.to_owned()).filter(|_| w.line.trim().is_empty());
                    rest = left;
                }
            }
            'w' => {
                if let Some((share, left)) = quoted {
                    w.paragraph();
                    let share = share.trim_end_matches('%').parse::<f32>().unwrap_or(100.0);
                    let page = w.pages.last_mut();
                    page.into_iter().for_each(|p| p.push_str(&format!("<hr style=\"width: {share}%\"/>\n")));
                    rest = left;
                }
            }
            'i' => w.toggle('i', "i"),
            'u' => w.toggle('u', "u"),
            'o' => w.toggle('o', "s"),
            'b' | 'B' => w.toggle('b', "b"),
            'k' => w.toggle('k', "span style=\"font-variant: small-caps\""),
            'l' => w.toggle('l', "span style=\"font-size: 1.3em\""),
            's' | 'n' => {
                // A font for a stretch, or the usual one from here on.
                if mark == 's' {
                    w.toggle('s', "span");
                }
            }
            'v' => w.hidden = !w.hidden,
            'S' => {
                let (kind, left) = rest.split_at_checked(1).unwrap_or(("", rest));
                rest = left;
                match (kind, value(left)) {
                    ("p", _) => w.toggle('p', "sup"),
                    ("b", _) => w.toggle('B', "sub"),
                    ("d", Some((to, left))) => {
                        link(&mut w, to);
                        rest = left;
                    }
                    ("d", None) => w.toggle('a', "a"),
                    _ => unknown += 1,
                }
            }
            'F' => {
                let left = rest.strip_prefix('n').unwrap_or(rest);
                match value(left) {
                    Some((to, left)) => {
                        link(&mut w, to);
                        rest = left;
                    }
                    None => {
                        w.toggle('a', "a");
                        rest = left;
                    }
                }
            }
            'q' => match quoted {
                Some((to, left)) => {
                    link(&mut w, to);
                    rest = left;
                }
                None => w.toggle('a', "a"),
            },
            'Q' => {
                if let Some((name, left)) = quoted {
                    w.name(name.trim_start_matches('#'));
                    rest = left;
                }
            }
            'm' => {
                if let Some((name, left)) = quoted {
                    let name = path::encode(&path::normalize(name));
                    let _ = write!(w.line, "<img src=\"images/{name}\" alt=\"\"/>");
                    rest = left;
                }
            }
            'a' => {
                let digits = rest.get(..3).and_then(|d| d.parse::<u8>().ok());
                if let Some(byte) = digits {
                    WINDOWS_1252.decode(&[byte]).0.chars().for_each(|c| w.push(c));
                    rest = &rest[3..];
                }
            }
            'U' => {
                let digits = rest.get(..4).and_then(|d| u32::from_str_radix(d, 16).ok());
                if let Some(code) = digits {
                    char::from_u32(code).into_iter().for_each(|c| w.push(c));
                    rest = &rest[4..];
                }
            }
            '-' => w.push('\u{ad}'),
            // The words of an index, and remarks.
            'I' => {}
            _ => unknown += 1,
        }
        // What a book says of itself, in a remark at its head.
        if mark == 'v' && w.hidden {
            if let Some((remark, _)) = rest.split_once("\\v") {
                for line in remark.lines() {
                    if let Some((title, left)) = line.strip_prefix("TITLE").and_then(value) {
                        facts.title = plain(title);
                        let author = left.trim_start().strip_prefix("AUTHOR").and_then(value);
                        facts.author = author.map(|a| plain(a.0)).unwrap_or(facts.author);
                    } else if let Some((author, _)) = line.strip_prefix("AUTHOR").and_then(value) {
                        facts.author = plain(author);
                    }
                }
            }
        }
    }
    w.paragraph();
    if unknown > 0 {
        warnings.push(Warning::Removed { what: "unknown marks".into(), count: unknown });
    }

    let place = |n: usize| format!("page{:04}.xhtml", n + 1);
    let mut pages = Pages {
        title: facts.title,
        authors: facts.author.split([';', '&']).map(|a| a.trim().to_owned()).collect(),
        publisher: facts.publisher,
        ..Pages::default()
    };
    if !facts.isbn.is_empty() {
        pages.identifiers.push(("ISBN".into(), facts.isbn));
    }
    for (n, body) in w.pages.iter().enumerate().filter(|p| !p.1.trim().is_empty()) {
        let mut whole = String::with_capacity(body.len());
        for (i, part) in body.split(BLANK).enumerate() {
            if i % 2 == 0 {
                whole.push_str(part);
                continue;
            }
            // A link: to a name, or out of the book.
            match w.names.get(part) {
                Some(&page) => whole.push_str(&format!("{}#{part}", place(page))),
                None => whole.push_str(part),
            }
        }
        pages.order.push(place(n));
        pages.files.push((place(n), page(&pages.title, None, None, &whole).into_bytes()));
    }
    if pages.order.is_empty() {
        pages.order.push(place(0));
        pages.files.push((place(0), page("", None, None, "").into_bytes()));
    }
    pages.contents = w
        .contents
        .into_iter()
        .filter(|c| !c.1.is_empty())
        .filter_map(|(depth, title, name)| {
            Some((depth, title, Some(format!("{}#{name}", place(*w.names.get(&name)?)))))
        })
        .collect();
    let cover = pictures.iter().find(|p| p.0.to_lowercase().starts_with("cover"));
    pages.cover = cover.map(|c| format!("images/{}", path::normalize(&c.0)));
    pages.files.extend(pictures.into_iter().map(|(n, d)| (format!("images/{}", path::normalize(&n)), d)));
    crate::epub::read_archive(pages.archive(), warnings)
}

fn link(w: &mut Writer, to: &str) {
    let to = escape(to.strip_prefix('#').unwrap_or(to));
    w.toggle('a', &format!("a href=\"{BLANK}{}{BLANK}\"", to.replace(BLANK, "").replace('"', "%22")));
}

/// A title without marks in it.
fn plain(title: &str) -> String {
    let mut out = String::new();
    let mut rest = title;
    while let Some((before, after)) = rest.split_once('\\') {
        out.push_str(before);
        let code = |from: usize, to: usize, base: u32| {
            after.get(from..to).and_then(|d| u32::from_str_radix(d, base).ok())
        };
        rest = match after.chars().next() {
            Some('a') if code(1, 4, 10).is_some_and(|b| b < 256) => {
                let byte = [code(1, 4, 10).unwrap_or(0) as u8];
                out.push_str(&WINDOWS_1252.decode(&byte).0);
                &after[4..]
            }
            Some('U') if code(1, 5, 16).is_some() => {
                out.extend(code(1, 5, 16).and_then(char::from_u32));
                &after[5..]
            }
            Some('S' | 'X') => after.get(2..).unwrap_or(""),
            Some(c) => &after[c.len_utf8()..],
            None => "",
        };
    }
    out.push_str(rest);
    collapse(&out)
}
