//! Properties of letters and paragraphs: lists of changes, each a number
//! that says what changes and how long its value is.
use super::cfb::{u16_at, u32_at};
use crate::book::build::escape_attribute;
use std::fmt::Write;

/// Each change, with its value.
pub(super) fn changes(mut list: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let what = u16_at(list, 0)?;
        let rest = &list[2..];
        let (skip, length) = match what >> 13 {
            0 | 1 => (0, 1),
            3 => (0, 4),
            7 => (0, 3),
            // Definitions of tables are long.
            6 if what == 0xd608 => (2, usize::from(u16_at(rest, 0)?).checked_sub(1)?),
            6 => (1, usize::from(*rest.first()?)),
            _ => (0, 2),
        };
        // Tab stops too many for the length to say end what can be read.
        let value = rest.get(skip..skip + length)?;
        list = &rest[skip + length..];
        Some((what, value))
    })
}

const COLORS: [&str; 17] = [
    "auto", "000000", "0000FF", "00FFFF", "00FF00", "FF00FF", "FF0000", "FFFF00", "FFFFFF", "000080",
    "008080", "008000", "800080", "800000", "808000", "808080", "C0C0C0",
];
const MARKERS: [&str; 17] = [
    "none",
    "black",
    "blue",
    "cyan",
    "green",
    "magenta",
    "red",
    "yellow",
    "white",
    "darkBlue",
    "darkCyan",
    "darkGreen",
    "darkMagenta",
    "darkRed",
    "darkYellow",
    "darkGray",
    "lightGray",
];

/// What is on or off, as OOXML names it.
pub(super) const SWITCHES: [(&str, u16); 8] = [
    ("b", 0x0835),
    ("i", 0x0836),
    ("strike", 0x0837),
    ("smallCaps", 0x083a),
    ("caps", 0x083b),
    ("vanish", 0x083c),
    ("dstrike", 0x2a53),
    ("rtl", 0x085a),
];

#[derive(Default, Clone)]
pub(super) struct Letters {
    pub switches: [Option<bool>; 8],
    pub size: Option<u16>,
    pub language: Option<u16>,
    pub style: Option<u16>,
    /// A letter that stands for something else.
    pub special: bool,
    /// Where the picture is.
    pub picture: Option<u32>,
    /// The picture is the data of a field.
    pub data: bool,
    /// A letter of a font of signs.
    pub symbol: Option<(u16, u16)>,
    pub font: Option<u16>,
    pub removed: bool,
    underline: Option<bool>,
    color: Option<String>,
    marker: Option<&'static str>,
    vertical: Option<&'static str>,
}

impl Letters {
    /// `base` is what the style of the paragraph has on.
    pub fn apply(&mut self, list: &[u8], base: &[Option<bool>; 8]) {
        for (what, value) in changes(list) {
            let first = value.first().copied().unwrap_or(0);
            let word = u16_at(value, 0).unwrap_or(0);
            if let Some(n) = SWITCHES.iter().position(|s| s.1 == what) {
                self.switches[n] = match first {
                    0x80 => None,
                    0x81 => Some(!base[n].unwrap_or(false)),
                    on => Some(on != 0),
                };
                continue;
            }
            match what {
                0x0800 => self.removed = first != 0,
                0x0806 => self.data = first != 0,
                0x0855 => self.special = first != 0,
                0x2a3e => self.underline = Some(first != 0 && first != 5),
                0x2a48 => {
                    self.vertical = Some(match first {
                        1 => "superscript",
                        2 => "subscript",
                        _ => "baseline",
                    })
                }
                0x2a42 => self.color = COLORS.get(usize::from(first)).map(|c| (*c).to_owned()),
                0x6870 => {
                    self.color = value.first_chunk::<4>().map(|[r, g, b, auto]| match auto {
                        0 => format!("{r:02X}{g:02X}{b:02X}"),
                        _ => "auto".to_owned(),
                    })
                }
                0x2a0c => self.marker = MARKERS.get(usize::from(first)).copied(),
                0x4a30 => self.style = Some(word),
                0x4a43 => self.size = Some(word),
                0x486d | 0x4873 => self.language = Some(word),
                0x6a03 => (self.picture, self.special) = (u32_at(value, 0), true),
                0x6a09 => {
                    self.symbol = u16_at(value, 2).map(|c| (word, c));
                    self.special = true;
                }
                0x4a4f => self.font = Some(word),
                _ => {}
            }
        }
    }

    pub fn write(&self, out: &mut String) {
        for (on, (name, _)) in self.switches.iter().zip(SWITCHES) {
            if let Some(on) = on {
                let _ = write!(out, "<{name} val=\"{}\"/>", u8::from(*on));
            }
        }
        let mut say = |name: &str, value: Option<&str>| {
            if let Some(value) = value {
                let _ = write!(out, "<{name} val=\"{value}\"/>");
            }
        };
        say("u", self.underline.map(|u| if u { "single" } else { "none" }));
        say("vertAlign", self.vertical);
        say("color", self.color.as_deref());
        say("highlight", self.marker);
        say("sz", self.size.map(|s| s.to_string()).as_deref());
        say("lang", self.language.and_then(language));
        say("rStyle", self.style.filter(|s| *s != 10).map(|s| format!("S{s}")).as_deref());
    }
}

#[derive(Default, Clone)]
pub(super) struct Paragraph {
    pub style: u16,
    /// Tables around it.
    pub depth: u32,
    /// The mark at its end closes a row, or a cell of a table in a table.
    pub row_end: bool,
    pub inner_cell: bool,
    pub cells: Vec<Cell>,
    align: Option<(u8, bool)>,
    left: Option<i16>,
    right: Option<i16>,
    first: Option<i16>,
    before: Option<u16>,
    after: Option<u16>,
    line: Option<(i16, bool)>,
    page: Option<bool>,
    outline: Option<u8>,
    level: Option<u8>,
    list: Option<u16>,
    right_to_left: Option<bool>,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Cell {
    /// Its edges, in twips.
    pub from: i16,
    pub to: i16,
    /// Goes on with the cell before it.
    pub joined: bool,
    /// Starts a cell of many rows, or goes on with one.
    pub down: Option<bool>,
}

impl Paragraph {
    /// `far` has the lists that are too long for their place.
    pub fn apply(&mut self, list: &[u8], far: &[u8]) {
        for (what, value) in changes(list) {
            let first = value.first().copied().unwrap_or(0);
            let word = u16_at(value, 0).unwrap_or(0);
            let on = first != 0;
            match what {
                0x6645 | 0x6646 => {
                    let list = u32_at(value, 0).and_then(|at| {
                        let at = at as usize;
                        far.get(at + 2..at + 2 + usize::from(u16_at(far, at)?))
                    });
                    // Such a list has no other in it.
                    if let Some(list) =
                        list.filter(|l| changes(l).all(|c| c.0 >> 1 != 0x6646 >> 1 && c.0 != 0x6645))
                    {
                        self.apply(list, &[]);
                    }
                }
                0x4600 => self.style = word,
                0x2403 => self.align = Some((first, true)),
                0x2461 => self.align = Some((first, false)),
                0x2416 => self.depth = if on { self.depth.max(1) } else { 0 },
                0x6649 => self.depth = u32_at(value, 0).unwrap_or(0).min(32),
                0x2417 | 0x244c => self.row_end = on,
                0x244b => self.inner_cell = on,
                0x840f | 0x845e => self.left = Some(word as i16),
                0x840e | 0x845d => self.right = Some(word as i16),
                0x8411 | 0x8460 => self.first = Some(word as i16),
                0xa413 => self.before = Some(word),
                0xa414 => self.after = Some(word),
                0x6412 => self.line = Some((word as i16, u16_at(value, 2) == Some(1))),
                0x2407 => self.page = Some(on),
                0x2640 => self.outline = Some(first),
                0x260a => self.level = Some(first),
                0x460b => self.list = Some(word),
                0x2441 => self.right_to_left = Some(on),
                0xd608 => self.cells = cells(value).unwrap_or_default(),
                _ => {}
            }
        }
    }

    pub fn write(&self, out: &mut String) {
        if let Some((align, on_page)) = self.align {
            // On the page left is left; for the text it is where lines start.
            let swap = on_page && self.right_to_left == Some(true);
            let name = match align {
                0 if swap => "right",
                2 if swap => "left",
                0 => "left",
                1 => "center",
                2 => "right",
                _ => "both",
            };
            let _ = write!(out, "<jc val=\"{name}\"/>");
        }
        let mut say = |tag: &str, values: &[(&str, Option<i32>)]| {
            if values.iter().any(|v| v.1.is_some()) {
                let _ = write!(out, "<{tag}");
                for (name, value) in values.iter().filter_map(|v| Some((v.0, v.1?))) {
                    let _ = write!(out, " {name}=\"{value}\"");
                }
                out.push_str("/>");
            }
        };
        let first = self.first.map(i32::from);
        say(
            "ind",
            &[
                ("left", self.left.map(i32::from)),
                ("right", self.right.map(i32::from)),
                ("firstLine", first.filter(|f| *f >= 0)),
                ("hanging", first.filter(|f| *f < 0).map(|f| -f)),
            ],
        );
        say(
            "spacing",
            &[
                ("before", self.before.map(i32::from)),
                ("after", self.after.map(i32::from)),
                ("line", self.line.filter(|l| l.1).map(|l| l.0.into())),
            ],
        );
        say("pageBreakBefore", &[("val", self.page.map(i32::from))]);
        say("bidi", &[("val", self.right_to_left.map(i32::from))]);
        say("outlineLvl", &[("val", self.outline.map(i32::from))]);
        if self.list.is_some() || self.level.is_some() {
            out.push_str("<numPr>");
            if let Some(level) = self.level {
                let _ = write!(out, "<ilvl val=\"{level}\"/>");
            }
            // Numbers this high say that the marker is not shown.
            if let Some(list) = self.list {
                let _ = write!(out, "<numId val=\"{}\"/>", if list < 0x7ff { list } else { 0 });
            }
            out.push_str("</numPr>");
        }
    }
}

fn cells(definition: &[u8]) -> Option<Vec<Cell>> {
    let count = usize::from(*definition.first()?);
    let edge = |n: usize| u16_at(definition, 1 + 2 * n).map(|e| e as i16);
    let mut cells = Vec::new();
    for n in 0..count {
        let flags = u16_at(definition, 1 + 2 * (count + 1) + 20 * n).unwrap_or(0);
        cells.push(Cell {
            from: edge(n)?,
            to: edge(n + 1)?,
            joined: flags & 3 == 2,
            down: match flags >> 5 & 3 {
                0 => None,
                1 => Some(false),
                _ => Some(true),
            },
        });
    }
    Some(cells)
}

/// The language of a Windows number.
pub(super) fn language(number: u16) -> Option<&'static str> {
    Some(match number {
        0x0416 => "pt-BR",
        0x0816 => "pt-PT",
        0x0409 => "en-US",
        0x0809 => "en-GB",
        0x0404 => "zh-TW",
        _ => match number & 0x3ff {
            0x01 => "ar",
            0x02 => "bg",
            0x03 => "ca",
            0x04 => "zh",
            0x05 => "cs",
            0x06 => "da",
            0x07 => "de",
            0x08 => "el",
            0x09 => "en",
            0x0a => "es",
            0x0b => "fi",
            0x0c => "fr",
            0x0d => "he",
            0x0e => "hu",
            0x0f => "is",
            0x10 => "it",
            0x11 => "ja",
            0x12 => "ko",
            0x13 => "nl",
            0x14 => "no",
            0x15 => "pl",
            0x16 => "pt",
            0x18 => "ro",
            0x19 => "ru",
            0x1b => "sk",
            0x1d => "sv",
            0x1e => "th",
            0x1f => "tr",
            0x21 => "id",
            0x22 => "uk",
            0x24 => "sl",
            0x25 => "et",
            0x26 => "lv",
            0x27 => "lt",
            0x29 => "fa",
            0x2a => "vi",
            0x2d => "eu",
            0x36 => "af",
            0x39 => "hi",
            0x56 => "gl",
            0x76 => "la",
            _ => return None,
        },
    })
}

pub(super) fn attribute(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    escape_attribute(&text)
}
