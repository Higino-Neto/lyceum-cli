//! RB, of the Rocket eBook: web pages and pictures, packed in pieces of 4 KB.
pub(super) mod write;

use super::{inflate, u32_of};
use crate::book::pack::Pages;
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{encoding, media, path};
use encoding_rs::WINDOWS_1252;

pub(super) const MAGIC: &[u8] = b"\xb0\x0c\xb0\x0c";
const LARGEST: usize = 1 << 28;

pub(super) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let short = Error::Damaged("the list of files of this book is cut short");
    let table = u32_of(data, 24).ok_or(short.clone())?;
    let count = u32_of(data, table).ok_or(short)?;
    let mut pages = Pages::default();
    let mut main = None;
    let mut lost = 0;
    for n in 0..count.min(data.len() / 44) {
        let entry = table.saturating_add(4).saturating_add(44 * n);
        let Some(entry) = data.get(entry..entry.saturating_add(44)) else {
            lost += 1;
            break;
        };
        let end = memchr::memchr(0, &entry[..32]).unwrap_or(32);
        let name = path::normalize(&WINDOWS_1252.decode(&entry[..end]).0);
        let field = |at: usize| u32_of(entry, at).unwrap_or(0);
        let (size, start, kind) = (field(32), field(36), field(40));
        let end = start.saturating_add(size);
        if end > data.len() {
            lost += 1;
        }
        let file = data.get(start..end.min(data.len())).unwrap_or(&[]);
        match kind {
            _ if kind & 1 != 0 => return Err(Error::Protected),
            2 => {
                for line in encoding::decode_or(file, Some(WINDOWS_1252)).lines() {
                    let Some((key, value)) = line.split_once('=') else { continue };
                    let value = value.trim().to_owned();
                    match key.trim() {
                        "TITLE" => pages.title = value,
                        "AUTHOR" => pages.authors.push(value),
                        "PUBLISHER" => pages.publisher = value,
                        "COMMENT" => pages.description = value,
                        "ISBN" => pages.identifiers.push(("ISBN".into(), value)),
                        "BODY" => main = Some(value),
                        _ => {}
                    }
                }
            }
            _ if name.ends_with(".hidx") || name.ends_with(".hkey") => {}
            _ => {
                let content = if kind & 8 != 0 { unpack(file, &mut lost) } else { file.to_vec() };
                if name.ends_with(".html") || name.ends_with(".htm") {
                    pages.order.push(name.clone());
                    let text = encoding::decode_or(&content, Some(WINDOWS_1252));
                    pages.files.push((name, marks(&text).into_bytes()));
                } else if media::sniff(&content).is_some() {
                    pages.files.push((name, content));
                }
            }
        }
    }
    if lost > 0 {
        warnings.push(Warning::Removed { what: "damaged parts of the book".into(), count: lost });
    }
    if let Some(at) = main.and_then(|m| pages.order.iter().position(|p| *p == m)) {
        pages.order[..=at].rotate_right(1);
    }
    crate::epub::read_archive(pages.archive(), warnings)
}

/// Names of places as spans: as links they would end the link they are in.
fn marks(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((before, after)) = rest.split_once("<A NAME=\"") {
        out.push_str(before);
        match after.split_once("\"></A>").filter(|(name, _)| !name.contains(['"', '<'])) {
            Some((name, left)) => {
                out.push_str(&format!("<SPAN ID=\"{name}\"></SPAN>"));
                rest = left;
            }
            None => {
                out.push_str("<A NAME=\"");
                rest = after;
            }
        }
    }
    out + rest
}

fn unpack(file: &[u8], lost: &mut usize) -> Vec<u8> {
    let mut out = Vec::new();
    let count = u32_of(file, 0).unwrap_or(0).min(file.len() / 4);
    let mut at = 8 + 4 * count;
    for n in 0..count {
        let size = u32_of(file, 8 + 4 * n).unwrap_or(0);
        let piece = file.get(at..at.saturating_add(size).min(file.len())).unwrap_or(&[]);
        let (text, whole) = inflate(piece, LARGEST);
        *lost += usize::from(!whole);
        out.extend(text);
        at = at.saturating_add(size);
    }
    out
}
