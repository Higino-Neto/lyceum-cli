//! Drawings of old Office files: records in records, with pictures apart
//! from the shapes that show them.
use super::cfb::{u16_at, u32_at};
use super::{places, wide, Places};
use rustc_hash::FxHashMap;
use std::ops::Range;

#[derive(Clone, Default)]
pub(super) struct Picture {
    pub data: Vec<u8>,
    pub alt: String,
    /// In twips; zero when nothing says it.
    pub width: i64,
}

struct Shape {
    /// The number of its picture in the list, from 1.
    picture: Option<usize>,
    alt: String,
}

#[derive(Default)]
pub(super) struct Drawings {
    /// Anchors: letter, shape, width.
    anchors: Vec<(usize, u32, i64)>,
    pictures: Vec<Vec<u8>>,
    shapes: FxHashMap<u32, Shape>,
    /// Shapes of each group, by the shape that stands for it.
    groups: FxHashMap<u32, Vec<u32>>,
    words: Places,
}

/// Records: number, kind and what is in each.
fn records(mut data: &[u8]) -> impl Iterator<Item = (u16, u16, &[u8])> {
    std::iter::from_fn(move || {
        let (head, kind, length) = (u16_at(data, 0)?, u16_at(data, 2)?, u32_at(data, 4)? as usize);
        let end = data.len().min(length.saturating_add(8));
        let inside = &data[8..end];
        data = &data[end..];
        Some((head >> 4, kind, inside))
    })
}

const GROUP: u16 = 0xf003;
const SHAPE: u16 = 0xf004;

/// The file in a record of a picture.
fn file(number: u16, kind: u16, data: &[u8]) -> Option<Vec<u8>> {
    // One or two names of 16 bytes come before; the number says which.
    let names = if number & 1 == 1 { 32 } else { 16 };
    match kind {
        // Drawings of Windows and of the Mac: nothing here shows them.
        0xf01a..=0xf01c => Some(data.get(names + 34..)?.to_vec()),
        0xf01d | 0xf01e | 0xf029 | 0xf02a => Some(data.get(names + 1..)?.to_vec()),
        0xf01f => {
            // A bitmap without the header of its file.
            let inside = data.get(names + 1..)?;
            let (head, depth) = (u32_at(inside, 0)?, u16_at(inside, 14)?);
            let colors = match u32_at(inside, 32)? {
                0 if depth <= 8 => 1 << depth,
                n => n.min(256),
            };
            let mut out = b"BM".to_vec();
            for n in [inside.len() as u32 + 14, 0, head.saturating_add(14 + 4 * colors)] {
                out.extend(n.to_le_bytes());
            }
            out.extend_from_slice(inside);
            Some(out)
        }
        _ => None,
    }
}

/// An entry of the list of pictures; `far` holds those kept elsewhere.
fn listed(entry: &[u8], far: &[u8]) -> Option<Vec<u8>> {
    let name = usize::from(*entry.get(33)?);
    let near = entry.get(36 + name..)?;
    let held = |data| records(data).next().and_then(|(n, kind, data)| file(n, kind, data));
    held(near).or_else(|| held(far.get(u32_at(entry, 28)? as usize..)?))
}

fn shape(data: &[u8]) -> (u32, Shape) {
    let mut number = 0;
    let mut shape = Shape { picture: None, alt: String::new() };
    for (count, kind, data) in records(data) {
        match kind {
            0xf00a => number = u32_at(data, 0).unwrap_or(0),
            0xf00b => {
                let mut long = 6 * usize::from(count);
                for n in 0..usize::from(count) {
                    let (Some(what), Some(value)) = (u16_at(data, 6 * n), u32_at(data, 6 * n + 2)) else {
                        break;
                    };
                    let value = value as usize;
                    match what & 0x3fff {
                        0x104 => shape.picture = Some(value),
                        0x381 if what & 0x8000 != 0 => {
                            let text = data.get(long..long.saturating_add(value)).unwrap_or_default();
                            shape.alt = wide(text).trim_end_matches('\0').to_owned();
                        }
                        _ => {}
                    }
                    if what & 0x8000 != 0 {
                        long = long.saturating_add(value);
                    }
                }
            }
            _ => {}
        }
    }
    (number, shape)
}

impl Drawings {
    pub fn read(drawings: &[u8], anchors: &[u8], main: &[u8]) -> Self {
        let mut all = Drawings::default();
        let (letters, sizes) = places(anchors, 26);
        for (at, size) in letters.into_iter().zip(sizes.as_chunks::<26>().0.iter()) {
            let edge = |at| u32_at(size, at).unwrap_or(0) as i32;
            all.anchors.push((at, u32_at(size, 0).unwrap_or(0), i64::from(edge(12)) - i64::from(edge(4))));
        }
        let Some((_, 0xf000, list)) = records(drawings).next() else { return all };
        for (_, _, entries) in records(list).filter(|r| r.1 == 0xf001) {
            all.pictures = records(entries)
                .map(|(number, kind, data)| {
                    let picture = if kind == 0xf007 { listed(data, main) } else { file(number, kind, data) };
                    picture.unwrap_or_default()
                })
                .collect();
        }
        // The drawings of the text and of the headers, each after a byte.
        let mut rest = drawings.get(8 + list.len()..).unwrap_or_default();
        while let Some((_, _, drawing)) = rest.get(1..).and_then(|r| records(r).next()) {
            for (_, _, group) in records(drawing).filter(|r| r.1 == GROUP) {
                all.group(group, 0);
            }
            rest = rest.get(9 + drawing.len()..).unwrap_or_default();
        }
        all
    }

    /// Reads the shapes of a group; returns them, the one that stands for
    /// the group first.
    fn group(&mut self, data: &[u8], depth: usize) -> Vec<u32> {
        let mut own = Vec::new();
        for (_, kind, inside) in records(data) {
            if kind == SHAPE {
                let (number, shape) = shape(inside);
                self.shapes.insert(number, shape);
                own.push(number);
            } else if kind == GROUP && depth < 16 {
                let inner = self.group(inside, depth + 1);
                if let Some(first) = inner.first() {
                    self.groups.insert(*first, inner.clone());
                }
                own.extend(inner);
            }
        }
        own
    }

    /// Takes the text boxes: where each ends, and whose it is.
    pub fn fill(&mut self, start: usize, places: &[usize], boxes: &[u8]) {
        for (range, one) in places.windows(2).zip(boxes.as_chunks::<22>().0.iter()) {
            // The box is one paragraph longer than its text.
            let words = start + range[0]..start + range[1];
            self.words.insert(u32_at(one, 14).unwrap_or(0), words);
        }
    }

    pub fn at(&self, letter: usize) -> Vec<(u32, i64)> {
        let Some((_, number, width)) = self.anchors.iter().find(|a| a.0 == letter) else { return Vec::new() };
        match self.groups.get(number) {
            // How wide each is in its group is not worth knowing.
            Some(group) => group.iter().map(|n| (*n, 0)).collect(),
            None => vec![(*number, *width)],
        }
    }

    pub fn picture(&self, (number, width): (u32, i64)) -> Option<Picture> {
        let shape = self.shapes.get(&number)?;
        let data = self.pictures.get(shape.picture?.checked_sub(1)?)?.clone();
        Some(Picture { data, alt: shape.alt.clone(), width })
    }

    /// The words in a shape, once.
    pub fn words(&mut self, (number, _): (u32, i64)) -> Option<Range<usize>> {
        self.words.remove(&number)
    }
}

/// A picture in the line, from the stream that holds them.
pub(super) fn inline(data: &[u8], at: usize) -> Option<Picture> {
    let whole = data.get(at..at.checked_add(u32_at(data, at)? as usize)?.min(data.len()))?;
    let mut start = usize::from(u16_at(whole, 4)?);
    // The name of the file it came from.
    if u16_at(whole, 6)? == 102 {
        start += 1 + usize::from(*whole.get(start)?);
    }
    let width = i64::from(u16_at(whole, 28)?) * i64::from(u16_at(whole, 32)?) / 1000;
    let mut picture = Picture { width, ..Picture::default() };
    for (number, kind, inside) in records(whole.get(start..)?) {
        match kind {
            SHAPE => picture.alt = shape(inside).1.alt,
            0xf007 => picture.data = listed(inside, &[]).unwrap_or_default(),
            _ => picture.data = file(number, kind, inside).unwrap_or(picture.data),
        }
    }
    Some(picture).filter(|p| !p.data.is_empty())
}
