//! EPUB 2 and 3 in, EPUB 3 out.
mod fonts;
mod navigation;
mod package;
mod read;
mod write;

pub(crate) use read::read;
pub(crate) use write::write;

use crate::util::path;

/// Reference to a place, in the form [`Book::link`](crate::book::Book) resolves.
fn reference(from: &str, href: &str) -> String {
    let (file, id) = path::resolve(from, href);
    format!("/{}#{}", path::encode(&file), path::encode(&id))
}
