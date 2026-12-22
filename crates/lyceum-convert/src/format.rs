//! The formats, and how to tell them apart.
//!
//! To add a format: give it a variant here, a module with `read` and/or
//! `write`, and an arm in [`read`] or [`write`]. Nothing else knows about it.
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::zip::Archive;
use crate::{comic, docx, epub, fb2, html, kf8, mobi, odt, pdf, rtf, text, Conversion, Options};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    Epub,
    /// Kindle's KF8.
    Azw3,
    Pdf,
    /// One web page.
    Html,
    /// A ZIP of a web page with its pictures and metadata.
    Htmlz,
    /// Plain text.
    Txt,
    Markdown,
    /// FictionBook.
    Fb2,
    /// FictionBook in a ZIP.
    Fbz,
    /// EPUB for Kobo readers.
    Kepub,
    /// The older Kindle format, and PalmDoc text.
    Mobi,
    /// A comic: a ZIP of pictures.
    Cbz,
    /// A Word document.
    Docx,
    /// An OpenDocument text.
    Odt,
    /// Rich Text Format.
    Rtf,
}

impl Format {
    pub const ALL: [Format; 15] = [
        Format::Epub,
        Format::Kepub,
        Format::Azw3,
        Format::Mobi,
        Format::Pdf,
        Format::Html,
        Format::Htmlz,
        Format::Txt,
        Format::Markdown,
        Format::Fb2,
        Format::Fbz,
        Format::Cbz,
        Format::Docx,
        Format::Odt,
        Format::Rtf,
    ];

    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        self.extensions()[0]
    }

    /// Every extension files of this format have, the usual one first.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Format::Epub => &["epub"],
            Format::Azw3 => &["azw3"],
            Format::Mobi => &["mobi", "azw", "prc", "pdb"],
            Format::Cbz => &["cbz"],
            Format::Docx => &["docx", "docm", "dotx"],
            Format::Odt => &["odt", "ott"],
            Format::Rtf => &["rtf"],
            Format::Pdf => &["pdf"],
            Format::Html => &["html", "htm", "xhtml"],
            Format::Htmlz => &["htmlz"],
            Format::Txt => &["txt", "text"],
            Format::Markdown => &["md", "markdown"],
            Format::Fb2 => &["fb2"],
            Format::Fbz => &["fbz", "fb2.zip"],
            Format::Kepub => &["kepub.epub", "kepub"],
        }
    }

    pub fn from_extension(extension: &str) -> Option<Format> {
        let extension = extension.trim_start_matches('.');
        Format::ALL.into_iter().find(|f| f.extensions().iter().any(|e| e.eq_ignore_ascii_case(extension)))
    }

    /// The format a file's name says, double extensions like `.kepub.epub`
    /// included.
    pub fn from_name(name: &str) -> Option<Format> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".kepub.epub") {
            return Some(Format::Kepub);
        }
        if lower.ends_with(".fb2.zip") {
            return Some(Format::Fb2);
        }
        Format::from_extension(lower.rsplit_once('.')?.1)
    }

    /// Whether its files are text that a person could have written or cut by hand.
    pub(crate) fn is_markup(self) -> bool {
        matches!(self, Format::Fb2 | Format::Rtf)
    }

    /// Recognises a file by its bytes; names lie.
    pub fn detect(data: &[u8]) -> Option<Format> {
        if mobi::is_palm_book(data) {
            return Some(if mobi::has_kf8(data) { Format::Azw3 } else { Format::Mobi });
        }
        if rtf::is_rtf(data) {
            return Some(Format::Rtf);
        }
        // Some programs write a few bytes before the header.
        if memchr::memmem::find(&data[..data.len().min(1024)], b"%PDF-").is_some() {
            return Some(Format::Pdf);
        }
        if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
            return match Archive::open(data) {
                Ok(archive) => zipped(&archive),
                // A broken archive: reading it will tell what is wrong.
                Err(_) => Some(Format::Epub),
            };
        }
        let head = text::head(data);
        if head.is_empty() && !data.is_empty() {
            return None;
        }
        let lower = head.trim_start().to_ascii_lowercase();
        if lower.starts_with("<?xml") && lower.contains("<fictionbook") {
            return Some(Format::Fb2);
        }
        let markup =
            lower.starts_with("<!doctype html") || lower.starts_with("<html") || lower.starts_with("<?xml");
        if markup && (lower.contains("<html") || lower.contains("<body")) {
            return Some(Format::Html);
        }
        if text::looks_like_markdown(&head) {
            return Some(Format::Markdown);
        }
        Some(Format::Txt)
    }

    pub fn can_read(self) -> bool {
        !matches!(self, Format::Kepub)
    }

    pub fn can_write(self) -> bool {
        matches!(
            self,
            Format::Epub
                | Format::Kepub
                | Format::Azw3
                | Format::Pdf
                | Format::Html
                | Format::Htmlz
                | Format::Txt
                | Format::Markdown
                | Format::Fb2
                | Format::Fbz
                | Format::Docx
        )
    }
}

/// What a ZIP holds.
fn zipped(archive: &Archive) -> Option<Format> {
    if archive.find("META-INF/container.xml").is_some() {
        return Some(Format::Epub);
    }
    if odt::is_odt(archive) {
        return Some(Format::Odt);
    }
    let names: Vec<String> = archive.names().map(str::to_ascii_lowercase).collect();
    if names.iter().any(|n| n.ends_with(".fb2")) {
        return Some(Format::Fbz);
    }
    if docx::is_docx(&names) {
        return Some(Format::Docx);
    }
    if comic::is_comic(&names) {
        return Some(Format::Cbz);
    }
    if names.iter().any(|n| n.ends_with(".html") || n.ends_with(".htm") || n.ends_with(".xhtml")) {
        return Some(Format::Htmlz);
    }
    // An EPUB that lost its container file.
    if names.iter().any(|n| n.ends_with(".opf")) {
        return Some(Format::Epub);
    }
    // Plain text, as many libraries of old books hand it out.
    let text = |n: &String| n.ends_with(".txt") || n.ends_with(".md") || n.ends_with(".markdown");
    names.iter().any(text).then_some(Format::Txt)
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Format::Epub => "EPUB",
            Format::Azw3 => "AZW3",
            Format::Pdf => "PDF",
            Format::Html => "HTML",
            Format::Htmlz => "HTMLZ",
            Format::Txt => "TXT",
            Format::Markdown => "Markdown",
            Format::Fb2 => "FB2",
            Format::Fbz => "FBZ",
            Format::Kepub => "KEPUB",
            Format::Mobi => "MOBI",
            Format::Cbz => "CBZ",
            Format::Docx => "DOCX",
            Format::Odt => "ODT",
            Format::Rtf => "RTF",
        })
    }
}

pub(crate) fn read(format: Format, data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    match format {
        Format::Epub => epub::read(data, warnings),
        Format::Pdf => pdf::read(data, warnings),
        Format::Html | Format::Htmlz => html::read(data, warnings),
        Format::Txt => text::read(data, false, warnings),
        Format::Markdown => text::read(data, true, warnings),
        Format::Fb2 | Format::Fbz => fb2::read(data, warnings),
        // A KEPUB is an EPUB; the detection says so.
        Format::Kepub => epub::read(data, warnings),
        Format::Azw3 | Format::Mobi => mobi::read(data, warnings),
        Format::Cbz => comic::read(data, warnings),
        Format::Docx => docx::read(data, warnings),
        Format::Odt => odt::read(data, warnings),
        Format::Rtf => rtf::read(data, warnings),
    }
}

fn plain(data: Vec<u8>) -> Result<Conversion, Error> {
    Ok(Conversion { data, ..Conversion::default() })
}

pub(crate) fn write(format: Format, book: &Book, options: &Options) -> Result<Conversion, Error> {
    match format {
        Format::Epub => Ok(Conversion {
            data: epub::write(book, options.timestamp, epub::Flavour::Standard)?,
            ..Conversion::default()
        }),
        Format::Kepub => Ok(Conversion {
            data: epub::write(book, options.timestamp, epub::Flavour::Kobo)?,
            ..Conversion::default()
        }),
        Format::Azw3 => kf8::write(book, options),
        Format::Pdf => pdf::write(book, options),
        Format::Html => plain(html::write::write(book, html::write::Packing::Single, options.timestamp)?),
        Format::Htmlz => plain(html::write::write(book, html::write::Packing::Zipped, options.timestamp)?),
        Format::Txt => plain(text::write::write(book, text::write::Flavour::Plain)),
        Format::Fb2 => plain(fb2::write::write(book)),
        Format::Docx => plain(docx::write::write(book, options.timestamp)?),
        Format::Fbz => {
            // Named after the book, in letters any system takes.
            let stem: String =
                book.metadata.title.chars().filter(|c| c.is_alphanumeric() || *c == ' ').take(60).collect();
            let stem = stem.trim();
            let name = format!("{}.fb2", if stem.is_empty() { "book" } else { stem });
            plain(crate::util::zip::write(&[crate::util::zip::Packed::deflated(
                name,
                fb2::write::write(book),
            )])?)
        }
        Format::Markdown => plain(text::write::write(book, text::write::Flavour::Markdown)),
        _ => Err(Error::Unsupported { format, writing: true }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_text_formats_apart() {
        assert_eq!(Format::detect(b"<!DOCTYPE html><html><body>x</body></html>"), Some(Format::Html));
        assert_eq!(Format::detect(b"\xef\xbb\xbf  <html lang=en>"), Some(Format::Html));
        let fb2 =
            b"<?xml version=\"1.0\"?><FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\">";
        assert_eq!(Format::detect(fb2), Some(Format::Fb2));
        assert_eq!(
            Format::detect(b"# Title\n\nSome *text* and a [link](x.html).\n\n## Two\n"),
            Some(Format::Markdown)
        );
        assert_eq!(Format::detect(b"CHAPTER I\n\nIt was a dark and stormy night."), Some(Format::Txt));
        assert_eq!(Format::detect(b"\x00\x01\x02\x03binary\x00\x00"), None);
        assert_eq!(Format::from_extension("HTM"), Some(Format::Html));
    }
}
