//! Kindle books in: KF8 (AZW3, and the KF8 half of a joint MOBI) and the
//! older MOBI markup, PalmDoc or dictionary compressed. Encrypted books are
//! refused.
mod decompress;
mod header;
mod index;

use crate::book::build::Builder;
use crate::book::{Book, Contents, TocEntry};
use crate::error::Error;
use crate::report::Warning;
use crate::util::media;
use header::{u32_at, Database, Header};
use index::Index;
use memchr::memmem;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::io::Read;

/// A contents entry as read: title, level, and the place it leads to.
type Listed<P> = (String, usize, Option<P>);

/// EXTH facts this reader uses.
const KF8_BOUNDARY: u32 = 121;
const COVER: u32 = 201;
/// Size of fixed-layout pages; containers repeat it as 538.
const RESOLUTION: u32 = 126;
const CONTAINER_RESOLUTION: u32 = 538;

/// Whether the bytes are a Palm database of a Kindle book or of plain text.
pub(crate) fn is_palm_book(data: &[u8]) -> bool {
    matches!(data.get(60..68), Some(b"BOOKMOBI" | b"TEXtREAd"))
}

/// The PDF inside a "print replica" (AZW4), which is that and little more.
pub(crate) fn replica(data: &[u8]) -> Option<&[u8]> {
    let db = Database::open(data).ok()?;
    db.records.iter().take(4).any(|r| r.starts_with(b"%MOP")).then_some(())?;
    let start = memchr::memmem::find(data, b"%PDF-")?;
    let end = memchr::memmem::rfind(data, b"%%EOF")? + 5;
    data.get(start..end)
}

/// Whether the book has a KF8 part, which is what AZW3 means.
pub(crate) fn has_kf8(data: &[u8]) -> bool {
    let Ok(db) = Database::open(data) else { return false };
    let Ok(first) = Header::read(&db, 0) else { return false };
    first.version >= 8 || kf8_base(&db, &first).is_some()
}

fn kf8_base(db: &Database, first: &Header) -> Option<usize> {
    let boundary = first.fact_number(KF8_BOUNDARY).filter(|&b| b != 0xffff_ffff && b > 0)?;
    // The record before the KF8 header says BOUNDARY.
    (db.record(boundary - 1).get(..8) == Some(b"BOUNDARY")).then_some(boundary)?;
    Header::read(db, boundary).ok().filter(|h| h.version >= 8).map(|_| boundary)
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    if data.get(60..68) == Some(b"TEXtREAd") {
        return read_palmdoc(data, warnings);
    }
    let db = Database::open(data)?;
    let first = Header::read(&db, 0)?;
    if first.encryption != 0 {
        return Err(Error::Protected);
    }
    let kf8 = if first.version >= 8 { Some(0) } else { kf8_base(&db, &first) };
    match kf8 {
        Some(base) => {
            let header = if base == 0 { first } else { Header::read(&db, base)? };
            Kf8::read(&db, header, warnings)
        }
        None => read_mobi6(&db, first, warnings),
    }
}

/// Plain text in a Palm database.
fn read_palmdoc(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let db = Database::open(data)?;
    let zero = db.record(0);
    let compression = header::u16_at(zero, 0).unwrap_or(0);
    let records = header::u16_at(zero, 8).unwrap_or(0);
    let mut text = Vec::new();
    for i in 1..=records {
        match compression {
            1 => text.extend_from_slice(db.record(i)),
            2 => text.extend(
                crate::kf8::palmdoc::decompress(db.record(i)).ok_or(Error::Damaged("the text is damaged"))?,
            ),
            _ => return Err(Error::Damaged("the text is compressed in an unknown way")),
        }
    }
    let mut book =
        crate::text::read(&crate::util::input::Input::memory(&text), crate::text::Kind::Plain, warnings)?;
    let name = data.get(..32).unwrap_or(&[]);
    let name = String::from_utf8_lossy(&name[..memchr::memchr(0, name).unwrap_or(name.len())]).into_owned();
    if book.metadata.title.is_empty() || book.metadata.title == "Untitled" {
        book.metadata.title = name.replace('_', " ").trim().to_owned();
    }
    Ok(book)
}

/// Pictures and fonts of the book, as files, added when first used.
struct Resources<'a, 'b> {
    db: &'b Database<'a>,
    first: usize,
    files: FxHashMap<usize, Option<String>>,
    added: Vec<(String, Vec<u8>)>,
}

impl<'a, 'b> Resources<'a, 'b> {
    fn new(db: &'b Database<'a>, first: usize) -> Self {
        Resources { db, first, files: FxHashMap::default(), added: Vec::new() }
    }

    /// The file of resource `number` (counted from 1), relative to the book.
    fn file(&mut self, number: usize) -> Option<String> {
        if let Some(path) = self.files.get(&number) {
            return path.clone();
        }
        let record = self.first.checked_add(number)?.checked_sub(1).map(|i| self.db.record(i)).unwrap_or(&[]);
        let path = if record.starts_with(b"FONT") {
            font(record).map(|data| {
                let extension = if data.starts_with(b"OTTO") { "otf" } else { "ttf" };
                let path = format!("fonts/font{number:05}.{extension}");
                self.added.push((path.clone(), data));
                path
            })
        } else {
            media::sniff(record).filter(|kind| kind.starts_with("image/")).map(|kind| {
                let path = format!("images/image{number:05}.{}", media::extension(kind));
                self.added.push((path.clone(), record.to_vec()));
                path
            })
        };
        self.files.insert(number, path.clone());
        path
    }
}

/// A font record: maybe scrambled with a key, maybe deflated.
fn font(record: &[u8]) -> Option<Vec<u8>> {
    let size = u32_at(record, 4)?;
    let flags = u32_at(record, 8)?;
    let start = u32_at(record, 12)?;
    let mut data = record.get(start..)?.to_vec();
    if flags & 2 != 0 {
        let (length, at) = (u32_at(record, 16)?, u32_at(record, 20)?);
        let key = record.get(at..at + length).filter(|k| !k.is_empty())?;
        for (i, byte) in data.iter_mut().take(1040).enumerate() {
            *byte ^= key[i % key.len()];
        }
    }
    if flags & 1 != 0 {
        let mut out = Vec::with_capacity(size.min(64 << 20));
        flate2::read::ZlibDecoder::new(&data[..]).take(64 << 20).read_to_end(&mut out).ok()?;
        data = out;
    }
    Some(data)
}

/// Removes attributes no reader needs and no checker accepts, like the
/// `aid` of KF8 fragments.
fn drop_attribute(html: &mut Vec<u8>, name: &[u8]) {
    let pattern = [b" ", name, b"=\""].concat();
    let finder = memmem::Finder::new(&pattern);
    let mut out = Vec::with_capacity(html.len());
    let mut at = 0;
    while let Some(found) = finder.find(&html[at..]) {
        let start = at + found;
        let value = start + pattern.len();
        let Some(end) = memchr::memchr(b'"', &html[value..]) else { break };
        out.extend_from_slice(&html[at..start]);
        at = value + end + 1;
    }
    out.extend_from_slice(&html[at..]);
    *html = out;
}

/// Puts `id`s at byte places of a page, from the last one back, and says
/// which id each place got: the one of the tag that starts there, a new one
/// in that tag, or an empty anchor where there is no tag.
fn place_ids(html: &mut Vec<u8>, places: &BTreeMap<usize, String>) -> FxHashMap<usize, String> {
    let mut given = FxHashMap::default();
    for (&place, wanted) in places.iter().rev() {
        let mut at = place.min(html.len());
        // Inside a tag: use the tag.
        if let Some(open) = memchr::memrchr(b'<', &html[..at]) {
            if memchr::memchr(b'>', &html[open..at]).is_none() {
                at = open;
            }
        }
        // Between tags, as between table rows, an anchor may not stand:
        // use the next start tag.
        let mut probe = at;
        loop {
            while html.get(probe).is_some_and(u8::is_ascii_whitespace) {
                probe += 1;
            }
            if !html[probe.min(html.len())..].starts_with(b"</") {
                break;
            }
            match memchr::memchr(b'>', &html[probe..]) {
                Some(end) => probe += end + 1,
                None => break,
            }
        }
        if probe != at
            && html.get(probe) == Some(&b'<')
            && html.get(probe + 1).is_some_and(u8::is_ascii_alphabetic)
        {
            at = probe;
        }
        let tag_end = memchr::memchr(b'>', &html[at..]).map(|e| at + e);
        let is_start_tag = html.get(at) == Some(&b'<')
            && html.get(at + 1).is_some_and(|c| c.is_ascii_alphabetic())
            && tag_end.is_some();
        if is_start_tag {
            let end = tag_end.unwrap_or(at);
            let tag = &html[at..end];
            if let Some(id) = existing_id(tag) {
                given.insert(place, id);
                continue;
            }
            let name_end =
                tag.iter().position(|c| c.is_ascii_whitespace() || *c == b'/').unwrap_or(tag.len());
            let insert = format!(" id=\"{wanted}\"");
            html.splice(at + name_end..at + name_end, insert.bytes());
        } else {
            let anchor = format!("<a id=\"{wanted}\"></a>");
            html.splice(at..at, anchor.bytes());
        }
        given.insert(place, wanted.clone());
    }
    given
}

fn existing_id(tag: &[u8]) -> Option<String> {
    let mut from = 0;
    while let Some(found) = memmem::find(&tag[from..], b"id=") {
        let at = from + found;
        from = at + 3;
        if at == 0 || !tag[at - 1].is_ascii_whitespace() {
            continue;
        }
        let quote = *tag.get(at + 3)?;
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        let end = memchr::memchr(quote, &tag[at + 4..])?;
        return Some(String::from_utf8_lossy(&tag[at + 4..at + 4 + end]).into_owned());
    }
    None
}

/// The entries of a contents index in reading order: the index lists them
/// level by level, each with its parent (tag 21).
fn in_tree_order(index: &Index) -> Vec<usize> {
    let count = index.entries.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut roots = Vec::new();
    for (i, entry) in index.entries.iter().enumerate() {
        match entry.tag(21, 0).filter(|&p| p < count && p != i) {
            Some(parent) => children[parent].push(i),
            None => roots.push(i),
        }
    }
    let mut order = Vec::with_capacity(count);
    let mut seen = vec![false; count];
    let mut stack: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        order.push(i);
        stack.extend(children[i].iter().rev());
    }
    // Entries caught in a loop of parents, at the end rather than lost.
    order.extend((0..count).filter(|&i| !seen[i]));
    order
}

/// A level for each entry that never jumps more than one below the entry
/// before.
fn tidy_levels(entries: &mut [TocEntry]) {
    let mut previous = 0;
    for entry in entries {
        entry.level = entry.level.clamp(1, previous + 1);
        previous = entry.level;
    }
}

struct Kf8<'a, 'b> {
    db: &'b Database<'a>,
    header: Header,
    /// Pages of the book put together, where each starts in the text.
    chapters: Vec<(usize, Vec<u8>)>,
    /// Where each fragment starts in the text put together.
    fragments: Vec<usize>,
    flows: Vec<Vec<u8>>,
}

impl<'a, 'b> Kf8<'a, 'b> {
    fn read(db: &'b Database<'a>, header: Header, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
        let text = header.text(db)?;
        let flows = flows(db, &header, &text);
        let body = flows.first().cloned().unwrap_or(text);
        let mut kf8 = Kf8 { db, header, chapters: Vec::new(), fragments: Vec::new(), flows };
        kf8.assemble(&body)?;
        kf8.into_book(warnings)
    }

    /// Fills the skeletons with their fragments.
    fn assemble(&mut self, body: &[u8]) -> Result<(), Error> {
        let skeletons = self.header.skeletons.map(|at| Index::read(self.db, at));
        let fragments = self.header.fragments.map(|at| Index::read(self.db, at));
        let (Some(skeletons), Some(fragments)) = (skeletons, fragments) else {
            // No skeleton: the whole text is one page.
            self.chapters.push((0, body.to_vec()));
            return Ok(());
        };
        let mut pieces = fragments.entries.iter();
        for skeleton in &skeletons.entries {
            let (Some(start), Some(length), Some(count)) =
                (skeleton.tag(6, 0), skeleton.tag(6, 1), skeleton.tag(1, 0))
            else {
                continue;
            };
            let mut html =
                body.get(start..start + length).ok_or(Error::Damaged("a page is outside the text"))?.to_vec();
            let mut at = start + length;
            for _ in 0..count {
                let Some(piece) = pieces.next() else { break };
                let position: usize = piece.label.parse().unwrap_or(start);
                let size = piece.tag(6, 1).unwrap_or(0);
                let insert = position.saturating_sub(start).min(html.len());
                let bytes = body.get(at..at + size).unwrap_or(&[]);
                html.splice(insert..insert, bytes.iter().copied());
                self.fragments.push(position);
                at += size;
            }
            self.chapters.push((start, html));
        }
        if self.chapters.is_empty() {
            self.chapters.push((0, body.to_vec()));
        }
        Ok(())
    }

    fn path(chapter: usize) -> String {
        format!("text/part{chapter:04}.xhtml")
    }

    /// The page and byte of a place given as fragment and offset.
    fn place(&self, fragment: usize, offset: usize) -> Option<(usize, usize)> {
        let position = self.fragments.get(fragment)? + offset;
        let chapter = self.chapters.partition_point(|(start, _)| *start <= position).checked_sub(1)?;
        Some((chapter, position - self.chapters[chapter].0))
    }

    fn into_book(mut self, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
        // Every place something points at, by page.
        let mut places: Vec<BTreeMap<usize, String>> = vec![BTreeMap::new(); self.chapters.len()];
        let want = |places: &mut Vec<BTreeMap<usize, String>>, (chapter, at): (usize, usize)| {
            places[chapter].entry(at).or_insert_with(|| format!("pos{at}"));
        };
        for (_, html) in &self.chapters {
            for link in kindle_links(html) {
                if let Some(place) = pos_link(&link).and_then(|(f, o)| self.place(f, o)) {
                    want(&mut places, place);
                }
            }
        }
        let ncx = self.header.ncx.map(|at| Index::read(self.db, at));
        let entries: Vec<Listed<(usize, usize)>> = ncx
            .iter()
            .flat_map(|index| {
                in_tree_order(index).into_iter().map(|i| {
                    let e = &index.entries[i];
                    let title = e.tag(3, 0).and_then(|o| index.string(o)).unwrap_or_default();
                    let place = e.tag(6, 0).zip(e.tag(6, 1)).and_then(|(f, o)| self.place(f, o));
                    (title, e.tag(4, 0).unwrap_or(0) + 1, place)
                })
            })
            .collect();
        for (_, _, place) in &entries {
            if let Some(place) = *place {
                want(&mut places, place);
            }
        }
        let given: Vec<FxHashMap<usize, String>> = self
            .chapters
            .iter_mut()
            .zip(&places)
            .map(|((_, html), places)| place_ids(html, places))
            .collect();

        let mut resources = Resources::new(self.db, self.header.first_resource);
        let mut flow_files: FxHashMap<usize, Option<String>> = FxHashMap::default();
        let mut flow_file = |number: usize, added: &mut Vec<(String, Vec<u8>)>| -> Option<String> {
            flow_files
                .entry(number)
                .or_insert_with(|| {
                    let data = self.flows.get(number)?;
                    let svg = memmem::find(&data[..data.len().min(512)], b"<svg").is_some();
                    let path = if svg {
                        format!("images/flow{number}.svg")
                    } else {
                        format!("styles/flow{number}.css")
                    };
                    added.push((path.clone(), data.clone()));
                    Some(path)
                })
                .clone()
        };
        let metadata = self.header.metadata();
        let mut builder = Builder::new(metadata);
        let mut flow_added = Vec::new();
        let chapters = std::mem::take(&mut self.chapters);
        for (index, (_, mut html)) in chapters.into_iter().enumerate() {
            drop_attribute(&mut html, b"aid");
            let html = rewrite_links(&html, |link| {
                if let Some((f, o)) = pos_link(link) {
                    let (chapter, at) = self.place(f, o)?;
                    let id = given[chapter].get(&at)?;
                    return Some(format!("{}#{id}", Self::path(chapter).trim_start_matches("text/")));
                }
                let (kind, number) = numbered_link(link)?;
                match kind {
                    "embed" => resources.file(number).map(|p| format!("../{p}")),
                    "flow" => flow_file(number, &mut flow_added).map(|p| format!("../{p}")),
                    _ => None,
                }
            });
            builder.chapter(&Self::path(index), String::from_utf8_lossy(&html).into_owned(), false, warnings);
        }
        for (path, data) in flow_added.drain(..) {
            // Stylesheets and pictures point at pictures and fonts too.
            let data = rewrite_links(&data, |link| {
                let (kind, number) = numbered_link(link)?;
                (kind == "embed").then(|| resources.file(number)).flatten().map(|p| format!("../{p}"))
            });
            builder.resource(&path, data);
        }
        let cover = self.header.fact_number(COVER).and_then(|n| resources.file(n + 1));
        for (path, data) in resources.added.drain(..) {
            builder.resource(&path, data);
        }
        builder.book.cover = cover;
        let mut toc: Vec<TocEntry> = entries
            .into_iter()
            .filter_map(|(title, level, place)| {
                let (chapter, at) = place?;
                let href = format!("/{}#{}", Self::path(chapter), given[chapter].get(&at)?);
                Some(TocEntry { title: crate::util::text::collapse(&title), href, level })
            })
            .collect();
        tidy_levels(&mut toc);
        let contents = if toc.is_empty() { Contents::FromTitles } else { Contents::Own };
        builder.book.toc = toc;
        let fixed = builder.book.metadata.fixed_layout;
        let viewport =
            self.header.facts(RESOLUTION).chain(self.header.facts(CONTAINER_RESOLUTION)).next().and_then(
                |r| {
                    let (w, h) = r.split_once('x')?;
                    Some(format!(
                        "width={}, height={}",
                        w.trim().parse::<u32>().ok()?,
                        h.trim().parse::<u32>().ok()?
                    ))
                },
            );
        let mut book = builder.finish(contents, warnings)?;
        if fixed {
            for chapter in &mut book.chapters {
                chapter.viewport = chapter.viewport.take().or_else(|| viewport.clone());
            }
        }
        book.show_cover();
        Ok(book)
    }
}

/// The flows of the text: the body first, then stylesheets and pictures.
fn flows(db: &Database, header: &Header, text: &[u8]) -> Vec<Vec<u8>> {
    let Some(table) = header.fdst.map(|at| db.record(at)).filter(|r| r.starts_with(b"FDST")) else {
        return vec![text.to_vec()];
    };
    let start = u32_at(table, 4).unwrap_or(12);
    let count = u32_at(table, 8).unwrap_or(0);
    (0..count.min(4096))
        .filter_map(|i| {
            let (from, to) = (u32_at(table, start + 8 * i)?, u32_at(table, start + 8 * i + 4)?);
            Some(text.get(from..to.min(text.len()))?.to_vec())
        })
        .collect()
}

/// Every `kindle:` reference of a page.
fn kindle_links(html: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for found in memmem::find_iter(html, b"kindle:") {
        let end =
            html[found..].iter().position(|c| matches!(c, b'"' | b'\'' | b')' | b' ' | b'>')).unwrap_or(0);
        out.push(String::from_utf8_lossy(&html[found..found + end]).into_owned());
    }
    out
}

/// Each `kindle:` reference replaced by what `resolve` gives, or left alone.
fn rewrite_links(html: &[u8], mut resolve: impl FnMut(&str) -> Option<String>) -> Vec<u8> {
    let mut out = Vec::with_capacity(html.len());
    let mut at = 0;
    for found in memmem::find_iter(html, b"kindle:") {
        if found < at {
            continue;
        }
        let end = found
            + html[found..].iter().position(|c| matches!(c, b'"' | b'\'' | b')' | b' ' | b'>')).unwrap_or(0);
        let link = String::from_utf8_lossy(&html[found..end]);
        if let Some(target) = resolve(&link) {
            out.extend_from_slice(&html[at..found]);
            out.extend_from_slice(target.as_bytes());
            at = end;
        }
    }
    out.extend_from_slice(&html[at..]);
    out
}

fn base32(digits: &str) -> Option<usize> {
    usize::from_str_radix(digits, 32).ok()
}

/// `kindle:pos:fid:XXXX:off:YYYYYYYYYY`.
fn pos_link(link: &str) -> Option<(usize, usize)> {
    let rest = link.strip_prefix("kindle:pos:fid:")?;
    let (fragment, offset) = rest.split_once(":off:")?;
    Some((base32(fragment)?, base32(offset.split(['?', '#']).next()?)?))
}

/// `kindle:embed:XXXX?mime=…` and `kindle:flow:XXXX?mime=…`.
fn numbered_link(link: &str) -> Option<(&str, usize)> {
    let rest = link.strip_prefix("kindle:")?;
    let (kind, rest) = rest.split_once(':')?;
    let digits = rest.split(['?', '#']).next()?;
    Some((kind, base32(digits)?))
}

/// The older markup: one HTML text, links by byte (`filepos`), pictures by
/// record (`recindex`).
fn read_mobi6(db: &Database, header: Header, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let mut text = header.text(db)?;
    // Places links point at, from the text and from the contents index.
    let mut targets: FxHashSet<usize> = filepos_values(&text).into_iter().collect();
    let ncx = header.ncx.map(|at| Index::read(db, at));
    let entries: Vec<Listed<usize>> = ncx
        .iter()
        .flat_map(|index| {
            in_tree_order(index).into_iter().map(|i| {
                let e = &index.entries[i];
                let title = e.tag(3, 0).and_then(|o| index.string(o)).unwrap_or_default();
                (title, e.tag(4, 0).unwrap_or(0) + 1, e.tag(1, 0))
            })
        })
        .collect();
    targets.extend(entries.iter().filter_map(|e| e.2));
    let places: BTreeMap<usize, String> = targets.into_iter().map(|p| (p, format!("filepos{p}"))).collect();
    let given = place_ids(&mut text, &places);

    let mut resources = Resources::new(db, header.first_resource);
    let text = rewrite_mobi_markup(&text, &given, &mut resources);
    let source = header.decode(&text);
    let mut builder = Builder::new(header.metadata());
    builder.chapter("text/book.xhtml", source, false, warnings);
    let cover = header.fact_number(COVER).and_then(|n| resources.file(n + 1));
    for (path, data) in resources.added.drain(..) {
        builder.resource(&path, data);
    }
    builder.book.cover = cover;
    let mut toc: Vec<TocEntry> = entries
        .into_iter()
        .filter_map(|(title, level, place)| {
            let id = given.get(&place?)?;
            Some(TocEntry {
                title: crate::util::text::collapse(&header.decode(title.as_bytes())),
                href: format!("/text/book.xhtml#{id}"),
                level,
            })
        })
        .collect();
    tidy_levels(&mut toc);
    let contents = if toc.is_empty() { Contents::FromTitles } else { Contents::Own };
    builder.book.toc = toc;
    let mut book = builder.finish(contents, warnings)?;
    book.show_cover();
    Ok(book)
}

/// The numbers of every `filepos=` in the text.
fn filepos_values(text: &[u8]) -> Vec<usize> {
    memmem::find_iter(text, b"filepos=")
        .filter_map(|at| {
            let digits: Vec<u8> = text[at + 8..]
                .iter()
                .skip_while(|c| matches!(c, b'"' | b'\''))
                .take_while(|c| c.is_ascii_digit())
                .copied()
                .collect();
            std::str::from_utf8(&digits).ok()?.parse().ok()
        })
        .collect()
}

/// Turns the MOBI markup into plain HTML: `filepos` and `recindex` become
/// links and sources, page breaks breaks, the guide and other `mbp:` tags
/// go.
fn rewrite_mobi_markup(text: &[u8], given: &FxHashMap<usize, String>, resources: &mut Resources) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + text.len() / 16);
    let mut at = 0;
    while let Some(found) = memchr::memchr(b'<', &text[at..]) {
        let start = at + found;
        out.extend_from_slice(&text[at..start]);
        let Some(end) = memchr::memchr(b'>', &text[start..]).map(|e| start + e + 1) else {
            at = start;
            break;
        };
        let tag = &text[start..end];
        let lower = tag.to_ascii_lowercase();
        at = end;
        if lower.starts_with(b"<guide") {
            if let Some(close) = memmem::find(&text[end..].to_ascii_lowercase(), b"</guide>") {
                at = end + close + 8;
            }
            continue;
        }
        if lower.starts_with(b"<mbp:pagebreak") {
            out.extend_from_slice(b"<div style=\"page-break-before: always\"></div>");
            continue;
        }
        if lower.starts_with(b"<mbp:") || lower.starts_with(b"</mbp:") {
            continue;
        }
        out.extend(rewrite_tag(tag, &lower, given, resources));
    }
    out.extend_from_slice(&text[at..]);
    out
}

fn rewrite_tag(
    tag: &[u8],
    lower: &[u8],
    given: &FxHashMap<usize, String>,
    resources: &mut Resources,
) -> Vec<u8> {
    let mut tag = tag.to_vec();
    let mut lower = lower.to_vec();
    let replace = |tag: &mut Vec<u8>,
                   lower: &mut Vec<u8>,
                   name: &[u8],
                   make: &mut dyn FnMut(&str) -> Option<String>| {
        let Some(at) = memmem::find(lower, name) else { return };
        if at == 0 || !lower[at - 1].is_ascii_whitespace() {
            return;
        }
        let value_start = at + name.len();
        let quoted = matches!(tag.get(value_start), Some(b'"' | b'\''));
        let digits_start = value_start + quoted as usize;
        let digits_end = digits_start + tag[digits_start..].iter().take_while(|c| c.is_ascii_digit()).count();
        let end = digits_end + (quoted && tag.get(digits_end) == tag.get(value_start)) as usize;
        let value = String::from_utf8_lossy(&tag[digits_start..digits_end]).into_owned();
        let replacement = make(&value).unwrap_or_default();
        tag.splice(at..end, replacement.bytes());
        lower.splice(at..end, replacement.to_ascii_lowercase().bytes());
    };
    if [&b"<p "[..], b"<div ", b"<blockquote "].iter().any(|t| lower.starts_with(t)) {
        spacing(&mut tag, &mut lower);
    }
    replace(&mut tag, &mut lower, b"filepos=", &mut |value| {
        let id = given.get(&value.parse().ok()?)?;
        Some(format!("href=\"#{id}\""))
    });
    replace(&mut tag, &mut lower, b"hirecindex=", &mut |_| None);
    replace(&mut tag, &mut lower, b"lorecindex=", &mut |_| None);
    replace(&mut tag, &mut lower, b"recindex=", &mut |value| {
        let path = resources.file(value.parse().ok()?)?;
        Some(format!("src=\"../{path}\""))
    });
    tag
}

/// `width` and `height` of a paragraph, which here are its indent and the
/// space above it, as a style.
fn spacing(tag: &mut Vec<u8>, lower: &mut Vec<u8>) {
    let mut style = String::new();
    for (name, property) in [(&b" width="[..], "text-indent"), (b" height=", "margin-top")] {
        let Some(at) = memmem::find(lower, name) else { continue };
        let start = at + name.len();
        let end = start + lower[start..].iter().take_while(|c| !matches!(c, b' ' | b'>' | b'/')).count();
        let value = String::from_utf8_lossy(&lower[start..end]).replace(['"', '\''], "");
        let number = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
        let unit = match &value[number.len()..] {
            "" => "px",
            unit @ ("em" | "pt" | "px" | "%") => unit,
            _ => "",
        };
        if number.parse::<f32>().is_ok() && !unit.is_empty() {
            style.push_str(&format!("{property}: {number}{unit}; "));
        }
        tag.drain(at..end);
        lower.drain(at..end);
    }
    let name = lower.iter().position(|c| matches!(c, b' ' | b'>')).unwrap_or(lower.len());
    if !style.is_empty() && memmem::find(lower, b"style=").is_none() {
        let style = format!(" style=\"{}\"", style.trim_end());
        tag.splice(name..name, style.bytes());
        lower.splice(name..name, style.bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_ids_in_tags_and_between_them() {
        let mut html = b"<p>One</p><p id=\"x\">Two</p>text".to_vec();
        let places = BTreeMap::from([(0, "a".to_owned()), (10, "b".to_owned()), (31, "c".to_owned())]);
        let given = place_ids(&mut html, &places);
        assert_eq!(given[&0], "a");
        assert_eq!(given[&10], "x");
        assert_eq!(given[&31], "c");
        assert_eq!(
            String::from_utf8(html).unwrap(),
            "<p id=\"a\">One</p><p id=\"x\">Two</p>text<a id=\"c\"></a>"
        );
    }

    #[test]
    fn rewrites_mobi_markup() {
        let db_bytes = Vec::new();
        let db = Database { records: vec![&db_bytes[..]] };
        let mut resources = Resources::new(&db, 1);
        let given = FxHashMap::from_iter([(12usize, "filepos12".to_owned())]);
        let text = b"<html><head><guide><reference filepos=12 /></guide></head><body><a filepos=0000000012>x</a><mbp:pagebreak/><img recindex=\"00001\"></body></html>";
        let out = String::from_utf8(rewrite_mobi_markup(text, &given, &mut resources)).unwrap();
        assert_eq!(
            out,
            "<html><head></head><body><a href=\"#filepos12\">x</a><div style=\"page-break-before: always\"></div><img ></body></html>"
        );
    }

    #[test]
    fn reads_kindle_links() {
        assert_eq!(pos_link("kindle:pos:fid:0001:off:000000000A"), Some((1, 10)));
        assert_eq!(numbered_link("kindle:embed:000B?mime=image/jpeg"), Some(("embed", 11)));
        assert_eq!(rewrite_links(b"url(kindle:embed:0001)", |_| Some("x.png".into())), b"url(x.png)");
    }

    #[test]
    fn drops_fragment_ids() {
        let mut html = b"<div aid=\"0\"><p aid=\"1A\" class=\"c\">x</p></div>".to_vec();
        drop_attribute(&mut html, b"aid");
        assert_eq!(html, b"<div><p class=\"c\">x</p></div>");
    }
}
