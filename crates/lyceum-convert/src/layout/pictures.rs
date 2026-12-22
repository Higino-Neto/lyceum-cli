//! Sizes of the pictures of a book, read once from their headers.
use super::tree::Source;
use crate::book::Book;
use crate::images;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

pub(crate) struct Pictures {
    files: FxHashMap<String, (f32, f32)>,
}

impl Pictures {
    pub fn new(book: &Book) -> Self {
        let read = |r: &crate::book::Resource| {
            if !r.is_image() {
                return None;
            }
            let (width, height) = images::dimensions(&r.data.bytes(), &r.media_type)?;
            Some((r.path.clone(), (width * 0.75, height * 0.75)))
        };
        Pictures { files: book.resources.par_iter().filter_map(read).collect() }
    }

    /// Width and height in points, at 96 pixels per inch.
    pub fn size(&self, source: &Source) -> Option<(f32, f32)> {
        match source {
            Source::File(path) => self.files.get(&**path).copied(),
            Source::Drawing(svg) => {
                images::dimensions(svg.as_bytes(), "image/svg+xml").map(|(w, h)| (w * 0.75, h * 0.75))
            }
        }
    }
}
