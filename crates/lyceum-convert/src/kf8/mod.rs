//! KF8, the format inside AZW3 files.
//!
//! The text of the book is one long string in 4 KB records: the chapters
//! first, then each stylesheet and drawing ("flows"). Indexes say where the
//! pieces are; links are positions in them. Chapters are written in parallel
//! with blanks for positions, which are filled in once all are known.
mod chapter;
mod contents;
mod css;
pub(crate) mod header;
mod index;
mod layout;
pub(crate) mod mobi6;
mod pages;
pub(crate) mod palmdoc;
mod resources;

use crate::book::{Book, Chapter};
use crate::error::Error;
use crate::report::Warning;
use crate::{Finished, Options};
use chapter::{Lost, Written};
use contents::{Contents, Item};
use header::Piece;
use layout::{Layout, Place};
pub(crate) use pages::usual_count;
use palmdoc::{Compressor, RECORD};
use rayon::prelude::*;
use std::ops::Range;

pub(crate) fn write(book: &Book, options: &Options, out: &mut dyn std::io::Write) -> Result<Finished, Error> {
    let metadata = &book.metadata;
    let mut warnings = Vec::new();
    // Off the main order, yet links lead there: they go at the end.
    let mut chapters: Vec<&Chapter> = book.chapters.iter().collect();
    chapters.sort_by_key(|c| c.auxiliary);
    if chapters.is_empty() {
        return Err(Error::Damaged("the book has no content"));
    }

    let resources = resources::collect(book, &mut warnings);
    let styles = css::Styles::new(book, &resources.embeds);
    let flows = styles.flows(&chapters);
    let first_aids: Vec<u32> = chapters
        .iter()
        .scan(0, |next, c| Some(std::mem::replace(next, *next + chapter::count_aids(c))))
        .collect();
    let mut written: Vec<Written> = chapters
        .par_iter()
        .enumerate()
        .map(|(i, c)| chapter::write(c, &flows.used[i], metadata.language(), first_aids[i], &styles))
        .collect();

    let layout = Layout::new(&written)?;
    let pages = pages::number(&book.pages, &written, &layout, options.page_count, metadata.language());
    let drawings = fill_blanks(&mut written, &layout, flows.sheets.len() + 1);
    let item = |entry: &crate::book::TocEntry| Item {
        title: entry.title.clone(),
        depth: entry.level.max(1) - 1,
        place: layout.find(&entry.href).unwrap_or(Place::default()),
    };
    let contents = Contents::new(book.toc.iter().map(item).collect(), layout.length as u32);
    // Pages of a fixed size stay so; the size of the first is the book's.
    let resolution = metadata
        .fixed_layout
        .then(|| {
            book.chapters
                .iter()
                .map(|c| c.viewport.as_deref().and_then(viewport_size))
                .collect::<Option<Vec<_>>>()
        })
        .flatten()
        .and_then(|sizes| sizes.first().copied());
    report_losses(&written, metadata.fixed_layout && resolution.is_none(), &mut warnings);

    // The text, and where each flow ends.
    let mut text = Vec::with_capacity(layout.length + flows.sheets.iter().map(String::len).sum::<usize>());
    for chapter in written {
        text.extend_from_slice(&chapter.skeleton);
        text.extend_from_slice(&chapter.body);
    }
    let mut ends = vec![text.len()];
    for flow in flows.sheets.iter().map(String::as_bytes).chain(drawings.iter().map(Vec::as_slice)) {
        text.extend_from_slice(flow);
        ends.push(text.len());
    }
    if text.len() > u32::MAX as usize {
        return Err(Error::TooLarge("the text does not fit in this format"));
    }
    let text_records = compress(&text, &contents)?;

    let fragments = layout.fragment_index(&first_aids);
    let skeletons = layout.skeleton_index();
    let contents = contents.index();
    // The records after the text start at a multiple of four bytes.
    let padding = vec![0; text_records.iter().map(Vec::len).sum::<usize>().wrapping_neg() % 4];
    let padding = Some(padding).filter(|p| !p.is_empty());
    let fragments_at = 1 + text_records.len() + padding.is_some() as usize;
    let skeletons_at = fragments_at + fragments.len();
    let contents_at = skeletons_at + skeletons.len();
    let resources_at = contents_at + contents.len();
    let map = header::Map {
        text_length: text.len() as u32,
        text_records: text_records.len(),
        fragments: fragments_at,
        skeletons: skeletons_at,
        contents: contents_at,
        resources: (!resources.records.is_empty()).then_some(resources_at),
        resource_count: resources.records.len(),
        flows: resources_at + resources.records.len(),
        flow_count: ends.len(),
        cover: resources.cover,
        thumbnail: resources.thumbnail,
        has_fonts: resources.has_fonts,
        vertical: flows.vertical,
        resolution,
    };
    let first = header::first_record(metadata, &map);
    let flow_map = flow_record(&ends);
    let layout_notes = fcis(text.len() as u32);

    let mut records = vec![Piece::Bytes(&first)];
    records.extend(text_records.iter().chain(&padding).map(|r| Piece::Bytes(r)));
    records.extend([&fragments, &skeletons, &contents].into_iter().flatten().map(|r| Piece::Bytes(r)));
    records.extend(resources.records.iter().map(Piece::File));
    records.extend([&flow_map[..], DATP, FLIS, &layout_notes, END].map(Piece::Bytes));
    let (name, id) = (header::file_name(metadata), header::book_id(metadata));
    header::database(b"BOOKMOBI", &name, id, options.timestamp, &records, out)?;
    let mut sidecars = Vec::new();
    if !pages.is_empty() {
        sidecars.push(("apnx", pages::apnx(&pages, &header::asin(metadata), &name, id)));
    }
    Ok(Finished { sidecars, warnings })
}

/// Fills in the links and gives numbers to the drawings, which it returns.
fn fill_blanks(written: &mut [Written], layout: &Layout, first_flow: usize) -> Vec<Vec<u8>> {
    written.par_iter_mut().for_each(|chapter| {
        for (at, reference) in std::mem::take(&mut chapter.links) {
            let place = layout.find(reference).unwrap_or_default();
            chapter.fill(at, &format!("{}:off:{}", base32(place.fragment, 4), base32(place.offset, 10)));
        }
    });
    let mut drawings = Vec::new();
    for chapter in written {
        for (at, drawing) in std::mem::take(&mut chapter.drawings) {
            chapter.fill(at, &base32((first_flow + drawings.len()) as u32, 4));
            drawings.push(drawing);
        }
    }
    drawings
}

/// Width and height of `width=W, height=H`.
fn viewport_size(viewport: &str) -> Option<(u32, u32)> {
    let mut size = (None, None);
    for part in viewport.split([',', ';']) {
        let (name, value) = part.split_once('=')?;
        let value = value.trim().trim_end_matches("px").parse().ok();
        match name.trim() {
            "width" => size.0 = value,
            "height" => size.1 = value,
            _ => {}
        }
    }
    Some((size.0?, size.1?))
}

fn report_losses(written: &[Written], fixed_layout: bool, warnings: &mut Vec<Warning>) {
    let mut lost = Lost::default();
    written.iter().for_each(|w| lost += w.lost);
    if fixed_layout {
        warnings.push(Warning::LostFixedLayout);
    }
    let removed =
        [("audio and video", lost.media), ("pictures embedded in the text", lost.embedded_pictures)];
    for (what, count) in removed.into_iter().filter(|r| r.1 > 0) {
        warnings.push(Warning::Removed { what: what.into(), count });
    }
    if lost.formulas > 0 {
        warnings.push(Warning::Unsupported { what: "MathML formulas".into(), count: lost.formulas });
    }
}

/// Text records of exactly 4 KB each, as a Kindle finds places by division: a
/// shorter one moves all that follows, and the ends of tags show as text. A
/// character cut in two is completed after the record.
fn compress(text: &[u8], contents: &Contents) -> Result<Vec<Vec<u8>>, Error> {
    let ranges: Vec<Range<usize>> =
        (0..text.len()).step_by(RECORD).map(|start| start..(start + RECORD).min(text.len())).collect();
    let trails = contents.trails(&ranges);
    ranges
        .into_par_iter()
        .zip(&trails)
        .map_init(Compressor::new, |compressor, (range, trail)| {
            let end = range.end;
            let input = &text[range];
            let mut out = Vec::with_capacity(input.len());
            compressor.compress(input, &mut out);
            if !palmdoc::verify(&out, input) {
                return Err(Error::Internal("a text record does not decompress"));
            }
            let rest = text[end..].iter().take_while(|b| **b & 0xc0 == 0x80).count().min(3);
            out.extend_from_slice(&text[end..end + rest]);
            out.push(rest as u8);
            out.extend_from_slice(trail);
            // The size counts itself.
            let size = trail.len() + 1;
            if size < 0x80 {
                out.push(size as u8 | 0x80);
            } else {
                out.extend_from_slice(&[((size + 1) >> 7) as u8 | 0x80, (size + 1) as u8 & 0x7f]);
            }
            Ok(out)
        })
        .collect()
}

/// Where each flow starts and ends.
fn flow_record(ends: &[usize]) -> Vec<u8> {
    let mut out = b"FDST".to_vec();
    let mut add = |value: usize| out.extend_from_slice(&(value as u32).to_be_bytes());
    add(12);
    add(ends.len());
    let mut start = 0;
    for &end in ends {
        add(start);
        add(end);
        start = end;
    }
    out
}

const DATP: &[u8] = b"DATP\0\0\0\x0d\x01\x04\0\x04\x02\0\0\x06\x19\0\0\0\0\0\0\x01\x6d\x02\x46\x02\x66\0\0\0";
const FLIS: &[u8] =
    b"FLIS\0\0\0\x08\0\x41\0\0\0\0\0\0\xff\xff\xff\xff\0\x01\0\x03\0\0\0\x03\0\0\0\x01\xff\xff\xff\xff";
const END: &[u8] = b"\xe9\x8e\x0d\x0a";

fn fcis(text_length: u32) -> Vec<u8> {
    let mut out = b"FCIS".to_vec();
    for value in [20, 16, 2, 0, text_length, 0, 40, 0, 40, 8, 0x10001, 0] {
        out.extend_from_slice(&u32::to_be_bytes(value));
    }
    out
}

/// A number in base 32 with at least `width` digits.
fn base32(mut value: u32, width: usize) -> String {
    let mut digits = Vec::with_capacity(width.max(7));
    while value > 0 || digits.len() < width {
        digits.push(b"0123456789ABCDEFGHIJKLMNOPQRSTUV"[value as usize % 32] as char);
        value /= 32;
    }
    digits.iter().rev().collect()
}

/// The same number for the same text (FNV-1a).
fn id_of(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| (hash ^ byte as u32).wrapping_mul(0x0100_0193))
}
