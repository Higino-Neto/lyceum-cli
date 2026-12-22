//! KFX out, in the shape Kindle Previewer gives its own files: a section for
//! each chapter, its story in elements, texts apart in pieces of 8 KB, and
//! maps from places to elements.
use super::ion::{annotated, decimal, fields, int, list, symbol, text, truth, Written, START};
use super::kind;
use crate::book::Book;
use crate::docx::made::{Block, Look, Made, Merge, Paragraph, Piece, Row, Shape, Table};
use crate::error::Error;
use crate::images;
use crate::util::media;
use rustc_hash::FxHashMap;
use sha1::{Digest, Sha1};
use std::ops::Range;

/// How many names Amazon's table has; those of the book come after.
const KNOWN: u32 = 851;
/// What a part that needs no name is called.
const NAMELESS: u32 = 348;
const TEXT_PIECE: usize = 8192;
/// A location of a Kindle, in letters.
const LOCATION: usize = 150;
/// Letters of the usual size across a screen, which margins are shares of.
const LINE: f32 = 32.0;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Target {
    Mark(String),
    Note(usize),
    Call(usize),
}

/// How a style came to be, to have each only once.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Origin {
    Paragraph(String, Shape),
    Look(Look),
    Plain,
    Table(bool),
    Cell(bool, bool, Option<[u8; 3]>),
    Picture(u32),
}

struct Writer<'m> {
    made: &'m Made,
    language: &'m str,
    names: Vec<String>,
    /// Kind, name and bytes.
    parts: Vec<(u32, u32, Written)>,
    styles: FxHashMap<Origin, u32>,
    /// The piece of text being filled: its name, texts and size.
    texts: (u32, Vec<Written>, usize),
    /// Element and letter of what links lead to.
    places: FxHashMap<Target, (usize, usize)>,
    /// Marks that wait for the next element.
    waiting: Vec<Target>,
    anchors: FxHashMap<Target, u32>,
    addresses: FxHashMap<String, u32>,
    pictures: FxHashMap<usize, u32>,
    /// Elements in order, and how many places each takes.
    elements: Vec<(usize, usize)>,
    sections: Vec<(u32, Vec<Written>)>,
    counts: Vec<u32>,
    notes: Vec<usize>,
    readings: Vec<Written>,
    readings_name: Option<u32>,
    headings: Vec<(u8, usize)>,
    tables: bool,
}

/// An element in the making: its number, and what is known of it.
struct Element {
    id: usize,
    fields: Vec<(u32, Written)>,
}

fn length(value: f32, unit: u32) -> Written {
    fields(&[(307, decimal(value.into())), (306, symbol(unit))])
}

fn color([r, g, b]: [u8; 3]) -> Written {
    int(u32::from_be_bytes([255, r, g, b]) as usize)
}

const EM: u32 = 308;
const LINES: u32 = 310;
const SHARE: u32 = 314;
const POINTS: u32 = 318;
const ROOT: u32 = 505;

impl<'m> Writer<'m> {
    fn name(&mut self, name: String) -> u32 {
        self.names.push(name);
        KNOWN + self.names.len() as u32
    }

    fn part(&mut self, kind: u32, name: u32, value: &Written) {
        self.parts.push((kind, name, [&START[..], value].concat()));
    }

    fn element(&mut self, kind: u32, places: usize) -> Element {
        let id = 1000 + self.elements.len();
        self.elements.push((id, places));
        for target in std::mem::take(&mut self.waiting) {
            self.places.insert(target, (id, 0));
        }
        Element { id, fields: vec![(155, int(id)), (159, symbol(kind))] }
    }

    fn style(&mut self, origin: Origin) -> Written {
        if let Some(&name) = self.styles.get(&origin) {
            return symbol(name);
        }
        let name = self.name(format!("s{}", self.styles.len()));
        let mut out = vec![(173, symbol(name))];
        match &origin {
            Origin::Plain => {}
            Origin::Paragraph(style, shape) => self.shape(style, shape, &mut out),
            Origin::Look(look) => {
                let flags = [
                    (look.bold, 13, 361),
                    (look.italic, 12, 382),
                    (look.underline, 23, 328),
                    (look.strike, 27, 328),
                    (look.caps, 41, 372),
                    (look.small_caps, 583, 369),
                    (look.raised > 0, 44, 370),
                    (look.raised < 0, 44, 371),
                ];
                out.extend(flags.iter().filter(|f| f.0).map(|f| (f.1, symbol(f.2))));
                if look.font > 0 {
                    out.push((11, text(if look.font == 2 { "monospace" } else { "sans-serif" })));
                }
                if look.size > 0 {
                    out.push((16, length(f32::from(look.size) / 24.0, ROOT)));
                } else if look.raised != 0 {
                    out.push((16, length(0.75, EM)));
                }
                out.extend(look.color.map(|c| (19, color(c))));
            }
            Origin::Table(bordered) => {
                out.push((47, length(0.8, LINES)));
                out.push((49, length(0.8, LINES)));
                if *bordered {
                    out.extend([(83, color([128; 3])), (88, symbol(328)), (93, length(0.45, POINTS))]);
                }
            }
            Origin::Cell(bordered, header, fill) => {
                out.extend((52..=55).map(|side| (side, length(0.2, EM))));
                out.push((633, symbol(320)));
                if *bordered {
                    out.extend([(83, color([128; 3])), (88, symbol(328)), (93, length(0.45, POINTS))]);
                }
                if *header {
                    out.push((13, symbol(361)));
                }
                out.extend(fill.map(|c| (70, color(c))));
            }
            Origin::Picture(share) => {
                out.push((580, symbol(320)));
                if (1..930).contains(share) {
                    out.push((56, length(*share as f32 / 10.0, SHARE)));
                }
            }
        }
        self.part(kind::STYLE, name, &fields(&out));
        self.styles.insert(origin, name);
        symbol(name)
    }

    fn shape(&self, style: &str, shape: &Shape, out: &mut Vec<(u32, Written)>) {
        let share = |twips: i32| length(twips as f32 / 240.0 / LINE * 100.0, SHARE);
        let level = style.strip_prefix("Heading").and_then(|l| l.parse::<usize>().ok());
        if let Some(level) = level {
            let size = [1.5, 1.333, 1.167, 1.083, 1.0, 1.0][level.clamp(1, 6) - 1];
            out.extend([(13, symbol(361)), (16, length(size, ROOT)), (127, symbol(349))]);
            out.push((761, list(&[symbol(760)])));
            out.push((49, length(0.5, LINES)));
        }
        let align = match shape.align.as_str() {
            "center" => Some(320),
            "right" | "end" => Some(if shape.rtl { 59 } else { 61 }),
            "both" => Some(321),
            "left" | "start" => Some(if shape.rtl { 61 } else { 59 }),
            _ => None,
        };
        out.extend(align.map(|a| (34, symbol(a))));
        if shape.before != 0 {
            out.push((47, length(shape.before as f32 / 240.0 / 1.2, LINES)));
        }
        out.extend((shape.left != 0).then(|| (48, share(shape.left))));
        out.extend((shape.right != 0).then(|| (50, share(shape.right))));
        // Without one, some readers put the indent they like.
        out.push((36, share(shape.first_line)));
        if shape.keep_next || level.is_some() {
            out.push((135, symbol(353)));
            out.push((788, symbol(353)));
        }
        if shape.rtl {
            out.push((192, symbol(375)));
        }
        if self.language != "und" {
            out.push((10, text(self.language)));
        }
    }

    /// Puts a text among the others; returns where it is.
    fn put(&mut self, value: &str) -> Written {
        if self.texts.1.is_empty() || self.texts.2 + value.len() > TEXT_PIECE {
            self.end_texts();
            let count = self.parts.iter().filter(|p| p.0 == kind::CONTENT).count() + 1;
            self.texts.0 = self.name(format!("content_{count}"));
        }
        self.texts.1.push(text(value));
        self.texts.2 += value.len();
        fields(&[(4, symbol(self.texts.0)), (403, int(self.texts.1.len() - 1))])
    }

    fn end_texts(&mut self) {
        let texts = std::mem::take(&mut self.texts.1);
        self.texts.2 = 0;
        if !texts.is_empty() {
            let name = self.texts.0;
            self.part(kind::CONTENT, name, &fields(&[(4, symbol(name)), (146, list(&texts))]));
        }
    }

    fn anchor(&mut self, target: Target) -> u32 {
        if let Some(&name) = self.anchors.get(&target) {
            return name;
        }
        let name = self.name(format!("a{}", self.anchors.len()));
        self.anchors.insert(target, name);
        name
    }

    fn address(&mut self, address: &str) -> u32 {
        if let Some(&name) = self.addresses.get(address) {
            return name;
        }
        let name = self.name(format!("x{}", self.addresses.len()));
        self.addresses.insert(address.to_owned(), name);
        self.part(kind::ANCHOR, name, &fields(&[(180, symbol(name)), (186, text(address))]));
        name
    }

    fn blocks(&mut self, blocks: &'m [Block]) -> Vec<Written> {
        let mut out = Vec::new();
        let mut rest = blocks;
        while let Some(block) = rest.first() {
            match block {
                Block::Paragraph(p) if self.is_item(p) => {
                    let depth = p.list.map_or(0, |l| l.1);
                    let (items, left) = self.list(rest, depth);
                    out.push(items);
                    rest = left;
                    continue;
                }
                Block::Paragraph(p) => out.extend(self.paragraph(p, 269, None)),
                Block::Table(table) => out.push(self.table(table)),
            }
            rest = &rest[1..];
        }
        out
    }

    fn is_item(&self, p: &Paragraph) -> bool {
        p.list.is_some_and(|l| (1..=self.made.lists.len()).contains(&l.0))
    }

    /// The items of a list, with the lists inside them.
    fn list(&mut self, blocks: &'m [Block], depth: u8) -> (Written, &'m [Block]) {
        let own = |block: &Block| match block {
            Block::Paragraph(p) if self.is_item(p) => p.list,
            _ => None,
        };
        let Some((number, _)) = blocks.first().and_then(own) else { return (Vec::new(), &blocks[1..]) };
        // How many blocks go in this list.
        let within = |block: &Block| {
            own(block).is_some_and(|(n, level)| level > depth || level == depth && n == number)
        };
        let count = blocks.iter().take_while(|b| within(b)).count();
        let levels: Vec<u8> = blocks[..count].iter().map(|b| own(b).map_or(0, |l| l.1)).collect();
        let sign = [340, 343, 346, 347, 344, 345][(self.made.lists[number - 1].0 as usize).min(5)];
        let mut element = self.element(276, 1);
        element.fields.push((157, self.style(Origin::Plain)));
        element.fields.extend([(100, symbol(sign)), (551, symbol(553))]);
        let first = self.counts[number - 1];
        if sign != 340 && first != 1 {
            element.fields.push((104, int(first as usize)));
        }
        let mut items = Vec::new();
        let mut at = 0;
        while at < count {
            let next = levels[at + 1..].iter().position(|l| *l <= depth).map_or(count, |n| at + 1 + n);
            self.counts[number - 1] += 1;
            let Block::Paragraph(p) = &blocks[at] else { break };
            if next == at + 1 {
                items.extend(self.paragraph(p, 277, None));
            } else {
                let mut item = self.element(277, 1);
                item.fields.push((157, self.style(Origin::Plain)));
                let mut inner = self.paragraph(p, 269, None);
                let mut deeper = &blocks[at + 1..next];
                while let Some(Block::Paragraph(p)) = deeper.first() {
                    let (list, left) = self.list(deeper, p.list.map_or(0, |l| l.1));
                    inner.push(list);
                    deeper = left;
                }
                item.fields.push((146, list(&inner)));
                items.push(fields(&item.fields));
            }
            at = next;
        }
        element.fields.push((146, list(&items)));
        (fields(&element.fields), &blocks[count..])
    }

    /// A paragraph, or an item that is one. `note` is the note it starts.
    fn paragraph(&mut self, p: &'m Paragraph, kind: u32, note: Option<(usize, usize)>) -> Vec<Written> {
        let mut out = Vec::new();
        if p.shape.rule_below && p.pieces.is_empty() {
            let mut rule = self.element(596, 1);
            rule.fields.push((157, self.style(Origin::Plain)));
            return vec![fields(&rule.fields)];
        }
        let is_picture = |p: &Piece| matches!(p, Piece::Picture(..));
        let says = |p: &Piece| match p {
            Piece::Text(_, t) => !t.trim().is_empty(),
            Piece::Ruby(..) | Piece::Note(_) | Piece::Picture(..) => true,
            _ => false,
        };
        if note.is_none() && kind == 269 && !p.pieces.iter().any(|p| says(p) && !is_picture(p)) {
            // Nothing but pictures: they stand by themselves.
            for piece in &p.pieces {
                match piece {
                    Piece::Mark(name) => self.waiting.push(Target::Mark(name.clone())),
                    Piece::Picture(file, width, _, alt) => {
                        out.extend(self.picture(*file, *width, alt, false))
                    }
                    _ => {}
                }
            }
            return out;
        }
        let mut element = self.element(kind, 1);
        let place = self.elements.len() - 1;
        let shape = Shape { page_break: false, rule_below: false, ..p.shape.clone() };
        // The list itself sets its items in.
        let shape = if p.list.is_some() { Shape { left: 0, first_line: 0, ..shape } } else { shape };
        element.fields.push((157, self.style(Origin::Paragraph(p.style.clone(), shape))));
        if let Some(level) = p.title() {
            element.fields.push((790, int(level.into())));
            self.headings.push((level, element.id));
        }
        let mut line = Line { id: element.id, title: p.title().is_some(), ..Line::default() };
        if let Some((n, shown)) = note {
            element.fields.push((615, symbol(618)));
            self.places.insert(Target::Note(n), (element.id, 0));
            let back = self.anchor(Target::Call(n));
            line.push(&format!("[{shown}]"));
            line.events.push((0, line.length, vec![(179, symbol(back))]));
            line.push(" ");
        }
        self.pieces(&p.pieces, &mut line);
        self.elements[place].1 = line.length.max(1);
        let Line { mut parts, text, events, .. } = line;
        if parts.is_empty() {
            element.fields.push((145, self.put(&text)));
        } else {
            parts.extend((!text.is_empty()).then(|| super::ion::text(&text)));
            element.fields.push((146, list(&parts)));
        }
        let events: Vec<Written> = events
            .into_iter()
            .map(|(start, end, what)| {
                fields(&[vec![(143, int(start)), (144, int(end - start))], what].concat())
            })
            .collect();
        if !events.is_empty() {
            element.fields.push((142, list(&events)));
        }
        out.push(fields(&element.fields));
        out
    }

    fn pieces(&mut self, pieces: &'m [Piece], line: &mut Line) {
        let mut link: Option<(usize, u32)> = None;
        for piece in pieces {
            match piece {
                Piece::Text(look, text) => {
                    let start = line.length;
                    line.push(text);
                    self.look(look, start, line);
                }
                Piece::Ruby(look, base, reading) => {
                    let start = line.length;
                    line.push(base);
                    self.look(look, start, line);
                    if line.length == start {
                        continue;
                    }
                    let name = match self.readings_name {
                        Some(name) => name,
                        None => self.name("readings".into()),
                    };
                    self.readings_name = Some(name);
                    let number = self.readings.len() + 1;
                    let mut element = self.element(269, 1);
                    // Readings stand over the text, not in it.
                    self.elements.pop();
                    element.fields[0].1 = int(1_000_000 + number);
                    element.fields.push((157, self.style(Origin::Plain)));
                    element.fields.extend([(758, int(number)), (145, text(reading))]);
                    self.readings.push(fields(&element.fields));
                    line.events.push((start, line.length, vec![(757, symbol(name)), (758, int(number))]));
                }
                Piece::Tab => line.push("\u{2003}"),
                Piece::Break => line.push("\n"),
                Piece::Mark(name) => {
                    self.places.insert(Target::Mark(name.clone()), (line.id, line.length));
                }
                Piece::Link(to) => {
                    let name = match to.strip_prefix('#') {
                        Some(mark) => self.anchor(Target::Mark(mark.to_owned())),
                        None => self.address(to),
                    };
                    link = Some((line.length, name));
                }
                Piece::LinkEnd => {
                    if let Some((start, name)) = link.take().filter(|l| l.0 < line.length) {
                        line.events.push((start, line.length, vec![(179, symbol(name))]));
                    }
                }
                Piece::Picture(file, width, _, alt) => {
                    if let Some(picture) = self.picture(*file, *width, alt, true) {
                        // Its place is that of the letter it stands for.
                        self.elements.last_mut().into_iter().for_each(|e| e.1 = 0);
                        let before = std::mem::take(&mut line.text);
                        line.parts.extend((!before.is_empty()).then(|| text(&before)));
                        line.parts.push(picture);
                        line.length += 1;
                    }
                }
                Piece::Note(n) => {
                    let start = line.length;
                    self.places.insert(Target::Call(*n), (line.id, start));
                    self.notes.push(*n);
                    line.push(&self.notes.len().to_string());
                    let look = self.style(Origin::Look(Look { raised: 1, ..Look::default() }));
                    let to = self.anchor(Target::Note(*n));
                    let what = vec![(157, look), (179, symbol(to)), (616, symbol(617))];
                    line.events.push((start, line.length, what));
                }
            }
        }
        if let Some((start, name)) = link.filter(|l| l.0 < line.length) {
            line.events.push((start, line.length, vec![(179, symbol(name))]));
        }
        // The longer of two that start together is the outer one.
        line.events.sort_by_key(|e| (e.0, std::cmp::Reverse(e.1)));
    }

    fn look(&mut self, look: &Look, start: usize, line: &mut Line) {
        let look = Look { bold: look.bold && !line.title, ..look.clone() };
        if look != Look::default() && start < line.length {
            let style = self.style(Origin::Look(look));
            line.events.push((start, line.length, vec![(157, style)]));
        }
    }

    fn picture(&mut self, file: usize, width: f32, alt: &str, inline: bool) -> Option<Written> {
        let resource = self.resource(file)?;
        let mut element = self.element(271, 1);
        // Shares of the screen for what was made for a page of 451 points.
        let share = (width / 4.51 * 10.0).round() as u32;
        let style = if inline { Origin::Plain } else { Origin::Picture(share.min(930)) };
        element.fields.extend([(157, self.style(style)), (175, symbol(resource))]);
        if inline {
            element.fields.push((601, symbol(283)));
        }
        if !alt.is_empty() {
            element.fields.push((584, text(alt)));
        }
        Some(fields(&element.fields))
    }

    fn resource(&mut self, file: usize) -> Option<u32> {
        if let Some(&name) = self.pictures.get(&file) {
            return Some(name);
        }
        let data = self.made.files.get(file)?.1.bytes().into_owned();
        let kind = media::sniff(&data)?;
        let (format, declared) = match kind {
            "image/jpeg" => (285, "image/jpg"),
            "image/png" => (284, "image/png"),
            "image/gif" => (286, "image/gif"),
            _ => return None,
        };
        let (width, height) = images::dimensions(&data, kind)?;
        let name = self.name(format!("e{file}"));
        let location = format!("resource/rsrc{file}");
        let place = self.name(location.clone());
        let about = [
            (175, symbol(name)),
            (165, text(&location)),
            (161, symbol(format)),
            (162, text(declared)),
            (422, int(width as usize)),
            (423, int(height as usize)),
        ];
        self.part(kind::RESOURCE, name, &fields(&about));
        self.parts.push((kind::MEDIA, place, data));
        self.pictures.insert(file, name);
        Some(name)
    }

    fn table(&mut self, table: &'m Table) -> Written {
        self.tables = true;
        let mut out = self.element(278, 1);
        out.fields.push((157, self.style(Origin::Table(table.bordered))));
        out.fields.extend([
            (629, list(&[symbol(581), symbol(326)])),
            (630, symbol(632)),
            (150, truth(true)),
            (456, length(0.0, POINTS)),
            (457, length(0.0, POINTS)),
        ]);
        let heads = table.rows.iter().take_while(|r| r.header).count();
        // A table is never all head.
        let heads = if heads == table.rows.len() { 0 } else { heads };
        let mut groups = Vec::new();
        for (kind, rows) in [(151, 0..heads), (454, heads..table.rows.len())] {
            if rows.is_empty() {
                continue;
            }
            let mut group = self.element(kind, 1);
            group.fields.push((157, self.style(Origin::Plain)));
            let rows: Vec<Written> = rows.map(|n| self.row(table, n)).collect();
            group.fields.push((146, list(&rows)));
            groups.push(fields(&group.fields));
        }
        out.fields.push((146, list(&groups)));
        fields(&out.fields)
    }

    fn row(&mut self, table: &'m Table, n: usize) -> Written {
        let mut out = self.element(279, 1);
        out.fields.push((157, self.style(Origin::Plain)));
        let row = &table.rows[n];
        let mut cells = Vec::new();
        let mut start = 0;
        for cell in &row.cells {
            let from = start;
            start += cell.columns;
            if cell.merge == Merge::Below {
                continue;
            }
            let mut element = self.element(270, 1);
            element.fields.push((157, self.style(Origin::Cell(table.bordered, row.header, cell.fill))));
            element.fields.push((156, symbol(323)));
            if cell.columns > 1 {
                element.fields.push((148, int(cell.columns)));
            }
            if cell.merge == Merge::First {
                let below = |row: &&Row| {
                    let mut at = 0;
                    row.cells.iter().any(|c| {
                        let here = at == from && c.merge == Merge::Below;
                        at += c.columns;
                        here
                    })
                };
                let high = 1 + table.rows[n + 1..].iter().take_while(below).count();
                element.fields.push((149, int(high)));
            }
            let inner = self.blocks(&cell.blocks);
            element.fields.push((146, list(&inner)));
            cells.push(fields(&element.fields));
        }
        out.fields.push((146, list(&cells)));
        fields(&out.fields)
    }

    /// Writes a section with its story.
    fn section(&mut self, page: Option<(usize, usize)>, build: impl FnOnce(&mut Self) -> Vec<Written>) {
        let first = self.elements.len();
        let mut template = self.element(269, 1);
        let story = build(self);
        if story.is_empty() {
            self.elements.truncate(first);
            return;
        }
        let number = self.sections.len();
        let (name, story_name) = (self.name(format!("c{number}")), self.name(format!("l{number}")));
        let story = fields(&[(176, symbol(story_name)), (146, list(&story))]);
        self.part(kind::STORY, story_name, &story);
        template.fields.insert(1, (176, symbol(story_name)));
        if let Some((width, height)) = page {
            // The cover fills the screen.
            template.fields.truncate(2);
            template.fields.extend([
                (66, int(width)),
                (67, int(height)),
                (156, symbol(326)),
                (140, symbol(320)),
                (159, symbol(270)),
            ]);
        }
        let section = fields(&[(174, symbol(name)), (141, list(&[fields(&template.fields)]))]);
        self.part(kind::SECTION, name, &section);
        let ids = self.elements[first..].iter().map(|e| int(e.0)).collect();
        self.sections.push((name, ids));
    }
}

/// What lies over some letters: first, end, and what it is.
type Over = (usize, usize, Vec<(u32, Written)>);

/// The text of a paragraph in the making.
#[derive(Default)]
struct Line {
    id: usize,
    title: bool,
    text: String,
    /// Letters so far, with one for each picture.
    length: usize,
    /// Texts and pictures, when there are pictures.
    parts: Vec<Written>,
    events: Vec<Over>,
}

impl Line {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.length += text.chars().count();
    }
}

/// One of the 32 letters and digits that names are made of.
fn letter(byte: u8, place: usize) -> char {
    let five = if place < 20 { byte & 31 } else { byte >> 3 };
    char::from(b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"[usize::from(five)])
}

pub(crate) fn write(book: &Book, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let mut writer = Writer {
        made: &made,
        language: book.metadata.language(),
        names: Vec::new(),
        parts: Vec::new(),
        styles: FxHashMap::default(),
        texts: (0, Vec::new(), 0),
        places: FxHashMap::default(),
        waiting: Vec::new(),
        anchors: FxHashMap::default(),
        addresses: FxHashMap::default(),
        pictures: FxHashMap::default(),
        elements: Vec::new(),
        sections: Vec::new(),
        counts: made.lists.iter().map(|l| l.1.unwrap_or(1)).collect(),
        notes: Vec::new(),
        readings: Vec::new(),
        readings_name: None,
        headings: Vec::new(),
        tables: false,
    };

    // The contents are lists of places here, not a page.
    let mut contents: Vec<(usize, String, Target)> = Vec::new();
    // Runs of blocks, whole so that lists are.
    let mut chapters: Vec<Vec<Range<usize>>> = vec![Vec::new()];
    let mut after_contents = None;
    for (n, block) in made.blocks.iter().enumerate() {
        if let Block::Paragraph(p) = block {
            if let Some(level) = p.style.strip_prefix("TOC") {
                if let Ok(level) = level.parse::<usize>() {
                    let mut entry = (level.max(1) - 1, String::new(), Target::Call(usize::MAX));
                    for piece in &p.pieces {
                        match piece {
                            Piece::Link(to) => entry.2 = Target::Mark(to.trim_start_matches('#').to_owned()),
                            Piece::Text(_, text) => entry.1.push_str(text),
                            _ => {}
                        }
                    }
                    contents.push(entry);
                }
                after_contents = Some(chapters.len());
                continue;
            }
            if p.shape.page_break && chapters.last().is_some_and(|c| !c.is_empty()) {
                chapters.push(Vec::new());
            }
        }
        if let Some(chapter) = chapters.last_mut() {
            match chapter.last_mut().filter(|r| r.end == n) {
                Some(run) => run.end = n + 1,
                None => chapter.push(n..n + 1),
            }
        }
    }
    let mut cover = None;
    let mut start = None;
    for (n, chapter) in chapters.iter().enumerate() {
        if let (0, Some(_), Some(Block::Paragraph(p))) =
            (n, &book.cover, chapter.first().and_then(|r| made.blocks.get(r.start)))
        {
            cover =
                p.pieces
                    .iter()
                    .find_map(|p| if let Piece::Picture(file, ..) = p { Some(*file) } else { None });
        }
        if after_contents.is_some_and(|a| n + 1 >= a) && !(n == 0 && cover.is_some()) {
            start.get_or_insert(writer.elements.len());
        }
        let alone = chapter.iter().map(|r| r.len()).sum::<usize>() == 1;
        let page = cover.filter(|_| n == 0 && alone).and_then(|c| made.files.get(c)).and_then(|f| {
            let data = f.1.bytes();
            let (width, height) = images::dimensions(&data, media::sniff(&data)?)?;
            Some((width as usize, height as usize))
        });
        writer
            .section(page, |w| chapter.iter().flat_map(|run| w.blocks(&made.blocks[run.clone()])).collect());
    }
    // Notes may call notes.
    let mut shown = 0;
    writer.section(None, |w| {
        let mut out = Vec::new();
        while shown < w.notes.len() {
            let n = w.notes[shown];
            shown += 1;
            for (i, block) in made.notes.get(n).into_iter().flatten().enumerate() {
                match block {
                    Block::Paragraph(p) if i == 0 => out.extend(w.paragraph(p, 269, Some((n, shown)))),
                    other => out.extend(w.blocks(std::slice::from_ref(other))),
                }
            }
        }
        out
    });
    if writer.sections.is_empty() {
        return Err(Error::Damaged("the book has no content"));
    }
    writer.end_texts();
    let places = std::mem::take(&mut writer.places);
    let beginning = (writer.elements[0].0, 0);
    let mut anchors: Vec<(Target, u32)> = std::mem::take(&mut writer.anchors).into_iter().collect();
    anchors.sort_by_key(|a| a.1);
    for (target, name) in anchors {
        let (element, letter) = places.get(&target).copied().unwrap_or(beginning);
        let place = fields(&[(155, int(element)), (143, int(letter))]);
        writer.part(kind::ANCHOR, name, &fields(&[(180, symbol(name)), (183, place)]));
    }
    if let Some(name) = writer.readings_name {
        let readings = list(&std::mem::take(&mut writer.readings));
        writer.part(kind::RUBY, name, &fields(&[(757, symbol(name)), (146, readings)]));
    }

    // Places by list: contents, headings and landmarks.
    let unit = |kind: Option<u32>, title: &str, place: (usize, usize), inner: &[Written]| {
        let mut out: Vec<(u32, Written)> = kind.map(|k| (238, symbol(k))).into_iter().collect();
        out.push((241, fields(&[(244, text(title))])));
        out.push((246, fields(&[(155, int(place.0)), (143, int(place.1))])));
        if !inner.is_empty() {
            out.push((247, list(inner)));
        }
        annotated(393, &fields(&out))
    };
    // The page of notes the book had is the section of notes now.
    let notes = writer.notes.first().and_then(|n| places.get(&Target::Note(*n)));
    let entries: Vec<(usize, &str, (usize, usize))> = contents
        .iter()
        .filter_map(|(depth, title, to)| Some((*depth, title.as_str(), *places.get(to).or(notes)?)))
        .collect();
    fn nested(entries: &[(usize, &str, (usize, usize))], unit: &Unit) -> Vec<Written> {
        let mut out = Vec::new();
        let mut rest = entries;
        while let Some(&(depth, title, place)) = rest.first() {
            let below = rest[1..].iter().take_while(|e| e.0 > depth).count();
            out.push(unit(None, title, place, &nested(&rest[1..=below], unit)));
            rest = &rest[1 + below..];
        }
        out
    }
    type Unit<'u> = dyn Fn(Option<u32>, &str, (usize, usize), &[Written]) -> Written + 'u;
    let mut lists = vec![(212, "toc", nested(&entries, &unit))];
    let mut by_level: Vec<Written> = Vec::new();
    for level in 1..=6u8 {
        let of: Vec<_> = writer.headings.iter().filter(|h| h.0 == level).map(|h| (h.1, 0)).collect();
        let inner: Vec<Written> = of.iter().map(|&p| unit(None, "heading-nav-unit", p, &[])).collect();
        if let Some(&first) = of.first() {
            by_level.push(unit(Some(798 + u32::from(level)), "heading-nav-unit", first, &inner));
        }
    }
    lists.push((798, "headings", by_level));
    let mut marks = Vec::new();
    if cover.is_some() {
        marks.push(unit(Some(233), "cover-nav-unit", beginning, &[]));
    }
    if let Some(&(id, _)) = start.and_then(|s| writer.elements.get(s)) {
        marks.push(unit(Some(396), &book.metadata.title, (id, 0), &[]));
    }
    lists.push((236, "landmarks", marks));
    let mut navigation = Vec::new();
    for (kind, name, units) in lists.into_iter().filter(|l| !l.2.is_empty()) {
        let name = writer.name(name.into());
        let about = [(235, symbol(kind)), (239, symbol(name)), (247, list(&units))];
        navigation.push(annotated(kind::NAVIGATION_LIST, &fields(&about)));
    }
    let navigation = list(&[fields(&[(178, symbol(351)), (392, list(&navigation))])]);
    writer.part(kind::NAVIGATION, NAMELESS, &navigation);

    let mut hash = Sha1::new();
    for (_, _, data) in &writer.parts {
        hash.update(data);
    }
    hash.update(book.metadata.title.as_bytes());
    let digest = hash.finalize();
    let own_id = format!("CR!{}", (0..28).map(|n| letter(digest[n % 20], n)).collect::<String>());
    writer.frame(book, &own_id, cover);
    writer.maps(&own_id);
    writer.container(&own_id, out)
}

impl Writer<'_> {
    /// What the book is, and the order of its sections.
    fn frame(&mut self, book: &Book, own_id: &str, cover: Option<usize>) {
        let metadata = &book.metadata;
        let fact = |key: &str, value: Written| fields(&[(492, text(key)), (307, value)]);
        let mut facts =
            vec![fact("title", text(if metadata.title.is_empty() { "Untitled" } else { &metadata.title }))];
        facts.extend(metadata.authors().map(|a| fact("author", text(&a.name))));
        facts.push(fact("language", text(metadata.language())));
        let mut more = |key: &str, value: Option<&str>| {
            facts.extend(value.filter(|v| !v.is_empty()).map(|v| fact(key, text(v))));
        };
        more("publisher", metadata.publisher.as_deref());
        more("description", metadata.description.as_deref());
        more("issue_date", metadata.published.as_deref().map(|d| d.get(..10).unwrap_or(d)));
        let asin = metadata
            .identifiers
            .iter()
            .find(|i| i.scheme == "asin")
            .map(|i| i.value.clone())
            .unwrap_or_else(|| own_id[3..].to_owned());
        more("ASIN", Some(&asin));
        more("content_id", Some(&asin));
        more("cde_content_type", Some("EBOK"));
        more("asset_id", Some(own_id));
        more("book_id", Some(&own_id[3..26]));
        let cover = cover
            .and_then(|c| self.pictures.get(&c))
            .map(|name| self.names[(name - KNOWN - 1) as usize].clone());
        more("cover_image", cover.as_deref());
        facts.push(fact("is_sample", truth(false)));
        facts.push(fact("override_kindle_font", truth(false)));
        let group = |name: &str, facts: &[Written]| fields(&[(495, text(name)), (258, list(facts))]);
        let groups = [
            group(
                "kindle_ebook_metadata",
                &[fact("selection", text("enabled")), fact("nested_span", text("enabled"))],
            ),
            group(
                "kindle_audit_metadata",
                &[
                    fact("file_creator", text("lyceum-convert")),
                    fact("creator_version", text(env!("CARGO_PKG_VERSION"))),
                ],
            ),
            group("kindle_title_metadata", &facts),
            group("kindle_capability_metadata", &[]),
        ];
        self.part(kind::FACTS, NAMELESS, &fields(&[(491, list(&groups))]));

        let names: Vec<Written> = self.sections.iter().map(|s| symbol(s.0)).collect();
        let order = list(&[fields(&[(178, symbol(351)), (170, list(&names))])]);
        self.part(kind::METADATA, NAMELESS, &fields(&[(169, order.clone())]));
        let backwards = metadata.direction == Some(crate::book::Direction::RightToLeft);
        let document = [
            (192, symbol(if backwards { 375 } else { 376 })),
            (112, symbol(383)),
            (16, length(1.0, EM)),
            (560, symbol(557)),
            (436, symbol(441)),
            (8, int(self.elements.last().map_or(0, |e| e.0))),
            (42, length(1.2, EM)),
            (477, symbol(56)),
            (169, order),
        ];
        self.part(kind::DOCUMENT, NAMELESS, &fields(&document));
        let feature = |space: &str, name: &str, version: usize| {
            let version = fields(&[(5, fields(&[(587, int(version)), (588, int(0))]))]);
            fields(&[(586, text(space)), (492, text(name)), (589, version)])
        };
        const OWN: &str = "com.amazon.yjconversion";
        let mut features = vec![feature(OWN, "reflow-style", 6), feature("SDK.Marker", "CanonicalFormat", 1)];
        if self.tables {
            features.extend([feature(OWN, "yj_table", 7), feature(OWN, "yj_table_viewer", 2)]);
        }
        self.part(585, NAMELESS, &fields(&[(590, list(&features))]));
        for section in self.sections.iter().map(|s| s.0).collect::<Vec<_>>() {
            let name = self.names[(section - KNOWN - 1) as usize].clone();
            let name = self.name(format!("{name}-ad"));
            let target = fields(&[(492, text("IS_TARGET_SECTION")), (307, truth(true))]);
            self.part(597, name, &fields(&[(598, symbol(name)), (258, list(&[target]))]));
        }
    }

    /// Where each element is in the book.
    fn maps(&mut self, own_id: &str) {
        let of = |s: &(u32, Vec<Written>)| fields(&[(181, list(&s.1)), (174, symbol(s.0))]);
        let by_section: Vec<Written> = self.sections.iter().map(of).collect();
        self.part(264, NAMELESS, &list(&by_section));
        let (mut at, mut next) = (0, 0);
        let mut positions = Vec::new();
        let mut locations = Vec::new();
        for &(id, places) in &self.elements {
            if places > 0 {
                positions.push(fields(&[(184, int(at)), (185, int(id))]));
            }
            while next < at + places {
                locations.push(fields(&[(155, int(id)), (143, int(next - at))]));
                next += LOCATION;
            }
            at += places;
        }
        positions.push(fields(&[(184, int(at)), (185, int(0))]));
        self.part(265, NAMELESS, &list(&positions));
        self.part(550, NAMELESS, &list(&[fields(&[(182, list(&locations))])]));
        self.part(395, NAMELESS, &fields(&[(247, list(&[]))]));
        let named = self.parts.iter().filter(|p| p.1 != NAMELESS).map(|p| symbol(p.1)).collect::<Vec<_>>();
        let container = fields(&[(155, text(own_id)), (181, list(&named))]);
        self.part(419, NAMELESS, &fields(&[(252, list(&[container]))]));
    }

    fn container(&self, own_id: &str, out: &mut dyn std::io::Write) -> Result<(), Error> {
        let numbers = |pairs: &[(u32, usize)]| {
            let pairs: Vec<_> = pairs.iter().map(|&(name, n)| (name, int(n))).collect();
            [&START[..], &fields(&pairs)].concat()
        };
        let part_info = numbers(&[(410, 0), (411, 0)]);
        let mut part_header = b"ENTY\x01\0".to_vec();
        part_header.extend((10 + part_info.len() as u32).to_le_bytes());
        part_header.extend(&part_info);

        let mut head = b"CONT\x02\0".to_vec();
        head.resize(18, 0);
        let mut at = 0u64;
        let mut payload = Sha1::new();
        for (kind, name, data) in &self.parts {
            let length = (part_header.len() + data.len()) as u64;
            head.extend(name.to_le_bytes());
            head.extend(kind.to_le_bytes());
            head.extend(at.to_le_bytes());
            head.extend(length.to_le_bytes());
            at += length;
            payload.update(&part_header);
            payload.update(data);
        }
        let table = head.len() - 18;
        let symbols_at = head.len();
        let shared = fields(&[(4, text("YJ_symbols")), (5, int(10)), (8, int(KNOWN as usize))]);
        let names: Vec<Written> = self.names.iter().map(|n| text(n)).collect();
        let most = KNOWN as usize + names.len();
        let symbols = fields(&[(8, int(most)), (6, list(&[shared])), (7, list(&names))]);
        head.extend(START);
        head.extend(annotated(3, &symbols));
        let abilities_at = head.len();
        let ability = fields(&[(492, text("kfxgen.textBlock")), (5, int(1))]);
        head.extend(START);
        head.extend(annotated(593, &list(&[ability])));
        let info_at = head.len();
        let info = [
            (409, text(own_id)),
            (410, int(0)),
            (411, int(0)),
            (413, int(18)),
            (414, int(table)),
            (415, int(symbols_at)),
            (416, int(abilities_at - symbols_at)),
            (412, int(4096)),
            (594, int(abilities_at)),
            (595, int(info_at - abilities_at)),
        ];
        head.extend(START);
        head.extend(fields(&info));
        let info_length = head.len() - info_at;
        let digest: String = payload.finalize().iter().map(|b| format!("{b:02x}")).collect();
        let end = format!(
            "[{{key:\"kfxgen_package_version\",value:\"\"}},{{key:\"kfxgen_application_version\",value:\"lyceum-convert-{}\"}},\
{{key:\"kfxgen_payload_sha1\",value:\"{digest}\"}},{{key:\"kfxgen_acr\",value:\"{own_id}\"}}]",
            env!("CARGO_PKG_VERSION")
        );
        head.extend(end.as_bytes());
        for (at, value) in [(6, head.len()), (10, info_at), (14, info_length)] {
            let value =
                u32::try_from(value).map_err(|_| Error::TooLarge("the book does not fit in this format"))?;
            head[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        out.write_all(&head).map_err(Error::output)?;
        for (_, _, data) in &self.parts {
            out.write_all(&part_header).map_err(Error::output)?;
            out.write_all(data).map_err(Error::output)?;
        }
        Ok(())
    }
}
