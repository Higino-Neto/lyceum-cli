//! Palm databases that are not of the Kindle family: eReader, which holds
//! PML with its pictures, and zTXT.
use super::{inflate, plain, pml, u16_at, u32_at};
use crate::book::Book;
use crate::error::Error;
use crate::kf8::palmdoc;
use crate::mobi::header::Database;
use crate::report::Warning;
use encoding_rs::{UTF_8, WINDOWS_1252};

const LARGEST: usize = 1 << 28;

pub(super) fn is_palm_text(data: &[u8]) -> bool {
    matches!(data.get(60..68), Some(b"PNRdPPrs" | b"zTXTGPlm" | b"TEXtREAd"))
}

pub(super) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    match data.get(60..68) {
        Some(b"TEXtREAd") => return crate::mobi::read(data, warnings),
        Some(b"PNRdPPrs") => return ereader(data, warnings),
        Some(b"zTXTGPlm") => {}
        _ => return Err(Error::UnknownFormat),
    }
    // One stream over all records, which may start anew in each.
    let db = Database::open(data)?;
    let count = u16_at(db.record(0), 2).unwrap_or(0);
    let all: Vec<u8> = (1..=count).flat_map(|n| db.record(n).iter().copied()).collect();
    let (text, _) = inflate(&all, LARGEST);
    // Many lack the sum at the end, which says nothing about the text.
    if u32_at(db.record(0), 4).is_some_and(|length| text.len() < length) {
        warnings.push(Warning::Removed { what: "damaged end of the text".into(), count: 1 });
    }
    let mut book = plain(&text, warnings)?;
    if book.metadata.title.is_empty() || book.metadata.title == "Untitled" {
        book.metadata.title = name(data);
    }
    Ok(book)
}

/// The name of the database, which is all some books say of themselves.
fn name(data: &[u8]) -> String {
    let name = data.get(..32).unwrap_or(&[]);
    let end = memchr::memchr(0, name).unwrap_or(name.len());
    WINDOWS_1252.decode(&name[..end]).0.replace('_', " ").trim().to_owned()
}

fn ereader(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let db = Database::open(data)?;
    let zero = db.record(0);
    let field = |at: usize| u16_at(zero, at).unwrap_or(0);
    let compression = field(0);
    if compression == 260 || compression == 272 {
        return Err(Error::Protected);
    }
    if zero.len() != 132 || !matches!(compression, 2 | 10) {
        return Err(Error::Damaged("this eReader book is of an unknown kind"));
    }
    let mut lost = 0;
    let mut unpack = |record: &[u8]| -> Vec<u8> {
        if compression == 2 {
            return palmdoc::decompress(record).unwrap_or_else(|| {
                lost += 1;
                Vec::new()
            });
        }
        let (text, whole) = inflate(record, LARGEST);
        lost += usize::from(!whole);
        text
    };
    let mut text = Vec::new();
    for n in 1..field(12) {
        text.extend(unpack(db.record(n)));
    }
    // Notes and sidebars: their names in one record, then each in its own.
    for (count, first, tag) in [(28, 48, "footnote"), (30, 50, "sidebar")] {
        let (count, first) = (field(count), field(first));
        let names = if count > 0 { db.record(first) } else { &[] };
        for (n, id) in names.split(|b| *b == 0).filter(|n| !n.is_empty()).take(count).enumerate() {
            // Before some names stands a number of two bytes.
            let id: String = id.iter().filter(|b| b.is_ascii_graphic()).map(|b| char::from(*b)).collect();
            text.extend(format!("\n<{tag} id=\"{id}\">").as_bytes());
            text.extend(unpack(db.record(first + 1 + n)));
            text.extend(format!("</{tag}>\n").as_bytes());
        }
    }
    if lost > 0 {
        warnings.push(Warning::Removed { what: "damaged parts of the text".into(), count: lost });
    }
    let mut pictures = Vec::new();
    for n in 0..field(20) {
        let record = db.record(field(40) + n);
        let Some(name) = record.get(4..36).filter(|_| record.starts_with(b"PNG ")) else { continue };
        let end = memchr::memchr(0, name).unwrap_or(name.len());
        let name = WINDOWS_1252.decode(&name[..end]).0.into_owned();
        pictures.extend(record.get(62..).map(|data| (name, data.to_vec())));
    }
    let mut facts = pml::Facts { title: name(data), ..pml::Facts::default() };
    if field(24) == 1 {
        let decoded = |t: &[u8]| {
            let whole = std::str::from_utf8(t).is_ok();
            if whole { UTF_8 } else { WINDOWS_1252 }.decode(t).0.trim().to_owned()
        };
        let record: Vec<String> = db.record(field(44)).split(|b| *b == 0).map(decoded).collect();
        let fact = |n: usize| record.get(n).filter(|f| !f.is_empty()).cloned();
        facts.title = fact(0).unwrap_or(facts.title);
        facts.author = fact(1).unwrap_or_default();
        facts.publisher = fact(3).unwrap_or_default();
        facts.isbn = fact(4).unwrap_or_default();
    }
    pml::read(&text, Some(facts), pictures, warnings)
}
