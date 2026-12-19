//! Where everything is in the text: a Kindle book is one long text, with each
//! chapter cut into a skeleton (what is around the body) and fragments.
use super::base32;
use super::chapter::Written;
use super::index::{self, Entry, Strings};
use crate::book::split_reference;
use crate::error::Error;
use crate::util::text::markup_piece_end;
use rustc_hash::FxHashMap;

const FRAGMENT: usize = 8192;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Place {
    pub fragment: u32,
    /// Inside the fragment.
    pub offset: u32,
    /// Inside the book, with the fragments put in their skeletons.
    pub position: u32,
    /// Inside the text as it is stored.
    pub stored: u32,
}

struct ChapterLayout<'a> {
    /// Where the chapter starts.
    start: usize,
    /// Where the body goes inside the skeleton.
    insert: usize,
    skeleton: usize,
    first_fragment: usize,
    /// Where each fragment starts in the body, and where the last one ends.
    cuts: Vec<usize>,
    anchors: FxHashMap<&'a str, usize>,
}

pub(super) struct Layout<'a> {
    chapters: Vec<ChapterLayout<'a>>,
    by_path: FxHashMap<&'a str, usize>,
    pub length: usize,
}

impl<'a> Layout<'a> {
    pub fn new(written: &[Written<'a>]) -> Result<Self, Error> {
        let mut chapters: Vec<ChapterLayout> = Vec::with_capacity(written.len());
        let (mut start, mut first_fragment) = (0, 0);
        for chapter in written {
            let mut cuts = vec![0];
            let mut at = 0;
            while at < chapter.body.len() {
                at = markup_piece_end(&chapter.body, at, FRAGMENT);
                cuts.push(at);
            }
            let layout = ChapterLayout {
                start,
                insert: chapter.insert,
                skeleton: chapter.skeleton.len(),
                first_fragment,
                cuts,
                anchors: chapter.anchors.iter().copied().collect(),
            };
            start += chapter.skeleton.len() + chapter.body.len();
            first_fragment += layout.cuts.len() - 1;
            chapters.push(layout);
        }
        // Links have four base 32 digits for the fragment.
        if start > u32::MAX as usize || first_fragment >= 1 << 20 {
            return Err(Error::TooLarge("the text does not fit in this format"));
        }
        let by_path = written.iter().enumerate().map(|(i, w)| (w.path, i)).collect();
        Ok(Layout { chapters, by_path, length: start })
    }

    /// The place of an offset in the body of a chapter.
    pub fn at(&self, chapter: usize, offset: usize) -> Place {
        let c = &self.chapters[chapter];
        let cut = c.cuts[..c.cuts.len() - 1].partition_point(|&cut| cut <= offset) - 1;
        Place {
            fragment: (c.first_fragment + cut) as u32,
            offset: (offset - c.cuts[cut]) as u32,
            position: (c.start + c.insert + offset) as u32,
            stored: (c.start + c.skeleton + offset) as u32,
        }
    }

    /// The place a reference of the model leads to.
    pub fn find(&self, reference: &str) -> Option<Place> {
        let (path, id) = split_reference(reference)?;
        let chapter = *self.by_path.get(path)?;
        Some(self.at(chapter, self.chapters[chapter].anchors.get(id).copied().unwrap_or(0)))
    }

    pub fn fragment_index(&self, first_aids: &[u32]) -> Vec<Vec<u8>> {
        let mut selectors = Strings::default();
        let mut entries = Vec::new();
        for (number, (c, &aid)) in self.chapters.iter().zip(first_aids).enumerate() {
            let selector = selectors.add(&format!("P-//*[@aid='{}']", base32(aid, 1)));
            for cut in c.cuts.windows(2) {
                let values = vec![
                    selector,
                    number as u32,
                    entries.len() as u32,
                    cut[0] as u32,
                    (cut[1] - cut[0]) as u32,
                ];
                entries.push(Entry {
                    label: format!("{:010}", c.start + c.insert + cut[0]),
                    control: 0b1111,
                    values,
                });
            }
        }
        let selectors = selectors.into_records();
        let mut records =
            index::write(&[[2, 1, 1], [3, 1, 2], [4, 1, 4], [6, 2, 8]], &entries, selectors.len());
        records.extend(selectors);
        records
    }

    pub fn skeleton_index(&self) -> Vec<Vec<u8>> {
        let entry = |(number, c): (usize, &ChapterLayout)| {
            let (count, start, length) = (c.cuts.len() as u32 - 1, c.start as u32, c.skeleton as u32);
            let values = vec![count, count, start, length, start, length];
            Entry { label: format!("SKEL{number:010}"), control: 0b1010, values }
        };
        let entries: Vec<Entry> = self.chapters.iter().enumerate().map(entry).collect();
        index::write(&[[1, 1, 3], [6, 2, 12]], &entries, 0)
    }
}
