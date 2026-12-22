//! The model every reader produces and every writer consumes.
//!
//! It is the web's own vocabulary (elements, classes, stylesheets) already
//! parsed, limited to what a book uses, plus what HTML does not say: contents,
//! printed pages, metadata.
//!
//! Writers may rely on these rules, which `Book::link` establishes:
//! - references inside the book are written `/path/of/file#id`, and both the
//!   file and the id exist; any other reference is a full URL, or a `#id` that
//!   stays within one SVG drawing;
//! - stylesheets refer to files that exist, relative to themselves;
//! - ids are unique within a chapter;
//! - paths are unique even for file systems that ignore case.
mod appearance;
pub(crate) mod build;
mod cover;
mod dom;
mod formulas;
mod jacket;
mod language;
mod links;
pub(crate) mod metadata;
pub(crate) mod pack;
mod polish;
mod split;
mod start;
mod typography;

pub use crate::util::input::Blob;
pub use appearance::{Appearance, Paragraphs};
pub(crate) use dom::{is_block, Attribute, Span};
pub use dom::{Document, Element, Namespace, Node, Text};
pub use metadata::{Contributor, Direction, Identifier, Metadata, Series};
pub use split::Titles;
pub(crate) use split::{Contents, LARGEST_CHAPTER};
pub use typography::Punctuation;

/// A whole book in memory.
#[derive(Default)]
pub struct Book {
    pub metadata: Metadata,
    pub chapters: Vec<Chapter>,
    /// Stylesheets, pictures, fonts and other files.
    pub resources: Vec<Resource>,
    pub toc: Vec<TocEntry>,
    /// Pages of the printed edition, in order.
    pub pages: Vec<PageMark>,
    /// Path of the cover picture.
    pub cover: Option<String>,
    /// Where the text itself starts, past cover, title page and contents,
    /// as `/path#id`, when the book says.
    pub start: Option<String>,
}

/// One content file.
pub struct Chapter {
    pub path: String,
    pub title: String,
    /// Off the main reading order, like a file of notes.
    pub auxiliary: bool,
    /// Size of a fixed-layout page, as in `<meta name="viewport">`.
    pub viewport: Option<String>,
    /// EPUB layout properties of this chapter alone, like `page-spread-left`.
    pub layout: Vec<String>,
    /// In cascade order.
    pub styles: Vec<Style>,
    /// `<html>` holding one `<body>`.
    pub document: Document,
}

#[derive(Clone)]
pub enum Style {
    /// Path of a stylesheet in the resources.
    File(String),
    Embedded(String),
}

pub struct Resource {
    pub path: String,
    pub media_type: String,
    pub data: Blob,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TocEntry {
    pub title: String,
    /// Reference to the place, like any other inside the book.
    pub href: String,
    /// 1 for the top; never more than one below the entry before.
    pub level: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageMark {
    pub label: String,
    pub href: String,
}

impl Resource {
    pub fn is_stylesheet(&self) -> bool {
        self.media_type == "text/css"
    }

    pub fn is_image(&self) -> bool {
        self.media_type.starts_with("image/")
    }

    pub fn is_font(&self) -> bool {
        self.media_type.starts_with("font/")
    }
}

/// Splits a reference inside the book into path and id; `None` for a URL.
pub fn split_reference(href: &str) -> Option<(&str, &str)> {
    let inside = href.strip_prefix('/')?;
    Some(inside.split_once('#').unwrap_or((inside, "")))
}
