//! PDF: fixed pages in, fixed pages out.
mod read;
mod write;

pub(crate) use read::{drawn_pages, read};
pub(crate) use write::write;
