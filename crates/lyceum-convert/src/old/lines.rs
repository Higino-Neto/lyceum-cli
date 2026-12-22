//! A book as lines one after the other, for formats that know of little
//! else: lists get their numbers written, and each row of a table is a line.
use crate::docx::made::{Block, Look, Made, Merge, Paragraph, Piece};
use crate::util::numbers::{letters, roman};
use rustc_hash::FxHashSet;
use std::borrow::Cow;

pub(super) enum Bit<'m> {
    Text(&'m Look, Cow<'m, str>),
    Break,
    /// The number of a file and its width in points.
    Picture(usize, f32),
    /// Start of a link to a mark of the book.
    Link(String),
    /// Start of the call of a note, by its place in the list of notes.
    Call(usize),
    LinkEnd,
    /// A place that links or the contents lead to.
    Mark(String),
}

#[derive(Default)]
pub(super) struct Line<'m> {
    /// 1 to 6 for a title.
    pub title: Option<u8>,
    pub align: &'static str,
    /// In twentieths of a point.
    pub left: i32,
    pub first: i32,
    pub before: i32,
    /// On a new page.
    pub page: bool,
    /// Only a rule.
    pub rule: bool,
    pub bits: Vec<Bit<'m>>,
}

impl Line<'_> {
    pub fn says(&self) -> bool {
        self.rule || self.bits.iter().any(|b| matches!(b, Bit::Text(..) | Bit::Picture(..)))
    }

    pub fn text(&self) -> String {
        let text = self.bits.iter().map(|b| match b {
            Bit::Text(_, text) => text,
            Bit::Break => " ",
            _ => "",
        });
        text.collect()
    }
}

#[derive(Default)]
pub(super) struct Lines<'m> {
    pub lines: Vec<Line<'m>>,
    /// The notes in the order they are called.
    pub notes: Vec<Vec<Line<'m>>>,
    /// Depth, title and mark.
    pub contents: Vec<(usize, String, String)>,
}

static PLAIN: Look = Look {
    font: 0,
    bold: false,
    italic: false,
    caps: false,
    small_caps: false,
    strike: false,
    underline: false,
    color: None,
    size: 0,
    raised: 0,
};

struct Maker<'m> {
    made: &'m Made,
    counts: Vec<u32>,
    /// Marks something leads to.
    wanted: FxHashSet<&'m str>,
    /// Notes called so far, by their number in the book.
    called: Vec<usize>,
}

pub(super) fn lines(made: &Made) -> Lines<'_> {
    let mut maker = Maker {
        made,
        counts: made.lists.iter().map(|l| l.1.unwrap_or(1)).collect(),
        wanted: FxHashSet::default(),
        called: Vec::new(),
    };
    maker.want(&made.blocks);
    made.notes.iter().for_each(|n| maker.want(n));
    let mut out = Lines::default();
    let mut most = 0;
    for block in &made.blocks {
        if let Block::Paragraph(p) = block {
            if let Some(level) = p.style.strip_prefix("TOC") {
                if let Ok(level) = level.parse::<usize>() {
                    let mut entry = ((level.max(1) - 1).min(most), String::new(), String::new());
                    for piece in &p.pieces {
                        match piece {
                            Piece::Link(to) => entry.2 = to.trim_start_matches('#').to_owned(),
                            Piece::Text(_, text) => entry.1.push_str(text),
                            _ => {}
                        }
                    }
                    if !entry.2.is_empty() && !entry.1.trim().is_empty() {
                        most = entry.0 + 1;
                        out.contents.push(entry);
                    }
                }
                continue;
            }
        }
        maker.block(block, &mut out.lines);
    }
    // Notes may call notes.
    let mut n = 0;
    while let Some(&note) = maker.called.get(n) {
        let mut lines = Vec::new();
        made.notes.get(note).into_iter().flatten().for_each(|b| maker.block(b, &mut lines));
        out.notes.push(lines);
        n += 1;
    }
    out
}

impl<'m> Maker<'m> {
    fn want(&mut self, blocks: &'m [Block]) {
        for block in blocks {
            match block {
                Block::Paragraph(p) => {
                    let links = p.pieces.iter().filter_map(|p| match p {
                        Piece::Link(to) => to.strip_prefix('#'),
                        _ => None,
                    });
                    self.wanted.extend(links);
                }
                Block::Table(t) => {
                    t.rows.iter().flat_map(|r| &r.cells).for_each(|c| self.want(&c.blocks));
                }
            }
        }
    }

    fn block(&mut self, block: &'m Block, out: &mut Vec<Line<'m>>) {
        let table = match block {
            Block::Paragraph(p) => return out.push(self.line(p)),
            Block::Table(table) => table,
        };
        for row in &table.rows {
            let mut line = Line::default();
            for (n, cell) in row.cells.iter().enumerate() {
                if n > 0 {
                    line.bits.push(Bit::Text(&PLAIN, " | ".into()));
                }
                if cell.merge == Merge::Below {
                    continue;
                }
                let mut own = Vec::new();
                cell.blocks.iter().for_each(|b| self.block(b, &mut own));
                for (n, part) in own.into_iter().filter(|l| l.says()).enumerate() {
                    if n > 0 {
                        line.bits.push(Bit::Break);
                    }
                    line.bits.extend(part.bits);
                }
            }
            out.push(line);
        }
    }

    fn label(&mut self, list: usize, depth: u8) -> String {
        let Some(&(kind, ..)) = self.made.lists.get(list.wrapping_sub(1)) else { return String::new() };
        let count = self.counts[list - 1];
        self.counts[list - 1] += 1;
        match kind {
            0 => format!("{}\u{a0}", ['•', '◦', '▪'][usize::from(depth) % 3]),
            2 | 3 => format!("{}.\u{a0}", letters(count, kind == 3)),
            4 => format!("{}.\u{a0}", roman(count).to_lowercase()),
            5 => format!("{}.\u{a0}", roman(count)),
            _ => format!("{count}.\u{a0}"),
        }
    }

    fn line(&mut self, p: &'m Paragraph) -> Line<'m> {
        let mut line = Line {
            title: p.title(),
            align: match p.shape.align.as_str() {
                "center" => "center",
                "right" | "end" => "right",
                _ => "",
            },
            left: p.shape.left.max(0),
            first: p.shape.first_line,
            before: p.shape.before,
            page: p.shape.page_break,
            rule: p.shape.rule_below && p.pieces.is_empty(),
            bits: Vec::new(),
        };
        if let Some((list, depth)) = p.list {
            let label = self.label(list, depth);
            line.left = line.left.max(360 * (i32::from(depth) + 1));
            line.first = 0;
            line.bits.push(Bit::Text(&PLAIN, label.into()));
        }
        let mut linked = false;
        for piece in &p.pieces {
            let bit = match piece {
                Piece::Text(look, text) if look.caps => Bit::Text(look, text.to_uppercase().into()),
                Piece::Text(look, text) => Bit::Text(look, text.as_str().into()),
                Piece::Ruby(look, base, reading) if base.is_empty() => {
                    Bit::Text(look, reading.as_str().into())
                }
                Piece::Ruby(look, base, reading) => {
                    Bit::Text(look, format!("{base}\u{ff08}{reading}\u{ff09}").into())
                }
                Piece::Tab => Bit::Text(&PLAIN, "\u{a0}\u{a0}\u{a0}\u{a0}".into()),
                Piece::Break => Bit::Break,
                Piece::Picture(file, width, ..) => Bit::Picture(*file, *width),
                Piece::Note(n) => {
                    let at = self.called.iter().position(|c| c == n).unwrap_or_else(|| {
                        self.called.push(*n);
                        self.called.len() - 1
                    });
                    line.bits.push(Bit::Call(at));
                    line.bits.push(Bit::Text(&PLAIN, format!("[{}]", at + 1).into()));
                    Bit::LinkEnd
                }
                Piece::Link(to) => match to.strip_prefix('#') {
                    Some(mark) => {
                        linked = true;
                        Bit::Link(mark.to_owned())
                    }
                    None => continue,
                },
                Piece::LinkEnd if std::mem::take(&mut linked) => Bit::LinkEnd,
                Piece::LinkEnd => continue,
                Piece::Mark(name) if self.wanted.contains(name.as_str()) => Bit::Mark(name.clone()),
                Piece::Mark(_) => continue,
            };
            line.bits.push(bit);
        }
        if linked {
            line.bits.push(Bit::LinkEnd);
        }
        line
    }
}
