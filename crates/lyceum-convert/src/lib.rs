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
mod chm;
mod comic;
mod css;
mod doc;
mod docbook;
mod docx;
mod epub;
mod error;
mod fb2;
mod format;
mod html;
mod images;
mod kf8;
mod kfx;
mod layout;
mod markup;
mod mobi;
mod odt;
#[cfg(feature = "old-formats")]
mod old;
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
use util::input::Input;
pub use util::input::Nearby;

/// A finished file.
#[derive(Debug, Default)]
pub struct Conversion {
    pub data: Vec<u8>,
    /// Files that go next to it under the same name, by extension.
    pub sidecars: Vec<(&'static str, Vec<u8>)>,
    pub warnings: Vec<Warning>,
}

/// What goes with a finished file that was written as it was made.
#[derive(Debug, Default)]
pub struct Finished {
    /// As in [`Conversion`].
    pub sidecars: Vec<(&'static str, Vec<u8>)>,
    pub warnings: Vec<Warning>,
}

/// The files of a ZIP archive, by path: what [`Format::Oeb`] gives, to be
/// written in a folder.
pub fn unzip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let archive = util::zip::Archive::open(&Input::memory(data))?;
    let files = archive.names_in_order().into_iter();
    Ok(files.filter_map(|name| Some((name.to_owned(), archive.read(name)?.data))).collect())
}

/// Opens a book, recognising its format by its content.
pub fn read(data: &[u8]) -> Result<(Book, Vec<Warning>), Error> {
    let input = Input::memory(data);
    let format = Format::detect_input(&input).ok_or(Error::UnknownFormat)?;
    let mut warnings = Vec::new();
    let book = format::read(format, &input, &mut warnings)?;
    Ok((book, warnings))
}

pub fn write(book: &Book, format: Format, options: &Options) -> Result<Conversion, Error> {
    let mut data = Vec::new();
    let Finished { sidecars, warnings } = format::write(format, book, options, &mut data)?;
    Ok(Conversion { data, sidecars, warnings })
}

/// Opens a book whose name says its format. The bytes win when they clearly
/// say otherwise; the name settles what bytes cannot tell, like plain text
/// from Markdown.
pub fn read_as(data: &[u8], named: Option<Format>) -> Result<(Book, Vec<Warning>), Error> {
    read_input(&Input::memory(data), named)
}

fn read_input(input: &Input, named: Option<Format>) -> Result<(Book, Vec<Warning>), Error> {
    let detected = Format::detect_input(input);
    let textual = |f: Format| f == Format::Html || f.is_text();
    let plain = Format::is_text;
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
    let book = format::read(format, input, &mut warnings)?;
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
    let mut out = Vec::new();
    let Finished { sidecars, warnings } = run(Input::memory(data), named, to, options, &mut out)?;
    Ok(Conversion { data: out, sidecars, warnings })
}

/// Converts an open file and writes the new book as it is made, which takes
/// far less memory than [`convert`] for a book with many pictures: they go from
/// one file to the other without being held.
///
/// When this fails, what was written so far is not a book.
pub fn convert_file(
    file: std::fs::File,
    named: Option<Format>,
    to: Format,
    options: &Options,
    out: &mut dyn std::io::Write,
) -> Result<Finished, Error> {
    let input = Input::file(file).map_err(|_| Error::Damaged("the file cannot be read"))?;
    run(input, named, to, options, out)
}

fn run(
    mut input: Input,
    named: Option<Format>,
    to: Format,
    options: &Options,
    out: &mut dyn std::io::Write,
) -> Result<Finished, Error> {
    input.nearby = options.nearby.clone();
    // Pages drawn once and for all stay as they are drawn.
    if to == Format::Pdf {
        if let Some(pages) = format::printed(&input)? {
            out.write_all(&pages).map_err(Error::output)?;
            return Ok(Finished::default());
        }
    }
    let (mut book, mut warnings) = read_input(&input, named)?;
    // What was read whole is not needed any more; pieces are read as they go.
    let input = input.close();
    if book.metadata.title.is_empty() {
        book.metadata.title = options.title.clone().unwrap_or_default();
    }
    for (field, value) in &options.metadata {
        book.metadata.set(field, value);
    }
    if let Some(cover) = &options.cover {
        book.set_cover(cover, &mut warnings);
    }
    let e_book = matches!(to, Format::Epub | Format::Kepub | Format::Azw3 | Format::Mobi);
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
    if matches!(to, Format::Azw3 | Format::Mobi) || to == Format::Epub && options.epub_2 {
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
    let mut finished = format::write(to, &book, options, out)?;
    if input.failed() {
        return Err(Error::Damaged("the file could not be read to the end"));
    }
    warnings.append(&mut finished.warnings);
    Ok(Finished { warnings, ..finished })
}
