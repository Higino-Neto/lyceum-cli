//! Formats of devices and programs no longer made. Most books in them are
//! older than EPUB, and nothing else opens them.
mod lines;
mod lit;
mod lrf;
mod palm;
mod pml;
mod rocket;
mod snb;
mod tcr;

use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{input::Input, media, zip::Archive};
use crate::Format;

pub(crate) fn detect(data: &[u8]) -> Option<Format> {
    Some(match data {
        _ if data.starts_with(tcr::MAGIC) => Format::Tcr,
        _ if data.starts_with(rocket::MAGIC) => Format::Rb,
        _ if data.starts_with(snb::MAGIC) => Format::Snb,
        _ if data.starts_with(lrf::MAGIC) => Format::Lrf,
        _ if data.starts_with(lit::MAGIC) => Format::Lit,
        _ if palm::is_palm_text(data) => Format::Pdb,
        _ if data.starts_with(b"\\vTITLE=\"") => Format::Pml,
        _ => return None,
    })
}

pub(crate) fn read(format: Format, input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let data = input.bytes();
    match format {
        Format::Tcr => plain(&tcr::unpack(data)?, warnings),
        Format::Rb => rocket::read(data, warnings),
        Format::Snb => snb::read(data, warnings),
        Format::Lrf => lrf::read(data, warnings),
        Format::Lit => lit::read(data, warnings),
        Format::Pdb => palm::read(data, warnings),
        _ => {
            if !data.starts_with(b"PK\x03\x04") {
                return pml::read(data, None, Vec::new(), warnings);
            }
            // PMLZ: the text, with its pictures around it.
            let archive = Archive::open(input)?;
            let mut names: Vec<&str> = archive.names().collect();
            names.sort_unstable();
            let is_text = |n: &str| n.to_ascii_lowercase().ends_with(".pml");
            let mut text = Vec::new();
            let mut pictures = Vec::new();
            for name in names {
                let Some(file) = archive.read(name) else { continue };
                if is_text(name) {
                    text.extend(file.data);
                    text.push(b'\n');
                } else if media::sniff(&file.data).is_some_and(|m| m.starts_with("image/")) {
                    pictures.push((name.rsplit('/').next().unwrap_or(name).to_owned(), file.data));
                }
            }
            pml::read(&text, None, pictures, warnings)
        }
    }
}

pub(crate) fn write(
    format: Format,
    book: &Book,
    timestamp: u64,
    out: &mut dyn std::io::Write,
) -> Result<(), Error> {
    match format {
        Format::Tcr => {
            let text = crate::text::write::write(book, crate::text::write::Flavour::Plain);
            out.write_all(&tcr::pack(&text)).map_err(Error::output)
        }
        Format::Pdb => pml::write::ereader(book, timestamp, out),
        Format::Pml | Format::Pmlz => pml::write::write(book, format == Format::Pmlz, out),
        Format::Rb => rocket::write::write(book, out),
        Format::Snb => snb::write::write(book, out),
        Format::Lrf => lrf::write::write(book, timestamp, out),
        Format::Lit => lit::write::write(book, timestamp, out),
        _ => Err(Error::Unsupported { format, writing: true }),
    }
}

fn plain(text: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    crate::text::read(&Input::memory(text), crate::text::Kind::Plain, warnings)
}

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?).into())
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// Text as old programs have it, or as UTF-8 when it has other letters.
fn bytes(text: &str) -> Vec<u8> {
    match encoding_rs::WINDOWS_1252.encode(text) {
        (_, _, true) => text.as_bytes().to_vec(),
        (bytes, ..) => bytes.into_owned(),
    }
}

/// Little end first.
fn u32_of(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn u16_of(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?).into())
}

/// Unpacks a zlib stream; what is there when it is cut short or damaged, and
/// whether it is whole.
fn inflate(data: &[u8], most: usize) -> (Vec<u8>, bool) {
    use std::io::Read;
    let mut out = Vec::new();
    let mut from = flate2::read::ZlibDecoder::new(data).take(most as u64);
    let mut piece = [0; 8192];
    loop {
        match from.read(&mut piece) {
            Ok(0) => return (out, true),
            Ok(n) => out.extend_from_slice(&piece[..n]),
            Err(_) => return (out, false),
        }
    }
}
