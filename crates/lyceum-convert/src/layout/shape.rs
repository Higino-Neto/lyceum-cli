//! Letters to glyphs.
use super::fonts::{is_invisible, Choice, Fonts};
use super::style::{Capitals, Inherited};
use rustc_hash::FxHashMap;
use rustybuzz::ttf_parser::Tag;
use rustybuzz::{Direction, Feature, UnicodeBuffer};
use std::rc::Rc;

/// Measures are in ems.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Glyph {
    pub id: u32,
    /// Bytes of the text it stands for.
    pub start: u32,
    pub end: u32,
    pub advance: f32,
    pub x: f32,
    pub y: f32,
}

/// A piece of text in one font, in the order it is seen.
#[derive(Debug, Default)]
pub(crate) struct Shape {
    pub glyphs: Vec<Glyph>,
    pub width: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    font: u16,
    rtl: bool,
    capitals: u8,
    ligatures: bool,
}

/// Fonts and what was already measured with them.
pub(crate) struct Shaper<'a> {
    pub fonts: &'a Fonts<'a>,
    words: FxHashMap<Key, FxHashMap<Box<str>, Rc<Shape>>>,
    choices: Vec<(Inherited, Rc<[Choice]>)>,
    buffer: Option<UnicodeBuffer>,
}

impl<'a> Shaper<'a> {
    pub fn new(fonts: &'a Fonts<'a>) -> Self {
        Shaper { fonts, words: FxHashMap::default(), choices: Vec::new(), buffer: None }
    }

    pub fn choices(&mut self, style: &Inherited) -> Rc<[Choice]> {
        let same = |s: &Inherited| {
            s.weight == style.weight && s.italic == style.italic && s.families == style.families
        };
        if let Some((_, found)) = self.choices.iter().find(|c| same(&c.0)) {
            return found.clone();
        }
        let found: Rc<[Choice]> = self.fonts.choose(style).into();
        self.choices.push((style.clone(), found.clone()));
        found
    }

    /// Splits text where the font has to change.
    pub fn split(&self, text: &str, choices: &[Choice], mut each: impl FnMut(usize, usize, Choice)) {
        let first = choices[0];
        let knows = |choice: &Choice, c: char| self.fonts.knows(*choice, c);
        let is_mark = |c: char| is_invisible(c) || unicode_normalization::char::is_combining_mark(c);
        let (mut start, mut current) = (0, None);
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            // A letter and its marks stay together.
            let after = at + c.len_utf8();
            let end = text[after..].find(|c| !is_mark(c)).map_or(text.len(), |n| after + n);
            let marks = &text[after..end];
            let whole = |f: &Choice| knows(f, c) && marks.chars().all(|m| is_invisible(m) || knows(f, m));
            let found = match current {
                Some(current) if is_mark(c) || c.is_whitespace() || current == first && whole(&first) => {
                    current
                }
                _ => {
                    let any = || choices.iter().find(|f| knows(f, c));
                    choices.iter().find(|f| whole(f)).or_else(any).copied().or(current).unwrap_or(first)
                }
            };
            if let Some(before) = current.filter(|b| *b != found) {
                each(start, at, before);
                start = at;
            }
            current = Some(found);
            at = end;
        }
        if start < text.len() {
            each(start, text.len(), current.unwrap_or(first));
        }
    }

    /// Whether small capitals must be imitated with large ones.
    pub fn imitates_capitals(&self, choice: Choice, capitals: Capitals) -> bool {
        capitals != Capitals::Normal && !self.fonts.list[choice.font as usize].has_small_capitals()
    }

    pub fn shape(
        &mut self,
        text: &str,
        font: u16,
        rtl: bool,
        capitals: Capitals,
        ligatures: bool,
    ) -> Rc<Shape> {
        let key = Key { font, rtl, capitals: capitals as u8, ligatures };
        let words = self.words.entry(key).or_default();
        if let Some(found) = words.get(text) {
            return found.clone();
        }
        let font = &self.fonts.list[font as usize];
        let mut buffer = self.buffer.take().unwrap_or_default();
        buffer.push_str(text);
        buffer.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
        buffer.guess_segment_properties();
        buffer.set_direction(if rtl { Direction::RightToLeft } else { Direction::LeftToRight });
        let on = |tag: &[u8; 4], value: u32| Feature::new(Tag::from_bytes(tag), value, ..);
        let mut features: Vec<Feature> = Vec::new();
        if capitals != Capitals::Normal {
            features.push(on(b"smcp", 1));
        }
        if capitals == Capitals::AllSmall {
            features.push(on(b"c2sc", 1));
        }
        if !ligatures {
            features.extend([on(b"liga", 0), on(b"clig", 0)]);
        }
        let output = rustybuzz::shape(&font.face, &features, buffer);
        let mut glyphs: Vec<Glyph> = output
            .glyph_infos()
            .iter()
            .zip(output.glyph_positions())
            .map(|(info, position)| Glyph {
                id: info.glyph_id,
                start: info.cluster,
                end: 0,
                advance: position.x_advance as f32 * font.scale,
                x: position.x_offset as f32 * font.scale,
                y: position.y_offset as f32 * font.scale,
            })
            .collect();
        // A cluster ends where the next in the text begins.
        let mut next = text.len() as u32;
        let mut seen = next;
        let mut finish = |glyph: &mut Glyph| {
            if glyph.start < seen {
                next = seen;
                seen = glyph.start;
            }
            glyph.end = next;
        };
        if rtl {
            glyphs.iter_mut().for_each(&mut finish);
        } else {
            glyphs.iter_mut().rev().for_each(&mut finish);
        }
        let width = glyphs.iter().map(|g| g.advance).sum();
        self.buffer = Some(output.clear());
        let shape = Rc::new(Shape { glyphs, width });
        words.insert(text.into(), shape.clone());
        shape
    }
}
