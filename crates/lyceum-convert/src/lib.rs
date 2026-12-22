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
mod comic;
mod css;
mod docx;
mod epub;
mod error;
mod fb2;
mod format;
mod html;
mod images;
mod kf8;
mod layout;
mod markup;
mod mobi;
mod odt;
mod options;
mod pdf;
pub mod reading;
mod report;
mod rtf;
mod text;
mod util;

pub use book::Book;
pub use error::Error;
pub use format::Format;
pub use layout::Paper;
pub use options::{BadChoice, Choice, Options, Profile, CHOICES};
pub use report::Warning;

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

/// Opens a book whose name says its format. The bytes win when they clearly
/// say otherwise; the name settles what bytes cannot tell, like plain text
/// from Markdown.
pub fn read_as(data: &[u8], named: Option<Format>) -> Result<(Book, Vec<Warning>), Error> {
    let detected = Format::detect(data);
    let textual = |f: Format| matches!(f, Format::Html | Format::Txt | Format::Markdown);
    let plain = |f: Format| matches!(f, Format::Txt | Format::Markdown);
    let format = match (named, detected) {
        // Any scrap of text passes for plain text, and what is left of a broken
        // download must not become a book.
        (Some(named), Some(detected)) if plain(detected) && !textual(named) && !named.is_markup() => {
            return Err(Error::Damaged("what is inside is not the format its name says"))
        }
        (Some(named), Some(detected)) if named.can_read() && textual(named) && textual(detected) => named,
        (_, Some(detected)) => detected,
        (Some(named), None) if named.can_read() => named,
        _ => return Err(Error::UnknownFormat),
    };
    let mut warnings = Vec::new();
    let book = format::read(format, data, &mut warnings)?;
    Ok((book, warnings))
}

/// Reads and writes in one step.
pub fn convert(data: &[u8], to: Format, options: &Options) -> Result<Conversion, Error> {
    convert_from(data, None, to, options)
}

/// Reads and writes in one step, for a book whose name says its format.
pub fn convert_from(
    data: &[u8],
    named: Option<Format>,
    to: Format,
    options: &Options,
) -> Result<Conversion, Error> {
    let (mut book, mut warnings) = read_as(data, named)?;
    if book.metadata.title.is_empty() {
        book.metadata.title = options.title.clone().unwrap_or_default();
    }
    for (field, value) in &options.metadata {
        book.metadata.set(field, value);
    }
    if let Some(cover) = &options.cover {
        book.set_cover(cover, &mut warnings);
    }
    let e_book = matches!(to, Format::Epub | Format::Kepub | Format::Azw3);
    if e_book && book.cover.is_none() && !options.no_drawn_cover && !book.metadata.fixed_layout {
        if let Some(drawn) = images::draw_cover(&book.metadata) {
            book.set_cover(&drawn, &mut warnings);
        }
    }
    book.set_punctuation(options.punctuation);
    book.restyle(&options.appearance);
    if options.jacket {
        book.add_jacket();
    }
    book.fit_pictures(options.profile, options.grey);
    if to != Format::Pdf {
        book.restructure_by(book::LARGEST_CHAPTER, book::Contents::Own, &options.titles);
    } else if options.titles != book::Titles::default() {
        // Paper is not cut in files, but its outline follows the titles chosen.
        book.restructure_by(usize::MAX, book::Contents::Own, &options.titles);
    }
    if to == Format::Azw3 {
        book.draw_formulas();
    }
    if options.polish {
        let files = book.drop_unused();
        if files > 0 {
            warnings.push(Warning::Polished { what: "unused files taken out".into(), count: files });
        }
        let saved = book.pack_pictures();
        if saved > 0 {
            warnings.push(Warning::Polished { what: "bytes saved in pictures".into(), count: saved });
        }
    }
    let mut conversion = write(&book, to, options)?;
    warnings.append(&mut conversion.warnings);
    Ok(Conversion { warnings, ..conversion })
}
