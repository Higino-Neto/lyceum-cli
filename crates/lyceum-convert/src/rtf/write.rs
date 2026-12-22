//! Rich Text out: plain ASCII, with a real list table, footnotes, bookmarks
//! and tables, so that word processors can go on editing.
use crate::book::Book;
use crate::docx::made::{marker, Block, Cell, Look, Made, Merge, Paragraph, Piece, Shape, Table};
use crate::error::Error;
use crate::images::{self, Limits};
use rustc_hash::FxHashMap;
use std::fmt::Write as _;
use std::io::Write;

const PICTURES: Limits = Limits { formats: &["image/jpeg", "image/png"], edge: 4096, bytes: 20 << 20 };
/// Half points, by level of title.
const SIZES: [u16; 6] = [36, 32, 28, 26, 24, 24];
/// Written out whenever this much is waiting.
const FLUSH: usize = 1 << 20;

fn push(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\\' | '{' | '}' => out.extend(['\\', c]),
            ' '..='~' => out.push(c),
            '\t' => out.push_str("\\tab "),
            '\n' | '\r' => out.push(' '),
            c if (c as u32) < 0x20 => {}
            c => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{}?", *unit as i16);
                }
            }
        }
    }
}

struct Writer<'m, 'o> {
    made: &'m Made,
    colors: FxHashMap<[u8; 3], usize>,
    counts: Vec<u32>,
    text: String,
    out: &'o mut dyn Write,
}

pub(crate) fn write(book: &Book, out: &mut dyn Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let mut order = Vec::new();
    colors(&made.blocks, &mut order);
    made.notes.iter().for_each(|n| colors(n, &mut order));
    let mut seen = FxHashMap::default();
    let mut table = String::from("{\\colortbl;");
    for color in order {
        let next = seen.len() + 1;
        seen.entry(color).or_insert_with(|| {
            let _ = write!(table, "\\red{}\\green{}\\blue{};", color[0], color[1], color[2]);
            next
        });
    }
    let counts = made.lists.iter().map(|l| l.1.unwrap_or(1)).collect();
    let mut writer = Writer { made: &made, colors: seen, counts, text: String::new(), out };
    writer.head(book, &table);
    writer.blocks(&made.blocks, 0)?;
    writer.text.push_str("}\n");
    writer.flush(0)
}

fn colors(blocks: &[Block], out: &mut Vec<[u8; 3]>) {
    for block in blocks {
        match block {
            Block::Paragraph(p) => out.extend(p.pieces.iter().filter_map(|piece| match piece {
                Piece::Text(look, _) => look.color,
                _ => None,
            })),
            Block::Table(t) => t.rows.iter().flat_map(|r| &r.cells).for_each(|cell| {
                out.extend(cell.fill);
                colors(&cell.blocks, out);
            }),
        }
    }
}

impl Writer<'_, '_> {
    fn flush(&mut self, limit: usize) -> Result<(), Error> {
        if self.text.len() > limit {
            self.out.write_all(self.text.as_bytes()).map_err(Error::output)?;
            self.text.clear();
        }
        Ok(())
    }

    fn head(&mut self, book: &Book, colors: &str) {
        let out = &mut self.text;
        out.push_str(
            "{\\rtf1\\ansi\\ansicpg1252\\uc1\\deff0\n{\\fonttbl{\\f0\\froman\\fcharset0 Times New Roman;}\
             {\\f1\\fswiss\\fcharset0 Arial;}{\\f2\\fmodern\\fcharset0 Courier New;}}\n",
        );
        out.push_str(colors);
        out.push_str("}\n{\\stylesheet{\\s0\\f0\\fs24 Normal;}");
        for (n, size) in SIZES.iter().enumerate() {
            let _ = write!(
                out,
                "{{\\s{0}\\keepn\\sb240\\sa120\\outlinelevel{n}\\b\\f0\\fs{size}\\sbasedon0\\snext0 heading {0};}}",
                n + 1
            );
        }
        for level in 1..=9 {
            let left = (level - 1) * 240;
            let _ = write!(
                out,
                "{{\\s{}\\li{left}\\sa60\\f0\\fs24\\sbasedon0\\snext0 toc {level};}}",
                level + 10
            );
        }
        out.push_str(
            "{\\s20\\sb480\\sa120\\b\\f0\\fs36\\sbasedon0\\snext0 TOC Heading;}\
             {\\s21\\sa40\\f0\\fs20\\sbasedon0 footnote text;}}\n",
        );
        if !self.made.lists.is_empty() {
            out.push_str("{\\*\\listtable");
            for kind in 0..6 {
                let _ = write!(out, "{{\\list\\listtemplateid{0}\\listhybrid", kind + 1);
                for level in 0..9 {
                    let (format, sign) = match kind {
                        0 => (23, "\\'01\\u8226 ?;}{\\levelnumbers;".to_owned()),
                        _ => {
                            ([0, 4, 3, 2, 1][kind - 1], format!("\\'02\\'0{level}.;}}{{\\levelnumbers\\'01;"))
                        }
                    };
                    let _ = write!(
                        out,
                        "{{\\listlevel\\levelnfc{format}\\levelnfcn{format}\\leveljc0\\levelfollow0\\levelstartat1\
                         {{\\leveltext{sign}}}\\fi-360\\li{}}}",
                        720 * (level + 1)
                    );
                }
                let _ = write!(out, "{{\\listname ;}}\\listid{}}}", kind + 1);
            }
            out.push_str("}\n{\\*\\listoverridetable");
            for (n, (kind, start, level)) in self.made.lists.iter().enumerate() {
                // Every list starts anew, though its kind is shared.
                let levels = *level as usize + 1;
                let _ = write!(out, "{{\\listoverride\\listid{}\\listoverridecount{levels}", kind + 1);
                for at in 0..levels {
                    let from = if at + 1 == levels { start.unwrap_or(1) } else { 1 };
                    let _ = write!(out, "{{\\lfolevel\\listoverridestartat\\levelstartat{from}}}");
                }
                let _ = write!(out, "\\ls{}}}", n + 1);
            }
            out.push_str("}\n");
        }
        out.push_str("{\\info");
        let authors: Vec<&str> = book.metadata.authors().map(|a| a.name.as_str()).collect();
        let facts = [
            ("title", book.metadata.title.clone()),
            ("author", authors.join("; ")),
            ("keywords", book.metadata.subjects.join(", ")),
            ("doccomm", book.metadata.description.clone().unwrap_or_default()),
        ];
        for (name, value) in facts.iter().filter(|f| !f.1.is_empty()) {
            let _ = write!(out, "{{\\{name} ");
            push(out, value);
            out.push('}');
        }
        // An A4 page with margins of an inch.
        out.push_str(
            "}\n\\paperw11906\\paperh16838\\margl1440\\margr1440\\margt1440\\margb1440\\widowctrl\\fet0\n",
        );
    }

    /// Blocks at a depth of tables. The last paragraph of a cell is left
    /// open, for the cell to close.
    fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<(), Error> {
        for (n, block) in blocks.iter().enumerate() {
            match block {
                Block::Paragraph(p) => {
                    self.paragraph(p, depth)?;
                    if depth == 0 || n + 1 < blocks.len() {
                        self.text.push_str("\\par\n");
                    }
                }
                Block::Table(t) => self.table(t, depth + 1)?,
            }
            self.flush(FLUSH)?;
        }
        Ok(())
    }

    fn paragraph(&mut self, p: &Paragraph, depth: usize) -> Result<(), Error> {
        let Shape { keep_next, page_break, rule_below, rtl, before, left, right, first_line, align } =
            &p.shape;
        let mut size = 24;
        let out = &mut self.text;
        out.push_str("\\pard\\plain");
        if depth > 0 {
            out.push_str("\\intbl");
        }
        if depth > 1 {
            let _ = write!(out, "\\itap{depth}");
        }
        let (mut left, mut first, mut bold) = (*left, *first_line, false);
        let mut space = (*before, 0);
        if let Some(level) = p.title() {
            size = SIZES[usize::from(level.clamp(1, 6)) - 1];
            let _ = write!(out, "\\s{level}\\outlinelevel{}\\keepn", level - 1);
            (bold, space) = (true, (space.0.max(240), 120));
        } else if p.style == "TOCHeading" {
            out.push_str("\\s20");
            (size, bold, space) = (36, true, (480, 120));
        } else if let Some(level) = p.style.strip_prefix("TOC").and_then(|l| l.parse::<i32>().ok()) {
            let _ = write!(out, "\\s{}", level + 10);
            (left, space.1) = (left + (level - 1) * 240, 60);
        } else if p.style == "FootnoteText" {
            out.push_str("\\s21");
            (size, space.1) = (20, 40);
        }
        if *keep_next && p.title().is_none() {
            out.push_str("\\keepn");
        }
        if *page_break && depth == 0 {
            out.push_str("\\pagebb");
        }
        if *rule_below {
            out.push_str("\\brdrb\\brdrs\\brdrw15\\brsp20");
        }
        if *rtl {
            out.push_str("\\rtlpar");
        }
        let mut sign = None;
        if let Some((list, level)) = p.list {
            if let Some(kind) = self.made.lists.get(list.wrapping_sub(1)) {
                let count = &mut self.counts[list - 1];
                sign = Some(marker(kind.0, *count));
                *count += 1;
                let _ = write!(out, "\\ls{list}\\ilvl{level}");
                if left == 0 {
                    left = 720 * (i32::from(level) + 1);
                }
                first = -360;
            }
        }
        for (word, value) in [("li", left), ("ri", *right), ("fi", first), ("sb", space.0), ("sa", space.1)] {
            if value != 0 {
                let _ = write!(out, "\\{word}{value}");
            }
        }
        out.push_str("\\sl264\\slmult1");
        out.push_str(match align.as_str() {
            "center" => "\\qc",
            "right" | "end" => "\\qr",
            "both" => "\\qj",
            _ => "",
        });
        let _ = write!(out, "{}\\f0\\fs{size} ", if bold { "\\b" } else { "" });
        if let Some(sign) = sign {
            out.push_str("{\\listtext ");
            push(out, &sign);
            out.push_str("\\tab}");
        }
        self.pieces(&p.pieces)
    }

    fn pieces(&mut self, pieces: &[Piece]) -> Result<(), Error> {
        let made = self.made;
        let mut open = 0;
        for piece in pieces {
            let out = &mut self.text;
            match piece {
                Piece::Text(look, text) => {
                    if *look == Look::default() {
                        push(out, text);
                        continue;
                    }
                    out.push('{');
                    self.look(look);
                    self.text.push(' ');
                    push(&mut self.text, text);
                    self.text.push('}');
                }
                Piece::Ruby(look, base, reading) => {
                    out.push('{');
                    self.look(look);
                    self.text.push(' ');
                    push(&mut self.text, &format!("{base}\u{ff08}{reading}\u{ff09}"));
                    self.text.push('}');
                }
                Piece::Tab => out.push_str("\\tab "),
                Piece::Break => out.push_str("\\line "),
                Piece::Mark(name) => {
                    let _ = write!(out, "{{\\*\\bkmkstart {name}}}{{\\*\\bkmkend {name}}}");
                }
                Piece::Link(target) => {
                    out.push_str("{\\field{\\*\\fldinst{HYPERLINK ");
                    let target = match target.strip_prefix('#') {
                        Some(mark) => {
                            out.push_str("\\\\l ");
                            mark
                        }
                        None => target,
                    };
                    out.push('"');
                    push(out, &target.replace('"', "%22"));
                    out.push_str("\"}}{\\fldrslt{");
                    open += 1;
                }
                Piece::LinkEnd if open > 0 => {
                    out.push_str("}}}");
                    open -= 1;
                }
                Piece::LinkEnd => {}
                Piece::Picture(file, width, height, alt) => self.picture(*file, *width, *height, alt)?,
                Piece::Note(n) => {
                    out.push_str("{\\super\\chftn}{\\footnote ");
                    if let Some(note) = made.notes.get(*n) {
                        for (i, block) in note.iter().enumerate() {
                            match block {
                                Block::Paragraph(p) => {
                                    if i > 0 {
                                        self.text.push_str("\\par\n");
                                    }
                                    let (style, shape) = ("FootnoteText".into(), p.shape.clone());
                                    self.paragraph(&Paragraph { style, shape, ..Paragraph::default() }, 0)?;
                                    if i == 0 {
                                        self.text.push_str("{\\super\\chftn}");
                                    }
                                    self.pieces(&p.pieces)?;
                                }
                                // No tables in notes: their words, a line for each cell.
                                Block::Table(t) => {
                                    for cell in t.rows.iter().flat_map(|r| &r.cells) {
                                        for block in &cell.blocks {
                                            if let Block::Paragraph(p) = block {
                                                self.text.push_str("\\par\n");
                                                self.paragraph(p, 0)?;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    self.text.push('}');
                }
            }
        }
        (0..open).for_each(|_| self.text.push_str("}}}"));
        Ok(())
    }

    fn look(&mut self, look: &Look) {
        let out = &mut self.text;
        if look.font > 0 {
            let _ = write!(out, "\\f{}", look.font);
        }
        let flags = [
            (look.bold, "\\b"),
            (look.italic, "\\i"),
            (look.caps, "\\caps"),
            (look.small_caps, "\\scaps"),
            (look.strike, "\\strike"),
            (look.underline, "\\ul"),
            (look.raised > 0, "\\super"),
            (look.raised < 0, "\\sub"),
        ];
        flags.iter().filter(|f| f.0).for_each(|f| out.push_str(f.1));
        if let Some(color) = look.color.and_then(|c| self.colors.get(&c)) {
            let _ = write!(out, "\\cf{color}");
        }
        if look.size > 0 {
            let _ = write!(out, "\\fs{}", look.size);
        }
        // Something must stand between the brace and the space.
        if out.ends_with('{') {
            out.push_str("\\plain");
        }
    }

    fn picture(&mut self, file: usize, width: f32, height: f32, alt: &str) -> Result<(), Error> {
        let (name, data) = &self.made.files[file];
        let bytes = data.bytes();
        let kind = match name.rsplit('.').next() {
            Some("jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            _ => "image/png",
        };
        let Ok(changed) = images::prepare(&bytes, kind, &PICTURES, &|_| None) else { return Ok(()) };
        let (bytes, kind) = match &changed {
            Some((bytes, kind)) => (&bytes[..], &kind[..]),
            None => (&bytes[..], kind),
        };
        let Some((wide, high)) = images::dimensions(bytes, kind) else { return Ok(()) };
        let out = &mut self.text;
        out.push_str("{\\*\\shppict{\\pict");
        if !alt.is_empty() {
            out.push_str("{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv ");
            push(out, alt);
            out.push_str("}}}");
        }
        let _ = writeln!(
            out,
            "\\{}\\picw{wide:.0}\\pich{high:.0}\\picwgoal{:.0}\\pichgoal{:.0}",
            if kind == "image/jpeg" { "jpegblip" } else { "pngblip" },
            width * 20.0,
            height * 20.0
        );
        for part in bytes.chunks(64 << 10) {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            for &byte in part {
                self.text.push(HEX[usize::from(byte >> 4)] as char);
                self.text.push(HEX[usize::from(byte & 15)] as char);
            }
            self.flush(FLUSH)?;
        }
        self.text.push_str("}}");
        Ok(())
    }

    fn row(&mut self, table: &Table, cells: &[Cell], header: bool) {
        let out = &mut self.text;
        out.push_str("\\trowd\\trgaph108\\trleft0");
        if header {
            out.push_str("\\trhdr");
        }
        let mut edge = 0;
        for cell in cells {
            out.push_str(match cell.merge {
                Merge::None => "",
                Merge::First => "\\clvmgf",
                Merge::Below => "\\clvmrg",
            });
            if table.bordered {
                for side in ["t", "l", "b", "r"] {
                    let _ = write!(out, "\\clbrdr{side}\\brdrs\\brdrw10");
                }
            }
            if let Some(color) = cell.fill.and_then(|c| self.colors.get(&c)) {
                let _ = write!(out, "\\clcbpat{color}");
            }
            edge += table.width.max(1) * cell.columns as i32;
            let _ = write!(out, "\\cellx{edge}");
        }
    }

    fn table(&mut self, table: &Table, depth: usize) -> Result<(), Error> {
        for row in &table.rows {
            if row.cells.is_empty() {
                continue;
            }
            if depth == 1 {
                self.row(table, &row.cells, row.header);
                self.text.push('\n');
            }
            for cell in &row.cells {
                self.blocks(&cell.blocks, depth)?;
                // A cell ends in a paragraph of its own level.
                if !matches!(cell.blocks.last(), Some(Block::Paragraph(_))) {
                    self.paragraph(&Paragraph::default(), depth)?;
                }
                self.text.push_str(if depth == 1 { "\\cell\n" } else { "\\nestcell\n" });
            }
            if depth == 1 {
                self.text.push_str("\\row\n");
            } else {
                self.text.push_str("{\\*\\nesttableprops");
                self.row(table, &row.cells, row.header);
                self.text.push_str("\\nestrow}{\\nonesttables\\par}\n");
            }
        }
        Ok(())
    }
}
