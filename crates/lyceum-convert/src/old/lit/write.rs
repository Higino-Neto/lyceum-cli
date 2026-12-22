//! LIT out: the pages of an EPUB 2, their markup in numbers, packed.
use super::names::{ATTRIBUTES, FACTS, PACKAGE, TAGS};
use super::pack::{pack, FRAME, FRESH};
use super::{MAGIC, PACKED, TABLE};
use crate::book::build::{escape, escape_attribute};
use crate::book::{is_block, Book, Document, Node};
use crate::error::Error;
use crate::images;
use crate::markup::parse_xml;
use crate::util::{encoding, input::Input, media, path, zip::Archive};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

const BROKEN: Error = Error::Internal("the pages of the book could not be read again");
const DOCUMENT: &str = "application/xhtml+xml";
/// Flags of a tag.
const OPENS: u8 = 1;
const CLOSES: u8 = 2;
const BLOCK: u8 = 4;
const HEAD: u8 = 8;

/// Markup in numbers.
#[derive(Default)]
struct Numbers {
    out: Vec<u8>,
}

impl Numbers {
    fn letter(&mut self, number: u32) {
        let letter = char::from_u32(number).unwrap_or('?');
        self.out.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes());
    }

    fn words(&mut self, words: &str) {
        self.letter(words.chars().count() as u32 + 1);
        self.out.extend_from_slice(words.as_bytes());
    }

    fn open(&mut self, flags: u8, tag: Result<u32, &str>) {
        self.out.extend_from_slice(&[0, flags | OPENS]);
        self.name(tag);
    }

    /// A number, or a name when there is none for it.
    fn name(&mut self, name: Result<u32, &str>) {
        match name {
            Ok(number) => self.letter(number),
            Err(name) => {
                self.letter(super::NAMED);
                self.words(name);
            }
        }
    }

    fn attribute(&mut self, key: Result<u32, &str>, value: &str) {
        // The length is a letter, and some numbers are none.
        const LONGEST: usize = 0xd000;
        if value.chars().count() < LONGEST {
            self.name(key);
            self.words(value);
        }
    }

    fn end(&mut self) {
        self.out.push(0);
    }

    fn close(&mut self, flags: u8) {
        self.out.extend_from_slice(&[0, flags & !OPENS | CLOSES, 0]);
    }

    fn text(&mut self, text: &str) {
        // A zero starts a tag.
        self.out.extend(text.bytes().filter(|b| *b != 0));
    }

    /// A tag of the package.
    fn fact(&mut self, tag: &str, flags: u8, attributes: &[(&str, &str)]) {
        let number = PACKAGE.iter().position(|t| *t == tag).unwrap_or(0) as u32;
        self.open(flags, Ok(number));
        for (key, value) in attributes.iter().filter(|a| !a.1.is_empty()) {
            let known = FACTS.iter().find(|f| f.1 == *key).map(|f| f.0);
            known.into_iter().for_each(|k| self.attribute(Ok(k), value));
        }
        self.end();
    }

    fn said(&mut self, tag: &str, text: &str, attributes: &[(&str, &str)]) {
        if !text.trim().is_empty() {
            self.fact(tag, 0, attributes);
            self.text(text);
            self.close(0);
        }
    }
}

/// What a link says to this format: a file of the book by its id, or an address.
fn target(href: &str, from: &str, ids: &FxHashMap<String, String>) -> String {
    if path::scheme(href).is_some() {
        return format!("\u{3}{href}");
    }
    let (file, place) = path::resolve(from, href);
    match ids.get(&file) {
        Some(id) if place.is_empty() => format!("\u{2}{id}"),
        Some(id) => format!("\u{2}{id}#{place}"),
        None => format!("\u{3}{href}"),
    }
}

/// A drawing in the page, as a picture: the format has no others.
fn drawing(doc: &Document, index: usize, find: &images::Lookup) -> Option<Vec<u8>> {
    const LIMITS: images::Limits = images::Limits { formats: &["image/png"], edge: 1200, bytes: usize::MAX };
    let end = doc.element(index)?.close as usize;
    let mut svg = String::new();
    let mut open = Vec::new();
    for node in &doc.nodes()[index..=end] {
        match node {
            Node::Open(element) => {
                let name = doc.name(element);
                svg.push_str(&format!("<{name}"));
                if open.is_empty() {
                    svg.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
                }
                for (key, value) in doc.attributes(element).filter(|a| !a.0.starts_with("xmlns")) {
                    let key = key.rsplit(':').next().unwrap_or(key);
                    svg.push_str(&format!(" {key}=\"{}\"", escape_attribute(value)));
                }
                svg.push('>');
                open.push(name);
            }
            Node::Close => svg.push_str(&format!("</{}>", open.pop().unwrap_or_default())),
            Node::Text(text) => svg.push_str(&escape(doc.text(text))),
            Node::Removed => {}
        }
    }
    images::prepare(svg.as_bytes(), "image/svg+xml", &LIMITS, find).ok()?.map(|p| p.0)
}

#[derive(Default)]
struct Page {
    data: Vec<u8>,
    /// Its names, and where each stands.
    places: Vec<(String, u32)>,
    /// Its drawings, by the id each has as a file.
    pictures: Vec<(String, Vec<u8>)>,
}

fn page(doc: &Document, item: &Item, ids: &FxHashMap<String, String>, find: &images::Lookup) -> Page {
    let (from, own) = (&item.path[..], &item.id);
    let mut pictures = Vec::new();
    let mut n = Numbers::default();
    let mut places = Vec::new();
    let mut open: Vec<u8> = Vec::new();
    let mut skip = 0;
    // Where the head ends.
    let mut head = 0;
    let nodes = doc.nodes();
    for (index, node) in nodes.iter().enumerate() {
        if index < skip {
            continue;
        }
        match node {
            Node::Open(element) => {
                let name = doc.name(element);
                if name == "svg" {
                    if let Some(picture) = drawing(doc, index, find) {
                        let picture_id = format!("{own}g{}", pictures.len() + 1);
                        n.open(CLOSES, Ok(53));
                        n.attribute(Ok(0x3ec), &format!("\u{2}{picture_id}"));
                        n.end();
                        pictures.push((picture_id, picture));
                    }
                }
                if matches!(name, "script" | "svg") {
                    skip = element.close as usize + 1;
                    continue;
                }
                if name == "head" {
                    head = element.close as usize;
                }
                let in_head = index < head;
                let block =
                    is_block(name) || matches!(name, "body" | "li" | "tr" | "td" | "th" | "dt" | "dd");
                let mut flags = if in_head {
                    BLOCK | HEAD
                } else if block {
                    BLOCK
                } else {
                    0
                };
                let empty = matches!(nodes.get(index + 1), Some(Node::Close));
                let single = matches!(name, "br" | "hr" | "img" | "col" | "meta" | "link" | "area" | "param");
                if empty && single {
                    flags |= CLOSES;
                }
                let start = n.out.len() as u32;
                let number = TAGS.iter().position(|t| *t == name).map(|t| t as u32);
                n.open(flags, number.ok_or(name));
                for (key, value) in doc.attributes(element) {
                    if key == "id" {
                        places.push((value.to_owned(), start));
                    }
                    if matches!(key, "xmlns" | "xml:lang") || key.starts_with("epub:") {
                        continue;
                    }
                    let fits = |tags: &str| tags.is_empty() || tags.split(' ').any(|t| t == name);
                    let known = ATTRIBUTES.iter().find(|a| a.1 == key && fits(a.2)).map(|a| a.0);
                    let leads = matches!(key, "href" | "src").then(|| target(value, from, ids));
                    n.attribute(known.ok_or(key), leads.as_deref().unwrap_or(value));
                }
                n.end();
                if flags & CLOSES != 0 {
                    skip = index + 2;
                } else {
                    open.push(flags);
                }
            }
            Node::Close => {
                if let Some(flags) = open.pop() {
                    n.close(flags);
                }
            }
            Node::Text(text) => {
                let text = doc.text(text);
                if index > head || !text.trim().is_empty() {
                    n.text(text);
                }
            }
            Node::Removed => {}
        }
    }
    Page { data: n.out, places, pictures }
}

struct Item {
    id: String,
    path: String,
    kind: String,
    /// Place in the reading order.
    order: Option<usize>,
}

/// Name, whether it is packed, where it is and its length.
type Entry = (String, u64, u64, u64);

/// Seven bits a byte, the highest first.
fn number(out: &mut Vec<u8>, value: u64) {
    let bytes = (u64::BITS - value.leading_zeros()).div_ceil(7).max(1);
    for n in (0..bytes).rev() {
        out.push((value >> (7 * n)) as u8 & 127 | if n > 0 { 128 } else { 0 });
    }
}

fn words(out: &mut Vec<u8>, words: &str) {
    let letter = char::from_u32(words.chars().count() as u32).unwrap_or('?');
    out.extend_from_slice(letter.encode_utf8(&mut [0; 4]).as_bytes());
    out.extend_from_slice(words.as_bytes());
}

fn put(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
}

/// Names of the archive's parts, from the family of ids of the format.
fn guid(first: u32) -> [u8; 16] {
    let mut id = [0; 16];
    id[..4].copy_from_slice(&first.to_le_bytes());
    id[4..].copy_from_slice(&[0x76, 0x40, 0xd3, 0x11, 0x87, 0x89, 0, 0, 0xf8, 0x10, 0x57, 0x54]);
    id
}

pub(crate) fn write(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let mut epub = Vec::new();
    crate::epub::write_old(book, timestamp, &mut epub)?;
    let archive = Archive::open(&Input::memory(&epub))?;
    let opf_path = archive.names().find(|n| n.ends_with(".opf")).ok_or(BROKEN)?.to_owned();
    let xml = |path: &str| {
        let file = archive.read(path)?;
        parse_xml(&encoding::decode(&file.data)).ok()
    };
    let opf = &xml(&opf_path).ok_or(BROKEN)?;
    let all = |tag: &'static str| opf.descendants(0).filter(move |e| opf.name(e.1) == tag).map(|e| e.1);
    let spine: Vec<&str> = all("itemref").filter_map(|e| opf.attribute(e, "idref")).collect();
    let (mut items, mut ncx) = (Vec::new(), None);
    for (n, element) in all("item").enumerate() {
        let of = |key: &str| opf.attribute(element, key).unwrap_or_default();
        let (path, _) = path::resolve(&opf_path, of("href"));
        let kind = of("media-type").to_owned();
        if kind == "application/x-dtbncx+xml" {
            ncx = Some(path);
            continue;
        }
        let order = spine.iter().position(|s| *s == of("id"));
        items.push(Item { id: format!("i{}", n + 1), path, kind, order });
    }
    items.sort_by_key(|i| (i.order.unwrap_or(usize::MAX), i.kind != "text/css"));
    let ids: FxHashMap<String, String> = items.iter().map(|i| (i.path.clone(), i.id.clone())).collect();

    // Pages go packed, one after the other, and the rest as it is.
    let mut files: Vec<Page> = items
        .par_iter()
        .map(|item| {
            if item.kind == DOCUMENT {
                let find = |href: &str| Some(archive.read(&path::resolve(&item.path, href).0)?.data.into());
                return xml(&item.path).map(|doc| page(&doc, item, &ids, &find)).ok_or(BROKEN);
            }
            let data = archive.read(&item.path).map(|f| f.data).unwrap_or_default();
            Ok(Page { data, ..Page::default() })
        })
        .collect::<Result<_, Error>>()?;
    let drawings: Vec<_> = files.iter_mut().flat_map(|f| std::mem::take(&mut f.pictures)).collect();
    for (id, data) in drawings {
        let kind = media::sniff(&data).unwrap_or("image/png");
        let path = format!("{id}.{}", media::extension(kind));
        items.push(Item { path, id, kind: kind.into(), order: None });
        files.push(Page { data, ..Page::default() });
    }
    let (mut plain, mut pages): (Vec<u8>, Vec<u8>) = Default::default();
    let mut entries: Vec<Entry> = vec![("/data/".into(), 0, 0, 0)];
    let mut starts = Vec::new();
    let add = |entries: &mut Vec<Entry>, plain: &mut Vec<u8>, name: String, data: &[u8]| {
        entries.push((name, 0, plain.len() as u64, data.len() as u64));
        plain.extend_from_slice(data);
    };
    for (item, Page { data, places, .. }) in items.iter().zip(&files) {
        starts.push(pages.len() as u32);
        let id = &item.id;
        if item.kind != DOCUMENT {
            add(&mut entries, &mut plain, format!("/data/{id}"), data);
            continue;
        }
        let mut names = Numbers::default();
        names.letter(places.len() as u32);
        for (name, at) in places {
            words(&mut names.out, name);
            put(&mut names.out, &[*at]);
        }
        entries.push((format!("/data/{id}/"), 0, 0, 0));
        add(&mut entries, &mut plain, format!("/data/{id}/ahc"), &names.out);
        add(&mut entries, &mut plain, format!("/data/{id}/aht"), &[0; 4]);
        entries.push((format!("/data/{id}/content"), 1, pages.len() as u64, data.len() as u64));
        pages.extend_from_slice(data);
    }

    // One folder; in it pages in order, other pages, styles and pictures.
    let mut manifest = vec![1, b'\\'];
    for group in 0..4 {
        let of = |item: &Item| match (&item.kind[..], item.order) {
            (DOCUMENT, Some(_)) => 0,
            (DOCUMENT, None) => 1,
            ("text/css", _) => 2,
            _ => 3,
        };
        let own: Vec<_> = items.iter().zip(&starts).filter(|i| of(i.0) == group).collect();
        put(&mut manifest, &[own.len() as u32]);
        for (item, start) in own {
            put(&mut manifest, &[if group < 2 { *start } else { 0 }]);
            [&item.id, &item.path, &item.kind].iter().for_each(|w| words(&mut manifest, w));
            manifest.push(0);
        }
    }
    add(&mut entries, &mut plain, "/manifest".into(), &manifest);
    let ncx = ncx.and_then(|path| Some((xml(&path)?, path)));
    let cover = book.cover.as_ref().and_then(|_| {
        let id = all("meta").find(|e| opf.attribute(e, "name") == Some("cover"))?;
        let id = opf.attribute(id, "content")?;
        let item = all("item").find(|e| opf.attribute(e, "id") == Some(id))?;
        ids.get(&path::resolve(&opf_path, opf.attribute(item, "href")?).0)
    });
    let facts = facts(book, &items, &ids, ncx.as_ref().map(|n| (&n.0, &n.1[..])), cover);
    add(&mut entries, &mut plain, "/meta".into(), &facts);
    add(&mut entries, &mut plain, "/Version".into(), &[8, 0, 1, 0]);

    let (packed, frames) = pack(&pages);
    let mut names = Vec::new();
    let list = ["Uncompressed", "MSCompressed"];
    names.extend(((2 + list.iter().map(|n| n.len() + 2).sum::<usize>()) as u16).to_le_bytes());
    names.extend((list.len() as u16).to_le_bytes());
    for name in list {
        names.extend((name.len() as u16).to_le_bytes());
        names.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    }
    add(&mut entries, &mut plain, "::DataSpace/NameList".into(), &names);
    let mut control = vec![7, 0, 0, 0];
    control.extend_from_slice(b"LZXC");
    put(&mut control, &[3, FRESH as u32, 4, 2, 0, 0]);
    let mut table = Vec::new();
    put(&mut table, &[3, frames.len() as u32, 8, 40]);
    let sizes = [pages.len(), packed.len(), FRAME];
    table.extend(sizes.iter().chain(&frames).flat_map(|v| (*v as u64).to_le_bytes()));
    let mut span = Vec::new();
    put(&mut span, &[pages.len() as u32, 0]);
    let transform = guid(0x0a90_07c6);
    for (name, data) in [
        ("Content", &packed),
        ("ControlData", &control),
        ("SpanInfo", &span),
        ("Transform/List", &transform.to_vec()),
        (TABLE, &table),
    ] {
        add(&mut entries, &mut plain, format!("{PACKED}{name}"), data);
    }
    entries.push((format!("{PACKED}{}", TABLE.trim_end_matches("ResetTable")), 0, 0, 0));
    entries.push(("::Transform/{0A9007C6-4076-11D3-8789-0000F8105754}/".into(), 0, 0, 0));
    if plain.len().max(pages.len()) >= 0x7000_0000 {
        return Err(Error::TooLarge("the file would pass 2 GB"));
    }
    let head = head(entries, plain.len());
    out.write_all(&head).and_then(|()| out.write_all(&plain)).map_err(Error::output)
}

/// What the book says of itself: a package in numbers.
fn facts(
    book: &Book,
    items: &[Item],
    ids: &FxHashMap<String, String>,
    ncx: Option<(&Document, &str)>,
    cover: Option<&String>,
) -> Vec<u8> {
    let metadata = &book.metadata;
    let mut n = Numbers::default();
    let id = crate::kf8::header::book_id(metadata);
    n.open(0, Ok(1));
    n.attribute(Ok(0x13), "book-id");
    // The version of the package: numbers, each after a sign that says so.
    for (key, value) in [(4, 1), (5, 2)] {
        n.letter(key);
        n.letter(super::COUNT);
        n.letter(value);
    }
    n.attribute(Ok(3), &format!("{{{id:08X}-4C59-4345-554D-{:012X}}}", u64::from(id) << 8));
    n.end();
    n.fact("metadata", 0, &[]);
    n.open(0, Ok(0x15));
    n.attribute(Ok(11), "http://purl.org/dc/elements/1.1/");
    n.attribute(Ok(12), "http://openebook.org/namespaces/oeb-package/1.0/");
    n.end();
    n.said("title", &metadata.title, &[]);
    for person in &metadata.contributors {
        let tag = if person.role == "aut" { "creator" } else { "contributor" };
        let sort = person.sort.as_deref().unwrap_or_default();
        n.said(tag, &person.name, &[("file-as", sort), ("role", &person.role)]);
    }
    n.said("language", metadata.language(), &[]);
    n.said("publisher", metadata.publisher.as_deref().unwrap_or_default(), &[]);
    n.said("description", metadata.description.as_deref().unwrap_or_default(), &[]);
    n.said("date", metadata.published.as_deref().unwrap_or_default(), &[]);
    metadata.subjects.iter().for_each(|s| n.said("subject", s, &[]));
    n.said("identifier", &format!("{id:08x}"), &[("id", "book-id")]);
    for identifier in &metadata.identifiers {
        n.said("identifier", &identifier.value, &[("scheme", &identifier.scheme.to_uppercase())]);
    }
    n.close(0);
    n.fact("x-metadata", 0, &[]);
    n.fact("meta", CLOSES, &[("name", "ms-chaptertour"), ("content", "chaptertour")]);
    n.close(0);
    n.close(0);
    n.fact("manifest", 0, &[]);
    for item in items {
        let kind = match &item.kind[..] {
            DOCUMENT => "text/x-oeb1-document",
            "text/css" => "text/x-oeb1-css",
            other => other,
        };
        n.fact(
            "item",
            CLOSES,
            &[("id", &item.id), ("href", &format!("\u{2}{}", item.id)), ("media-type", kind)],
        );
    }
    n.close(0);
    n.fact("spine", 0, &[]);
    for item in items.iter().filter(|i| i.order.is_some()) {
        n.fact("itemref", CLOSES, &[("idref", &item.id)]);
    }
    n.close(0);
    if let Some((doc, from)) = ncx {
        n.fact("tours", 0, &[]);
        n.fact("tour", 0, &[("id", "chaptertour"), ("title", "Chapter Tour")]);
        for (at, _) in doc.descendants(0).filter(|(_, e)| doc.name(e) == "navPoint") {
            let label = doc.child(at, "navLabel").map(|l| doc.text_content(l)).unwrap_or_default();
            let source = doc.child(at, "content").and_then(|c| doc.attribute(doc.element(c)?, "src"));
            if let Some(source) = source {
                n.fact("site", CLOSES, &[("title", label.trim()), ("href", &target(source, from, ids))]);
            }
        }
        n.close(0);
        n.close(0);
    }
    if let Some(cover) = cover {
        n.fact("guide", 0, &[]);
        for kind in ["cover", "other.ms-coverimage-standard", "other.ms-coverimage"] {
            let href = format!("\u{2}{cover}");
            n.fact("reference", CLOSES, &[("type", kind), ("href", &href), ("title", "Cover")]);
        }
        n.close(0);
    }
    n.close(0);
    n.out
}

const LEAF: usize = 0x2000;
const LEAF_HEAD: usize = 48;
/// One in so many names is listed at the end of its piece.
const LISTED: usize = 5;

/// All before the files: the header and the list of names, in pieces.
fn head(mut entries: Vec<Entry>, content: usize) -> Vec<u8> {
    entries.sort_by_cached_key(|e| (e.0.to_lowercase(), e.0.clone()));
    // The first folder has no place; these are what stands there in all books.
    entries.insert(0, ("/".into(), 0, 1_284_508_585_713_721_976, 4_165_955_342_166_943_123));
    // Names, places of some of them, the first name and how many.
    struct Leaf {
        names: Vec<u8>,
        listed: Vec<u16>,
        first: String,
        count: usize,
    }
    let mut leaves: Vec<Leaf> = Vec::new();
    for (name, section, offset, length) in &entries {
        let mut entry = Vec::new();
        number(&mut entry, name.len() as u64);
        entry.extend_from_slice(name.as_bytes());
        [*section, *offset, *length].iter().for_each(|v| number(&mut entry, *v));
        let fits =
            |leaf: &&mut Leaf| leaf.names.len() + entry.len() + 2 * leaf.listed.len() + 6 <= LEAF - LEAF_HEAD;
        let leaf = match leaves.last_mut().filter(fits) {
            Some(_) => leaves.len() - 1,
            None => {
                leaves.push(Leaf { names: Vec::new(), listed: Vec::new(), first: name.clone(), count: 0 });
                leaves.len() - 1
            }
        };
        let leaf = &mut leaves[leaf];
        if leaf.count.is_multiple_of(LISTED) {
            leaf.listed.push(leaf.names.len() as u16);
        }
        leaf.names.extend(entry);
        leaf.count += 1;
    }
    let long = |out: &mut Vec<u8>, value: usize| out.extend_from_slice(&(value as u64).to_le_bytes());
    const NONE: usize = u64::MAX as usize;
    let wide = |value: usize| if value == NONE { u64::MAX } else { value as u64 };
    let finish = |piece: &mut Vec<u8>, listed: &[u16], count: usize| {
        piece.resize(LEAF - 2 * listed.len() - 2, 0);
        listed.iter().rev().for_each(|l| piece.extend_from_slice(&l.to_le_bytes()));
        piece.extend_from_slice(&(count as u16).to_le_bytes());
    };
    let last = leaves.len() - 1;
    let mut pieces: Vec<Vec<u8>> = Vec::new();
    let mut before = 0;
    for (n, leaf) in leaves.iter().enumerate() {
        let mut piece = b"AOLL".to_vec();
        put(&mut piece, &[(LEAF - LEAF_HEAD - leaf.names.len()) as u32]);
        let (previous, next) = (n.checked_sub(1).unwrap_or(NONE), if n == last { NONE } else { n + 1 });
        long(&mut piece, n);
        piece.extend_from_slice(&wide(previous).to_le_bytes());
        piece.extend_from_slice(&wide(next).to_le_bytes());
        long(&mut piece, before);
        long(&mut piece, 1);
        piece.extend_from_slice(&leaf.names);
        finish(&mut piece, &leaf.listed, leaf.count);
        before += leaf.count;
        pieces.push(piece);
    }
    // Lists of the pieces, until one holds them all.
    let mut level: Vec<(String, usize)> =
        leaves.iter().enumerate().map(|(n, l)| (l.first.clone(), n)).collect();
    let mut depth = 1;
    while level.len() > 1 {
        depth += 1;
        let mut above: Vec<(String, usize)> = Vec::new();
        let mut names = Vec::new();
        let mut listed: Vec<u16> = Vec::new();
        let mut count = 0usize;
        for (n, (first, piece)) in level.iter().enumerate() {
            if count == 0 {
                above.push((first.clone(), pieces.len()));
            }
            if count.is_multiple_of(LISTED) {
                listed.push(names.len() as u16);
            }
            number(&mut names, first.len() as u64);
            names.extend_from_slice(first.as_bytes());
            number(&mut names, *piece as u64);
            count += 1;
            let next = level.get(n + 1).map_or(0, |l| l.0.len() + 8);
            if n + 1 == level.len() || 16 + names.len() + next + 2 * listed.len() + 6 > LEAF {
                let mut piece = b"AOLI".to_vec();
                put(&mut piece, &[(LEAF - 16 - names.len()) as u32]);
                long(&mut piece, pieces.len());
                piece.append(&mut names);
                finish(&mut piece, &listed, count);
                pieces.push(piece);
                listed.clear();
                count = 0;
            }
        }
        level = above;
    }
    let root = if depth > 1 { pieces.len() - 1 } else { NONE };

    let list = |size: usize, unit: u32, pieces: &[Vec<u8>]| {
        let mut out = b"IFCM".to_vec();
        put(&mut out, &[1, size as u32, unit, u32::MAX, u32::MAX, pieces.len() as u32, 0]);
        pieces.iter().for_each(|p| out.extend_from_slice(p));
        out
    };
    let names = list(LEAF, 0x10_0000, &pieces);
    // A second list, by number, that is always empty.
    const SMALL: usize = 0x200;
    let mut empty = b"AOLL".to_vec();
    put(&mut empty, &[0x1cb, 0, 0, u32::MAX, u32::MAX, u32::MAX, u32::MAX, 0, 0, 1, 0]);
    empty.extend_from_slice(&[0, 0x7b]);
    empty.resize(SMALL - 2, 0);
    empty.extend_from_slice(&[1, 0]);
    let numbers = list(SMALL, 0x2_0000, &[empty]);

    const PARTS: usize = 0x160;
    let sizes = [24, names.len(), numbers.len(), 16, 16];
    let start = PARTS + sizes.iter().sum::<usize>();
    let mut out = MAGIC.to_vec();
    put(&mut out, &[1, 0x28, 5, 0xe8]);
    out.extend(guid(0x0a90_07c1));
    let mut at = PARTS;
    for size in sizes {
        long(&mut out, at);
        long(&mut out, size);
        at += size;
    }
    put(&mut out, &[2, 0x98]);
    out.extend_from_slice(&wide(root).to_le_bytes());
    long(&mut out, 0);
    long(&mut out, if depth > 1 { last } else { 0 });
    long(&mut out, 0);
    put(&mut out, &[LEAF as u32, 2, 0, depth, 0, 0]);
    long(&mut out, entries.len());
    put(&mut out, &[u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0, SMALL as u32, 2, 0, 1, 0, 0, 1, 0]);
    put(&mut out, &[0x10_0000, 0x2_0000, 0, 0]);
    out.extend_from_slice(b"CAOL");
    put(&mut out, &[2, 0x50, 0x31337, 0, LEAF as u32, SMALL as u32, 0x10_0000, 0x2_0000, 0, 0, 0]);
    out.extend_from_slice(b"ITSF");
    put(&mut out, &[4, 0x20, 1]);
    long(&mut out, start);
    put(&mut out, &[0, 0x409]);
    debug_assert_eq!(out.len(), PARTS);
    put(&mut out, &[0x1fe, 0]);
    long(&mut out, start + content);
    long(&mut out, 0);
    out.extend(names);
    out.extend(numbers);
    out.extend(guid(0x0a90_07c3));
    out.extend(guid(0x0a90_07c4));
    out
}
