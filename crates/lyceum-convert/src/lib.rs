//! Fast and careful e-book conversion.
//!
//! ```no_run
//! use lyceum_convert::{convert, Format, Options};
//!
//! let epub = std::fs::read("book.epub")?;
//! let result = convert(&epub, Format::Azw3, &Options::default())?;
//! for warning in &result.warnings {
//!     eprintln!("{warning}");
//! }
//! std::fs::write("book.azw3", result.data)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Everything happens in memory: the library opens no file and no connection,
//! whatever a document asks for. To change a book on the way, use [`read`] and
//! [`write()`] and edit the [`Book`] in between.
pub mod book;
mod css;
mod epub;
mod error;
mod format;
mod images;
mod kf8;
mod layout;
mod markup;
mod pdf;
mod report;
mod util;

pub use book::Book;
pub use error::Error;
pub use format::Format;
pub use layout::Paper;
pub use report::Warning;

use std::sync::Arc;

/// How to write a book.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Options {
    /// Seconds since 1970 to record as the date of the file. The default, 0,
    /// makes the same input always give the same bytes.
    pub timestamp: u64,
    /// Title for a book that states none; the name of its file, for example.
    pub title: Option<String>,
    /// Facts that replace those of the book: name and value, in order. The
    /// names are those of [`set`](book::Metadata::set); others are ignored.
    pub metadata: Vec<(String, String)>,
    /// Pages of the printed edition, for the page numbers of a Kindle. Used when
    /// the book does not mark its pages itself; without it they are estimated.
    pub page_count: Option<u32>,
    /// The page of a PDF.
    pub paper: Paper,
    /// Font files to look in for letters that neither the book nor the fonts
    /// that come with this library have.
    pub fonts: Vec<Arc<Vec<u8>>>,
}

impl Options {
    pub fn with_timestamp(timestamp: u64) -> Self {
        Options { timestamp, ..Options::default() }
    }
}

/// A finished file.
#[derive(Debug, Default)]
pub struct Conversion {
    pub data: Vec<u8>,
    /// Files that go next to it under the same name, by extension.
    pub sidecars: Vec<(&'static str, Vec<u8>)>,
    pub warnings: Vec<Warning>,
}

/// Opens a book, recognising its format by its content.
pub fn read(data: &[u8]) -> Result<(Book, Vec<Warning>), Error> {
    let format = Format::detect(data).ok_or(Error::UnknownFormat)?;
    let mut warnings = Vec::new();
    let book = format::read(format, data, &mut warnings)?;
    Ok((book, warnings))
}

pub fn write(book: &Book, format: Format, options: &Options) -> Result<Conversion, Error> {
    format::write(format, book, options)
}

/// Reads and writes in one step.
pub fn convert(data: &[u8], to: Format, options: &Options) -> Result<Conversion, Error> {
    let (mut book, mut warnings) = read(data)?;
    if book.metadata.title.is_empty() {
        book.metadata.title = options.title.clone().unwrap_or_default();
    }
    for (field, value) in &options.metadata {
        book.metadata.set(field, value);
    }
    let mut conversion = write(&book, to, options)?;
    warnings.append(&mut conversion.warnings);
    Ok(Conversion { warnings, ..conversion })
}
