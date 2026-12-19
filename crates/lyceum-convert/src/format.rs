//! The formats, and how to tell them apart.
//!
//! To add a format: give it a variant here, a module with `read` and/or
//! `write`, and an arm in [`read`] or [`write`]. Nothing else knows about it.
use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::zip::Archive;
use crate::{epub, kf8, pdf, Conversion, Options};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Format {
    Epub,
    /// Kindle's KF8.
    Azw3,
    Pdf,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Epub, Format::Azw3, Format::Pdf];

    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Format::Epub => "epub",
            Format::Azw3 => "azw3",
            Format::Pdf => "pdf",
        }
    }

    pub fn from_extension(extension: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.extension().eq_ignore_ascii_case(extension))
    }

    /// Recognises a file by its bytes; names lie.
    pub fn detect(data: &[u8]) -> Option<Format> {
        if data.get(60..68) == Some(b"BOOKMOBI") {
            return Some(Format::Azw3);
        }
        // Some programs write a few bytes before the header.
        if memchr::memmem::find(&data[..data.len().min(1024)], b"%PDF-").is_some() {
            return Some(Format::Pdf);
        }
        match Archive::open(data) {
            Ok(archive) => archive.find("META-INF/container.xml").map(|_| Format::Epub),
            // A broken archive: reading it will tell what is wrong.
            Err(_) => data.starts_with(b"PK\x03\x04").then_some(Format::Epub),
        }
    }

    pub fn can_read(self) -> bool {
        matches!(self, Format::Epub | Format::Pdf)
    }

    pub fn can_write(self) -> bool {
        matches!(self, Format::Epub | Format::Azw3)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Format::Epub => "EPUB",
            Format::Azw3 => "AZW3",
            Format::Pdf => "PDF",
        })
    }
}

pub(crate) fn read(format: Format, data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    match format {
        Format::Epub => epub::read(data, warnings),
        Format::Pdf => pdf::read(data, warnings),
        Format::Azw3 => Err(Error::Unsupported { format, writing: false }),
    }
}

pub(crate) fn write(format: Format, book: &Book, options: &Options) -> Result<Conversion, Error> {
    match format {
        Format::Epub => {
            Ok(Conversion { data: epub::write(book, options.timestamp)?, ..Conversion::default() })
        }
        Format::Azw3 => kf8::write(book, options.timestamp),
        Format::Pdf => Err(Error::Unsupported { format, writing: true }),
    }
}
