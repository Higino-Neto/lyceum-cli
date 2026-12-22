//! Word documents of before 2007 (DOC), from Word 6 on. The file is taken
//! apart and handed over as the parts of a DOCX, so both read the same.
//!
//! Text lies in pieces; what it looks like, in pages of 512 bytes with one
//! list of changes for each run of letters and each paragraph; notes and
//! text boxes, after the text, one after the other.
pub(crate) mod cfb;
mod drawing;
mod facts;
mod older;
mod props;

use crate::book::Book;
use crate::error::Error;
use crate::report::Warning;
use crate::util::zip::Archive;
use cfb::{u16_at, u32_at, Compound};
use drawing::Drawings;
use encoding_rs::Encoding;
use props::{attribute, Cell, Letters, Paragraph};
use rustc_hash::FxHashMap;
use std::fmt::Write;
use std::ops::Range;

const PAGE: usize = 512;
const DAMAGED: Error = Error::Damaged("the text of the document is unreadable");

pub(crate) fn is_doc(data: &[u8]) -> bool {
    data.starts_with(cfb::MAGIC) && Compound::open(data).is_some_and(|c| c.holds("WordDocument"))
}

/// A newer document behind a password: the ZIP is inside, enciphered.
pub(crate) fn is_locked_docx(data: &[u8]) -> bool {
    data.starts_with(cfb::MAGIC) && Compound::open(data).is_some_and(|c| c.holds("EncryptedPackage"))
}

/// Text from one place of the file.
struct Piece {
    /// Of its letters in the text.
    start: usize,
    /// Of its bytes in the file.
    at: usize,
    narrow: bool,
    /// Changes made to all of it.
    changes: Vec<u8>,
}

/// Bytes of the file, and where the changes for them are.
type Runs = Vec<(Range<usize>, Range<usize>)>;

/// What stands between two letters.
enum Mark {
    Place(String),
    Note(&'static str, usize),
}

#[derive(Default)]
struct Style {
    paragraph: Vec<u8>,
    letters: Vec<u8>,
    based_on: usize,
}

struct Document {
    main: Vec<u8>,
    table: Vec<u8>,
    data: Vec<u8>,
    text: Vec<u16>,
    pieces: Vec<Piece>,
    letters: Runs,
    paragraphs: Runs,
    styles: Vec<Style>,
    /// What the style of each paragraph has on.
    switches: Vec<[Option<bool>; 8]>,
    marks: Vec<(usize, Mark)>,
    /// Where sections end.
    sections: Vec<usize>,
    drawings: Drawings,
    /// Pictures found, by name in the package.
    pictures: Vec<(String, Vec<u8>)>,
    /// For each field that is open, whether its words are what it does.
    fields: Vec<bool>,
    /// Name of each font, and what its letters are when they are bytes.
    fonts: Vec<(String, Option<&'static Encoding>)>,
    /// The font of each style of a file whose letters are bytes.
    style_fonts: Vec<Option<u16>>,
    /// Letters of an older file that are two bytes, as East Asian ones are.
    wide: bool,
    /// Of letters in fonts that do not say.
    code_page: Option<&'static Encoding>,
}

/// Whether it is from Word 95 or older.
fn is_older(main: &[u8]) -> bool {
    u16_at(main, 2).is_some_and(|version| version < 193)
}

/// A table being read, at one depth.
#[derive(Default)]
struct Table {
    blocks: String,
    cells: Vec<String>,
    rows: Vec<(Vec<String>, Vec<Cell>)>,
}

/// Places in the text, and what goes with each: numbers first, then the data.
fn places(data: &[u8], size: usize) -> (Vec<usize>, &[u8]) {
    let count = data.len().saturating_sub(4) / (4 + size);
    let places = (0..=count).filter_map(|n| Some(u32_at(data, 4 * n)? as usize)).collect();
    (places, data.get(4 * (count + 1)..).unwrap_or_default())
}

impl Document {
    /// A part of the table stream, by its number.
    fn part<'a>(main: &[u8], table: &'a [u8], n: usize) -> &'a [u8] {
        let older = is_older(main);
        // Later parts moved.
        if older && n > 33 {
            return &[];
        }
        let at = if older { 88 } else { 154 } + 8 * n;
        let part = || {
            let (at, length) = (u32_at(main, at)? as usize, u32_at(main, at + 4)? as usize);
            table.get(at..at.checked_add(length)?)
        };
        part().unwrap_or_default()
    }

    fn open(file: &Compound) -> Result<(Self, [usize; 8]), Error> {
        let main = file.stream("WordDocument").ok_or(DAMAGED)?;
        let flags = u16_at(&main, 10).ok_or(DAMAGED)?;
        let older = is_older(&main);
        if u16_at(&main, 2).ok_or(DAMAGED)? < 100 {
            return Err(Error::Unfit(
                "this document is from before Word 6; open it in a word processor and save it as DOCX",
            ));
        }
        if flags & 0x100 != 0 {
            return Err(Error::Locked);
        }
        let table = match (older, flags & 0x200 != 0) {
            (true, _) => main.clone(),
            (_, true) => file.stream("1Table").ok_or(DAMAGED)?,
            _ => file.stream("0Table").ok_or(DAMAGED)?,
        };
        // Letters of the text, its notes, headers, macros, comments, end
        // notes, and boxes.
        let mut stories = [0; 8];
        for (n, story) in stories.iter_mut().enumerate() {
            *story = u32_at(&main, if older { 52 } else { 76 } + 4 * n)
                .filter(|n| *n < 1 << 28)
                .ok_or(DAMAGED)? as usize;
        }
        let mut doc = Document {
            data: file.stream("Data").unwrap_or_default(),
            text: Vec::new(),
            pieces: Vec::new(),
            letters: Vec::new(),
            paragraphs: Vec::new(),
            styles: Vec::new(),
            switches: Vec::new(),
            marks: Vec::new(),
            sections: Vec::new(),
            drawings: Drawings::read(Self::part(&main, &table, 50), Self::part(&main, &table, 40), &main),
            pictures: Vec::new(),
            fields: Vec::new(),
            fonts: Vec::new(),
            style_fonts: Vec::new(),
            wide: flags & 0x1000 != 0,
            code_page: older.then(|| older::code_page(u16_at(&main, 6).unwrap_or(0))),
            main,
            table,
        };
        doc.read_text().ok_or(DAMAGED)?;
        doc.letters = doc.runs(12, |page, n, count| {
            let at = 2 * usize::from(*page.get(4 * (count + 1) + n)?);
            Some(if at > 0 { at + 1..at + 1 + usize::from(page[at]) } else { 0..0 })
        });
        doc.paragraphs = doc.runs(13, |page, n, count| {
            let at = 2 * usize::from(*page.get(4 * (count + 1) + if older { 7 } else { 13 } * n)?);
            if at == 0 {
                return Some(0..0);
            }
            if older {
                return Some(at + 1..at + 1 + 2 * usize::from(page[at]));
            }
            Some(match usize::from(page[at]) {
                0 => at + 2..at + 2 + 2 * usize::from(*page.get(at + 1)?),
                half => at + 1..at + 2 * half,
            })
        });
        if older {
            doc.renew();
        }
        doc.read_fonts();
        doc.read_styles();
        doc.read_marks(&stories);
        Ok((doc, stories))
    }

    /// Puts the lists of changes of an older file in the words of today,
    /// at the end of the file.
    fn renew(&mut self) {
        for (runs, skip) in [(&mut self.letters, 0), (&mut self.paragraphs, 2)] {
            let mut known: FxHashMap<Range<usize>, Range<usize>> = FxHashMap::default();
            for (_, list) in runs {
                *list = known
                    .entry(list.clone())
                    .or_insert_with(|| {
                        let old = self.main.get(list.clone()).unwrap_or_default();
                        let (style, old) = old.split_at(old.len().min(skip));
                        let new = [style, &older::changes(old)].concat();
                        let start = self.main.len();
                        self.main.extend(new);
                        start..self.main.len()
                    })
                    .clone();
            }
        }
    }

    fn read_fonts(&mut self) {
        let list = Self::part(&self.main, &self.table, 15);
        let older = self.code_page.is_some();
        let mut at = if older { 2 } else { 4 };
        while let Some(length) = list.get(at).map(|l| usize::from(*l)) {
            let Some(font) = list.get(at..at + 1 + length) else { break };
            at += 1 + length;
            let name = font.get(if older { 6 } else { 40 }..).unwrap_or_default();
            let name = if older { name.iter().map(|b| char::from(*b)).collect() } else { wide(name) };
            let name = name.split('\0').next().unwrap_or_default().to_owned();
            // Plain letters are of the language of the file.
            let charset = font.get(4).filter(|c| **c > 1);
            self.fonts.push((name, charset.and_then(|c| crate::rtf::charset_encoding((*c).into()))));
        }
    }

    fn read_text(&mut self) -> Option<()> {
        if self.code_page.is_some() {
            return self.read_bytes();
        }
        let mut clx = Self::part(&self.main, &self.table, 33);
        let mut lists: Vec<&[u8]> = Vec::new();
        while clx.first() == Some(&1) {
            let end = 3 + usize::from(u16_at(clx, 1)?);
            lists.push(clx.get(3..end)?);
            clx = &clx[end..];
        }
        let (starts, pieces) = places(clx.get(5..)?, 8);
        for (range, piece) in starts.windows(2).zip(pieces.as_chunks::<8>().0.iter()) {
            let (at, how) = (u32_at(piece, 2)?, usize::from(u16_at(piece, 6)?));
            let narrow = at & 1 << 30 != 0;
            let at = (at & 0x3fff_ffff) as usize;
            let at = if narrow { at / 2 } else { at };
            let count = range[1].checked_sub(range[0])?;
            let size = if narrow { count } else { count.checked_mul(2)? };
            // A file cut short keeps the text that is there.
            let bytes = self.main.get(at..self.main.len().min(at.checked_add(size)?)).unwrap_or_default();
            let changes = if how & 1 != 0 { lists.get(how >> 1).copied() } else { None };
            let changes = changes.unwrap_or_default().to_vec();
            self.pieces.push(Piece { start: self.text.len(), at, narrow, changes });
            if narrow {
                let text = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes).0;
                self.text.extend(text.encode_utf16());
            } else {
                self.text.extend(bytes.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)));
            }
        }
        Some(())
    }

    /// The text of an older file: its bytes, until their font is known.
    fn read_bytes(&mut self) -> Option<()> {
        let clx = Self::part(&self.main, &self.table, 33);
        let mut table = clx;
        while table.first() == Some(&1) {
            table = table.get(3 + usize::from(u16_at(table, 1)?)..)?;
        }
        let (starts, places) = places(table.get(5..).unwrap_or_default(), 8);
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        for (range, piece) in starts.windows(2).zip(places.as_chunks::<8>().0.iter()) {
            ranges.push((u32_at(piece, 2)? as usize, range[1].checked_sub(range[0])?));
        }
        if ranges.is_empty() {
            let from = u32_at(&self.main, 24)? as usize;
            ranges.push((from, (u32_at(&self.main, 28)? as usize).checked_sub(from)? >> u8::from(self.wide)));
        }
        for (at, count) in ranges {
            let end = self.main.len().min(at.checked_add(count << u8::from(self.wide))?);
            let bytes = self.main.get(at..end).unwrap_or_default();
            let start = self.text.len();
            self.pieces.push(Piece { start, at, narrow: !self.wide, changes: Vec::new() });
            if self.wide {
                self.text.extend(bytes.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)));
            } else {
                self.text.extend(bytes.iter().map(|b| u16::from(*b)));
            }
        }
        Some(())
    }

    /// Reads the pages that say what bytes look like.
    fn runs(&self, part: usize, place: impl Fn(&[u8], usize, usize) -> Option<Range<usize>>) -> Runs {
        let mut runs = Runs::new();
        let part = Self::part(&self.main, &self.table, part);
        let pages: Vec<u32> = if self.code_page.is_some() {
            let pages = places(part, 2).1;
            pages.as_chunks().0.iter().map(|p| u16::from_le_bytes(*p).into()).collect()
        } else {
            numbers(places(part, 4).1).collect()
        };
        for page in pages {
            let start = (page as usize & 0x3f_ffff) * PAGE;
            let Some(page) = self.main.get(start..start + PAGE) else { continue };
            let count = usize::from(page[PAGE - 1]);
            for n in 0..count {
                let edge = |n: usize| u32_at(page, 4 * n).map(|e| e as usize);
                let (Some(from), Some(to), Some(list)) = (edge(n), edge(n + 1), place(page, n, count)) else {
                    break;
                };
                let list = list.start.min(PAGE)..list.end.min(PAGE);
                runs.push((from..to, start + list.start..start + list.end));
            }
        }
        runs.sort_by_key(|r| r.0.start);
        runs
    }

    fn read_styles(&mut self) {
        let sheet = Self::part(&self.main, &self.table, 1);
        let older = self.code_page.is_some();
        let mut read = || {
            let head = usize::from(u16_at(sheet, 0)?);
            let base = usize::from(u16_at(sheet, 4)?);
            let mut at = 2 + head;
            while let Some(length) = u16_at(sheet, at) {
                let entry = sheet.get(at + 2..at + 2 + usize::from(length)).unwrap_or_default();
                at += 2 + usize::from(length);
                self.styles.push(style(entry, base, older).unwrap_or_default());
            }
            Some(())
        };
        read();
        for n in 0..self.styles.len() {
            let mut line = vec![n];
            while let Some(above) = line.last().map(|s| self.styles[*s].based_on) {
                if above >= self.styles.len() || line.contains(&above) {
                    break;
                }
                line.push(above);
            }
            let mut letters = Letters::default();
            for style in line.iter().rev() {
                let base = letters.switches;
                letters.apply(&self.styles[*style].letters, &base);
            }
            self.switches.push(letters.switches);
            self.style_fonts.push(letters.font);
        }
    }

    fn read_marks(&mut self, stories: &[usize; 8]) {
        let part = |n| Self::part(&self.main, &self.table, n);
        self.sections = places(part(6), 12).0;
        for (kind, n) in [("footnote", 2), ("endnote", 46)] {
            let refs = places(part(n), 2).0;
            let count = refs.len().saturating_sub(1);
            self.marks
                .extend(refs.into_iter().take(count).enumerate().map(|(n, at)| (at, Mark::Note(kind, n))));
        }
        let names = part(21);
        let older = self.code_page.is_some();
        let mut at = if older { 2 } else { 6 };
        for place in places(part(22), if older { 2 } else { 4 }).0 {
            let Some((name, end)) = name(names, at, older) else { break };
            at = end;
            if place < stories.iter().sum() {
                self.marks.push((place, Mark::Place(name)));
            }
        }
        self.marks.sort_by_key(|m| m.0);
    }

    /// The piece a letter is in, and the place of its byte in the file.
    fn place(&self, at: usize) -> Option<(&Piece, usize)> {
        let piece = &self.pieces[self.pieces.partition_point(|p| p.start <= at).checked_sub(1)?];
        let inside = at - piece.start;
        Some((piece, piece.at + if piece.narrow { inside } else { 2 * inside }))
    }

    fn list(&self, runs: &Runs, byte: usize) -> (&[u8], usize) {
        let n = runs.partition_point(|r| r.0.start <= byte);
        match n.checked_sub(1).map(|n| &runs[n]).filter(|r| r.0.contains(&byte)) {
            Some(run) => (self.main.get(run.1.clone()).unwrap_or_default(), run.0.end),
            None => (&[], runs.get(n).map_or(usize::MAX, |r| r.0.start)),
        }
    }

    fn paragraph(&self, mark: usize) -> Paragraph {
        let mut paragraph = Paragraph::default();
        let Some((piece, byte)) = self.place(mark) else { return paragraph };
        let (list, _) = self.list(&self.paragraphs, byte);
        paragraph.style = u16_at(list, 0).unwrap_or(0);
        paragraph.apply(list.get(2..).unwrap_or_default(), &self.data);
        paragraph.apply(&piece.changes, &self.data);
        paragraph
    }

    /// The paragraphs and tables of a stretch of the text.
    fn story(&mut self, range: Range<usize>) -> String {
        let end = range.end.min(self.text.len());
        let mut tables = vec![Table::default()];
        let mut start = range.start;
        while start < end {
            let ends = |at: &usize| match self.text[*at] {
                0x0d | 0x07 => true,
                0x0c => self.sections.binary_search(&(at + 1)).is_ok(),
                _ => false,
            };
            let mark = (start..end).find(ends).unwrap_or(end);
            let props = self.paragraph(mark.min(end - 1));
            let depth = props.depth as usize;
            while tables.len() > depth + 1 {
                close(&mut tables);
            }
            tables.resize_with(tables.len().max(depth + 1), Table::default);
            let by_mark = mark < end && self.text[mark] == 0x07;
            if props.row_end && depth > 0 {
                if let Some(table) = tables.last_mut() {
                    let cells = std::mem::take(&mut table.cells);
                    table.rows.push((cells, props.cells));
                }
            } else {
                let mut out = String::from("<p><pPr>");
                let _ = write!(out, "<pStyle val=\"S{}\"/>", props.style);
                props.write(&mut out);
                out.push_str("</pPr>");
                self.letters_of(start..mark, props.style, &mut out);
                out.push_str("</p>");
                if let Some(table) = tables.last_mut() {
                    table.blocks.push_str(&out);
                    if depth > 0 && (by_mark || props.inner_cell) {
                        let cell = std::mem::take(&mut table.blocks);
                        table.cells.push(cell);
                    }
                }
            }
            start = mark + 1;
        }
        while tables.len() > 1 {
            close(&mut tables);
        }
        tables.pop().map(|t| t.blocks).unwrap_or_default()
    }

    fn letters_of(&mut self, range: Range<usize>, style: u16, out: &mut String) {
        let base = self.switches.get(usize::from(style)).copied().unwrap_or_default();
        let mut at = range.start;
        let mut mark = self.marks.partition_point(|m| m.0 < at);
        // An empty paragraph may have a name too.
        while let Some((_, Mark::Place(name))) = self.marks.get(mark).filter(|m| m.0 == at) {
            let _ = write!(out, "<bookmarkStart name=\"{}\"/>", attribute(name));
            mark += 1;
        }
        while at < range.end {
            let Some((piece, byte)) = self.place(at) else { break };
            let (list, end) = self.list(&self.letters, byte);
            let left = end.saturating_sub(byte).max(1);
            let mut end = at + if piece.narrow { left } else { left.div_ceil(2) };
            let next = self.pieces.partition_point(|p| p.start <= at);
            end = end.min(range.end).min(self.pieces.get(next).map_or(usize::MAX, |p| p.start));
            let mut letters = Letters::default();
            letters.font = self.style_fonts.get(usize::from(style)).copied().flatten();
            letters.apply(list, &base);
            letters.apply(&piece.changes, &base);

            let mut noted = false;
            while let Some((place, what)) = self.marks.get(mark) {
                if *place > at {
                    end = end.min(*place);
                    break;
                }
                match what {
                    Mark::Place(name) => {
                        let _ = write!(out, "<bookmarkStart name=\"{}\"/>", attribute(name));
                    }
                    Mark::Note(kind, n) => {
                        let _ = write!(out, "<r><{kind}Reference id=\"{n}\"/></r>");
                        noted = true;
                    }
                }
                mark += 1;
            }
            if noted {
                // The letter is the call of the note.
                at += 1;
                continue;
            }
            if !letters.removed {
                self.run(at..end, &letters, out);
            }
            at = end;
        }
    }

    /// Letters that look the same.
    fn run(&mut self, range: Range<usize>, letters: &Letters, out: &mut String) {
        out.push_str("<r><rPr>");
        letters.write(out);
        out.push_str("</rPr>");
        let font = letters.font.and_then(|f| self.fonts.get(usize::from(f)));
        let code = self.code_page.filter(|_| !self.wide).map(|c| font.and_then(|f| f.1).unwrap_or(c));
        let signs = font.map(|f| f.0.clone()).filter(|_| code.is_none());
        let mut from = range.start;
        for at in range.clone() {
            let unit = self.text[at];
            let symbol = letters.symbol.filter(|_| unit == 0x28 && letters.special);
            if unit >= 0x20 && symbol.is_none() {
                continue;
            }
            self.words(from..at, code, signs.as_deref(), out);
            from = at + 1;
            if let Some((font, symbol)) = symbol {
                let font = self.fonts.get(usize::from(font)).map_or("", |f| &f.0);
                let _ = write!(out, "<sym font=\"{}\" char=\"{symbol:04X}\"/>", attribute(font));
                continue;
            }
            match unit {
                0x01 if !letters.data => {
                    let picture = letters.picture.and_then(|p| drawing::inline(&self.data, p as usize));
                    if let Some(picture) = picture {
                        self.picture(picture, out);
                    }
                }
                0x08 => {
                    for shape in self.drawings.at(at) {
                        if let Some(picture) = self.drawings.picture(shape) {
                            self.picture(picture, out);
                        }
                        if let Some(words) = self.drawings.words(shape) {
                            // Its fields are its own.
                            let fields = std::mem::take(&mut self.fields);
                            let words = self.story(words);
                            self.fields = fields;
                            let _ = write!(out, "<pict><txbxContent>{words}</txbxContent></pict>");
                        }
                    }
                }
                0x09 => out.push_str("<tab/>"),
                0x0b => out.push_str("<br/>"),
                0x0c => out.push_str("<br type=\"page\"/>"),
                0x13 => {
                    self.fields.push(true);
                    out.push_str("<fldChar fldCharType=\"begin\"/>");
                }
                0x14 => {
                    if let Some(field) = self.fields.last_mut() {
                        *field = false;
                        out.push_str("<fldChar fldCharType=\"separate\"/>");
                    }
                }
                0x15 => {
                    if self.fields.pop().is_some() {
                        out.push_str("<fldChar fldCharType=\"end\"/>");
                    }
                }
                0x1e => out.push_str("<noBreakHyphen/>"),
                0x1f => out.push_str("<softHyphen/>"),
                _ => {}
            }
        }
        self.words(from..range.end, code, signs.as_deref(), out);
        out.push_str("</r>");
    }

    fn words(
        &self,
        range: Range<usize>,
        code: Option<&'static Encoding>,
        font: Option<&str>,
        out: &mut String,
    ) {
        if !range.is_empty() {
            let tag = if self.fields.last() == Some(&true) { "instrText" } else { "t" };
            let units = &self.text[range];
            let words = match (code, font) {
                (Some(code), _) => {
                    let bytes: Vec<u8> = units.iter().map(|u| *u as u8).collect();
                    code.decode_without_bom_handling(&bytes).0.into_owned()
                }
                // Signs have places of their own.
                (_, Some(font)) if units.iter().any(|u| u >> 8 == 0xf0) => String::from_utf16_lossy(units)
                    .chars()
                    .map(|c| match c as u32 {
                        c @ 0xf000..=0xf0ff => crate::util::symbols::letter(font, c as u8),
                        _ => c,
                    })
                    .collect(),
                _ => String::from_utf16_lossy(units),
            };
            let _ = write!(out, "<{tag}>{}</{tag}>", crate::book::build::escape(&words));
        }
    }

    fn picture(&mut self, picture: drawing::Picture, out: &mut String) {
        let known = self.pictures.iter().position(|p| p.1 == picture.data);
        let n = known.unwrap_or_else(|| {
            self.pictures.push((format!("picture{}", self.pictures.len() + 1), picture.data));
            self.pictures.len() - 1
        });
        // A twip is 635 of the units there.
        let (width, alt) = (picture.width * 635, attribute(&picture.alt));
        let _ = write!(
            out,
            "<drawing><extent cx=\"{width}\"/><docPr descr=\"{alt}\"/><blip embed=\"p{n}\"/></drawing>"
        );
    }
}

fn numbers(data: &[u8]) -> impl Iterator<Item = u32> + '_ {
    data.as_chunks().0.iter().map(|n| u32::from_le_bytes(*n))
}

fn wide(text: &[u8]) -> String {
    let units: Vec<u16> = text.as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units)
}

/// Ends the innermost table: it goes to the cell or text it is in.
fn close(tables: &mut Vec<Table>) {
    let Some(mut table) = tables.pop() else { return };
    let Some(around) = tables.last_mut() else { return };
    if table.rows.is_empty() {
        around.blocks.extend(table.cells.drain(..));
        around.blocks.push_str(&table.blocks);
        return;
    }
    // Columns are between all the edges there are; near ones are the same.
    const NEAR: i16 = 15;
    let mut edges: Vec<i16> = table.rows.iter().flat_map(|r| &r.1).flat_map(|c| [c.from, c.to]).collect();
    edges.sort_unstable();
    edges.dedup_by(|b, a| b.saturating_sub(*a) <= NEAR);
    let column = |edge: i16| edges.partition_point(|e| e.saturating_add(NEAR) < edge);
    let out = &mut around.blocks;
    out.push_str("<tbl>");
    for (words, cells) in table.rows {
        out.push_str("<tr>");
        for (n, words) in words.iter().enumerate() {
            let cell = cells.get(n).copied().unwrap_or_default();
            if cell.joined && n > 0 {
                continue;
            }
            let to = cells.iter().skip(n + 1).take_while(|c| c.joined).last().map_or(cell.to, |c| c.to);
            let span = column(to).saturating_sub(column(cell.from)).max(1);
            let _ = write!(out, "<tc><tcPr><gridSpan val=\"{span}\"/>");
            if let Some(starts) = cell.down {
                let _ = write!(out, "<vMerge val=\"{}\"/>", if starts { "restart" } else { "continue" });
            }
            let _ = write!(out, "</tcPr>{words}</tc>");
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbl>");
}

/// What a style changes; the names are read apart.
fn style(entry: &[u8], base: usize, older: bool) -> Option<Style> {
    let kind = u16_at(entry, 2)?;
    let count = u16_at(entry, 4)? & 15;
    let mut at = name(entry, base, older)?.1;
    // A zero ends the names of the newer ones too.
    at += if older { at % 2 } else { 2 };
    let mut style = Style { based_on: usize::from(kind >> 4), ..Style::default() };
    let renew = |list: &[u8]| if older { older::changes(list) } else { list.to_vec() };
    for n in 0..count {
        let length = usize::from(u16_at(entry, at)?);
        let list = entry.get(at + 2..at + 2 + length)?;
        at += 2 + length + length % 2;
        match (kind & 15, n) {
            (1, 0) => style.paragraph = renew(list.get(2..)?),
            (1, 1) | (2, 0) => style.letters = renew(list),
            _ => {}
        }
    }
    Some(style)
}

/// A name, and where it ends.
fn name(data: &[u8], at: usize, older: bool) -> Option<(String, usize)> {
    if older {
        let end = at + 1 + usize::from(*data.get(at)?);
        // In lists of names nothing stands after each.
        let zero = usize::from(data.get(end) == Some(&0));
        return Some((data.get(at + 1..end)?.iter().map(|b| char::from(*b)).collect(), end + zero));
    }
    let end = at + 2 + 2 * usize::from(u16_at(data, at)?);
    Some((wide(data.get(at + 2..end)?), end))
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let file = Compound::open(data).ok_or(DAMAGED)?;
    let (mut doc, stories) = Document::open(&file)?;
    // Where each story starts.
    let mut starts = [0; 9];
    for (n, length) in stories.iter().enumerate() {
        starts[n + 1] = starts[n] + length;
    }
    let boxes = places(Document::part(&doc.main, &doc.table, 56), 22);
    doc.drawings.fill(starts[6], &boxes.0, boxes.1);
    let body = doc.story(0..starts[1]);
    let mut notes = |kind: &str, part: usize, start: usize| {
        let places = places(Document::part(&doc.main, &doc.table, part), 0).0;
        let mut out = String::from("<notes>");
        // The last two say where the notes end.
        for (n, range) in places.windows(2).take(places.len().saturating_sub(2)).enumerate() {
            let note = doc.story(start + range[0]..start + range[1]);
            let _ = write!(out, "<{kind} id=\"{n}\">{note}</{kind}>");
        }
        out + "</notes>"
    };
    let footnotes = notes("footnote", 3, starts[1]);
    let endnotes = notes("endnote", 47, starts[5]);

    let mut relations = String::from("<Relationships>");
    let mut relate = |id: &str, kind: &str, target: &str| {
        let _ = write!(relations, "<Relationship Id=\"{id}\" Type=\"/{kind}\" Target=\"{target}\"/>");
    };
    for part in ["styles", "numbering", "footnotes", "endnotes"] {
        relate(part, part, &format!("{part}.xml"));
    }
    let mut files = Vec::new();
    for (n, (name, data)) in std::mem::take(&mut doc.pictures).into_iter().enumerate() {
        relate(&format!("p{n}"), "image", &name);
        files.push((format!("word/{name}"), data));
    }
    relations.push_str("</Relationships>");
    for (name, text) in [
        ("word/document.xml", format!("<document><body>{body}</body></document>")),
        ("word/_rels/document.xml.rels", relations),
        ("word/styles.xml", doc.style_sheet()),
        ("word/numbering.xml", facts::numbering(&doc.main, &doc.table, &doc.data)),
        ("word/footnotes.xml", footnotes),
        ("word/endnotes.xml", endnotes),
        ("docProps/core.xml", facts::core(&file, u16_at(&doc.main, 6).and_then(props::language))),
    ] {
        files.push((name.to_owned(), text.into_bytes()));
    }
    drop(doc);
    crate::docx::read_archive(&Archive::held(files), warnings)
}

impl Document {
    fn style_sheet(&self) -> String {
        let sheet = Self::part(&self.main, &self.table, 1);
        let base = usize::from(u16_at(sheet, 4).unwrap_or(10));
        let mut at = 2 + usize::from(u16_at(sheet, 0).unwrap_or(0));
        let mut out = String::from("<styles><docDefaults><rPrDefault><rPr>");
        // The size of plain text; without it all sizes would be said.
        let mut plain = Letters::default();
        plain.size = Some(20);
        plain.apply(self.styles.first().map(|s| &s.letters[..]).unwrap_or_default(), &Default::default());
        let mut said = Letters::default();
        (said.size, said.language) = (plain.size, plain.language);
        said.write(&mut out);
        out.push_str("</rPr></rPrDefault></docDefaults>");
        for (n, style) in self.styles.iter().enumerate() {
            let entry = sheet.get(at + 2..).unwrap_or_default();
            at += 2 + usize::from(u16_at(sheet, at).unwrap_or(0));
            let Some((name, _)) = name(entry, base, self.code_page.is_some()) else { continue };
            // Names of titles are in the language of the program; the
            // numbers of the styles are not.
            let name = match u16_at(entry, 0).map(|n| n & 0xfff) {
                _ if at > sheet.len() => continue,
                Some(level @ 1..=9) => format!("heading {level}"),
                Some(0) => "Normal".to_owned(),
                _ => name,
            };
            let kind = match u16_at(entry, 2).map(|k| k & 15) {
                Some(1) => "paragraph",
                Some(2) => "character",
                _ => continue,
            };
            let default = if n == 0 { " default=\"1\"" } else { "" };
            let _ = write!(
                out,
                "<style type=\"{kind}\" styleId=\"S{n}\"{default}><name val=\"{}\"/>",
                attribute(&name)
            );
            if style.based_on < self.styles.len() {
                let _ = write!(out, "<basedOn val=\"S{}\"/>", style.based_on);
            }
            let mut paragraph = Paragraph::default();
            paragraph.apply(&style.paragraph, &self.data);
            let above = self.switches.get(style.based_on).copied().unwrap_or_default();
            let mut letters = Letters::default();
            letters.apply(&style.letters, &above);
            out.push_str("<pPr>");
            paragraph.write(&mut out);
            out.push_str("</pPr><rPr>");
            letters.write(&mut out);
            out.push_str("</rPr></style>");
        }
        out + "</styles>"
    }
}

/// Places by the number of the shape there.
type Places = FxHashMap<u32, Range<usize>>;
