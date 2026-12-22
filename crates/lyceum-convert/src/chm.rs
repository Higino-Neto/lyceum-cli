//! Microsoft's compiled help (CHM): web pages in an archive of its own, with
//! a page of contents.
use crate::book::pack::Pages;
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{encoding, locale, lzx, media, path, text};
use encoding_rs::Encoding;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;

const SHORT: Error = Error::Damaged("the help file is cut short");
/// Far beyond any real file; a damaged size asks for more.
const LARGEST: u64 = 2 << 30;

struct Entry {
    packed: bool,
    offset: u64,
    length: u64,
}

struct Chm<'a> {
    data: &'a [u8],
    content: usize,
    language: u32,
    entries: Vec<(String, Entry)>,
    /// All packed files, one after the other.
    unpacked: Vec<u8>,
    /// Stretches of them that could not be unpacked.
    lost: Vec<std::ops::Range<usize>>,
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// Seven bits a byte, the highest first.
fn number(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    loop {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value = value.checked_mul(128)? + u64::from(byte & 127);
        if byte < 128 {
            return Some(value);
        }
    }
}

fn listing(data: &[u8], directory: usize) -> Option<Vec<(String, Entry)>> {
    let head = data.get(directory..)?;
    if !head.starts_with(b"ITSP") {
        return None;
    }
    let (start, size) = (u32_at(head, 8)? as usize, u32_at(head, 16)? as usize);
    if size < 32 {
        return None;
    }
    let mut out = Vec::new();
    for chunk in head.get(start..)?.chunks_exact(size).take(u32_at(head, 44)? as usize) {
        if !chunk.starts_with(b"PMGL") {
            continue;
        }
        let spare = u32_at(chunk, 4)? as usize;
        let mut rest = chunk.get(20..size.saturating_sub(spare)).unwrap_or_default();
        while !rest.is_empty() {
            let Some(length) = number(&mut rest).map(|l| l as usize).filter(|&l| l <= rest.len()) else {
                break;
            };
            let name = String::from_utf8_lossy(&rest[..length]).into_owned();
            rest = &rest[length..];
            let (Some(section), Some(offset), Some(length)) =
                (number(&mut rest), number(&mut rest), number(&mut rest))
            else {
                break;
            };
            out.push((name, Entry { packed: section != 0, offset, length }));
        }
    }
    Some(out)
}

impl<'a> Chm<'a> {
    fn open(data: &'a [u8]) -> Result<Self, Error> {
        let version = u32_at(data, 4).ok_or(SHORT)?;
        let directory = u64_at(data, 0x48).ok_or(SHORT)? as usize;
        let size = u64_at(data, 0x50).ok_or(SHORT)? as usize;
        let content = if version >= 3 {
            u64_at(data, 0x58).ok_or(SHORT)? as usize
        } else {
            directory.saturating_add(size)
        };
        let entries = listing(data, directory)
            .ok_or(Error::Damaged("the list of files of the help file is damaged"))?;
        let language = u32_at(data, 0x14).unwrap_or(0);
        let mut chm = Chm { data, content, language, entries, unpacked: Vec::new(), lost: Vec::new() };
        if chm.entries.iter().any(|e| e.1.packed && e.1.length > 0) {
            chm.unpack()?;
        }
        Ok(chm)
    }

    fn find(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.0.eq_ignore_ascii_case(name)).map(|e| &e.1)
    }

    fn plain(&self, entry: &Entry) -> Option<&'a [u8]> {
        let start = self.content.checked_add(usize::try_from(entry.offset).ok()?)?;
        let end = start.checked_add(usize::try_from(entry.length).ok()?)?;
        self.data.get(start..end.min(self.data.len()))
    }

    fn file(&self, entry: &Entry) -> Option<&[u8]> {
        if !entry.packed {
            return self.plain(entry);
        }
        let start = usize::try_from(entry.offset).ok()?;
        self.unpacked.get(start..start.checked_add(usize::try_from(entry.length).ok()?)?)
    }

    fn is_lost(&self, entry: &Entry) -> bool {
        let (start, end) = (entry.offset, entry.offset.saturating_add(entry.length));
        entry.packed && self.lost.iter().any(|l| (l.start as u64) < end && start < l.end as u64)
    }

    /// The packer starts afresh every so often, and a table says where: each
    /// stretch is unpacked by itself.
    fn unpack(&mut self) -> Result<(), Error> {
        const STORE: &str = "::DataSpace/Storage/MSCompressed/";
        const TABLE: &str = "Transform/{7FC28940-9D31-11D0-9B27-00A0C91E9C7C}/InstanceData/ResetTable";
        let missing = Error::Damaged("the help file does not say how it was packed");
        let part = |name: &str| self.find(&format!("{STORE}{name}")).and_then(|e| self.plain(e));
        let packed = part("Content").ok_or(missing.clone())?;
        let control = part("ControlData").ok_or(missing.clone())?;
        let table = part(TABLE).ok_or(missing.clone())?;
        if control.get(4..8) != Some(b"LZXC") {
            return Err(missing);
        }
        let field = |at| u32_at(control, at).ok_or(missing.clone());
        // The second version counts in frames.
        let unit = if field(8)? >= 2 { 0x8000 } else { 1 };
        let window = field(16)?.saturating_mul(unit);
        let frames = (field(12)?.saturating_mul(unit) / 0x8000).max(1) as usize;
        let size = u64_at(table, 16).filter(|&s| s <= LARGEST).ok_or(missing.clone())? as usize;
        let start = u32_at(table, 12).ok_or(missing.clone())? as usize;
        let count = u32_at(table, 4).ok_or(missing.clone())? as usize;
        let offsets: Vec<usize> = (0..count.min(table.len() / 8))
            .map_while(|i| u64_at(table, start.checked_add(i * 8)?))
            .map(|o| (o as usize).min(packed.len()))
            .collect();
        if !window.is_power_of_two() || offsets.len() < size.div_ceil(0x8000) {
            return Err(missing);
        }
        let bits = window.trailing_zeros();
        let stretches: Vec<(Vec<u8>, usize)> = (0..size.div_ceil(frames * 0x8000))
            .into_par_iter()
            .map(|i| {
                let from = offsets[i * frames];
                let to = offsets.get((i + 1) * frames).map_or(packed.len(), |&o| o.max(from));
                let length = (frames * 0x8000).min(size - i * frames * 0x8000);
                let mut out = Vec::with_capacity(length);
                let _ = lzx::unpack(&packed[from..to], length, bits, &mut out);
                let good = out.len();
                out.resize(length, b' ');
                (out, good)
            })
            .collect();
        let mut unpacked = Vec::with_capacity(size);
        for (stretch, good) in stretches {
            let start = unpacked.len();
            unpacked.extend_from_slice(&stretch);
            if good < stretch.len() {
                self.lost.push(start + good..unpacked.len());
            }
        }
        self.unpacked = unpacked;
        Ok(())
    }
}

/// What the compiler noted: the page of contents, the first page, the title
/// and the language.
#[derive(Default)]
struct Notes<'a> {
    contents: &'a [u8],
    first: &'a [u8],
    title: &'a [u8],
    language: Option<u32>,
}

fn notes(system: &[u8]) -> Notes<'_> {
    let mut out = Notes::default();
    let mut rest = system.get(4..).unwrap_or_default();
    while let Some(head) = rest.get(..4) {
        let (code, length) = (u16::from_le_bytes([head[0], head[1]]), u16::from_le_bytes([head[2], head[3]]));
        let Some(value) = rest.get(4..4 + usize::from(length)) else { break };
        rest = &rest[4 + usize::from(length)..];
        let words = value.split(|&b| b == 0).next().unwrap_or_default();
        match code {
            0 => out.contents = words,
            2 => out.first = words,
            3 => out.title = words,
            4 => out.language = u32_at(value, 0),
            _ => {}
        }
    }
    out
}

/// A tag of a page: its name in small letters, and all of it.
fn tags(html: &str) -> impl Iterator<Item = (String, &str)> {
    html.split('<').skip(1).map(|piece| {
        // A `>` may stand inside a value.
        let mut quote = None;
        let end = piece.bytes().position(|b| match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
                false
            }
            None if b == b'"' || b == b'\'' => {
                quote = Some(b);
                false
            }
            None => b == b'>',
        });
        let tag = &piece[..end.unwrap_or(piece.len())];
        let name = tag.split(|c: char| c.is_ascii_whitespace()).next().unwrap_or("");
        (name.trim_end_matches('/').to_ascii_lowercase(), tag)
    })
}

fn value<'t>(tag: &'t str, name: &str) -> Option<Cow<'t, str>> {
    let mut from = 0;
    loop {
        let at = from + tag.get(from..)?.to_ascii_lowercase().find(name)?;
        let free = tag[..at].ends_with(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'');
        let rest = tag[at + name.len()..].trim_start();
        from = at + name.len();
        let Some(rest) = rest.strip_prefix('=').filter(|_| free).map(str::trim_start) else { continue };
        let value = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => rest[1..].split(quote).next().unwrap_or(""),
            _ => rest.split(|c: char| c.is_ascii_whitespace()).next().unwrap_or(""),
        };
        return Some(text::decode_references(value).unwrap_or(Cow::Borrowed(value)));
    }
}

/// An address inside this file, with its fragment; what lies elsewhere is not.
fn inside(address: &str) -> Option<(String, String)> {
    let address = address.trim();
    let address = address.rsplit_once("::").map_or(address, |a| a.1).replace('\\', "/");
    if address.is_empty() || path::scheme(&address).is_some() {
        return None;
    }
    let (page, fragment) = address.split_once('#').unwrap_or((&address, ""));
    Some((path::normalize(&path::decode(page)), path::decode(fragment).into_owned()))
}

/// Depth, name and address: page and fragment.
type Listed = (usize, String, Option<(String, String)>);

/// The page of contents: lists in lists, each item an object with a name and
/// an address.
fn contents(html: &str) -> Vec<Listed> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let (mut in_item, mut name, mut local) = (false, None, None);
    for (tag_name, tag) in tags(html) {
        match tag_name.as_str() {
            "ul" => depth += 1,
            "/ul" => depth = depth.saturating_sub(1),
            "object" => {
                in_item = value(tag, "type").is_some_and(|t| t.eq_ignore_ascii_case("text/sitemap"));
                (name, local) = (None, None);
            }
            "param" if in_item => {
                let is = value(tag, "name").unwrap_or_default().to_ascii_lowercase();
                let what = value(tag, "value").map(Cow::into_owned);
                // The first name is that of the entry, the rest those of its pages.
                match is.as_str() {
                    "name" if name.is_none() => name = what,
                    "local" if local.is_none() => local = what,
                    _ => {}
                }
            }
            "/object" if in_item => {
                in_item = false;
                let title = text::collapse(&name.take().unwrap_or_default());
                let target = local.take().as_deref().and_then(inside);
                if !title.is_empty() {
                    out.push((depth.saturating_sub(1), title, target));
                }
            }
            _ => {}
        }
    }
    out
}

fn is_page(name: &str) -> bool {
    media::by_extension(name) == Some("application/xhtml+xml")
}

/// The text of a page in UTF-8, with its links to this very file made plain.
fn page(data: &[u8], usual: Option<&'static Encoding>) -> String {
    let html = encoding::decode_or(data, usual);
    if !html.contains("::") {
        return html;
    }
    let mut out = String::with_capacity(html.len());
    let mut rest = html.as_str();
    while let Some(at) = rest.find("::") {
        let start = rest[..at].rfind(['"', '\'', '=', '>', '\n']).map_or(0, |s| s + 1);
        let head = rest[start..at].trim_start().to_ascii_lowercase();
        let ours = head.starts_with("mk:") || head.starts_with("ms-its") || head.ends_with(".chm");
        out.push_str(&rest[..if ours { start } else { at + 2 }]);
        rest = &rest[at + 2..];
        if ours && !rest.starts_with(['/', '\\']) {
            out.push('/');
        }
    }
    out + rest
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let chm = Chm::open(data)?;
    let system = chm.find("/#SYSTEM").and_then(|e| chm.file(e)).unwrap_or_default();
    let system = system.to_vec();
    let notes = notes(&system);
    let place = locale::of(notes.language.unwrap_or(chm.language)).or_else(|| locale::of(chm.language));
    let usual = place.map(|p| p.1);
    let words = |bytes: &[u8]| encoding::decode_or(bytes, usual);

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut list = None;
    let named = words(notes.contents).to_lowercase();
    for (name, entry) in &chm.entries {
        let Some(path) = name.strip_prefix('/').filter(|n| !n.is_empty() && !n.ends_with('/')) else {
            continue;
        };
        // What the compiler wrote for itself.
        if path.starts_with(['#', '$']) || entry.length == 0 {
            continue;
        }
        let lower = path.to_lowercase();
        let Some(bytes) = chm.file(entry).filter(|_| lower != "lyceum-package.opf") else {
            warnings.push(Warning::DamagedFile { path: path.into() });
            continue;
        };
        if chm.is_lost(entry) {
            warnings.push(Warning::DamagedFile { path: path.into() });
        }
        if lower.ends_with(".hhc") {
            if list.is_none() || lower == named {
                list = Some(words(bytes));
            }
        } else if media::by_extension(path).is_some_and(|m| m != "application/oebps-package+xml") {
            files.push((path::normalize(path), bytes.to_vec()));
        }
    }
    drop(chm.unpacked);
    files.par_iter_mut().for_each(|(name, data)| {
        if is_page(name) {
            *data = page(data, usual).into_bytes();
        } else if name.to_ascii_lowercase().ends_with(".css") {
            *data = encoding::decode_or(data, usual).into_bytes();
        }
    });
    // A page of frames only says where the others go on a screen.
    files.retain(|(name, data)| {
        !is_page(name) || !tags(&String::from_utf8_lossy(data)).any(|t| t.0 == "frameset")
    });

    let known: FxHashMap<String, usize> =
        files.iter().enumerate().filter(|f| is_page(&f.1 .0)).map(|(i, f)| (f.0.to_lowercase(), i)).collect();
    let listed = list.map(|l| contents(&l)).unwrap_or_default();
    let mut order: Vec<usize> = Vec::new();
    let mut seen = FxHashSet::default();
    let first = inside(&words(notes.first)).and_then(|f| known.get(&f.0.to_lowercase()).copied());
    let of_contents = listed.iter().filter_map(|c| known.get(&c.2.as_ref()?.0.to_lowercase()).copied());
    let of_contents: Vec<usize> = of_contents.collect();
    if !of_contents.iter().any(|&p| Some(p) == first) {
        order.extend(first);
        seen.extend(first);
    }
    order.extend(of_contents.into_iter().filter(|p| seen.insert(*p)));
    // Then the pages these lead to, in the order they name them, and any left.
    let mut next = 0;
    let mut left = 0..files.len();
    loop {
        while next < order.len() {
            let (from, data) = &files[order[next]];
            next += 1;
            for (name, tag) in tags(&String::from_utf8_lossy(data)) {
                let target = if name == "a" || name == "area" { value(tag, "href") } else { None };
                let Some(target) = target.filter(|t| !t.starts_with('#') && path::scheme(t).is_none()) else {
                    continue;
                };
                let target = path::resolve(from, &target.replace('\\', "/")).0.to_lowercase();
                order.extend(known.get(&target).filter(|p| seen.insert(**p)));
            }
        }
        match left.find(|p| is_page(&files[*p].0) && seen.insert(*p)) {
            Some(p) => order.push(p),
            None => break,
        }
    }

    let title = text::collapse(&words(notes.title));
    let pages = Pages {
        title,
        language: place.map(|p| p.0.to_owned()),
        order: order.iter().map(|&p| files[p].0.clone()).collect(),
        contents: listed
            .into_iter()
            .map(|(depth, title, target)| {
                let target = target.and_then(|(page, fragment)| {
                    let path = path::encode(&files[*known.get(&page.to_lowercase())?].0);
                    Some(if fragment.is_empty() {
                        path
                    } else {
                        format!("{path}#{}", path::encode(&fragment))
                    })
                });
                (depth, title, target)
            })
            .collect(),
        files,
        ..Pages::default()
    };
    let book = crate::epub::read_archive(pages.archive(), warnings);
    // Pages of help are HTML of the nineties: closing its tags is no news.
    warnings.retain(|w| !matches!(w, Warning::RepairedMarkup { .. }));
    book
}
