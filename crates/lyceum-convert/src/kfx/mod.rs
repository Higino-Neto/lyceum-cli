//! KFX, the newer Kindle format: a container of small parts in Ion. Stories
//! hold elements, elements name their style and their text, and places are
//! an element and a count of letters. Books with DRM are refused.
//!
//! Written from what the files themselves show. A number after `get` is the
//! number of a name in Amazon's table, which no book carries.
mod ion;
mod story;
mod style;
pub(crate) mod write;

use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{input::Input, zip::Archive};
use ion::{Names, Value};
use rustc_hash::FxHashMap;

const LOCKED: &[u8] = b"\xeaDRMION\xee";

pub(crate) fn is_kfx(data: &[u8]) -> bool {
    data.starts_with(b"CONT") && data.get(4..6).is_some_and(|v| v[1] == 0) || data.starts_with(LOCKED)
}

/// Whether a ZIP holds the containers of one book.
pub(crate) fn is_bundle(names: &[String]) -> bool {
    names.iter().any(|n| [".kfx", ".azw8", ".azw"].iter().any(|e| n.ends_with(e)))
}

/// Kinds of parts this reader uses.
pub(super) mod kind {
    pub const CONTENT: u32 = 145;
    pub const STYLE: u32 = 157;
    pub const RESOURCE: u32 = 164;
    pub const METADATA: u32 = 258;
    pub const STORY: u32 = 259;
    pub const SECTION: u32 = 260;
    pub const FONT: u32 = 262;
    pub const ANCHOR: u32 = 266;
    pub const NAVIGATION: u32 = 389;
    pub const NAVIGATION_LIST: u32 = 391;
    pub const MEDIA: u32 = 417;
    pub const FONT_DATA: u32 = 418;
    pub const FACTS: u32 = 490;
    pub const DOCUMENT: u32 = 538;
    pub const RUBY: u32 = 756;
}

/// Every part of a book by kind and name.
#[derive(Default)]
pub(super) struct Parts<'a> {
    values: FxHashMap<(u32, String), Value<'a>>,
    /// Pictures and fonts.
    files: FxHashMap<String, &'a [u8]>,
    /// Kind and name in the order of the file.
    order: Vec<(u32, String)>,
}

impl<'a> Parts<'a> {
    fn get(&self, kind: u32, name: &str) -> Option<&Value<'a>> {
        self.values.get(&(kind, name.to_owned()))
    }

    fn all(&self, kind: u32) -> impl Iterator<Item = (&str, &Value<'a>)> {
        let of_kind = self.order.iter().filter(move |o| o.0 == kind);
        of_kind.filter_map(|key| Some((key.1.as_str(), self.values.get(key)?)))
    }

    /// The only part of its kind.
    fn only(&self, kind: u32) -> &Value<'a> {
        self.all(kind).next().map_or(&Value::Null, |p| p.1)
    }

    fn add(&mut self, data: &'a [u8], lost: &mut usize) -> Result<(), Error> {
        let short = Error::Damaged("this KFX container is cut short");
        let long = |at: usize| -> Result<usize, Error> {
            let bytes = data.get(at..at + 4).ok_or(short.clone())?;
            Ok(u32::from_le_bytes(bytes.try_into().unwrap_or_default()) as usize)
        };
        let piece = |start: usize, length: usize| {
            start.checked_add(length).and_then(|end| data.get(start..end)).ok_or(short.clone())
        };
        let header = long(6)?;
        let info = ion::read(piece(long(10)?, long(14)?)?, &Names::default())?;
        check(&info)?;
        let field = |n: u32| info.get(n).number().unwrap_or(0.0) as usize;
        let table = piece(field(415), field(416))?;
        let table = ion::read(table, &Names::default())?;
        let known = table.get(6).list().iter().filter_map(|i| i.get(8).number()).fold(9.0, f64::max);
        let names = Names {
            first: known as u32 + 1,
            names: table.get(7).list().iter().map(|n| n.text().unwrap_or("")).collect(),
        };
        for entry in piece(field(413), field(414))?.as_chunks::<24>().0 {
            let number =
                |at: usize| u32::from_le_bytes([entry[at], entry[at + 1], entry[at + 2], entry[at + 3]]);
            let (name, kind) = (number(0), number(4));
            let part = piece(header.saturating_add(number(8) as usize), number(16) as usize);
            let own = name.checked_sub(names.first).and_then(|n| names.names.get(n as usize));
            let name = own.map_or_else(|| format!("${name}"), |n| (*n).to_owned());
            match part.and_then(|p| self.part(kind, name, p, &names)) {
                Err(Error::Protected) => return Err(Error::Protected),
                Err(_) => *lost += 1,
                Ok(()) => {}
            }
        }
        Ok(())
    }

    fn part(&mut self, kind: u32, name: String, data: &'a [u8], names: &Names<'a>) -> Result<(), Error> {
        if !data.starts_with(b"ENTY") {
            return Err(ion::BAD);
        }
        let header = data.get(6..10).ok_or(ion::BAD)?;
        let header = u32::from_le_bytes(header.try_into().unwrap_or_default()) as usize;
        check(&ion::read(data.get(10..header).ok_or(ion::BAD)?, names)?)?;
        let body = &data[header..];
        if matches!(kind, kind::MEDIA | kind::FONT_DATA) {
            self.files.insert(name, body);
            return Ok(());
        }
        let value = ion::read(body, names)?;
        // Parts that nothing names all bear the same name.
        let name = if self.values.contains_key(&(kind, name.clone())) {
            format!("{name} {}", self.order.len())
        } else {
            name
        };
        self.order.push((kind, name.clone()));
        self.values.insert((kind, name), value);
        Ok(())
    }
}

/// Refuses what is locked, or packed in some new way.
fn check(header: &Value) -> Result<(), Error> {
    if header.get(411).number().is_some_and(|n| n != 0.0) {
        return Err(Error::Protected);
    }
    if header.get(410).number().is_some_and(|n| n != 0.0) {
        return Err(Error::Damaged("this KFX book is packed in an unknown way"));
    }
    Ok(())
}

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let mut files: Vec<Vec<u8>> = Vec::new();
    if input.head().starts_with(b"PK") {
        let archive = Archive::open(input)?;
        let mut names: Vec<&str> = archive.names().collect();
        names.sort_unstable();
        files.extend(names.iter().filter_map(|n| archive.read(n)).map(|f| f.data).filter(|d| is_kfx(d)));
    }
    let containers: Vec<&[u8]> =
        if files.is_empty() { vec![input.bytes()] } else { files.iter().map(Vec::as_slice).collect() };
    let (mut parts, mut lost) = (Parts::default(), 0);
    for data in containers {
        if data.starts_with(LOCKED) {
            return Err(Error::Protected);
        }
        parts.add(data, &mut lost)?;
    }
    if lost > 0 {
        warnings.push(Warning::Removed { what: "damaged parts".into(), count: lost });
    }
    let pages = story::pages(&parts, warnings)?;
    crate::epub::read_archive(pages.archive(), warnings)
}
