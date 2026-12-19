//! Pictures and fonts as records a Kindle can read.
use super::base32;
use super::index::put;
use crate::book::{Book, Resource};
use crate::images::{self, Limits};
use crate::report::Warning;
use crate::util::path;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::io::{Read, Write};

const LIMITS: Limits =
    Limits { formats: &["image/jpeg", "image/png", "image/gif"], edge: 4096, bytes: 5 * 1024 * 1024 };

const THUMBNAIL: (u32, u32) = (330, 470);

/// Number and media type of each embedded file, by path.
#[derive(Default)]
pub(super) struct Embeds {
    files: FxHashMap<String, (u32, &'static str)>,
}

impl Embeds {
    pub fn url(&self, path: &str) -> Option<String> {
        self.files.get(path).map(|(number, kind)| format!("kindle:embed:{}?mime={kind}", base32(*number, 4)))
    }
}

#[derive(Default)]
pub(super) struct Records<'a> {
    pub records: Vec<Cow<'a, [u8]>>,
    pub embeds: Embeds,
    /// Positions in `records`.
    pub cover: Option<usize>,
    pub thumbnail: Option<usize>,
    pub has_fonts: bool,
}

enum Outcome<'a> {
    Ready(Cow<'a, [u8]>, &'static str),
    Unreadable,
    /// Not a picture or a font.
    Other,
}

pub(super) fn collect<'a>(book: &'a Book, warnings: &mut Vec<Warning>) -> Records<'a> {
    let by_path: FxHashMap<&str, &Resource> = book.resources.iter().map(|r| (r.path.as_str(), r)).collect();
    let ready: Vec<Outcome> = book.resources.par_iter().map(|r| prepare(r, &by_path)).collect();
    let mut out = Records::default();
    let mut lost_fonts = 0;
    // Pictures go first: some readers expect it.
    for fonts in [false, true] {
        for (resource, outcome) in book.resources.iter().zip(&ready).filter(|(r, _)| r.is_font() == fonts) {
            match outcome {
                Outcome::Ready(data, kind) => {
                    if book.cover.as_ref() == Some(&resource.path) {
                        out.cover = Some(out.records.len());
                    }
                    out.records.push(data.clone());
                    out.embeds.files.insert(resource.path.clone(), (out.records.len() as u32, kind));
                    out.has_fonts |= fonts;
                }
                Outcome::Unreadable if fonts => lost_fonts += 1,
                Outcome::Unreadable => {
                    warnings.push(Warning::UnreadableImage { path: resource.path.clone() })
                }
                Outcome::Other => {}
            }
        }
    }
    if lost_fonts > 0 {
        warnings.push(Warning::Removed { what: "fonts a Kindle cannot read".into(), count: lost_fonts });
    }
    let small = out.cover.and_then(|i| images::thumbnail(&out.records[i], THUMBNAIL.0, THUMBNAIL.1).ok());
    if let Some(small) = small {
        out.thumbnail = Some(out.records.len());
        out.records.push(small.into());
    }
    out
}

fn prepare<'a>(resource: &'a Resource, by_path: &FxHashMap<&str, &'a Resource>) -> Outcome<'a> {
    if resource.is_font() {
        return match font(&resource.data) {
            Some((data, kind)) => Outcome::Ready(font_record(&data).into(), kind),
            None => Outcome::Unreadable,
        };
    }
    if !resource.is_image() {
        return Outcome::Other;
    }
    let lookup =
        |href: &str| by_path.get(path::resolve(&resource.path, href).0.as_str()).map(|r| r.data.as_slice());
    match images::prepare(&resource.data, &resource.media_type, &LIMITS, &lookup) {
        Ok(Some((data, kind))) => Outcome::Ready(data.into(), kind),
        Ok(None) => {
            let kind = LIMITS.formats.iter().find(|f| **f == resource.media_type);
            Outcome::Ready(Cow::Borrowed(&resource.data), kind.unwrap_or(&"image/jpeg"))
        }
        Err(images::Unreadable) => Outcome::Unreadable,
    }
}

/// A font as TrueType or OpenType, the two a Kindle reads.
fn font(data: &[u8]) -> Option<(Cow<'_, [u8]>, &'static str)> {
    let data = if data.starts_with(b"wOFF") { Cow::Owned(unpack_woff(data)?) } else { Cow::Borrowed(data) };
    let kind = match data.get(..4)? {
        b"OTTO" => "font/otf",
        b"\0\x01\0\0" | b"true" => "font/ttf",
        _ => return None,
    };
    Some((data, kind))
}

/// WOFF is the same font with each table compressed.
fn unpack_woff(data: &[u8]) -> Option<Vec<u8>> {
    const LARGEST: usize = 64 * 1024 * 1024;
    let short = |at: usize| Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    let count = short(12)?;
    let power = count.checked_ilog2()?;
    let range = 16u16 << power;
    let mut out = data.get(4..8)?.to_vec();
    for value in [count, range, power as u16, (count * 16).wrapping_sub(range)] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    let mut body = Vec::new();
    let body_start = 12 + 16 * count as usize;
    for table in 0..count as usize {
        let entry = 44 + 20 * table;
        let (start, packed, length) = (long(entry + 4)?, long(entry + 8)?, long(entry + 12)?);
        let bytes = data.get(start..start.checked_add(packed)?)?;
        if length > LARGEST - body.len().min(LARGEST) {
            return None;
        }
        out.extend_from_slice(data.get(entry..entry + 4)?);
        out.extend_from_slice(data.get(entry + 16..entry + 20)?);
        out.extend_from_slice(&((body_start + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(length as u32).to_be_bytes());
        let before = body.len();
        if packed < length {
            flate2::read::ZlibDecoder::new(bytes).take(length as u64).read_to_end(&mut body).ok()?;
        } else {
            body.extend_from_slice(bytes);
        }
        if body.len() - before != length {
            return None;
        }
        body.resize(body.len().next_multiple_of(4), 0);
    }
    out.extend(body);
    Some(out)
}

fn font_record(font: &[u8]) -> Vec<u8> {
    const HEADER: usize = 24;
    let mut record = vec![0; HEADER];
    record[..4].copy_from_slice(b"FONT");
    // Size, compressed, where the data starts and where a key would be.
    for (at, value) in [(4, font.len() as u32), (8, 1), (12, HEADER as u32), (20, HEADER as u32)] {
        put(&mut record, at, value);
    }
    let mut encoder = ZlibEncoder::new(record, Compression::new(6));
    let written = encoder.write_all(font).and_then(|()| encoder.finish());
    written.expect("writing to memory does not fail")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_woff() {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
        encoder.write_all(&[7; 101]).unwrap();
        let packed = encoder.finish().unwrap();
        let mut woff = b"wOFF\0\x01\0\0\0\0\0\0\0\x01\0\0".to_vec();
        woff.resize(44, 0);
        woff.extend_from_slice(b"glyf");
        for value in [64, packed.len() as u32, 101, 0xabcd] {
            woff.extend_from_slice(&value.to_be_bytes());
        }
        woff.extend_from_slice(&packed);
        let (font, kind) = font(&woff).unwrap();
        assert_eq!((kind, font.len(), &font[12..16]), ("font/ttf", 28 + 104, &b"glyf"[..]));
        assert_eq!(font[28..129], [7; 101]);
        for end in 0..woff.len() {
            assert!(unpack_woff(&woff[..end]).is_none());
        }
    }
}
