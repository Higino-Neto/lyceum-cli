//! Why a conversion could not be done.
use crate::format::Format;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The bytes are not a format this library reads.
    UnknownFormat,
    /// The format is known, but cannot be read or cannot be written.
    Unsupported { format: Format, writing: bool },
    /// The file is broken beyond repair.
    Damaged(&'static str),
    /// The content is encrypted.
    Protected,
    /// The book has nothing the output format can hold.
    Unfit(&'static str),
    /// The file asks for a password.
    Locked,
    /// A limit of this library or of the output format.
    TooLarge(&'static str),
    /// The new book could not be written.
    Output(String),
    /// A bug: the output did not pass its own check.
    Internal(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::UnknownFormat => f.write_str("this is not a file format that can be read"),
            Error::Unsupported { format, writing: false } => write!(f, "reading {format} is not supported"),
            Error::Unsupported { format, writing: true } => write!(f, "writing {format} is not supported"),
            Error::Damaged(what) => write!(f, "damaged file: {what}"),
            Error::Protected => f.write_str("the book is protected (DRM) and cannot be converted"),
            Error::Unfit(what) => f.write_str(what),
            Error::Locked => f.write_str("the file is locked with a password"),
            Error::TooLarge(what) => write!(f, "too large: {what}"),
            Error::Output(what) => f.write_str(what),
            Error::Internal(what) => write!(f, "internal error: {what}"),
        }
    }
}

impl Error {
    pub(crate) fn output(error: std::io::Error) -> Self {
        Error::Output(error.to_string())
    }
}

impl std::error::Error for Error {}
