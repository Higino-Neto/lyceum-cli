//! MOBI 6 out: the older Kindle format, one long HTML 3.2 text without
//! styles, links that count bytes, and pictures by record. For devices from
//! before 2011 and programs that never learned KF8.
use super::contents::{Contents, Item};
use super::header::{self, Extended, Piece as Record};
use super::index::put;
use super::layout::Place;
use super::palmdoc::{self, Compressor, RECORD};
use super::{fcis, END, FLIS};
use crate::book::{Blob, Book};
use crate::docx::made::{Block, Look, Made, Merge, Paragraph, Piece, Table};
use crate::error::Error;
use crate::images;
use crate::util::text::{push_attribute, push_text};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::fmt::Write as _;

const THUMBNAIL: (u32, u32) = (180, 240);

/// What a link leads to.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Target {
    Mark(String),
    Note(usize),
    /// Back from a note to where it was called.
    Call(usize),
}

struct Writer<'m> {
    made: &'m Made,
    out: Vec<u8>,
    places: FxHashMap<Target, usize>,
    /// Blanks of ten digits, and what they are for.
    blanks: Vec<(usize, Target)>,
    counts: Vec<u32>,
    notes: Vec<usize>,
    /// Entries of the contents: title, depth and mark.
    contents: Vec<(String, usize, String)>,
    contents_at: Option<usize>,
    text_at: Option<usize>,
}

impl<'m> Writer<'m> {
    fn new(made: &'m Made) -> Self {
        Writer {
            made,
            out: Vec::with_capacity(1 << 20),
            places: FxHashMap::default(),
            blanks: Vec::new(),
            counts: made.lists.iter().map(|l| l.1.unwrap_or(1)).collect(),
            notes: Vec::new(),
            contents: Vec::new(),
            contents_at: None,
            text_at: None,
        }
    }

    fn raw(&mut self, markup: &str) {
        self.out.extend_from_slice(markup.as_bytes());
    }

    fn blank(&mut self, target: Target) {
        self.raw("filepos=");
        self.blanks.push((self.out.len(), target));
        self.raw("0000000000");
    }

    fn blocks(&mut self, blocks: &[Block]) {
        let mut open: Vec<(usize, &str)> = Vec::new();
        for block in blocks {
            let list = match block {
                Block::Paragraph(p) => p.list.filter(|l| (1..=self.made.lists.len()).contains(&l.0)),
                Block::Table(_) => None,
            };
            let Some((list, level)) = list else {
                self.close(&mut open, 0);
                match block {
                    Block::Paragraph(p) => self.paragraph(p, false),
                    Block::Table(t) => self.table(t),
                }
                continue;
            };
            let depth = usize::from(level) + 1;
            self.close(&mut open, depth);
            if open.len() == depth {
                if open[depth - 1].0 == list {
                    self.raw("</li>");
                } else {
                    self.close(&mut open, depth - 1);
                }
            }
            let kind = self.made.lists[list - 1].0;
            let mut fresh = false;
            while open.len() < depth {
                let own = open.len() + 1 == depth;
                let tag = if own && kind > 0 { "ol" } else { "ul" };
                self.raw(&format!("<{tag}"));
                if let (true, Some(sign)) =
                    (own, [None, None, Some("a"), Some("A"), Some("i"), Some("I")][kind as usize])
                {
                    self.raw(&format!(" type=\"{sign}\""));
                }
                self.raw(if own { ">" } else { "><li>" });
                open.push((if own { list } else { 0 }, tag));
                fresh = true;
            }
            let count = self.counts[list - 1];
            self.counts[list - 1] += 1;
            if fresh && kind > 0 && count != 1 {
                self.raw(&format!("<li value=\"{count}\">"));
            } else {
                self.raw("<li>");
            }
            if let Block::Paragraph(p) = block {
                self.marks(p);
                self.pieces(&p.pieces, false);
            }
        }
        self.close(&mut open, 0);
    }

    fn close(&mut self, open: &mut Vec<(usize, &str)>, depth: usize) {
        while open.len() > depth {
            if let Some((_, tag)) = open.pop() {
                self.raw(&format!("</li></{tag}>"));
            }
        }
    }

    /// Marks before any text belong to the tag that opens.
    fn marks(&mut self, p: &Paragraph) {
        for piece in p.pieces.iter().take_while(|p| matches!(p, Piece::Mark(_))) {
            if let Piece::Mark(name) = piece {
                self.places.insert(Target::Mark(name.clone()), self.out.len());
            }
        }
    }

    fn paragraph(&mut self, p: &Paragraph, cell: bool) {
        if p.shape.page_break && !cell {
            self.raw("<mbp:pagebreak/>");
        }
        if p.style == "TOCHeading" {
            self.contents_at.get_or_insert(self.out.len());
        } else if let Some(level) = p.style.strip_prefix("TOC").and_then(|l| l.parse::<usize>().ok()) {
            let mut entry = (String::new(), level.max(1) - 1, String::new());
            for piece in &p.pieces {
                match piece {
                    Piece::Link(to) => entry.2 = to.trim_start_matches('#').to_owned(),
                    Piece::Text(_, text) => entry.0.push_str(text),
                    _ => {}
                }
            }
            self.contents.push(entry);
        } else if self.contents_at.is_some() {
            self.text_at.get_or_insert(self.out.len());
        }
        if p.shape.rule_below && p.pieces.is_empty() {
            self.raw("<hr/>");
            return;
        }
        let toc = p.style.starts_with("TOC");
        let left = if toc { 0 } else { p.shape.left };
        let depth = ((left as f32 / 720.0).round() as i32).clamp(0, 6);
        (0..depth).for_each(|_| self.raw("<blockquote>"));
        self.marks(p);
        let level = p.title().or_else(|| (p.style == "TOCHeading").then_some(2));
        let tag = level.map_or("p".to_owned(), |l| format!("h{}", l.clamp(1, 6)));
        self.raw(&format!("<{tag}"));
        // How this format says the space above and the indent.
        let ems = |twips: i32| (twips as f32 / 24.0).round() / 10.0;
        if level.is_none() {
            let _ = write!(
                Text(&mut self.out),
                " height=\"{}em\" width=\"{}em\"",
                ems(p.shape.before),
                ems(p.shape.first_line)
            );
        }
        match p.shape.align.as_str() {
            "center" => self.raw(" align=\"center\""),
            "right" | "end" => self.raw(" align=\"right\""),
            "both" => self.raw(" align=\"justify\""),
            "left" | "start" => self.raw(" align=\"left\""),
            _ => {}
        }
        if p.shape.rtl {
            self.raw(" dir=\"rtl\"");
        }
        self.raw(">");
        if let Some(level) = p.style.strip_prefix("TOC").and_then(|l| l.parse::<usize>().ok()) {
            self.raw(&"&nbsp;&nbsp;&nbsp;".repeat(level.max(1) - 1));
        }
        self.pieces(&p.pieces, level.is_some());
        self.raw(&format!("</{tag}>"));
        (0..depth).for_each(|_| self.raw("</blockquote>"));
    }

    fn pieces(&mut self, pieces: &[Piece], title: bool) {
        let mut link = false;
        let mut started = false;
        for piece in pieces {
            started |= !matches!(piece, Piece::Mark(_));
            match piece {
                Piece::Text(look, text) => self.text(look, text, title),
                Piece::Ruby(look, base, reading) => {
                    self.text(look, &format!("{base}\u{ff08}{reading}\u{ff09}"), title);
                }
                Piece::Tab => self.raw("&nbsp;&nbsp;&nbsp;&nbsp;"),
                Piece::Break => self.raw("<br/>"),
                Piece::Mark(name) => {
                    if started {
                        self.places.insert(Target::Mark(name.clone()), self.out.len());
                    }
                }
                Piece::Link(to) => {
                    self.raw("<a ");
                    match to.strip_prefix('#') {
                        Some(mark) => self.blank(Target::Mark(mark.to_owned())),
                        None => {
                            self.out.pop();
                            push_attribute(&mut self.out, "href", to);
                        }
                    }
                    self.raw(">");
                    link = true;
                }
                Piece::LinkEnd => {
                    if std::mem::take(&mut link) {
                        self.raw("</a>");
                    }
                }
                Piece::Picture(file, width, _, alt) => self.picture(*file, *width, alt),
                Piece::Note(n) => {
                    self.places.insert(Target::Call(*n), self.out.len());
                    self.raw("<sup><a ");
                    self.blank(Target::Note(*n));
                    self.notes.push(*n);
                    self.raw(&format!(">[{}]</a></sup>", self.notes.len()));
                }
            }
        }
        if link {
            self.raw("</a>");
        }
    }

    fn text(&mut self, look: &Look, text: &str, title: bool) {
        let mut tags: Vec<&str> = Vec::new();
        let flags = [
            (look.bold && !title, "b"),
            (look.italic, "i"),
            (look.underline, "u"),
            (look.strike, "strike"),
            (look.font == 2, "tt"),
            (look.raised > 0, "sup"),
            (look.raised < 0, "sub"),
        ];
        tags.extend(flags.iter().filter(|f| f.0).map(|f| f.1));
        let mut font = String::new();
        if let Some([r, g, b]) = look.color {
            let _ = write!(font, " color=\"#{r:02x}{g:02x}{b:02x}\"");
        }
        // Seven sizes, 3 being the usual one of 12 points.
        if look.size > 0 && !title {
            let size = match look.size {
                0..=16 => 1,
                17..=21 => 2,
                22..=26 => 3,
                27..=32 => 4,
                33..=42 => 5,
                43..=60 => 6,
                _ => 7,
            };
            if size != 3 {
                let _ = write!(font, " size=\"{size}\"");
            }
        }
        if !font.is_empty() {
            self.raw(&format!("<font{font}>"));
        }
        tags.iter().for_each(|t| self.raw(&format!("<{t}>")));
        if look.caps {
            push_text(&mut self.out, &text.to_uppercase());
        } else if look.small_caps {
            // Small letters as small capitals.
            let mut small = false;
            for part in text.split_inclusive(|c: char| c.is_whitespace()) {
                for c in part.chars() {
                    let lower = c.is_lowercase();
                    if lower != small && !c.is_whitespace() {
                        self.raw(if lower { "<small>" } else { "</small>" });
                        small = lower;
                    }
                    push_text(
                        &mut self.out,
                        &if lower { c.to_uppercase().to_string() } else { c.to_string() },
                    );
                }
            }
            self.raw(if small { "</small>" } else { "" });
        } else {
            push_text(&mut self.out, text);
        }
        tags.iter().rev().for_each(|t| self.raw(&format!("</{t}>")));
        if !font.is_empty() {
            self.raw("</font>");
        }
    }

    fn picture(&mut self, file: usize, width: f32, alt: &str) {
        let _ = write!(Text(&mut self.out), "<img recindex=\"{:05}\"", file + 1);
        let (name, data) = &self.made.files[file];
        let kind = match name.rsplit('.').next() {
            Some("jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            _ => "image/png",
        };
        // A size of its own only for pictures shown smaller than they are.
        let natural = images::dimensions(&data.bytes(), kind).map_or(0.0, |d| d.0);
        let shown = width / 0.75;
        if shown < natural * 0.95 && width < 400.0 {
            let _ = write!(Text(&mut self.out), " width=\"{shown:.0}\"");
        }
        if !alt.is_empty() {
            push_attribute(&mut self.out, "alt", alt);
        }
        self.raw("/>");
    }

    fn table(&mut self, table: &Table) {
        self.raw(if table.bordered { "<table border=\"1\">" } else { "<table>" });
        for (n, row) in table.rows.iter().enumerate() {
            self.raw("<tr>");
            let mut start = 0;
            for cell in &row.cells {
                let from = start;
                start += cell.columns;
                if cell.merge == Merge::Below {
                    continue;
                }
                let tag = if row.header { "th" } else { "td" };
                self.raw(&format!("<{tag}"));
                if cell.columns > 1 {
                    self.raw(&format!(" colspan=\"{}\"", cell.columns));
                }
                if cell.merge == Merge::First {
                    let below = |row: &&crate::docx::made::Row| {
                        let mut at = 0;
                        row.cells.iter().any(|c| {
                            let here = at == from && c.merge == Merge::Below;
                            at += c.columns;
                            here
                        })
                    };
                    let high = 1 + table.rows[n + 1..].iter().take_while(below).count();
                    self.raw(&format!(" rowspan=\"{high}\""));
                }
                if let Some([r, g, b]) = cell.fill {
                    self.raw(&format!(" bgcolor=\"#{r:02x}{g:02x}{b:02x}\""));
                }
                self.raw(">");
                match &cell.blocks[..] {
                    [Block::Paragraph(p)] if p.list.is_none() => {
                        self.marks(p);
                        self.pieces(&p.pieces, row.header);
                    }
                    blocks => {
                        for block in blocks {
                            match block {
                                Block::Paragraph(p) if p.list.is_none() => self.paragraph(p, true),
                                other => self.blocks(std::slice::from_ref(other)),
                            }
                        }
                    }
                }
                self.raw(&format!("</{tag}>"));
            }
            self.raw("</tr>");
        }
        self.raw("</table>");
    }

    fn notes(&mut self) {
        let made = self.made;
        let mut shown = 0;
        // Notes may call notes.
        while shown < self.notes.len() {
            if shown == 0 {
                self.raw("<mbp:pagebreak/>");
            }
            let n = self.notes[shown];
            shown += 1;
            self.places.insert(Target::Note(n), self.out.len());
            self.raw("<p height=\"0.5em\" width=\"0em\"><a ");
            self.blank(Target::Call(n));
            self.raw(&format!(">[{shown}]</a> "));
            let mut first = true;
            for block in made.notes.get(n).into_iter().flatten() {
                match block {
                    Block::Paragraph(p) if first => {
                        self.marks(p);
                        self.pieces(&p.pieces, false);
                        self.raw("</p>");
                    }
                    other => {
                        self.raw(if first { "</p>" } else { "" });
                        self.blocks(std::slice::from_ref(other));
                    }
                }
                first = false;
            }
            self.raw(if first { "</p>" } else { "" });
        }
    }
}

/// Formats into bytes.
struct Text<'o>(&'o mut Vec<u8>);

impl std::fmt::Write for Text<'_> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.extend_from_slice(text.as_bytes());
        Ok(())
    }
}

/// Text records of exactly 4 KB each, as places are found by division. A
/// character cut in two is completed after the record.
fn records(text: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let starts: Vec<usize> = (0..text.len()).step_by(RECORD).collect();
    let pack = |compressor: &mut Compressor, start: usize| {
        let end = (start + RECORD).min(text.len());
        let input = &text[start..end];
        let mut out = Vec::with_capacity(RECORD);
        compressor.compress(input, &mut out);
        if !palmdoc::verify(&out, input) {
            return Err(Error::Internal("a text record does not decompress"));
        }
        let rest = text[end..].iter().take_while(|b| **b & 0xc0 == 0x80).count().min(3);
        out.extend_from_slice(&text[end..end + rest]);
        out.push(rest as u8);
        Ok(out)
    };
    starts.into_par_iter().map_init(Compressor::new, pack).collect()
}

/// The book as old HTML, for others that read little more: the text, and each
/// place in it with the place it leads to. There the address is `filepos=`
/// and ten digits.
#[cfg(feature = "old-formats")]
pub(crate) fn markup(made: &Made) -> (Vec<u8>, Vec<(usize, Option<usize>)>) {
    let mut writer = Writer::new(made);
    writer.blocks(&made.blocks);
    writer.notes();
    let Writer { out, places, blanks, .. } = writer;
    let blanks = blanks.into_iter().map(|(at, to)| (at, places.get(&to).copied())).collect();
    (out, blanks)
}

pub(crate) fn write(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let mut writer = Writer::new(&made);
    // The guide is at the head, with blanks of the same width.
    writer.raw("<html><head><guide>");
    let guide = writer.out.len();
    const REFERENCE: usize = 80;
    writer.raw(&" ".repeat(2 * REFERENCE));
    writer.raw("</guide></head><body>");

    // The first page shows the cover, which the device shows by itself.
    let mut blocks = &made.blocks[..];
    let mut cover = None;
    if let (Some(_), Some(Block::Paragraph(p))) = (&book.cover, blocks.first()) {
        let mut pictures = p.pieces.iter().filter(|p| !matches!(p, Piece::Mark(_)));
        if let (Some(Piece::Picture(file, ..)), None) = (pictures.next(), pictures.next()) {
            cover = Some(*file);
            writer.marks(p);
            blocks = &blocks[1..];
        }
    }
    writer.blocks(blocks);
    writer.notes();
    writer.raw("</body></html>");
    let Writer { out: mut text, places, blanks, contents, contents_at, text_at, .. } = writer;
    let mut references = String::new();
    for (kind, title, place) in [("toc", "Contents", contents_at), ("text", "Start", text_at)] {
        if let Some(place) = place {
            let _ = write!(references, "<reference type=\"{kind}\" title=\"{title}\" filepos={place:010} />");
        }
    }
    debug_assert!(references.len() <= 2 * REFERENCE);
    text[guide..guide + references.len()].copy_from_slice(references.as_bytes());
    for (at, target) in blanks {
        let place = places.get(&target).copied().unwrap_or(0);
        text[at..at + 10].copy_from_slice(format!("{place:010}").as_bytes());
    }
    if text.len() > u32::MAX as usize {
        return Err(Error::TooLarge("the text does not fit in this format"));
    }

    // No entry is more than one level below the one before.
    let mut most = 0;
    let item = |(title, depth, mark): (String, usize, String)| {
        let depth = depth.min(most);
        most = depth + 1;
        let position = places.get(&Target::Mark(mark)).copied().unwrap_or(0) as u32;
        Item { title, depth, place: Place { position, ..Place::default() } }
    };
    let items: Vec<Item> = contents.into_iter().map(item).collect();
    let index =
        if items.is_empty() { Vec::new() } else { Contents::new(items, text.len() as u32).old_index() };

    let text_records = records(&text)?;
    let padding = vec![0; text_records.iter().map(Vec::len).sum::<usize>().wrapping_neg() % 4];
    let padding = Some(padding).filter(|p| !p.is_empty());
    let mut pictures: Vec<Blob> = made.files.iter().map(|f| f.1.clone()).collect();
    let small = cover.and_then(|c| images::thumbnail(&pictures[c].bytes(), THUMBNAIL.0, THUMBNAIL.1).ok());
    let thumbnail = small.map(|small| {
        pictures.push(small.into());
        pictures.len() - 1
    });
    let index_at = 1 + text_records.len() + usize::from(padding.is_some());
    let pictures_at = index_at + index.len();
    let after = pictures_at + pictures.len();
    let metadata = &book.metadata;
    let title = header::title(metadata);
    let mut facts = Extended::default();
    header::describe(&mut facts, metadata);
    facts.number(125, pictures.len());
    cover.iter().for_each(|&c| facts.number(201, c));
    thumbnail.iter().for_each(|&t| facts.number(202, t));
    for (kind, value) in [(204, 201), (205, 2), (206, 9), (207, 0)] {
        facts.number(kind, value);
    }
    facts.text(501, "EBOK");
    facts.text(503, title);
    if metadata.language() != "und" {
        facts.text(524, metadata.language());
    }
    let facts = facts.finish();

    const HEADER: usize = 248;
    let mut first = vec![0; HEADER];
    first[1] = 2; // PalmDoc compression
    put(&mut first, 4, text.len() as u32);
    first[8..10].copy_from_slice(&(text_records.len() as u16).to_be_bytes());
    first[10..12].copy_from_slice(&(RECORD as u16).to_be_bytes());
    first[16..20].copy_from_slice(b"MOBI");
    for at in (40..80).step_by(4).chain([164, 168, 224, 232, 236]) {
        put(&mut first, at, header::NONE);
    }
    let fields = [
        (20, HEADER as u32 - 16),
        (24, 2), // a book
        (28, header::UTF8),
        (32, header::book_id(metadata)),
        (36, 6), // file version
        (80, index_at as u32),
        (84, (HEADER + facts.len()) as u32),
        (88, title.len() as u32),
        (92, header::locale(metadata.language())),
        (104, 6), // version needed
        (108, if pictures.is_empty() { header::NONE } else { pictures_at as u32 }),
        (128, 0x50), // there is an EXTH
        // First and last record of the content, in half a field each.
        (192, 1 << 16 | (after as u32 - 1)),
        (196, 1),
        (200, after as u32 + 1),
        (204, 1),
        (208, after as u32),
        (212, 1),
        (240, 1), // each text record ends with the rest of its last character
        (244, if index.is_empty() { header::NONE } else { index_at as u32 }),
    ];
    if after > usize::from(u16::MAX) || text_records.len() > usize::from(u16::MAX) {
        return Err(Error::TooLarge("the book needs too many records"));
    }
    fields.into_iter().for_each(|(at, value)| put(&mut first, at, value));
    first.extend(facts);
    first.extend_from_slice(title.as_bytes());
    first.extend_from_slice(&[0, 0]);
    super::index::pad(&mut first);

    let notes = fcis(text.len() as u32);
    let mut all = vec![Record::Bytes(&first)];
    all.extend(text_records.iter().chain(&padding).chain(&index).map(|r| Record::Bytes(r)));
    all.extend(pictures.iter().map(Record::File));
    all.extend([FLIS, &notes[..], END].map(Record::Bytes));
    header::database(
        b"BOOKMOBI",
        &header::file_name(metadata),
        header::book_id(metadata),
        timestamp,
        &all,
        out,
    )
}
