//! LIT, of Microsoft Reader: an archive like that of compiled help, with
//! its markup in numbers instead of names. Books with DRM are refused.
mod names;
mod pack;
pub(super) mod write;

use super::u32_of;
use crate::book::build::{escape, escape_attribute};
use crate::book::pack::Pages;
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{lzx, path};
use names::{attribute, ATTRIBUTES, FACTS, PACKAGE, TAGS};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::ops::Range;

pub(super) const MAGIC: &[u8] = b"ITOLITLS";
const SHORT: Error = Error::Damaged("the list of files of this book is cut short");
const PACKED: &str = "::DataSpace/Storage/MSCompressed/";
const TABLE: &str = "Transform/{0A9007C6-4076-11D3-8789-0000F8105754}/InstanceData/ResetTable";

/// Name, attributes and text.
type Fact = (String, Vec<(String, String)>, String);

struct Entry {
    section: usize,
    offset: usize,
    length: usize,
}

struct Lit<'a> {
    /// The files that are not packed.
    plain: &'a [u8],
    entries: FxHashMap<String, Entry>,
    /// All packed files, one after the other.
    unpacked: Vec<u8>,
    lost: Vec<Range<usize>>,
}

/// Seven bits a byte, the highest first.
fn number(data: &mut &[u8]) -> Option<usize> {
    let mut value = 0usize;
    loop {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value = value.checked_mul(128)? | usize::from(byte & 127);
        if byte < 128 {
            return Some(value);
        }
    }
}

fn listing(data: &[u8], head: usize) -> Option<FxHashMap<String, Entry>> {
    // Of five parts, the second lists the files in pieces.
    let start = u32_of(data, head.checked_add(16)?)?;
    let list = data.get(start..)?;
    if !list.starts_with(b"IFCM") {
        return None;
    }
    let (size, count) = (u32_of(list, 8)?, u32_of(list, 24)?);
    let mut entries = FxHashMap::default();
    for piece in list.get(32..)?.chunks(size.max(64)).take(count) {
        if !piece.starts_with(b"AOLL") {
            continue;
        }
        let end = piece.len().saturating_sub(u32_of(piece, 4)?);
        let mut rest = piece.get(48..end.max(48))?;
        while !rest.is_empty() {
            let Some(length) = number(&mut rest).filter(|l| *l > 0 && *l <= rest.len()) else { break };
            let (name, after) = rest.split_at(length);
            rest = after;
            let mut next = || number(&mut rest);
            let (Some(section), Some(offset), Some(length)) = (next(), next(), next()) else { break };
            entries.insert(String::from_utf8_lossy(name).into_owned(), Entry { section, offset, length });
        }
    }
    Some(entries)
}

impl<'a> Lit<'a> {
    fn open(data: &'a [u8]) -> Result<Lit<'a>, Error> {
        let head = u32_of(data, 12).ok_or(SHORT)?;
        let entries = listing(data, head).filter(|e| !e.is_empty()).ok_or(SHORT)?;
        // After the parts and the header of the list stands where files begin.
        let mark = data.get(head..).and_then(|d| memchr::memmem::find(d, b"ITSF")).ok_or(SHORT)?;
        let content = u32_of(data, head + mark + 16).ok_or(SHORT)?;
        let plain = data.get(content..).ok_or(SHORT)?;
        let mut lit = Lit { plain, entries, unpacked: Vec::new(), lost: Vec::new() };
        if lit.entries.iter().any(|e| e.0.starts_with("/data/") && e.1.section > 1 && e.1.length > 0) {
            return Err(Error::Protected);
        }
        if lit.entries.values().any(|e| e.section == 1 && e.length > 0) {
            let part = |name: &str| lit.file(&format!("{PACKED}{name}"));
            let parts = part("Content").zip(part("ControlData")).zip(part(TABLE));
            let ((packed, control), table) = parts.ok_or(SHORT)?;
            let done = lzx::stretches(packed, control, table);
            (lit.unpacked, lit.lost) = done.ok_or(Error::Damaged("this book is packed in an unknown way"))?;
        }
        Ok(lit)
    }

    fn file(&self, name: &str) -> Option<&[u8]> {
        let entry = self.entries.get(name)?;
        let from = if entry.section == 0 { self.plain } else { &self.unpacked[..] };
        let rest = from.get(entry.offset..)?;
        rest.get(..entry.length.min(rest.len()))
    }

    /// What the book says of itself: tags with their attributes and text.
    fn facts(&self) -> Vec<Fact> {
        let mut facts: Vec<Fact> = Vec::new();
        let meta = Tokens::new(self.file("/meta").unwrap_or(&[]), &PACKAGE, FACTS);
        meta.each(|token| match token {
            Token::Open(name, attributes, _) => facts.push((name, attributes, String::new())),
            Token::Text(text) => {
                if let Some(last) = facts.last_mut() {
                    last.2.push_str(text);
                }
            }
            Token::Close => {}
        });
        facts
    }
}

enum Token<'a> {
    Text(&'a str),
    /// Name, attributes and whether it closes itself.
    Open(String, Vec<(String, String)>, bool),
    Close,
}

/// Markup in numbers, each a letter of UTF-8.
struct Tokens<'a> {
    rest: std::borrow::Cow<'a, str>,
    at: usize,
    tags: &'static [&'static str],
    attributes: &'static [(u32, &'static str, &'static str)],
}

/// A letter that says a name follows, in full.
const NAMED: u32 = 0x8000;
/// A length that says a number follows.
const COUNT: u32 = 0xffff;

impl<'a> Tokens<'a> {
    fn new(
        data: &'a [u8],
        tags: &'static [&'static str],
        attributes: &'static [(u32, &'static str, &'static str)],
    ) -> Self {
        Tokens { rest: String::from_utf8_lossy(data), at: 0, tags, attributes }
    }

    fn letter(&mut self) -> Option<u32> {
        let letter = self.rest[self.at..].chars().next()?;
        self.at += letter.len_utf8();
        Some(letter.into())
    }

    /// Text after its length and one.
    fn words(&mut self, length: u32) -> String {
        let rest = &self.rest[self.at..];
        let end = rest.char_indices().nth(length.saturating_sub(1) as usize).map_or(rest.len(), |c| c.0);
        self.at += end;
        rest[..end].to_owned()
    }

    fn each(mut self, mut see: impl FnMut(Token)) {
        while self.at < self.rest.len() {
            let from = self.at;
            if self.rest.as_bytes()[from] != 0 {
                self.at =
                    memchr::memchr(0, &self.rest.as_bytes()[from..]).map_or(self.rest.len(), |e| from + e);
                see(Token::Text(&self.rest[from..self.at]));
                continue;
            }
            self.at += 1;
            let Some(flags) = self.letter() else { return };
            if flags & 1 == 0 {
                if flags & 2 != 0 {
                    see(Token::Close);
                }
                // What ends every tag.
                if self.rest.as_bytes().get(self.at) == Some(&0) {
                    self.at += 1;
                }
                continue;
            }
            let Some(tag) = self.letter() else { return };
            let name = match tag {
                NAMED => {
                    let length = self.letter().unwrap_or(1);
                    self.words(length)
                }
                _ => self.tags.get(tag as usize).copied().unwrap_or("").to_owned(),
            };
            let mut attributes = Vec::new();
            while let Some(key) = self.letter().filter(|&k| k != 0) {
                let key = match key {
                    NAMED => {
                        let length = self.letter().unwrap_or(1);
                        self.words(length)
                    }
                    _ => attribute(self.attributes, key, &name).unwrap_or("").to_owned(),
                };
                let value = match self.letter() {
                    Some(COUNT) => self.letter().unwrap_or(1).saturating_sub(1).to_string(),
                    length => self.words(length.unwrap_or(1)),
                };
                if !key.is_empty() {
                    attributes.push((key, value));
                }
            }
            see(Token::Open(name, attributes, flags & 2 != 0));
        }
    }
}

/// Text with its length before it.
fn short(data: &mut &[u8]) -> Option<String> {
    let letter = std::str::from_utf8(data.get(..data.len().min(4))?);
    let first = match letter {
        Ok(text) => text.chars().next()?,
        Err(e) => std::str::from_utf8(&data[..e.valid_up_to()]).ok()?.chars().next()?,
    };
    *data = &data[first.len_utf8()..];
    // The length counts letters, not bytes.
    let text = data.split(|&b| b == 0).next().unwrap_or(data);
    let text = String::from_utf8_lossy(text);
    let words: String = text.chars().take(first as usize).collect();
    *data = data.get(words.len()..).unwrap_or(&[]);
    Some(words)
}

/// A file of the book: its name in the archive, its path and what it is.
struct Item {
    id: String,
    path: String,
    linear: bool,
}

/// The files, in reading order.
fn manifest(data: &[u8]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    let mut rest = data;
    // For each folder: pages in order, other pages, styles and pictures.
    while let Some((&length, after)) = rest.split_first().filter(|l| *l.0 != 0) {
        rest = after.get(usize::from(length)..).unwrap_or(&[]);
        for group in 0..4 {
            let count = u32_of(rest, 0).unwrap_or(0);
            rest = rest.get(4..).unwrap_or(&[]);
            for _ in 0..count {
                rest = rest.get(4..).unwrap_or(&[]);
                let mut next = || short(&mut rest);
                let (Some(id), Some(name), Some(_)) = (next(), next(), next()) else { return items };
                rest = rest.get(1..).unwrap_or(&[]);
                let mut path = path::normalize(&name.replace('\\', "/"));
                if path.is_empty() || items.iter().any(|i| i.path.eq_ignore_ascii_case(&path)) {
                    path = format!("{id}-{path}");
                }
                items.push(Item { id, path, linear: group == 0 });
            }
        }
    }
    items
}

/// Where a link leads: files are named by their id, after a letter that says
/// whether they are of the book.
fn target(href: &str, from: &str, paths: &FxHashMap<&str, &str>) -> String {
    let link = href.trim_start_matches(|c: char| c < ' ');
    let (id, place) = link.split_once('#').map_or((link, None), |(i, p)| (i, Some(p)));
    match paths.get(id).filter(|_| link.len() < href.len()) {
        Some(path) => {
            let path = if from.is_empty() { path::encode(path) } else { path::relative(from, path) };
            place.map_or(path.clone(), |p| format!("{path}#{}", path::encode(p)))
        }
        None => link.to_owned(),
    }
}

/// A link of a page of contents: how deep it lies, its text and target.
type Line = (usize, String, String);

/// A file as it goes into the book, and its links.
type Done = (Vec<u8>, Vec<Line>);

/// The page as markup with names, and its links.
fn page(data: &[u8], from: &str, paths: &FxHashMap<&str, &str>) -> (String, Vec<Line>) {
    let mut out = String::with_capacity(data.len() * 2);
    let mut open: Vec<String> = Vec::new();
    let mut lines: Vec<Line> = Vec::new();
    let mut linked = false;
    Tokens::new(data, &TAGS, ATTRIBUTES).each(|token| match token {
        Token::Text(text) => {
            out.push_str(&escape(text));
            if linked {
                if let Some(line) = lines.last_mut() {
                    line.1.push_str(text);
                }
            }
        }
        Token::Open(name, attributes, empty) => {
            let good = |n: &str| {
                let fits = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':');
                n.starts_with(|c: char| c.is_ascii_alphabetic()) && n.chars().all(fits)
            };
            let name = if good(&name) { name } else { "span".to_owned() };
            out.push('<');
            out.push_str(&name);
            let mut seen: Vec<&str> = Vec::new();
            for (key, value) in &attributes {
                if !good(key) || seen.contains(&key.as_str()) {
                    continue;
                }
                seen.push(key);
                let value = match key.as_str() {
                    "href" | "src" => target(value, from, paths),
                    _ => value.chars().filter(|c| *c >= ' ').collect(),
                };
                if key == "href" && name == "a" {
                    let depth = open
                        .iter()
                        .filter(|o| matches!(o.as_str(), "div" | "ul" | "ol" | "blockquote" | "dd"));
                    lines.push((depth.count(), String::new(), value.clone()));
                    linked = true;
                }
                out.push_str(&format!(" {key}=\"{}\"", escape_attribute(&value)));
            }
            let single = matches!(
                name.as_str(),
                "area"
                    | "base"
                    | "basefont"
                    | "br"
                    | "col"
                    | "frame"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "wbr"
            );
            match (empty, single) {
                (true, true) => out.push_str("/>"),
                (true, false) => out.push_str(&format!("></{name}>")),
                (false, _) => {
                    out.push('>');
                    open.push(name);
                }
            }
        }
        Token::Close => {
            if let Some(name) = open.pop() {
                linked &= name != "a";
                out.push_str(&format!("</{name}>"));
            }
        }
    });
    for name in open.iter().rev() {
        out.push_str(&format!("</{name}>"));
    }
    (out, lines)
}

pub(super) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let lit = Lit::open(data)?;
    let items = manifest(lit.file("/manifest").ok_or(SHORT)?);
    let paths: FxHashMap<&str, &str> = items.iter().map(|i| (i.id.as_str(), i.path.as_str())).collect();
    let mut pages = Pages::default();
    let mut tour: Vec<(usize, String, Option<String>)> = Vec::new();
    let mut guide = FxHashMap::default();
    for (name, attributes, text) in lit.facts() {
        let of = |key: &str| attributes.iter().find(|a| a.0 == key).map_or("", |a| a.1.as_str());
        let text = text.trim().to_owned();
        match name.as_str() {
            _ if text.is_empty() && !matches!(name.as_str(), "site" | "reference") => {}
            "title" => pages.title = text,
            "creator" => pages.authors.push(text),
            "publisher" => pages.publisher = text,
            "description" => pages.description = text,
            "language" => pages.language = Some(text),
            "identifier" if !of("scheme").is_empty() => {
                pages.identifiers.push((of("scheme").to_owned(), text))
            }
            "site" => tour.push((0, of("title").to_owned(), Some(target(of("href"), "", &paths)))),
            "reference" => {
                guide.insert(of("type").to_owned(), of("href").trim_start_matches(|c| c < ' ').to_owned());
            }
            _ => {}
        }
    }
    let done: Vec<(&Item, Option<Done>)> = items
        .par_iter()
        .map(|item| {
            if let Some(text) = lit.file(&format!("/data/{}/content", item.id)) {
                let (page, lines) = page(text, &item.path, &paths);
                return (item, Some((page.into_bytes(), lines)));
            }
            (item, lit.file(&format!("/data/{}", item.id)).map(|f| (f.to_vec(), Vec::new())))
        })
        .collect();
    let mut lost = lit.lost.len();
    for (item, file) in done {
        let Some((file, lines)) = file else {
            lost += 1;
            continue;
        };
        if guide.get("toc") == Some(&item.id) && !lines.is_empty() {
            let least = lines.iter().map(|l| l.0).min().unwrap_or(0);
            let place = |href: &str| {
                let (path, id) = path::resolve(&item.path, href);
                if id.is_empty() {
                    path::encode(&path)
                } else {
                    format!("{}#{}", path::encode(&path), path::encode(&id))
                }
            };
            pages.contents =
                lines.iter().map(|l| (l.0 - least, l.1.trim().to_owned(), Some(place(&l.2)))).collect();
            if !item.linear {
                continue;
            }
        }
        if item.linear {
            pages.order.push(item.path.clone());
        }
        pages.files.push((item.path.clone(), file));
    }
    if pages.contents.is_empty() {
        pages.contents = tour;
    }
    let cover =
        ["cover", "other.ms-coverimage-standard", "other.ms-coverimage"].iter().find_map(|k| guide.get(*k));
    pages.cover = cover.and_then(|id| paths.get(id.as_str())).map(|p| (*p).to_owned());
    if pages.order.is_empty() {
        return Err(Error::Damaged("this book has no text"));
    }
    if lost > 0 {
        warnings.push(Warning::Removed { what: "damaged parts of the book".into(), count: lost });
    }
    crate::epub::read_archive(pages.archive(), warnings)
}
