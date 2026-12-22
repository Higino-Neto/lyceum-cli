//! How to write a book, and the same choices by name, so that the command, the
//! JavaScript package and any other caller share one list and one way to read
//! a value.
use crate::book::metadata::FIELDS;
use crate::format::Format;
use crate::layout::Paper;
use std::fmt;
use std::sync::Arc;

/// How to write a book.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Seconds since 1970 to record as the date of the file. The default, 0,
    /// makes the same input always give the same bytes.
    pub timestamp: u64,
    /// Title for a book that states none; the name of its file, for example.
    pub title: Option<String>,
    /// Facts that replace those of the book: name and value, in order. The
    /// names are those of [`set`](crate::book::Metadata::set); others are ignored.
    pub metadata: Vec<(String, String)>,
    /// Pages of the printed edition, for the page numbers of a Kindle. Used when
    /// the book does not mark its pages itself; without it they are estimated.
    pub page_count: Option<u32>,
    /// The page of a PDF.
    pub paper: Paper,
    /// Font files to look in for letters that neither the book nor the fonts
    /// that come with this library have.
    pub fonts: Vec<Arc<Vec<u8>>>,
    /// A picture that becomes the cover, in place of the book's own.
    pub cover: Option<Arc<Vec<u8>>>,
    /// The device the book is made for.
    pub profile: Profile,
    /// Pictures in shades of grey, smaller for grey screens. The cover keeps
    /// its colours.
    pub grey: bool,
    /// A book without a cover stays without one; by default an e-book gets
    /// a cover drawn with its title and author.
    pub no_drawn_cover: bool,
    /// A page after the cover with the book's title, authors, series and
    /// description.
    pub jacket: bool,
    /// Quotes, dashes and ellipses as typeset, or as typed.
    pub punctuation: crate::book::Punctuation,
    /// Size, spacing and style of the text, over the book's own.
    pub appearance: crate::book::Appearance,
    /// Elements that are titles of the contents, and before which a chapter
    /// starts.
    pub titles: crate::book::Titles,
    /// Lines at the head and foot of each page of a PDF: text with
    /// `{title}`, `{author}`, `{section}`, `{page}` and `{pages}`. `None`
    /// leaves the default: nothing at the head, the number at the foot.
    pub header: Option<String>,
    /// Takes out files nothing uses and packs pictures tighter, losing nothing.
    pub polish: bool,
    pub footer: Option<String>,
    /// EPUB 2 in place of EPUB 3, for readers and shops that take nothing newer.
    pub epub_2: bool,
    /// The way to the files next to the source, for a page or a package
    /// (HTML, Markdown, OPF) that names them. Without it they are missing.
    pub nearby: Option<crate::Nearby>,
}

/// A device, as far as a book needs to know it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    /// No device in particular: pictures keep their size.
    #[default]
    Generic,
    Kindle,
    KindleScribe,
    KindleColor,
    Kobo,
    KoboColor,
    PocketBook,
    Boox,
    Tablet,
    Phone,
}

impl Profile {
    pub const ALL: [Profile; 10] = [
        Profile::Generic,
        Profile::Kindle,
        Profile::KindleScribe,
        Profile::KindleColor,
        Profile::Kobo,
        Profile::KoboColor,
        Profile::PocketBook,
        Profile::Boox,
        Profile::Tablet,
        Profile::Phone,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Profile::Generic => "generic",
            Profile::Kindle => "kindle",
            Profile::KindleScribe => "kindle-scribe",
            Profile::KindleColor => "kindle-color",
            Profile::Kobo => "kobo",
            Profile::KoboColor => "kobo-color",
            Profile::PocketBook => "pocketbook",
            Profile::Boox => "boox",
            Profile::Tablet => "tablet",
            Profile::Phone => "phone",
        }
    }

    /// Width and height of the screen in pixels, upright; `None` for no device.
    pub fn screen(self) -> Option<(u32, u32)> {
        Some(match self {
            Profile::Generic => return None,
            Profile::Kindle | Profile::Kobo | Profile::PocketBook => (1264, 1680),
            Profile::KindleColor | Profile::KoboColor => (1264, 1680),
            Profile::KindleScribe => (1860, 2480),
            Profile::Boox => (1404, 1872),
            Profile::Tablet => (1600, 2560),
            Profile::Phone => (1080, 2400),
        })
    }

    pub fn from_name(name: &str) -> Option<Profile> {
        Profile::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name.trim()))
    }
}

/// A choice that can be given by name.
#[derive(Clone, Copy, Debug)]
pub struct Choice {
    pub name: &'static str,
    /// What the value looks like, for help texts.
    pub value: &'static str,
    pub help: &'static str,
    /// The formats written that heed it; empty for all.
    pub formats: &'static [Format],
}

const fn choice(name: &'static str, value: &'static str, help: &'static str) -> Choice {
    Choice { name, value, help, formats: &[] }
}

const fn only(
    name: &'static str,
    value: &'static str,
    help: &'static str,
    formats: &'static [Format],
) -> Choice {
    Choice { name, value, help, formats }
}

/// Every choice [`Options::set`] knows, in the order of a help text.
pub const CHOICES: &[Choice] = &[
    choice("title", "TEXT", "Title of the book"),
    choice("title-sort", "TEXT", "Title as it is sorted, like \"Time Machine, The\""),
    choice("author", "NAMES", "Authors, separated by & or ;"),
    choice("author-sort", "TEXT", "First author as sorted, like \"Wells, H. G.\""),
    choice("language", "CODE", "Main language, like en or pt-BR"),
    choice("publisher", "TEXT", "Publisher"),
    choice("description", "TEXT", "Description of the book"),
    choice("published", "DATE", "Date of publication, like 1895 or 1895-05-07"),
    choice("subjects", "LIST", "Subjects or tags, separated by , or ;"),
    choice("series", "TEXT", "Series the book belongs to"),
    choice("series-position", "N", "Position in the series, like 2 or 2.5"),
    choice("isbn", "ISBN", "ISBN of the book"),
    choice("asin", "ASIN", "Amazon's number for the book"),
    choice("identifier", "TEXT", "Main identifier, like a URL or a UUID"),
    choice(
        "profile",
        "DEVICE",
        "Device the book is for: generic, kindle, kindle-scribe, kindle-color, kobo, \
         kobo-color, pocketbook, boox, tablet or phone. Pictures are made to fit its \
         screen (default: generic, pictures as they are)",
    ),
    choice("grey", "yes|no", "Pictures in shades of grey, which are smaller; the cover keeps its colours"),
    choice("text-size", "PERCENT", "Size of the text in percent of the book's own, like 120"),
    choice("line-height", "RATIO", "Height of a line, in times the size of the text, like 1.5"),
    choice("paragraphs", "indent|space", "Paragraphs told apart by an indent, or by a blank line"),
    choice("justify", "yes|no", "Text justified, or ragged on the right (default: as the book has it)"),
    choice("linear-tables", "yes|no", "Tables shown one cell after another, for narrow screens"),
    choice(
        "drop-css",
        "LIST",
        "Properties to take out of the book's style, like color,font-family; margin takes margin-top too",
    ),
    choice("extra-css", "CSS", "Rules added after the book's own"),
    choice(
        "toc-1",
        "SELECTORS",
        "Elements that are titles of the first level of the contents, like h1,p.chapter",
    ),
    choice("toc-2", "SELECTORS", "Elements that are titles of the second level"),
    choice("toc-3", "SELECTORS", "Elements that are titles of the third level"),
    choice("break-before", "SELECTORS", "Elements before which a new chapter starts"),
    choice(
        "punctuation",
        "typographic|plain",
        "Quotes, dashes and ellipses: curly and in the manner of the book's language, or as \
         typed on a keyboard (default: as the book has them)",
    ),
    choice(
        "polish",
        "yes|no",
        "Take out the files nothing uses and pack pictures tighter, losing nothing (default: no)",
    ),
    choice(
        "jacket",
        "yes|no",
        "A page after the cover with title, authors, series and description (default: no)",
    ),
    only(
        "draw-cover",
        "yes|no",
        "A book without a cover gets one drawn with its title and author (default: yes)",
        &[Format::Epub, Format::Kepub, Format::Azw3, Format::Mobi],
    ),
    only("epub-version", "3|2", "Version of an EPUB: 2 is for old readers (default: 3)", &[Format::Epub]),
    only(
        "page",
        "SIZE",
        "Page: a4, a5, a6, b5, letter, legal, or WIDTHxHEIGHT with mm, cm, in or pt, \
         like 6x9in (default: a5)",
        &[Format::Pdf],
    ),
    only(
        "header",
        "TEXT",
        "Line at the head of each page, with {title}, {author}, {section}, {page} and {pages} \
         (default: none)",
        &[Format::Pdf],
    ),
    only(
        "footer",
        "TEXT",
        "Line at the foot of each page, as for --header (default: {page})",
        &[Format::Pdf],
    ),
    only("font-size", "N", "Size of the main text in points (default: 10.5)", &[Format::Pdf]),
    only(
        "margin",
        "N",
        "Margins, with a unit like 15mm. One for all sides, or four: top,right,bottom,left",
        &[Format::Pdf],
    ),
    only(
        "pages",
        "N",
        "Pages of the printed edition, for the page numbers of a Kindle. Used when the \
         book does not mark its pages itself; without it they are estimated",
        &[Format::Azw3],
    ),
];

/// A value that does not fit its choice, or a choice that does not exist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadChoice(pub String);

impl fmt::Display for BadChoice {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BadChoice {}

impl Options {
    pub fn with_timestamp(timestamp: u64) -> Self {
        Options { timestamp, ..Options::default() }
    }

    /// Sets a choice of [`CHOICES`] from its text, as a person writes it.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), BadChoice> {
        let bad = |what: &str| Err(BadChoice(format!("{value:?} is not {what}")));
        match name {
            _ if FIELDS.contains(&name) => self.metadata.push((name.to_owned(), value.to_owned())),
            "profile" => match Profile::from_name(value) {
                Some(profile) => self.profile = profile,
                None => return bad("a known device"),
            },
            "text-size" => match value.trim().trim_end_matches('%').parse::<f32>() {
                Ok(n) if (20.0..=500.0).contains(&n) => self.appearance.text_scale = Some(n),
                _ => return bad("a percent between 20 and 500"),
            },
            "line-height" => match value.trim().parse::<f32>() {
                Ok(n) if (0.8..=4.0).contains(&n) => self.appearance.line_height = Some(n),
                _ => return bad("a number between 0.8 and 4"),
            },
            "paragraphs" => match value.trim().to_ascii_lowercase().as_str() {
                "indent" | "indented" => self.appearance.paragraphs = Some(crate::book::Paragraphs::Indented),
                "space" | "spaced" => self.appearance.paragraphs = Some(crate::book::Paragraphs::Spaced),
                _ => return bad("indent or space"),
            },
            "justify" => match yes_or_no(value) {
                Some(justify) => self.appearance.justify = Some(justify),
                None => return bad("yes or no"),
            },
            "linear-tables" => match yes_or_no(value) {
                Some(linear) => self.appearance.linear_tables = linear,
                None => return bad("yes or no"),
            },
            "drop-css" => {
                self.appearance.dropped = value
                    .split([',', ';', ' '])
                    .map(|p| p.trim().to_ascii_lowercase())
                    .filter(|p| !p.is_empty())
                    .collect();
            }
            "extra-css" => self.appearance.extra = value.to_owned(),
            "header" => self.header = Some(value.to_owned()),
            "footer" => self.footer = Some(value.to_owned()),
            "toc-1" | "toc-2" | "toc-3" => {
                let level = usize::from(name.as_bytes()[4] - b'0');
                if self.titles.set_level(level, value).is_none() {
                    return bad("CSS selectors");
                }
            }
            "break-before" => {
                if self.titles.set_breaks(value).is_none() {
                    return bad("CSS selectors");
                }
            }
            "punctuation" => match value.trim().to_ascii_lowercase().as_str() {
                "typographic" | "smart" => self.punctuation = crate::book::Punctuation::Typographic,
                "plain" | "straight" => self.punctuation = crate::book::Punctuation::Plain,
                "kept" | "keep" | "" => self.punctuation = crate::book::Punctuation::Kept,
                _ => return bad("typographic or plain"),
            },
            "epub-version" => match value.trim() {
                "2" | "2.0" | "2.0.1" => self.epub_2 = true,
                "3" | "3.0" | "3.2" | "3.3" | "" => self.epub_2 = false,
                _ => return bad("2 or 3"),
            },
            "polish" => match yes_or_no(value) {
                Some(polish) => self.polish = polish,
                None => return bad("yes or no"),
            },
            "jacket" => match yes_or_no(value) {
                Some(jacket) => self.jacket = jacket,
                None => return bad("yes or no"),
            },
            "draw-cover" => match yes_or_no(value) {
                Some(draw) => self.no_drawn_cover = !draw,
                None => return bad("yes or no"),
            },
            "grey" => match yes_or_no(value) {
                Some(grey) => self.grey = grey,
                None => return bad("yes or no"),
            },
            "page" => match page(value) {
                Some((width, height)) => (self.paper.width, self.paper.height) = (width, height),
                None => return bad("a page size"),
            },
            "font-size" => match length(value).filter(|n| (4.0..=72.0).contains(n)) {
                Some(size) => self.paper.font_size = size,
                None => return bad("a font size from 4 to 72"),
            },
            "margin" => match margins(value) {
                Some(margins) => self.paper.margins = margins,
                None => return bad("a margin"),
            },
            "pages" => match value.trim().parse::<u32>() {
                Ok(n) => self.page_count = Some(n).filter(|n| *n > 0),
                Err(_) => return bad("a number of pages"),
            },
            _ => return Err(BadChoice(format!("there is no choice named {name:?}"))),
        }
        Ok(())
    }
}

fn yes_or_no(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "on" | "1" => Some(true),
        "no" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// A length with its unit, in points.
fn length(text: &str) -> Option<f32> {
    let text = text.trim();
    let split = text.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(text.len());
    let unit = match &text[split..] {
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        "in" => 72.0,
        "pt" | "" => 1.0,
        _ => return None,
    };
    text[..split].trim().parse::<f32>().ok().map(|n| n * unit).filter(|n| (0.0..=14_400.0).contains(n))
}

fn page(text: &str) -> Option<(f32, f32)> {
    let text = text.trim().to_ascii_lowercase();
    let (width, height) = match text.as_str() {
        "a4" => (595.28, 841.89),
        "a5" => (419.53, 595.28),
        "a6" => (297.64, 419.53),
        "b5" => (498.9, 708.66),
        "letter" => (612.0, 792.0),
        "legal" => (612.0, 1008.0),
        _ => {
            let (width, height) = text.split_once('x')?;
            let unit = &height[height.find(|c: char| c.is_ascii_alphabetic())?..];
            let has_unit = width.ends_with(|c: char| c.is_ascii_alphabetic());
            let width = if has_unit { width.to_owned() } else { format!("{width}{unit}") };
            (length(&width)?, length(height)?)
        }
    };
    (width >= 72.0 && height >= 72.0).then_some((width, height))
}

fn margins(text: &str) -> Option<[f32; 4]> {
    let sides: Vec<f32> = text.split(',').map(length).collect::<Option<_>>()?;
    match sides[..] {
        [all] => Some([all; 4]),
        [top, right, bottom, left] => Some([top, right, bottom, left]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_page_sizes() {
        assert_eq!(page("A5"), Some((419.53, 595.28)));
        assert_eq!(page("6x9in"), Some((432.0, 648.0)));
        assert_eq!(page("432ptx9in"), Some((432.0, 648.0)));
        assert_eq!(page("0x9in"), None);
        assert_eq!(page("6x9"), None);
        assert_eq!(page("big"), None);
    }

    #[test]
    fn reads_margins() {
        assert_eq!(margins("1in"), Some([72.0; 4]));
        assert_eq!(margins("1in,2in,3in,4in"), Some([72.0, 144.0, 216.0, 288.0]));
        assert_eq!(margins("1in,2in"), None);
        assert_eq!(margins("-3mm"), None);
    }

    #[test]
    fn every_choice_is_known() {
        for choice in CHOICES {
            let sample = match choice.value {
                "N" => "12",
                "SIZE" => "a5",
                "DEVICE" => "kobo",
                "yes|no" => "yes",
                "3|2" => "2",
                "typographic|plain" => "plain",
                "indent|space" => "space",
                "LIST" => "color",
                "PERCENT" => "120",
                "RATIO" => "1.5",
                "CSS" => "p{}",
                "SELECTORS" => "h1, p.chapter",
                _ => "x",
            };
            let mut options = Options::default();
            assert_eq!(options.set(choice.name, sample), Ok(()), "{}", choice.name);
        }
        assert!(Options::default().set("colour", "red").is_err());
        assert!(Options::default().set("profile", "toaster").is_err());
    }
}
