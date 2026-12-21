//! What a conversion could not carry over. Nothing is lost without a line here.
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Warning {
    /// A file the book lists is not in it.
    MissingFile { path: String },
    /// A file is there, but some of its bytes are wrong.
    DamagedFile { path: String },
    /// The markup was broken and was read the way browsers do.
    RepairedMarkup { path: String },
    /// Content that has no place in a book, or in the output format.
    Removed { what: String, count: usize },
    /// Links to nowhere became plain text.
    BrokenLinks { count: usize },
    /// Pictures and sounds that are not in the book gave way to their description.
    MissingMedia { count: usize },
    /// A picture could not be converted; its description took its place.
    UnreadableImage { path: String },
    /// Content that is there, but that the output format may not show well.
    Unsupported { what: String, count: usize },
    /// The book does not say its language; this one was recognised, if any.
    GuessedLanguage { language: Option<String> },
    /// Pages with a fixed layout became flowing text.
    LostFixedLayout,
    /// Pages that could not be read at all.
    DamagedPages { count: usize },
    /// Scanned pages, or pages whose letters have no known meaning, kept as pictures.
    PagesAsPictures { count: usize },
    /// The text of these pages was recognised by a scanning program, errors included.
    RecognisedText { pages: usize },
    /// Letters the file does not identify, shown as a replacement sign.
    UnknownLetters { count: usize },
    /// Not a loss: what polishing changed.
    Polished { what: String, count: usize },
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Warning::MissingFile { path } => write!(f, "{path} is listed but missing"),
            Warning::DamagedFile { path } => write!(f, "{path} is damaged"),
            Warning::RepairedMarkup { path } => write!(f, "{path} has broken markup, repaired"),
            Warning::Removed { what, count } => write!(f, "{what} removed ({count})"),
            Warning::BrokenLinks { count } => write!(f, "{count} links lead nowhere and became text"),
            Warning::MissingMedia { count } => write!(f, "{count} pictures or sounds are not in the book"),
            Warning::UnreadableImage { path } => write!(f, "{path} is not a readable picture"),
            Warning::Unsupported { what, count } => write!(f, "{what} may not show well ({count})"),
            Warning::GuessedLanguage { language: Some(l) } => {
                write!(f, "no declared language, recognised as {l}")
            }
            Warning::GuessedLanguage { language: None } => f.write_str("no declared language"),
            Warning::DamagedPages { count } => write!(f, "{count} pages are damaged and were left out"),
            Warning::PagesAsPictures { count } => {
                write!(f, "{count} pages have no readable text and became pictures")
            }
            Warning::RecognisedText { pages } => {
                write!(f, "the text of {pages} scanned pages was recognised by a program and may have errors")
            }
            Warning::UnknownLetters { count } => write!(f, "{count} letters are not identified in the file"),
            Warning::Polished { what, count } => write!(f, "{what}: {count}"),
            Warning::LostFixedLayout => f.write_str("fixed-layout pages became flowing text"),
        }
    }
}
