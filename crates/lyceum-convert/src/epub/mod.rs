//! EPUB 2 and 3 in, EPUB 3 or 2 out.
mod fonts;
mod kobo;
mod navigation;
mod old;
mod package;
mod read;
mod write;

pub(crate) use old::write as write_old;
pub(crate) use read::{read, read_archive};
pub(crate) use write::{metadata_opf, write, Flavour};

use crate::util::path;

/// Reference to a place, in the form [`Book::link`](crate::book::Book) resolves.
fn reference(from: &str, href: &str) -> String {
    let (file, id) = path::resolve(from, href);
    format!("/{}#{}", path::encode(&file), path::encode(&id))
}

/// Metadata and cover path of a lone OPF file, as other formats carry one.
pub(crate) fn opf_facts(xml: &str, path: &str) -> Option<(crate::book::Metadata, Option<String>)> {
    let package = package::parse(xml, path).ok()?;
    Some((package.metadata, package.cover))
}
