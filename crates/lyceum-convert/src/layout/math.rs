//! Formulas: MathML set with the measures that a mathematical font carries.
use super::flow::{Context, Inset};
use super::fonts::Choice;
use super::galley::{Draw, Galley, Item, Run};
use super::shape::Glyph;
use super::style::{Capitals, Color, Style};
use crate::book::{Document, Node};
use rustybuzz::ttf_parser::{math::GlyphAssembly, GlyphId};
use std::sync::Arc;

/// Deeper formulas are nonsense, and would exhaust the stack.
const MAX_DEPTH: usize = 60;

/// A piece of formula around its base line. Positive heights are above it.
#[derive(Default)]
struct Piece {
    marks: Vec<Mark>,
    width: f32,
    ascent: f32,
    descent: f32,
    class: Class,
    /// Leaning of the last letter, which what is above must follow.
    lean: f32,
}

enum Mark {
    Letters { x: f32, y: f32, size: f32, text: String, glyphs: Vec<Glyph> },
    Rule { x: f32, y: f32, width: f32, thickness: f32 },
}

/// How a piece keeps its distance from the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Class {
    #[default]
    Plain,
    Name,
    Relation,
    Binary,
    Comma,
    Open,
    Close,
    Large,
    Blank,
}

fn class(c: char) -> Class {
    match c {
        '=' | '<' | '>' | ':' | '∈' | '∉' | '∋' | '∝' | '∣' | '∥' | '≔' => Class::Relation,
        '\u{2190}'..='\u{21ff}'
        | '\u{223c}'..='\u{2292}'
        | '\u{22a2}'..='\u{22b3}'
        | '\u{27f5}'..='\u{27ff}'
        | '\u{2a7d}'
        | '\u{2a7e}' => Class::Relation,
        '+'
        | '−'
        | '-'
        | '±'
        | '∓'
        | '×'
        | '÷'
        | '·'
        | '∗'
        | '*'
        | '∘'
        | '∙'
        | '∪'
        | '∩'
        | '∧'
        | '∨'
        | '⋅'
        | '∖'
        | '\u{2293}'..='\u{22a1}'
        | '⋆' => Class::Binary,
        ',' | ';' => Class::Comma,
        '(' | '[' | '{' | '⟨' | '⌈' | '⌊' | '⟦' => Class::Open,
        ')' | ']' | '}' | '⟩' | '⌉' | '⌋' | '⟧' => Class::Close,
        '∑' | '∏' | '∐' | '∫'..='∳' | '⋀'..='⋃' | '⨀'..='⨌' => Class::Large,
        _ => Class::Plain,
    }
}

fn is_integral(c: char) -> bool {
    ('∫'..='∳').contains(&c)
}

fn stretches(c: char) -> bool {
    matches!(class(c), Class::Open | Class::Close) || matches!(c, '|' | '‖' | '∣' | '∥')
}

/// Letters of mathematical alphabets, for a base letter.
fn styled(c: char, variant: &str) -> char {
    let (capital, small): (u32, u32) = match variant {
        "italic" => (0x1d434, 0x1d44e),
        "bold" => (0x1d400, 0x1d41a),
        "bold-italic" => (0x1d468, 0x1d482),
        "double-struck" => (0x1d538, 0x1d552),
        "script" | "bold-script" => (0x1d49c, 0x1d4b6),
        "fraktur" | "bold-fraktur" => (0x1d504, 0x1d51e),
        "sans-serif" => (0x1d5a0, 0x1d5ba),
        "monospace" => (0x1d670, 0x1d68a),
        _ => return c,
    };
    // Letters that had a place of their own before these alphabets.
    let early = match (variant, c) {
        ("italic", 'h') => 'ℎ',
        ("double-struck", 'C') => 'ℂ',
        ("double-struck", 'H') => 'ℍ',
        ("double-struck", 'N') => 'ℕ',
        ("double-struck", 'P') => 'ℙ',
        ("double-struck", 'Q') => 'ℚ',
        ("double-struck", 'R') => 'ℝ',
        ("double-struck", 'Z') => 'ℤ',
        ("script", 'B') => 'ℬ',
        ("script", 'E') => 'ℰ',
        ("script", 'F') => 'ℱ',
        ("script", 'H') => 'ℋ',
        ("script", 'I') => 'ℐ',
        ("script", 'L') => 'ℒ',
        ("script", 'M') => 'ℳ',
        ("script", 'R') => 'ℛ',
        ("script", 'e') => 'ℯ',
        ("script", 'g') => 'ℊ',
        ("script", 'o') => 'ℴ',
        ("fraktur", 'C') => 'ℭ',
        ("fraktur", 'H') => 'ℌ',
        ("fraktur", 'I') => 'ℑ',
        ("fraktur", 'R') => 'ℜ',
        ("fraktur", 'Z') => 'ℨ',
        _ => c,
    };
    if early != c {
        return early;
    }
    let code = match c {
        'A'..='Z' => capital + (c as u32 - 'A' as u32),
        'a'..='z' => small + (c as u32 - 'a' as u32),
        '0'..='9' if variant == "bold" => 0x1d7ce + (c as u32 - '0' as u32),
        'α'..='ω' if variant == "italic" => 0x1d6fc + (c as u32 - 'α' as u32),
        'α'..='ω' if variant == "bold" => 0x1d6c2 + (c as u32 - 'α' as u32),
        'ϕ' if variant == "italic" => 0x1d719,
        'ϵ' if variant == "italic" => 0x1d716,
        _ => return c,
    };
    char::from_u32(code).unwrap_or(c)
}

impl Piece {
    fn space(width: f32) -> Piece {
        Piece { width, class: Class::Blank, ..Piece::default() }
    }

    /// Adds another piece at a place, without growing sideways.
    fn put(&mut self, other: Piece, dx: f32, dy: f32) {
        self.ascent = self.ascent.max(other.ascent + dy);
        self.descent = self.descent.max(other.descent - dy);
        self.marks.extend(other.marks.into_iter().map(|mut mark| {
            match &mut mark {
                Mark::Letters { x, y, .. } | Mark::Rule { x, y, .. } => {
                    *x += dx;
                    *y += dy;
                }
            }
            mark
        }));
    }

    fn join(&mut self, other: Piece) {
        let (at, width) = (self.width, other.width);
        self.lean = other.lean;
        self.put(other, at, 0.0);
        self.width += width;
    }
}

/// Measures of the font, in ems.
struct Measures {
    axis: f32,
    rule: f32,
    up: f32,
    down: f32,
    drop_up: f32,
    drop_down: f32,
    between: f32,
    above_bar: f32,
    below_bar: f32,
    numerator: f32,
    denominator: f32,
    radical_gap: f32,
    script: f32,
    second_script: f32,
    display: f32,
}

struct Maths<'c, 'a> {
    context: &'c mut Context<'a>,
    doc: &'c Document,
    font: u16,
    base_size: f32,
    m: Measures,
}

#[derive(Clone, Copy)]
struct Setting {
    size: f32,
    display: bool,
    depth: usize,
}

pub(super) fn layout(context: &mut Context, index: usize, style: &Arc<Style>, part: u32) -> Inset {
    let doc = context.doc;
    let empty = Inset { galley: Galley::default(), width: 0.0, ascent: 0.0, descent: 0.0 };
    let Some(font) = context.shaper.fonts.math_font() else { return empty };
    let size = style.inherited.size;
    let m = measures(context, font);
    let display = doc.element(index).is_some_and(|e| {
        doc.attribute(e, "display") == Some("block") || doc.attribute(e, "displaystyle") == Some("true")
    });
    let mut maths = Maths { context, doc, font, base_size: size, m };
    let piece = maths.row(index, Setting { size, display, depth: 0 });
    let color = style.inherited.color;
    // One too wide for the page is made smaller.
    let scale = (context.page.0 / piece.width.max(1.0)).min(1.0);
    let galley = finish(piece, font, color, part, context, scale);
    Inset { width: galley.1, ascent: galley.2, descent: galley.0.height - galley.2, galley: galley.0 }
}

fn finish(
    piece: Piece,
    font: u16,
    color: Color,
    part: u32,
    context: &Context,
    scale: f32,
) -> (Galley, f32, f32) {
    let (ascent, height) = (piece.ascent, piece.ascent + piece.descent);
    let mut galley = Galley { height, ..Galley::default() };
    let _ = context;
    for mark in piece.marks {
        let item = match mark {
            Mark::Letters { x, y, size, text, glyphs } => {
                let choice = Choice { font, fake_bold: false, fake_italic: false };
                let run = Arc::new(Run { font: choice, size, color, text, glyphs });
                Item { top: 0.0, bottom: height, part, draw: Draw::Text { x, base: ascent - y, run } }
            }
            Mark::Rule { x, y, width, thickness } => {
                let top = ascent - y - thickness;
                let draw = Draw::Fill { x, width, color, radius: 0.0 };
                Item { top, bottom: top + thickness, part, draw }
            }
        };
        galley.items.push(item);
    }
    if scale < 1.0 {
        let mut smaller = Galley { height: height * scale, ..Galley::default() };
        smaller.append(galley, 0.0, 0.0, scale, false);
        return (smaller, piece.width * scale, ascent * scale);
    }
    (galley, piece.width, ascent)
}

fn measures(context: &Context, font: u16) -> Measures {
    let font = &context.shaper.fonts.list[font as usize];
    let table = font.math().and_then(|t| t.constants);
    let get = |read: &dyn Fn(&rustybuzz::ttf_parser::math::Constants) -> i16, or: f32| {
        table.as_ref().map_or(or, |t| read(t) as f32 * font.scale)
    };
    Measures {
        axis: get(&|t| t.axis_height().value, 0.25),
        rule: get(&|t| t.fraction_rule_thickness().value, 0.05),
        up: get(&|t| t.superscript_shift_up().value, 0.36),
        down: get(&|t| t.subscript_shift_down().value, 0.2),
        drop_up: get(&|t| t.superscript_baseline_drop_max().value, 0.25),
        drop_down: get(&|t| t.subscript_baseline_drop_min().value, 0.1),
        between: get(&|t| t.sub_superscript_gap_min().value, 0.15),
        above_bar: get(&|t| t.fraction_numerator_gap_min().value, 0.06),
        below_bar: get(&|t| t.fraction_denominator_gap_min().value, 0.06),
        numerator: get(&|t| t.fraction_numerator_shift_up().value, 0.4),
        denominator: get(&|t| t.fraction_denominator_shift_down().value, 0.35),
        radical_gap: get(&|t| t.radical_vertical_gap().value, 0.08),
        script: table.as_ref().map_or(0.7, |t| t.script_percent_scale_down() as f32 / 100.0).clamp(0.5, 0.9),
        second_script: table
            .as_ref()
            .map_or(0.55, |t| t.script_script_percent_scale_down() as f32 / 100.0)
            .clamp(0.4, 0.8),
        display: table.as_ref().map_or(1.3, |t| t.display_operator_min_height() as f32 * font.scale),
    }
}

impl Maths<'_, '_> {
    fn children(&self, index: usize) -> Vec<usize> {
        self.doc.children(index).map(|c| c.0).collect()
    }

    fn name(&self, index: usize) -> &str {
        self.doc.element(index).map_or("", |e| self.doc.name(e))
    }

    fn attribute(&self, index: usize, name: &str) -> Option<&str> {
        self.doc.element(index).and_then(|e| self.doc.attribute(e, name))
    }

    fn content(&self, index: usize) -> String {
        let text = self.doc.text_content(index);
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn smaller(&self, s: Setting) -> Setting {
        let size = if s.size > 0.95 * self.base_size { self.m.script } else { self.m.second_script };
        Setting { size: (self.base_size * size).min(s.size), display: false, ..s }
    }

    /// The elements inside another, set side by side.
    fn row(&mut self, index: usize, s: Setting) -> Piece {
        let children = self.children(index);
        if children.is_empty() {
            let has_text = matches!(self.doc.nodes().get(index + 1), Some(Node::Text(_)));
            let text = if has_text { self.content(index) } else { String::new() };
            return self.letters(&text, &text.clone(), s.size);
        }
        self.sequence(&children, s)
    }

    /// The character of an operator that grows with what it surrounds.
    fn fence(&self, index: usize) -> Option<char> {
        if self.name(index) != "mo" || self.attribute(index, "stretchy") == Some("false") {
            return None;
        }
        let text = self.content(index);
        let mut chars = text.chars();
        chars.next().filter(|c| chars.next().is_none() && stretches(*c))
    }

    fn sequence(&mut self, list: &[usize], s: Setting) -> Piece {
        let mut pieces: Vec<Option<Piece>> = Vec::with_capacity(list.len());
        let (mut ascent, mut descent) = (0.0f32, 0.0f32);
        for &index in list {
            if self.fence(index).is_some() {
                pieces.push(None);
                continue;
            }
            let piece = self.node(index, s);
            ascent = ascent.max(piece.ascent);
            descent = descent.max(piece.descent);
            pieces.push(Some(piece));
        }
        let axis = self.m.axis * s.size;
        let target = 2.0 * (ascent - axis).max(descent + axis);
        let count = list.len();
        let mut bars = 0;
        let pieces: Vec<Piece> = list
            .iter()
            .zip(pieces)
            .map(|(&index, piece)| {
                piece.unwrap_or_else(|| {
                    let c = self.fence(index).unwrap_or('|');
                    let mut piece = self.tall(c, target, s.size);
                    piece.class = class(c);
                    if matches!(c, '|' | '‖' | '∣' | '∥') {
                        // Bars come in pairs, when they surround something.
                        bars += 1;
                        piece.class = if count < 3 {
                            Class::Plain
                        } else if bars % 2 == 1 {
                            Class::Open
                        } else {
                            Class::Close
                        };
                    }
                    piece
                })
            })
            .collect();
        self.space_out(pieces, s)
    }

    fn space_out(&self, pieces: Vec<Piece>, s: Setting) -> Piece {
        let script = s.size < 0.95 * self.base_size;
        let mut out = Piece::default();
        let mut before = Class::Open;
        let single = pieces.len() == 1;
        let mut pending = 0.0;
        let mut lean = 0.0;
        for mut piece in pieces {
            if piece.class == Class::Binary
                && matches!(
                    before,
                    Class::Open | Class::Binary | Class::Relation | Class::Comma | Class::Large
                )
            {
                // A sign, not an operation.
                piece.class = Class::Plain;
            }
            let (left, right) = match piece.class {
                Class::Relation if !script => (0.278, 0.278),
                Class::Binary if !script => (0.222, 0.222),
                Class::Comma => (0.0, 0.167),
                Class::Large => (if before == Class::Open { 0.0 } else { 0.167 }, 0.167),
                Class::Name => (
                    if matches!(before, Class::Plain | Class::Close | Class::Name) { 0.167 } else { 0.0 },
                    0.167,
                ),
                _ => (0.0, 0.0),
            };
            let pulled =
                matches!(piece.class, Class::Open | Class::Comma | Class::Close) && before == Class::Name;
            let gap = if pulled { 0.0f32 } else { f32::max(pending, left) };
            if !single && out.width > 0.0 {
                out.width += gap * s.size;
            }
            if piece.class != Class::Blank {
                pending = right;
                // A leaning letter must not touch what stands upright.
                let upright = matches!(piece.class, Class::Open | Class::Close);
                out.width += if upright && before == Class::Plain { lean } else { 0.0 };
                before = piece.class;
            }
            lean = piece.lean;
            let class = piece.class;
            out.join(piece);
            if single {
                out.class = class;
            }
        }
        out
    }

    fn node(&mut self, index: usize, s: Setting) -> Piece {
        if s.depth > MAX_DEPTH {
            return Piece::default();
        }
        let s = Setting { depth: s.depth + 1, ..s };
        let name = self.name(index).to_owned();
        let list = self.children(index);
        let child = |i: usize| list.get(i).copied();
        match name.as_str() {
            "mi" | "mn" | "mtext" | "ms" => self.token(index, &name, s),
            "mo" => self.operator(index, s),
            "mspace" => Piece::space(self.length(index, "width", s.size).unwrap_or(0.0)),
            "mfrac" => match (child(0), child(1)) {
                (Some(a), Some(b)) => self.fraction(index, a, b, s),
                _ => self.row(index, s),
            },
            "msup" | "msub" | "msubsup" => {
                let Some(base) = child(0) else { return Piece::default() };
                let (below, above) = match name.as_str() {
                    "msup" => (None, child(1)),
                    "msub" => (child(1), None),
                    _ => (child(1), child(2)),
                };
                let base = self.node(base, s);
                self.scripts(base, below, above, s)
            }
            "munder" | "mover" | "munderover" => {
                let Some(base) = child(0) else { return Piece::default() };
                let (below, above) = match name.as_str() {
                    "mover" => (None, child(1)),
                    "munder" => (child(1), None),
                    _ => (child(1), child(2)),
                };
                let text = self.content(base);
                let limits = text.chars().next().is_some_and(|c| class(c) == Class::Large);
                let named =
                    matches!(text.as_str(), "lim" | "max" | "min" | "sup" | "inf" | "lim sup" | "lim inf");
                let set = self.node(base, s);
                if (limits || named) && !s.display && self.attribute(base, "movablelimits") != Some("false") {
                    return self.scripts(set, below, above, s);
                }
                self.stack(set, below, above, s)
            }
            "msqrt" => {
                let inside = self.row(index, s);
                self.radical(inside, None, s)
            }
            "mroot" => {
                let Some(base) = child(0) else { return Piece::default() };
                let inside = self.node(base, s);
                let degree = child(1).map(|i| {
                    let small = Setting { size: self.base_size * self.m.second_script, ..self.smaller(s) };
                    self.node(i, small)
                });
                self.radical(inside, degree, s)
            }
            "mtable" => self.table(index, s),
            "mfenced" => {
                let open = self.attribute(index, "open").unwrap_or("(").trim().chars().next();
                let close = self.attribute(index, "close").unwrap_or(")").trim().chars().next();
                let separators: Vec<char> = self
                    .attribute(index, "separators")
                    .unwrap_or(",")
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                let mut pieces = Vec::new();
                for (i, &item) in list.iter().enumerate() {
                    if i > 0 {
                        if let Some(&c) = separators.get(i - 1).or(separators.last()) {
                            let text = c.to_string();
                            let mut piece = self.letters(&text, &text, s.size);
                            piece.class = class(c);
                            pieces.push(piece);
                        }
                    }
                    pieces.push(self.node(item, s));
                }
                let inside = self.space_out(pieces, s);
                let axis = self.m.axis * s.size;
                let target = 2.0 * (inside.ascent - axis).max(inside.descent + axis);
                let mut out = Piece::default();
                if let Some(c) = open {
                    out.join(self.tall(c, target, s.size));
                }
                out.join(inside);
                if let Some(c) = close {
                    out.join(self.tall(c, target, s.size));
                }
                out
            }
            "mphantom" => {
                let inside = self.row(index, s);
                Piece { marks: vec![], ..inside }
            }
            "semantics" => child(0).map_or_else(Piece::default, |i| self.node(i, s)),
            "annotation" | "annotation-xml" | "maligngroup" | "malignmark" => Piece::default(),
            "mstyle" => {
                let display = match self.attribute(index, "displaystyle") {
                    Some("true") => true,
                    Some("false") => false,
                    _ => s.display,
                };
                let s = match self.attribute(index, "scriptlevel") {
                    Some("1" | "+1") => self.smaller(s),
                    _ => s,
                };
                self.row(index, Setting { display, ..s })
            }
            _ => self.row(index, s),
        }
    }

    fn length(&self, index: usize, name: &str, size: f32) -> Option<f32> {
        let value = self.attribute(index, name)?.trim();
        let split = value.find(|c: char| c.is_alphabetic() || c == '%').unwrap_or(value.len());
        let n: f32 = value[..split].parse().ok().filter(|n: &f32| n.abs() < 1000.0)?;
        Some(match &value[split..] {
            "em" => n * size,
            "ex" => n * 0.45 * size,
            "px" => n * 0.75,
            "pt" => n,
            "mu" => n * size / 18.0,
            _ => return None,
        })
    }

    /// Letters as they are to be seen, standing for a text that may differ.
    fn letters(&mut self, text: &str, seen: &str, size: f32) -> Piece {
        if text.is_empty() {
            return Piece::default();
        }
        let shape = self.context.shaper.shape(seen, self.font, false, Capitals::Normal, true);
        // From bytes of what is seen to bytes of the text.
        let same = text.chars().count() == seen.chars().count();
        let places: Vec<(usize, usize)> =
            seen.char_indices().map(|c| c.0).zip(text.char_indices().map(|c| c.0)).collect();
        let map = |at: u32| {
            if !same || at as usize >= seen.len() {
                return if at == 0 { 0 } else { text.len() as u32 };
            }
            places.iter().find(|p| p.0 == at as usize).map_or(text.len(), |p| p.1) as u32
        };
        let font = &self.context.shaper.fonts.list[self.font as usize];
        let (mut ascent, mut descent) = (0.0f32, 0.0f32);
        let mut lean = 0.0;
        for glyph in &shape.glyphs {
            let id = GlyphId(glyph.id as u16);
            if let Some(area) = font.face.glyph_bounding_box(id) {
                ascent = ascent.max(area.y_max as f32 * font.scale);
                descent = descent.max(-area.y_min as f32 * font.scale);
                lean = (area.x_max as f32 * font.scale - glyph.advance).max(0.0);
            }
        }
        let glyphs =
            shape.glyphs.iter().map(|g| Glyph { start: map(g.start), end: map(g.end), ..*g }).collect();
        let width = shape.width * size;
        let mark = Mark::Letters { x: 0.0, y: 0.0, size, text: text.to_owned(), glyphs };
        Piece {
            marks: vec![mark],
            width,
            ascent: ascent * size,
            descent: descent * size,
            class: Class::Plain,
            lean: lean * size,
        }
    }

    fn token(&mut self, index: usize, name: &str, s: Setting) -> Piece {
        let mut text = self.content(index);
        if name == "mtext" {
            let whole = self.doc.text_content(index);
            let spaced = |c: Option<char>| c.is_some_and(|c| c.is_whitespace());
            if !text.is_empty() && spaced(whole.chars().next()) {
                text.insert(0, ' ');
            }
            if !text.trim().is_empty() && spaced(whole.chars().next_back()) {
                text.push(' ');
            }
        }
        let single = text.chars().count() == 1;
        let variant = self.attribute(index, "mathvariant").unwrap_or(match name {
            "mi" if single => "italic",
            _ => "normal",
        });
        let font = &self.context.shaper.fonts.list[self.font as usize];
        let seen: String = text
            .chars()
            .map(|c| Some(styled(c, variant)).filter(|s| font.has(*s)).unwrap_or(c))
            .map(|c| if name == "mn" && c == '-' { '−' } else { c })
            .collect();
        let mut piece = self.letters(&text, &seen, s.size);
        if name == "mi" && !single {
            piece.class = Class::Name;
        }
        if name == "mtext" && text.is_empty() {
            return Piece::space(0.2 * s.size);
        }
        piece
    }

    fn operator(&mut self, index: usize, s: Setting) -> Piece {
        let text: String =
            self.content(index).chars().filter(|c| !('\u{2061}'..='\u{2064}').contains(c)).collect();
        let mut chars = text.chars();
        let Some(first) = chars.next() else { return Piece::space(0.0) };
        if chars.next().is_some() {
            let mut piece = self.letters(&text, &text, s.size);
            let name = first.is_alphabetic();
            piece.class = if name { Class::Name } else { Class::Relation };
            return piece;
        }
        let kind = class(first);
        if kind == Class::Large && s.display {
            let mut piece = self.tall(first, self.m.display * s.size, s.size);
            piece.class = kind;
            return piece;
        }
        let seen = match first {
            '-' => "−".to_owned(),
            '\'' => "′".to_owned(),
            '*' => "∗".to_owned(),
            c => c.to_string(),
        };
        let mut piece = self.letters(&text, &seen, s.size);
        piece.class = kind;
        piece
    }

    /// A glyph at least as tall as asked, centered on the axis.
    fn tall(&mut self, c: char, target: f32, size: f32) -> Piece {
        let text = c.to_string();
        let plain = self.letters(&text, &text, size);
        let fonts = self.context.shaper.fonts;
        let font = &fonts.list[self.font as usize];
        let axis = self.m.axis * size;
        let large = class(c) == Class::Large;
        if !large && plain.ascent + plain.descent >= 0.95 * target {
            return plain;
        }
        let Some(id) = font.face.glyph_index(c) else { return plain };
        let table = font.math().and_then(|t| t.variants);
        let Some(construction) = table.as_ref().and_then(|v| v.vertical_constructions.get(id)) else {
            return plain;
        };
        let units = size * font.scale;
        let measure = |id: GlyphId| {
            let area = font.face.glyph_bounding_box(id);
            let (top, bottom) = area.map_or((0.0, 0.0), |a| (a.y_max as f32 * units, a.y_min as f32 * units));
            (top, bottom, font.face.glyph_hor_advance(id).unwrap_or(0) as f32 * units)
        };
        let mark = |id: GlyphId, y: f32, width: f32, text: &str| Mark::Letters {
            x: 0.0,
            y,
            size,
            text: text.to_owned(),
            glyphs: vec![Glyph {
                id: id.0 as u32,
                start: 0,
                end: text.len() as u32,
                advance: width / size,
                x: 0.0,
                y: 0.0,
            }],
        };
        let wanted = if large { target } else { 0.92 * target };
        let mut chosen = None;
        for variant in construction.variants {
            chosen = Some(variant.variant_glyph);
            if variant.advance_measurement as f32 * units >= wanted {
                break;
            }
        }
        let reaches = chosen.is_some_and(|id| {
            let (top, bottom, _) = measure(id);
            top - bottom >= 0.9 * wanted
        });
        if let Some(assembly) = construction.assembly.filter(|_| !reaches && !large) {
            let least = table.map_or(0, |v| v.min_connector_overlap) as f32 * units;
            return assemble(&assembly, target, least, units, axis, &text, measure, mark);
        }
        let Some(id) = chosen else { return plain };
        let (top, bottom, width) = measure(id);
        let shift = axis - (top + bottom) / 2.0;
        Piece {
            marks: vec![mark(id, shift, width, &text)],
            width,
            ascent: top + shift,
            descent: -(bottom + shift),
            class: Class::Plain,
            lean: if is_integral(c) { 0.35 * width } else { 0.0 },
        }
    }

    fn scripts(&mut self, base: Piece, below: Option<usize>, above: Option<usize>, s: Setting) -> Piece {
        let small = self.smaller(s);
        let below = below.map(|i| self.node(i, small));
        let above = above.map(|i| self.node(i, small));
        let tall = base.ascent > 0.9 * s.size || base.descent > 0.4 * s.size;
        let m = &self.m;
        let mut up = m.up * s.size;
        let mut down = m.down * s.size;
        if tall {
            up = up.max(base.ascent - m.drop_up * s.size);
            down = down.max(base.descent + m.drop_down * s.size);
        }
        if let Some(above) = &above {
            up = up.max(above.descent + 0.12 * s.size);
        }
        if let (Some(below), Some(above)) = (&below, &above) {
            let gap = (up - above.descent) - (below.ascent - down);
            down += (m.between * s.size - gap).max(0.0);
        }
        let mut out = Piece {
            class: if base.class == Class::Binary { Class::Plain } else { base.class },
            ..Piece::default()
        };
        let (width, lean) = (base.width, base.lean);
        out.put(base, 0.0, 0.0);
        // Large signs lean: what is below starts where they end.
        let inset = if tall { lean } else { 0.0 };
        let mut right = width;
        if let Some(piece) = below {
            right = right.max(width - inset + piece.width);
            out.put(piece, width - inset, -down);
        }
        if let Some(piece) = above {
            let at = width + if tall { 0.0 } else { 0.6 * lean };
            right = right.max(at + piece.width);
            out.put(piece, at, up);
        }
        out.width = right + 0.04 * s.size;
        out
    }

    /// What goes above and below a sign, centered.
    fn stack(&mut self, base: Piece, below: Option<usize>, above: Option<usize>, s: Setting) -> Piece {
        let small = self.smaller(s);
        let over_text = above.map(|i| self.content(i)).unwrap_or_default();
        let under_text = below.map(|i| self.content(i)).unwrap_or_default();
        let is_bar = |t: &str| matches!(t, "¯" | "‾" | "_" | "\u{304}" | "\u{305}" | "―" | "─" | "\u{332}");
        let accent = |t: &str| {
            matches!(
                t,
                "^" | "ˆ"
                    | "~"
                    | "˜"
                    | "˙"
                    | "¨"
                    | "ˇ"
                    | "´"
                    | "`"
                    | "→"
                    | "⃗"
                    | "."
                    | "˘"
                    | "˚"
                    | "\u{302}"
                    | "\u{303}"
            )
        };
        let gap = 0.12 * s.size;
        let mut out = Piece { class: base.class, width: base.width, ..Piece::default() };
        let (top, bottom, lean) = (base.ascent, base.descent, base.lean);
        let mut pieces = vec![(base, 0.0)];
        let rule = 0.8 * self.m.rule * s.size;
        let bar = |y: f32, width: f32| Piece {
            marks: vec![Mark::Rule { x: 0.0, y: 0.0, width, thickness: rule }],
            width,
            ascent: rule,
            descent: if y < 0.0 { rule } else { 0.0 },
            ..Piece::default()
        };
        if let Some(index) = above {
            if is_bar(&over_text) {
                pieces.push((bar(1.0, out.width), top + 0.8 * gap));
            } else if accent(&over_text) {
                let seen = match over_text.as_str() {
                    "^" | "\u{302}" => "ˆ",
                    "~" | "\u{303}" => "˜",
                    "." => "˙",
                    "⃗" => "→",
                    other => other,
                };
                let arrow = seen == "→";
                let piece = self.letters(&over_text, seen, if arrow { 0.6 * s.size } else { s.size });
                // Accents are drawn for letters without ascenders.
                let x_height = 0.43 * s.size;
                let y = if arrow { top + 0.02 * s.size } else { top - x_height };
                let mut piece = Piece { descent: 0.0, ..piece };
                piece.ascent = piece.ascent.min(0.8 * s.size);
                pieces.push((piece, y));
            } else {
                let piece = self.node(index, small);
                let y = top + gap + piece.descent;
                pieces.push((piece, y));
            }
        }
        if let Some(index) = below {
            if is_bar(&under_text) {
                pieces.push((bar(-1.0, out.width), -(bottom + 0.8 * gap) - rule));
            } else {
                let piece = self.node(index, small);
                let y = -(bottom + gap + piece.ascent);
                pieces.push((piece, y));
            }
        }
        out.width = pieces.iter().map(|p| p.0.width).fold(0.0, f32::max);
        for (i, (piece, y)) in pieces.into_iter().enumerate() {
            let shift = if i > 0 && y > 0.0 { 0.5 * lean } else { 0.0 };
            let x = (out.width - piece.width) / 2.0 + shift;
            out.put(piece, x, y);
        }
        out
    }

    fn fraction(&mut self, index: usize, above: usize, below: usize, s: Setting) -> Piece {
        let inner = if s.display { Setting { display: false, ..s } } else { self.smaller(s) };
        let above = self.node(above, inner);
        let below = self.node(below, inner);
        let bare = self.attribute(index, "linethickness").is_some_and(|t| t.trim_start().starts_with('0'));
        let m = &self.m;
        let (axis, rule) = (m.axis * s.size, m.rule * s.size);
        let gap = if s.display { 2.5 } else { 1.0 };
        let up =
            (axis + rule / 2.0 + gap * m.above_bar * s.size + above.descent).max(m.numerator * inner.size);
        let down =
            (rule / 2.0 - axis + gap * m.below_bar * s.size + below.ascent).max(m.denominator * inner.size);
        let side = 0.1 * s.size;
        let width = above.width.max(below.width) + side;
        let mut out = Piece { width: width + side, ..Piece::default() };
        let (a, b) = ((width - above.width) / 2.0, (width - below.width) / 2.0);
        out.put(above, a + side / 2.0, up);
        if !bare {
            out.marks.push(Mark::Rule { x: side / 2.0, y: axis - rule / 2.0, width, thickness: rule });
        }
        out.put(below, b + side / 2.0, -down);
        out
    }

    fn radical(&mut self, inside: Piece, degree: Option<Piece>, s: Setting) -> Piece {
        let rule = self.m.rule * s.size;
        let gap = (self.m.radical_gap * s.size).max(0.1 * s.size);
        let height = inside.ascent.max(0.5 * s.size) + inside.descent + gap + rule;
        let mut sign = self.tall('√', height, s.size);
        // The sign hangs from the bar.
        let bar = inside.ascent.max(0.5 * s.size) + gap;
        let shift = bar + rule - sign.ascent;
        sign.class = Class::Plain;
        let mut out = Piece::default();
        let mut at = 0.0;
        if let Some(degree) = degree {
            let raise = bar - 0.45 * height + 0.05 * s.size;
            let reach = degree.width - 0.45 * sign.width;
            at = reach.max(0.0);
            let x = at + 0.45 * sign.width - degree.width;
            out.put(degree, x, raise.max(0.2 * s.size));
        }
        let width = sign.width;
        out.put(sign, at, shift);
        at += width;
        out.marks.push(Mark::Rule {
            x: at - 0.02 * s.size,
            y: bar,
            width: inside.width + 0.08 * s.size,
            thickness: rule,
        });
        out.ascent = out.ascent.max(bar + rule);
        out.width = at + inside.width + 0.1 * s.size;
        out.put(inside, at + 0.03 * s.size, 0.0);
        out
    }

    fn table(&mut self, index: usize, s: Setting) -> Piece {
        let inner = Setting { display: self.attribute(index, "displaystyle") == Some("true"), ..s };
        let mut rows: Vec<Vec<Piece>> = Vec::new();
        for row in self.children(index) {
            let cells = self.children(row);
            let skip = usize::from(self.name(row) == "mlabeledtr");
            rows.push(cells.into_iter().skip(skip).map(|c| self.row(c, inner)).collect());
        }
        let count = rows.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<f32> = (0..count)
            .map(|i| rows.iter().filter_map(|r| r.get(i)).map(|p| p.width).fold(0.0, f32::max))
            .collect();
        let aligns: Vec<String> = self
            .attribute(index, "columnalign")
            .unwrap_or("center")
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let mut gaps = vec![0.8 * s.size; count];
        if let Some(text) = self.attribute(index, "columnspacing") {
            let read =
                |t: &str| t.trim_end_matches("em").parse::<f32>().ok().map(|n| n.clamp(0.0, 4.0) * s.size);
            let list: Vec<f32> = text.split_whitespace().filter_map(read).collect();
            for (i, gap) in gaps.iter_mut().enumerate() {
                *gap = list.get(i).or(list.last()).copied().unwrap_or(*gap);
            }
        }
        let mut out = Piece::default();
        let mut y = 0.0;
        let total_gap = 0.35 * s.size;
        for (number, row) in rows.into_iter().enumerate() {
            let ascent = row.iter().map(|p| p.ascent).fold(0.7 * s.size, f32::max);
            let descent = row.iter().map(|p| p.descent).fold(0.25 * s.size, f32::max);
            if number > 0 {
                y -= total_gap;
            }
            y -= ascent;
            let mut x = 0.0;
            for (i, piece) in row.into_iter().enumerate() {
                let free = widths[i] - piece.width;
                let align = aligns.get(i).or(aligns.last()).map_or("center", String::as_str);
                let shift = match align {
                    "left" => 0.0,
                    "right" => free,
                    _ => free / 2.0,
                };
                out.put(piece, x + shift, y);
                x += widths[i] + gaps[i];
            }
            y -= descent;
        }
        // Centered on the axis.
        let shift = self.m.axis * s.size - y / 2.0;
        let mut centered = Piece::default();
        out.ascent = 0.0;
        out.descent = -y;
        centered.put(out, 0.0, shift);
        centered.width = widths.iter().sum::<f32>() + gaps.iter().take(count.saturating_sub(1)).sum::<f32>();
        centered
    }
}

/// Builds a tall sign from its parts, repeating those that may repeat.
#[allow(clippy::too_many_arguments)]
fn assemble(
    assembly: &GlyphAssembly,
    target: f32,
    least: f32,
    units: f32,
    axis: f32,
    text: &str,
    measure: impl Fn(GlyphId) -> (f32, f32, f32),
    mark: impl Fn(GlyphId, f32, f32, &str) -> Mark,
) -> Piece {
    let parts: Vec<(GlyphId, f32, bool)> = assembly
        .parts
        .into_iter()
        .map(|p| (p.glyph_id, p.full_advance as f32 * units, p.part_flags.extender()))
        .collect();
    let length = |times: usize| {
        let list = parts.iter().flat_map(|p| std::iter::repeat_n(p.1, if p.2 { times } else { 1 }));
        let (sum, count) = list.fold((0.0, 0), |a, b| (a.0 + b, a.1 + 1));
        (sum - least * (count as f32 - 1.0), count)
    };
    let mut times = 1;
    while times < 200 && length(times).0 < target && parts.iter().any(|p| p.2 && p.1 > least) {
        times += 1;
    }
    let (total, count) = length(times);
    // What is left over is taken by longer overlaps.
    let overlap = least + (total - target).max(0.0) / (count as f32 - 1.0).max(1.0);
    let total = total.min(target.max(0.0)).max(total - (total - target).max(0.0));
    let mut y = axis - total / 2.0;
    let mut out = Piece { ascent: axis + total / 2.0, descent: total / 2.0 - axis, ..Piece::default() };
    let mut first = true;
    for (id, advance, extends) in &parts {
        for _ in 0..if *extends { times } else { 1 } {
            let (_, bottom, width) = measure(*id);
            out.width = out.width.max(width);
            // The sign is read once.
            out.marks.push(mark(*id, y - bottom, width, if first { text } else { "\u{200b}" }));
            first = false;
            y += advance - overlap;
        }
    }
    out
}
