//! LRF, Sony's before EPUB: numbered objects made of tags. Pages hold
//! blocks, blocks hold text and pictures, and buttons lead to places.
pub(super) mod write;

use super::{inflate, u16_of, u32_of};
use crate::book::build::{escape, page};
use crate::book::pack::Pages;
use crate::book::Book;
use crate::error::Error;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::{encoding, media};
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write;

pub(super) const MAGIC: &[u8] = b"L\0R\0F\0\0\0";
const LARGEST: usize = 1 << 28;

/// Kinds of objects.
const TREE: usize = 1;
const TEXT: usize = 10;
const PICTURE: usize = 12;
const PICTURE_DATA: usize = 17;
const BUTTON: usize = 19;
const CONTENTS: usize = 30;

/// How many bytes follow a tag: a number, or its text or list.
enum Size {
    Fixed(usize),
    Text,
    List,
}

fn size(tag: u8) -> Size {
    Size::Fixed(match tag {
        0x0b | 0x16 | 0x55 | 0x56 | 0x59 | 0x5a | 0x5d | 0x6d | 0xcc => return Size::Text,
        0x5c => return Size::List,
        0x02..=0x04 | 0x07..=0x0a | 0x17 | 0x18 | 0x2d | 0x34 | 0x37 | 0x44 | 0x45 => 4,
        0x4b | 0x4c | 0x53 | 0x5b | 0x78 | 0x7b | 0x7c | 0xa1 | 0xa7 | 0xd8 | 0xf2 | 0xf3 | 0xf8 => 4,
        0x0e | 0x11..=0x15 | 0x19..=0x1e | 0x21..=0x28 | 0x2a..=0x2c | 0x2e | 0x31..=0x33 => 2,
        0x35 | 0x36 | 0x38..=0x3a | 0x3c..=0x3e | 0x41 | 0x42 | 0x46..=0x48 | 0x51 | 0x52 | 0x54 => 2,
        0x57 | 0x58 | 0x5e | 0x61 | 0x75..=0x77 | 0x79 | 0x7a | 0xc3 | 0xc5 | 0xc6 | 0xc8 | 0xca => 2,
        0xd4 | 0xda..=0xdd | 0xf1 | 0xf4..=0xf7 => 2,
        0x00 | 0x29 | 0xf9 => 6,
        0x49 | 0x4a | 0x6c | 0xd9 => 8,
        0x73 => 10,
        0x4e | 0xd1 => 12,
        0xd7 => 14,
        _ => 0,
    })
}

enum Item<'a> {
    Tag(u8, &'a [u8]),
    Text(String),
}

/// The tags and the text of an object or of what it holds.
struct Items<'a> {
    rest: &'a [u8],
    /// Bytes of the stream, as its tag said.
    stream: usize,
}

impl<'a> Items<'a> {
    fn new(rest: &'a [u8]) -> Self {
        Items { rest, stream: 0 }
    }

    fn take(&mut self, count: usize) -> &'a [u8] {
        let (part, rest) = self.rest.split_at(count.min(self.rest.len()));
        self.rest = rest;
        part
    }
}

impl<'a> Iterator for Items<'a> {
    type Item = Item<'a>;

    fn next(&mut self) -> Option<Item<'a>> {
        const STREAM_SIZE: u8 = 4;
        const STREAM: u8 = 5;
        let mut letters = Vec::new();
        while let Some(unit) = self.rest.get(..2) {
            if unit[1] == 0xf5 {
                break;
            }
            letters.push(u16::from_le_bytes([unit[0], unit[1]]));
            self.rest = &self.rest[2..];
        }
        if !letters.is_empty() {
            return Some(Item::Text(String::from_utf16_lossy(&letters)));
        }
        let tag = self.rest.get(..2)?[0];
        self.rest = &self.rest[2..];
        let data = match size(tag) {
            _ if tag == STREAM => self.take(self.stream),
            Size::Fixed(count) => self.take(count),
            Size::Text => {
                let count = u16_of(self.take(2), 0).unwrap_or(0);
                self.take(count)
            }
            Size::List => {
                let count = u16_of(self.take(2), 0).unwrap_or(0);
                self.take(4 * count)
            }
        };
        if tag == STREAM_SIZE {
            self.stream = u32_of(data, 0).unwrap_or(0);
        }
        Some(Item::Tag(tag, data))
    }
}

struct Object<'a> {
    kind: usize,
    data: &'a [u8],
}

struct Reader<'a> {
    objects: FxHashMap<usize, Object<'a>>,
    key: usize,
    lost: usize,
    /// The usual size of the letters.
    body: usize,
    /// Text objects links and contents lead to.
    wanted: FxHashSet<usize>,
    titles: FxHashSet<usize>,
    homes: FxHashMap<usize, usize>,
    /// The first text of each block a button leads to.
    firsts: FxHashMap<usize, usize>,
    pictures: Vec<(usize, String)>,
    out: String,
}

fn utf16(data: &[u8]) -> String {
    let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    String::from_utf16_lossy(&units)
}

/// What one says of its letters and lines.
#[derive(Clone, Copy, Default, PartialEq)]
struct Look {
    size: usize,
    bold: bool,
    align: usize,
}

impl<'a> Reader<'a> {
    /// A number an object says of itself.
    fn fact(&self, id: usize, tag: u8) -> Option<usize> {
        Items::new(self.objects.get(&id)?.data).find_map(|i| match i {
            Item::Tag(t, data) if t == tag => match data.len() {
                2 => u16_of(data, 0),
                _ => u32_of(data, 0),
            },
            _ => None,
        })
    }

    fn stream(&mut self, id: usize) -> Vec<u8> {
        let Some(object) = self.objects.get(&id) else { return Vec::new() };
        let (mut flags, mut found) = (0, &[][..]);
        for item in Items::new(object.data) {
            match item {
                Item::Tag(0x54, data) => flags = u16_of(data, 0).unwrap_or(0),
                Item::Tag(5, data) => found = data,
                _ => {}
            }
        }
        let mut data = found.to_vec();
        if flags & 0x200 != 0 && self.key != 0 {
            // Only a veil: the key is in the file.
            let key = (data.len() % self.key + 0x0f) as u8;
            let most = if object.kind == PICTURE_DATA { 0x400 } else { usize::MAX };
            data.iter_mut().take(most).for_each(|b| *b ^= key);
        }
        if flags & 0x100 != 0 && data.len() > 4 {
            let (text, whole) = inflate(&data[4..], LARGEST);
            self.lost += usize::from(!whole);
            return text;
        }
        data
    }

    /// Text objects of a page, in order; with their pictures.
    fn parts(&mut self, id: usize, depth: usize, out: &mut Vec<usize>) {
        let Some(kind) = self.objects.get(&id).map(|o| o.kind).filter(|_| depth < 20) else { return };
        if matches!(kind, TEXT | PICTURE) {
            return out.push(id);
        }
        // Pages, blocks and canvases; headers and footers say little.
        if !matches!(kind, 2 | 6 | 8 | 13) {
            return;
        }
        let stream = self.stream(id);
        for item in Items::new(&stream) {
            match item {
                Item::Tag(3, data) => self.parts(u32_of(data, 0).unwrap_or(0), depth + 1, out),
                Item::Tag(0x49, data) => self.parts(u32_of(data, 4).unwrap_or(0), depth + 1, out),
                _ => {}
            }
        }
    }

    fn look(&self, id: usize) -> Look {
        let own = |tag: u8| self.fact(id, tag).or_else(|| self.fact(self.fact(id, 3)?, tag));
        Look {
            size: own(0x11).unwrap_or(self.body),
            bold: own(0x15).is_some_and(|w| w >= 600),
            align: own(0x3c).unwrap_or(1),
        }
    }

    fn picture(&mut self, id: usize, depth: usize) {
        let Some(kind) = self.objects.get(&id).map(|o| o.kind) else { return };
        match kind {
            PICTURE_DATA => {
                let known = self.pictures.iter().find(|p| p.0 == id).map(|p| p.1.clone());
                let path = known.or_else(|| {
                    let head = self.stream(id);
                    let kind = media::sniff(&head).or(head.starts_with(b"BM").then_some("image/bmp"))?;
                    let path = format!("images/{id}.{}", media::extension(kind));
                    self.pictures.push((id, path.clone()));
                    Some(path)
                });
                if let Some(path) = path {
                    let _ = write!(self.out, "<img src=\"{path}\" alt=\"\"/>");
                }
            }
            PICTURE => {
                if let Some(data) = self.fact(id, 0x4c).filter(|_| depth < 5) {
                    self.picture(data, depth + 1);
                }
            }
            _ => {
                let mut parts = Vec::new();
                self.parts(id, 0, &mut parts);
                let pictures: Vec<usize> =
                    parts.into_iter().filter(|p| self.objects[p].kind == PICTURE && depth < 5).collect();
                pictures.into_iter().for_each(|p| self.picture(p, depth + 1));
            }
        }
    }

    fn text(&mut self, id: usize) {
        let look = self.look(id);
        let stream = self.stream(id);
        let title = self.titles.contains(&id);
        let tag = match (title, look.size * 10 / self.body.max(1)) {
            (true, 15..) => "h1",
            (true, 12..) => "h2",
            (true, _) => "h3",
            _ => "p",
        };
        let align = match look.align {
            4 => "text-align: center",
            8 => "text-align: right",
            _ => "",
        };
        let mut id_text = if self.wanted.contains(&id) { format!(" id=\"o{id}\"") } else { String::new() };
        let mut inside = false;
        // What is open, as tags to close it, and the letters now.
        let mut open: Vec<(u8, &'static str)> = Vec::new();
        let mut now = look;
        for item in Items::new(&stream) {
            if !inside && matches!(&item, Item::Text(t) if !t.trim().is_empty())
                || !inside && matches!(item, Item::Tag(0xa1 | 0xcc | 0xd1, _))
            {
                let mut style = align.to_owned();
                if tag == "p" && look.size * 10 / self.body.max(1) != 10 {
                    let share = look.size as f32 / self.body.max(1) as f32;
                    let _ =
                        write!(style, "{}font-size: {share:.2}em", if style.is_empty() { "" } else { "; " });
                }
                if tag == "p" && look.bold {
                    let _ = write!(style, "{}font-weight: bold", if style.is_empty() { "" } else { "; " });
                }
                let style = if style.is_empty() { style } else { format!(" style=\"{style}\"") };
                let _ = write!(self.out, "<{tag}{}{style}>", std::mem::take(&mut id_text));
                inside = true;
            }
            match item {
                Item::Text(text) => self.letters(&text, look, now),
                Item::Tag(0xcc, data) => self.letters(&utf16(data), look, now),
                Item::Tag(0xd2, _) if inside && !matches!(tag, "p") => self.out.push(' '),
                Item::Tag(0xa2, _) if inside => {
                    open.drain(..).rev().for_each(|o| self.out.push_str(o.1));
                    let _ = writeln!(self.out, "</{tag}>");
                    inside = false;
                }
                Item::Tag(0xd2, _) if inside => self.out.push_str("<br/>"),
                Item::Tag(0x11, data) => now.size = u16_of(data, 0).unwrap_or(look.size),
                Item::Tag(0x15, data) => now.bold = u16_of(data, 0).is_some_and(|w| w >= 600),
                Item::Tag(0xd1, data) => self.picture(u32_of(data, 4).unwrap_or(0), 0),
                Item::Tag(mark @ (0x81 | 0xa7 | 0xb7 | 0xb9 | 0xc1), data) => {
                    let (start, end) = match mark {
                        0x81 => ("<i>".to_owned(), "</i>"),
                        0xb7 => ("<sup>".into(), "</sup>"),
                        0xb9 => ("<sub>".into(), "</sub>"),
                        0xc1 => ("<u>".into(), "</u>"),
                        _ => {
                            let to = u32_of(data, 0).and_then(|button| self.leads(button));
                            let to = to.map(|t| *self.firsts.get(&t).unwrap_or(&t));
                            match to.and_then(|t| Some((t, self.homes.get(&t)?))) {
                                Some((to, home)) => (format!("<a href=\"{}#o{to}\">", place(*home)), "</a>"),
                                None => ("<span>".into(), "</span>"),
                            }
                        }
                    };
                    self.out.push_str(&start);
                    open.push((mark, end));
                }
                Item::Tag(mark @ (0x82 | 0xa8 | 0xb8 | 0xba | 0xc2), _) => {
                    let Some(at) = open.iter().rposition(|o| o.0 + 1 == mark) else { continue };
                    // Those inside it end with it; books seldom cross them.
                    open.drain(at..).rev().for_each(|o| self.out.push_str(o.1));
                }
                _ => {}
            }
        }
        if inside {
            open.drain(..).rev().for_each(|o| self.out.push_str(o.1));
            let _ = writeln!(self.out, "</{tag}>");
        } else if !id_text.is_empty() {
            let _ = writeln!(self.out, "<div{id_text}></div>");
        }
    }

    fn letters(&mut self, text: &str, usual: Look, now: Look) {
        let text = escape(text);
        let small = usual.size.max(1) * 85 / 100 > now.size;
        let digits = text.chars().all(|c| c.is_ascii_digit() || matches!(c, '[' | ']' | '*'));
        match (now.size != usual.size, now.bold && !usual.bold) {
            // The calls of notes.
            _ if small && digits && !text.is_empty() => {
                let _ = write!(self.out, "<sup>{text}</sup>");
            }
            (true, bold) => {
                let share = now.size as f32 / usual.size.max(1) as f32;
                let bold = if bold { "; font-weight: bold" } else { "" };
                let _ = write!(self.out, "<span style=\"font-size: {share:.2}em{bold}\">{text}</span>");
            }
            (false, true) => {
                let _ = write!(self.out, "<b>{text}</b>");
            }
            _ => self.out.push_str(&text),
        }
    }

    /// The text object a button jumps to.
    fn leads(&self, button: usize) -> Option<usize> {
        let object = self.objects.get(&button).filter(|o| o.kind == BUTTON)?;
        Items::new(object.data).find_map(|i| match i {
            Item::Tag(0x6c, data) => u32_of(data, 4),
            _ => None,
        })
    }
}

fn place(page: usize) -> String {
    format!("page{:04}.xhtml", page + 1)
}

pub(super) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let short = Error::Damaged("the list of parts of this book is cut short");
    let field = |at: usize| u32_of(data, at).ok_or(short.clone());
    let version = u16_of(data, 8).unwrap_or(0);
    let (count, index) = (field(0x10)?, field(0x18)?);
    let mut objects = FxHashMap::default();
    for n in 0..count.min(data.len() / 16) {
        let at = index.saturating_add(16 * n);
        let (Some(id), Some(start), Some(size)) =
            (u32_of(data, at), u32_of(data, at.saturating_add(4)), u32_of(data, at.saturating_add(8)))
        else {
            break;
        };
        let Some(part) = data.get(start..start.saturating_add(size).min(data.len())) else { continue };
        let Some(kind) = u16_of(part, 6) else { continue };
        objects.insert(id, Object { kind, data: part });
    }
    if objects.is_empty() {
        return Err(short);
    }
    let mut r = Reader {
        objects,
        key: u16_of(data, 10).unwrap_or(0),
        lost: 0,
        body: 100,
        wanted: FxHashSet::default(),
        titles: FxHashSet::default(),
        homes: FxHashMap::default(),
        firsts: FxHashMap::default(),
        pictures: Vec::new(),
        out: String::new(),
    };

    let mut pages = Pages::default();
    let start: usize = if version >= 800 { 0x54 } else { 0x53 };
    let length = u16_of(data, 0x4c).unwrap_or(0);
    if let Some(packed) = data.get(start + 4..start.saturating_add(length)) {
        let (info, _) = inflate(packed, LARGEST);
        let info = encoding::decode(&info);
        if let Ok(doc) = parse_xml(info.trim_start_matches('\u{feff}').trim_end_matches('\0')) {
            let fact = |name: &str| {
                let (at, _) = doc.descendants(0).find(|(_, e)| doc.name(e) == name)?;
                Some(doc.text_content(at).trim().to_owned()).filter(|v| !v.is_empty())
            };
            pages.title = fact("Title").unwrap_or_default();
            pages.authors.extend(fact("Author"));
            pages.publisher = fact("Publisher").unwrap_or_default();
            pages.description = fact("FreeText").unwrap_or_default();
            pages.language = fact("Language");
        }
    }

    // Pages in the order of the tree, or of the file when it has none.
    let of = |r: &Reader, kind: usize| {
        let mut ids: Vec<usize> = r.objects.iter().filter(|o| o.1.kind == kind).map(|o| *o.0).collect();
        ids.sort_unstable();
        ids
    };
    let mut order: Vec<usize> = Vec::new();
    for tree in of(&r, TREE) {
        for item in Items::new(r.objects[&tree].data) {
            if let Item::Tag(0x5c, list) = item {
                order.extend((0..list.len() / 4).filter_map(|n| u32_of(list, 4 * n)));
            }
        }
    }
    if order.is_empty() {
        order = of(&r, 2);
    }
    let mut parts: Vec<Vec<usize>> = Vec::new();
    let mut taken = FxHashSet::default();
    for (n, page) in order.iter().enumerate() {
        let mut own = Vec::new();
        if taken.insert(*page) {
            r.parts(*page, 0, &mut own);
        }
        own.iter().for_each(|p| {
            r.homes.entry(*p).or_insert(n);
        });
        parts.push(own);
    }

    let mut contents: Vec<(String, usize)> = Vec::new();
    for id in of(&r, CONTENTS) {
        let list = r.stream(id);
        let count = u32_of(&list, 0).unwrap_or(0).min(list.len() / 4);
        for n in 0..count {
            let at = u32_of(&list, 4 + 4 * n).unwrap_or(0).saturating_add(4 + 4 * count);
            let (Some(page), Some(block), Some(length)) =
                (u32_of(&list, at), u32_of(&list, at.saturating_add(4)), u16_of(&list, at.saturating_add(8)))
            else {
                continue;
            };
            let title = utf16(list.get(at + 10..at.saturating_add(10 + length)).unwrap_or(&[]));
            // A block, or the first text of its page.
            let mut own = Vec::new();
            r.parts(block, 0, &mut own);
            let home = order.iter().position(|p| *p == page);
            let to = own.first().or_else(|| parts[home?].first()).copied();
            if let Some(to) = to.filter(|t| r.homes.contains_key(t) && !title.trim().is_empty()) {
                contents.push((title.trim().to_owned(), to));
            }
        }
    }
    r.titles.extend(contents.iter().map(|c| c.1));
    r.wanted.extend(contents.iter().map(|c| c.1));
    for button in of(&r, BUTTON) {
        let Some(to) = r.leads(button) else { continue };
        let mut own = Vec::new();
        r.parts(to, 0, &mut own);
        let first = own.first().map_or(to, |f| *f);
        r.firsts.insert(to, first);
        r.wanted.insert(first);
    }

    // The size most letters have.
    let mut sizes: FxHashMap<usize, usize> = FxHashMap::default();
    for id in parts.iter().flatten().filter(|p| r.objects[p].kind == TEXT) {
        *sizes.entry(r.look(*id).size).or_default() += r.objects[id].data.len();
    }
    r.body = sizes.iter().max_by_key(|s| (*s.1, *s.0)).map_or(100, |s| (*s.0).max(1));

    for (n, own) in parts.iter().enumerate() {
        r.out.clear();
        for part in own {
            if r.objects[part].kind == TEXT {
                r.text(*part);
            } else {
                r.out.push_str(if r.wanted.contains(part) { "" } else { "<div>" });
                if r.wanted.contains(part) {
                    let _ = write!(r.out, "<div id=\"o{part}\">");
                }
                r.picture(*part, 0);
                r.out.push_str("</div>\n");
            }
        }
        if r.out.trim().is_empty() {
            continue;
        }
        pages.order.push(place(n));
        pages.files.push((place(n), page(&pages.title, None, None, &r.out).into_bytes()));
    }
    if pages.order.is_empty() {
        return Err(Error::Damaged("this book has no text"));
    }
    pages.contents = contents
        .into_iter()
        .map(|(title, to)| (0, title, Some(format!("{}#o{to}", place(r.homes[&to])))))
        .collect();
    // A first page with nothing but a picture is the cover.
    let first = parts.iter().find(|p| !p.is_empty());
    let alone = first.filter(|p| p.iter().all(|i| r.objects[i].kind == PICTURE) && p.len() == 1);
    if alone.is_some() || r.pictures.len() == 1 {
        pages.cover = r.pictures.first().map(|p| p.1.clone());
    }
    for (id, path) in std::mem::take(&mut r.pictures) {
        pages.files.push((path, r.stream(id)));
    }
    if r.lost > 0 {
        warnings.push(Warning::Removed { what: "damaged parts of the book".into(), count: r.lost });
    }
    crate::epub::read_archive(pages.archive(), warnings)
}
