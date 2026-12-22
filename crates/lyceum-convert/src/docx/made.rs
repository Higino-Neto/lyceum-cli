//! What the writer of Word documents made, as blocks and runs, for formats
//! that say the same in other words: RTF and ODT.
use crate::book::Blob;
use crate::util::text::decode_references;

#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct Look {
    /// 0 for the usual letters, 1 without serifs, 2 for a typewriter's.
    pub font: u8,
    pub bold: bool,
    pub italic: bool,
    pub caps: bool,
    pub small_caps: bool,
    pub strike: bool,
    pub underline: bool,
    pub color: Option<[u8; 3]>,
    /// Half points; 0 for the paragraph's own.
    pub size: u16,
    /// 1 above the line, -1 below.
    pub raised: i8,
}

pub(crate) enum Piece {
    Text(Look, String),
    Tab,
    Break,
    /// The number of a file, its size in points and its description.
    Picture(usize, f32, f32, String),
    Note(usize),
    /// Characters and the reading that stands above them.
    Ruby(Look, String, String),
    /// An address, or a mark of the document after `#`.
    Link(String),
    LinkEnd,
    Mark(String),
}

/// Lengths are in twentieths of a point.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct Shape {
    pub keep_next: bool,
    pub page_break: bool,
    pub rule_below: bool,
    pub rtl: bool,
    pub before: i32,
    pub left: i32,
    pub right: i32,
    pub first_line: i32,
    /// `center`, `right`, `both` or `left`; empty for the usual.
    pub align: String,
}

#[derive(Default)]
pub(crate) struct Paragraph {
    /// `Heading1`, `TOC2`, or nothing.
    pub style: String,
    /// The list it is in, from 1, and its depth.
    pub list: Option<(usize, u8)>,
    pub shape: Shape,
    pub pieces: Vec<Piece>,
}

impl Paragraph {
    /// 1 to 6 for a title.
    pub fn title(&self) -> Option<u8> {
        self.style.strip_prefix("Heading")?.parse().ok()
    }
}

pub(crate) enum Block {
    Paragraph(Paragraph),
    Table(Table),
}

#[derive(Default)]
pub(crate) struct Table {
    pub bordered: bool,
    pub columns: usize,
    pub width: i32,
    pub rows: Vec<Row>,
}

#[derive(Default)]
pub(crate) struct Row {
    pub header: bool,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Merge {
    #[default]
    None,
    First,
    Below,
}

#[derive(Default)]
pub(crate) struct Cell {
    pub columns: usize,
    pub merge: Merge,
    pub fill: Option<[u8; 3]>,
    pub blocks: Vec<Block>,
}

pub(crate) struct Made {
    pub blocks: Vec<Block>,
    pub notes: Vec<Vec<Block>>,
    /// Name and bytes: JPEG, PNG or GIF.
    pub files: Vec<(String, Blob)>,
    /// Kind (bullets, numbers, letters, capitals, Roman small and large),
    /// first number and the depth it is for.
    pub lists: Vec<(u32, Option<u32>, u8)>,
}

/// The tags and the text of markup this library wrote itself.
struct Tags<'x> {
    rest: &'x str,
}

enum Token<'x> {
    /// Name, attributes, and whether it closes itself.
    Open(&'x str, &'x str, bool),
    Close(&'x str),
    Text(&'x str),
}

impl<'x> Iterator for Tags<'x> {
    type Item = Token<'x>;

    fn next(&mut self) -> Option<Token<'x>> {
        let end = self.rest.find('<')?;
        if end > 0 {
            let text = &self.rest[..end];
            self.rest = &self.rest[end..];
            return Some(Token::Text(text));
        }
        // A `>` inside a value is written as a reference.
        let close = self.rest.find('>')?;
        let tag = &self.rest[1..close];
        self.rest = &self.rest[close + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            return Some(Token::Close(name));
        }
        let (tag, empty) = tag.strip_suffix('/').map_or((tag, false), |t| (t, true));
        let (name, attributes) = tag.split_once(' ').unwrap_or((tag, ""));
        Some(Token::Open(name, attributes, empty))
    }
}

fn value(attributes: &str, name: &str) -> Option<String> {
    let mut rest = attributes;
    loop {
        let at = rest.find(name)?;
        let after = rest[at + name.len()..].strip_prefix("=\"");
        let starts = at == 0 || rest.as_bytes()[at - 1] == b' ';
        if let Some(after) = after.filter(|_| starts) {
            return decode_references(after.split('"').next()?).map(|v| v.into_owned());
        }
        rest = &rest[at + name.len()..];
    }
}

fn number(attributes: &str, name: &str) -> i32 {
    value(attributes, name).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn color(attributes: &str, name: &str) -> Option<[u8; 3]> {
    let digits = u32::from_str_radix(&value(attributes, name)?, 16).ok()?;
    let [_, r, g, b] = digits.to_be_bytes();
    Some([r, g, b])
}

struct Reader<'x> {
    tags: Tags<'x>,
    /// Id of a relationship, address or file, and whether it is an address.
    rels: Vec<(String, String, bool)>,
    files: &'x [(String, Blob)],
}

pub(super) fn read(
    document: &str,
    notes: &[Vec<u8>],
    rels: &str,
    files: Vec<(String, Blob)>,
    lists: Vec<(u32, Option<u32>, u8)>,
) -> Made {
    let related = Tags { rest: rels }.filter_map(|t| match t {
        Token::Open("Relationship", a, _) => {
            Some((value(a, "Id")?, value(a, "Target")?, a.contains("TargetMode=\"External\"")))
        }
        _ => None,
    });
    let rels: Vec<_> = related.collect();
    let all = |text: &str| Reader { tags: Tags { rest: text }, rels: rels.clone(), files: &files }.blocks("");
    let blocks = all(document);
    let notes = notes.iter().map(|n| all(&String::from_utf8_lossy(n))).collect();
    Made { blocks, notes, files, lists }
}

impl Reader<'_> {
    /// Blocks up to the closing tag of what holds them.
    fn blocks(&mut self, end: &str) -> Vec<Block> {
        let mut out = Vec::new();
        while let Some(token) = self.tags.next() {
            match token {
                Token::Open("w:p", _, false) => out.push(Block::Paragraph(self.paragraph())),
                Token::Open("w:p", _, true) => out.push(Block::Paragraph(Paragraph::default())),
                Token::Open("w:tbl", ..) => out.push(Block::Table(self.table())),
                Token::Close(name) if name == end => break,
                _ => {}
            }
        }
        out
    }

    fn paragraph(&mut self) -> Paragraph {
        let mut out = Paragraph::default();
        let mut look = Look::default();
        let mut picture = (0.0, 0.0, String::new());
        let mut field = false;
        let mut ruby: Option<(String, bool)> = None;
        while let Some(token) = self.tags.next() {
            let Token::Open(name, a, empty) = token else {
                match token {
                    Token::Close("w:p") => break,
                    Token::Close("w:hyperlink") => out.pieces.push(Piece::LinkEnd),
                    Token::Close("w:instrText") => field = false,
                    Token::Close("w:rt") => ruby.iter_mut().for_each(|r| r.1 = false),
                    Token::Close("w:ruby") => ruby = None,
                    Token::Text(text) if ruby.is_some() => {
                        let text =
                            decode_references(text).map_or_else(|| text.to_owned(), |t| t.into_owned());
                        if let Some((reading, above)) = &mut ruby {
                            if *above {
                                reading.push_str(&text);
                            } else {
                                let reading = std::mem::take(reading);
                                out.pieces.push(Piece::Ruby(look.clone(), text, reading));
                            }
                        }
                    }
                    Token::Text(text) if !field => {
                        let text =
                            decode_references(text).map_or_else(|| text.to_owned(), |t| t.into_owned());
                        out.pieces.push(Piece::Text(look.clone(), text));
                    }
                    _ => {}
                }
                continue;
            };
            let shape = &mut out.shape;
            match name {
                "w:pStyle" => out.style = value(a, "w:val").unwrap_or_default(),
                "w:keepNext" => shape.keep_next = true,
                "w:pageBreakBefore" => shape.page_break = true,
                "w:ilvl" => out.list = Some((0, number(a, "w:val") as u8)),
                "w:numId" => {
                    if let Some(list) = &mut out.list {
                        list.0 = number(a, "w:val") as usize;
                    }
                }
                "w:pBdr" => shape.rule_below = true,
                "w:bidi" => shape.rtl = true,
                "w:spacing" => shape.before = number(a, "w:before"),
                "w:ind" => {
                    (shape.left, shape.right) = (number(a, "w:left"), number(a, "w:right"));
                    shape.first_line = number(a, "w:firstLine") - number(a, "w:hanging");
                }
                "w:jc" => shape.align = value(a, "w:val").unwrap_or_default(),
                "w:r" => look = Look::default(),
                "w:rFonts" => look.font = if a.contains("Courier") { 2 } else { 1 },
                "w:b" => look.bold = true,
                "w:i" => look.italic = true,
                "w:caps" => look.caps = true,
                "w:smallCaps" => look.small_caps = true,
                "w:strike" => look.strike = true,
                "w:u" => look.underline = true,
                "w:color" => look.color = color(a, "w:val"),
                "w:sz" => look.size = number(a, "w:val") as u16,
                "w:vertAlign" => look.raised = if a.contains("super") { 1 } else { -1 },
                "w:ruby" => ruby = Some((String::new(), true)),
                "w:tab" => out.pieces.push(Piece::Tab),
                "w:br" => out.pieces.push(Piece::Break),
                "w:instrText" => field = !empty,
                "w:footnoteReference" => out.pieces.push(Piece::Note(number(a, "w:id").max(1) as usize - 1)),
                "w:bookmarkStart" => out.pieces.extend(value(a, "w:name").map(Piece::Mark)),
                "w:hyperlink" => {
                    let place = value(a, "w:anchor").map(|m| format!("#{m}"));
                    let id = value(a, "r:id");
                    let address =
                        || self.rels.iter().find(|r| Some(&r.0) == id.as_ref()).map(|r| r.1.clone());
                    out.pieces.push(Piece::Link(place.or_else(address).unwrap_or_default()));
                }
                "wp:extent" => {
                    let points =
                        |name| value(a, name).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0) / 12700.0;
                    (picture.0, picture.1) = (points("cx"), points("cy"));
                }
                "wp:docPr" => picture.2 = value(a, "descr").unwrap_or_default(),
                "a:blip" => {
                    let id = value(a, "r:embed");
                    let name = self.rels.iter().find(|r| Some(&r.0) == id.as_ref()).map(|r| &r.1);
                    let file = name.and_then(|n| self.files.iter().position(|f| f.0.ends_with(n.as_str())));
                    if let Some(file) = file {
                        let alt = std::mem::take(&mut picture.2);
                        out.pieces.push(Piece::Picture(file, picture.0, picture.1, alt));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn table(&mut self) -> Table {
        let mut out = Table::default();
        while let Some(token) = self.tags.next() {
            match token {
                Token::Open("w:tblStyle", a, _) => out.bordered = a.contains("TableGrid"),
                Token::Open("w:gridCol", a, _) => {
                    out.columns += 1;
                    out.width = number(a, "w:w");
                }
                Token::Open("w:tr", ..) => out.rows.push(Row::default()),
                Token::Open("w:tblHeader", ..) => {
                    out.rows.iter_mut().last().into_iter().for_each(|r| r.header = true)
                }
                Token::Open("w:tc", ..) => {
                    let mut cell = Cell { columns: 1, ..Cell::default() };
                    for token in self.tags.by_ref() {
                        match token {
                            Token::Open("w:gridSpan", a, _) => {
                                cell.columns = number(a, "w:val").max(1) as usize
                            }
                            Token::Open("w:vMerge", a, _) => {
                                cell.merge = if a.is_empty() { Merge::Below } else { Merge::First }
                            }
                            Token::Open("w:shd", a, _) => cell.fill = color(a, "w:fill"),
                            Token::Close("w:tcPr") => break,
                            _ => {}
                        }
                    }
                    cell.blocks = self.blocks("w:tc");
                    if let Some(row) = out.rows.last_mut() {
                        row.cells.push(cell);
                    }
                }
                Token::Close("w:tbl") => break,
                _ => {}
            }
        }
        out
    }
}

/// The marker of an item: the sign of its list and how many came before.
pub(crate) fn marker(kind: u32, count: u32) -> String {
    use crate::util::numbers::{letters, roman};
    match kind {
        0 => "\u{2022}".into(),
        2 => format!("{}.", letters(count, false)),
        3 => format!("{}.", letters(count, true)),
        4 => format!("{}.", roman(count).to_lowercase()),
        5 => format!("{}.", roman(count)),
        _ => format!("{count}."),
    }
}
