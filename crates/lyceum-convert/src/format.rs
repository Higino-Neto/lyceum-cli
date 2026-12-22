//! The formats, and how to tell them apart.
//!
//! To add a format: give it a variant here, a module with `read` and/or
//! `write`, and an arm in [`read`] or [`write`]. Nothing else knows about it.
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::input::Input;
use crate::util::zip::{self, Archive, Packed};
use crate::{comic, docx, epub, fb2, html, kf8, mobi, odt, pdf, rtf, text, Conversion, Finished, Options};
use std::fmt;
use std::io::Write;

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
        Format::detect_input(&Input::memory(data))
    }

    pub(crate) fn detect_input(input: &Input) -> Option<Format> {
        let data = &input.head()[..];
        if mobi::is_palm_book(data) {
            return Some(if mobi::has_kf8(input.bytes()) { Format::Azw3 } else { Format::Mobi });
        }
        if rtf::is_rtf(data) {
            return Some(Format::Rtf);
        }
        // Some programs write a few bytes before the header.
        if memchr::memmem::find(&data[..data.len().min(1024)], b"%PDF-").is_some() {
            return Some(Format::Pdf);
        }
        if data.starts_with(b"PK\x03\x04") || data.starts_with(b"PK\x05\x06") {
            return match Archive::open(input) {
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

pub(crate) fn read(format: Format, input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    match format {
        Format::Epub => epub::read(input, warnings),
        Format::Pdf => pdf::read(input, warnings),
        Format::Html | Format::Htmlz => html::read(input, warnings),
        Format::Txt => text::read(input, false, warnings),
        Format::Markdown => text::read(input, true, warnings),
        Format::Fb2 | Format::Fbz => fb2::read(input, warnings),
        // A KEPUB is an EPUB; the detection says so.
        Format::Kepub => epub::read(input, warnings),
        Format::Azw3 | Format::Mobi => mobi::read(input.bytes(), warnings),
        Format::Cbz => comic::read(input, warnings),
        Format::Docx => docx::read(input, warnings),
        Format::Odt => odt::read(input, warnings),
        Format::Rtf => rtf::read(input.bytes(), warnings),
    }
}

pub(crate) fn write(
    format: Format,
    book: &Book,
    options: &Options,
    out: &mut dyn Write,
) -> Result<Finished, Error> {
    let time = options.timestamp;
    match format {
        Format::Azw3 => return kf8::write(book, options, out),
        Format::Pdf => {
            let Conversion { data, sidecars, warnings } = pdf::write(book, options)?;
            out.write_all(&data).map_err(Error::output)?;
            return Ok(Finished { sidecars, warnings });
        }
        Format::Epub => epub::write(book, time, epub::Flavour::Standard, out)?,
        Format::Kepub => epub::write(book, time, epub::Flavour::Kobo, out)?,
        Format::Html => html::write::write(book, html::write::Packing::Single, time, out)?,
        Format::Htmlz => html::write::write(book, html::write::Packing::Zipped, time, out)?,
        Format::Docx => docx::write::write(book, time, out)?,
        Format::Txt => plain(&text::write::write(book, text::write::Flavour::Plain), out)?,
        Format::Markdown => plain(&text::write::write(book, text::write::Flavour::Markdown), out)?,
        Format::Fb2 => plain(&fb2::write::write(book), out)?,
        Format::Fbz => {
            let file = Packed::deflated(format!("{}.fb2", file_stem(book)), fb2::write::write(book));
            zip::write(&[file], out)?;
        }
        _ => return Err(Error::Unsupported { format, writing: true }),
    }
    Ok(Finished::default())
}

fn plain(data: &[u8], out: &mut dyn Write) -> Result<(), Error> {
    out.write_all(data).map_err(Error::output)
}

/// The title, in letters any system takes in a name.
fn file_stem(book: &Book) -> String {
    let title = &book.metadata.title;
    let stem: String = title.chars().filter(|c| c.is_alphanumeric() || *c == ' ').take(60).collect();
    let stem = stem.trim();
    if stem.is_empty() {
        "book".into()
    } else {
        stem.to_owned()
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
