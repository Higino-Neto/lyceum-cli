//! What a page draws, with positions: letters, pictures, lines and other shapes.
//!
//! Coordinates are in points, from the top left corner of the page as it is seen.
use super::fonts::{Font, Fonts};
use hayro::hayro_interpret::font::{Glyph as PdfGlyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::{BfString, WritingMode};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    interpret_page, BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image,
    ImageDrawProps, InterpreterCache, InterpreterSettings, Paint, RenderContent, SoftMask,
};
use hayro::hayro_syntax::object::{dict::keys, Dict, String as PdfString};
use hayro::hayro_syntax::page::Page as PdfPage;
use hayro::kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape, Vec2};
use unicode_normalization::char::{canonical_combining_class, compose};

/// Letters a single page may have; more than any real page, and a bound on memory.
const MAX_GLYPHS: usize = 400_000;
const MAX_SHAPES: usize = 60_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Area {
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Area {
        Area { x0, y0, x1, y1 }
    }

    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }

    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }

    pub fn size(&self) -> f32 {
        self.width().max(0.0) * self.height().max(0.0)
    }

    pub fn union(&self, other: &Area) -> Area {
        Area::new(self.x0.min(other.x0), self.y0.min(other.y0), self.x1.max(other.x1), self.y1.max(other.y1))
    }

    pub fn intersect(&self, other: &Area) -> Area {
        Area::new(self.x0.max(other.x0), self.y0.max(other.y0), self.x1.min(other.x1), self.y1.min(other.y1))
    }

    pub fn grow(&self, by: f32) -> Area {
        Area::new(self.x0 - by, self.y0 - by, self.x1 + by, self.y1 + by)
    }

    pub fn touches(&self, other: &Area) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x0..=self.x1).contains(&x) && (self.y0..=self.y1).contains(&y)
    }

    /// How much of this area lies inside the other, from 0 to 1.
    pub fn share_in(&self, other: &Area) -> f32 {
        let (width, height) = (self.width().max(0.01), self.height().max(0.01));
        let common = self.intersect(other);
        let (w, h) = (common.width().max(0.0), common.height().max(0.0));
        (w.max(if self.width() < 0.01 && common.width() >= 0.0 { 0.01 } else { 0.0 }) / width)
            * (h.max(if self.height() < 0.01 && common.height() >= 0.0 { 0.01 } else { 0.0 }) / height)
    }

    fn of(rect: Rect) -> Area {
        Area::new(rect.x0 as f32, rect.y0 as f32, rect.x1 as f32, rect.y1 as f32)
    }
}

/// One character. A ligature becomes several, side by side.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub c: char,
    pub x0: f32,
    pub x1: f32,
    /// Baseline.
    pub y: f32,
    pub size: f32,
    /// Where it starts above the baseline and ends below it, seen for the signs
    /// of formulas and assumed for letters.
    pub top: f32,
    pub bottom: f32,
    /// Index in [`Page::fonts`].
    pub font: u16,
    /// Position in the links of the page, plus one.
    pub link: u16,
}

impl Glyph {
    pub fn area(&self) -> Area {
        Area::new(self.x0, self.top, self.x1, self.bottom)
    }
}

const ASCENT: f32 = 0.72;
const DESCENT: f32 = 0.22;

/// Index of an image in the order the page draws them.
#[derive(Clone, Debug)]
pub struct Picture {
    pub area: Area,
    pub order: usize,
    /// The same picture has the same key on every page.
    pub key: u128,
    pub pixels: (u32, u32),
    /// Seen whole, upright and alone: its own bytes can be used.
    pub plain: bool,
    pub stencil: bool,
}

#[derive(Default)]
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub glyphs: Vec<Glyph>,
    pub fonts: Vec<Font>,
    pub pictures: Vec<Picture>,
    /// Thin straight lines, as drawn: table borders, underlines, fraction bars.
    pub rules: Vec<Area>,
    /// Everything else that is drawn.
    pub shapes: Vec<Area>,
    /// Areas painted in a colour behind the text.
    pub fills: Vec<Area>,
    /// Letters without a known meaning.
    pub unknown: usize,
    /// Letters written but not shown, as scanners do over the picture of a page.
    pub hidden: usize,
    /// Letters not written from left to right.
    pub turned: usize,
    /// Letters of lines that run downwards, as in Japanese.
    pub vertical: usize,
}

struct Extractor<'p> {
    page: &'p mut Page,
    known: &'p Fonts,
    bounds: Area,
    clips: Vec<Area>,
    groups: Vec<f32>,
    /// For each marked content sequence open: is it decoration, where it began, what it says.
    marks: Vec<(bool, usize, Option<String>)>,
    artifacts: usize,
    pictures: usize,
    /// Quarter turns applied to pages written sideways.
    runs: Vec<Turned>,
}

/// A letter that does not run left to right, with its direction.
struct Turned {
    glyph: char,
    at: Point,
    advance: f32,
    size: f32,
    font: u16,
    quarter: u8,
}

pub fn settings() -> InterpreterSettings {
    InterpreterSettings { render_content: RenderContent::PAGE, ..InterpreterSettings::default() }
}

pub fn extract<'a>(page: &PdfPage<'a>, cache: &InterpreterCache<'a>, known: &Fonts) -> Page {
    let (width, height) = page.render_dimensions();
    let mut out = Page { width, height, ..Page::default() };
    let transform = page.initial_transform(true).to_kurbo();
    let whole = Rect::new(0.0, 0.0, width as f64, height as f64);
    let mut context = Context::new(transform, whole, cache, page.xref(), settings());
    let mut extractor = Extractor {
        bounds: Area::new(0.0, 0.0, width, height),
        page: &mut out,
        known,
        clips: Vec::new(),
        groups: Vec::new(),
        marks: Vec::new(),
        artifacts: 0,
        pictures: 0,
        runs: Vec::new(),
    };
    interpret_page(page, &mut context, &mut extractor);
    let runs = std::mem::take(&mut extractor.runs);
    out.turn(runs);
    out
}

impl Page {
    /// A page written sideways, like one with a wide table, is turned upright.
    /// Any other turned text is a stamp or a label on a drawing.
    fn turn(&mut self, runs: Vec<Turned>) {
        self.turned = runs.len();
        let count = |q: u8| runs.iter().filter(|r| r.quarter == q).count();
        let Some(quarter) = [1u8, 2, 3].into_iter().max_by_key(|&q| count(q)) else { return };
        if count(quarter) < 80 || count(quarter) < 4 * self.glyphs.len() {
            return;
        }
        let (w, h) = (self.width, self.height);
        let place = |x: f32, y: f32| match quarter {
            1 => (y, w - x),
            2 => (w - x, h - y),
            _ => (h - y, x),
        };
        let area = |a: &Area| {
            let ((ax, ay), (bx, by)) = (place(a.x0, a.y0), place(a.x1, a.y1));
            Area::new(ax.min(bx), ay.min(by), ax.max(bx), ay.max(by))
        };
        self.glyphs = runs
            .iter()
            .filter(|r| r.quarter == quarter)
            .map(|r| {
                let (x, y) = place(r.at.x as f32, r.at.y as f32);
                Glyph {
                    c: r.glyph,
                    x0: x,
                    x1: x + r.advance,
                    y,
                    size: r.size,
                    top: y - ASCENT * r.size,
                    bottom: y + DESCENT * r.size,
                    font: r.font,
                    link: 0,
                }
            })
            .collect();
        for list in [&mut self.rules, &mut self.shapes, &mut self.fills] {
            list.iter_mut().for_each(|a| *a = area(a));
        }
        // Pictures and drawings would have to be turned too: they are left out of the text flow.
        self.pictures.iter_mut().for_each(|p| (p.area, p.plain) = (area(&p.area), false));
        if quarter != 2 {
            (self.width, self.height) = (h, w);
        }
        self.turned = 0;
    }

    fn font(&mut self, font: Font) -> u16 {
        let at = self.fonts.iter().position(|f| *f == font).unwrap_or_else(|| {
            self.fonts.push(font);
            self.fonts.len() - 1
        });
        at.min(u16::MAX as usize) as u16
    }
}

/// Characters of a glyph in their usual form: ligatures open up.
fn characters(text: &BfString, mut each: impl FnMut(char)) {
    let mut one = |c: char| match c {
        '\u{FB00}' => "ff".chars().for_each(&mut each),
        '\u{FB01}' => "fi".chars().for_each(&mut each),
        '\u{FB02}' => "fl".chars().for_each(&mut each),
        '\u{FB03}' => "ffi".chars().for_each(&mut each),
        '\u{FB04}' => "ffl".chars().for_each(&mut each),
        '\u{FB05}' | '\u{FB06}' => "st".chars().for_each(&mut each),
        '\t' | '\n' | '\r' | '\u{A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' => each(' '),
        '\u{2028}' | '\u{2029}' | '\u{200B}' | '\u{FEFF}' | '\u{200E}' | '\u{200F}' => {}
        // Where the Symbol font used to live, for the marks lists are made of.
        '\u{F0B7}' | '\u{F0A7}' | '\u{F076}' | '\u{F0D8}' | '\u{F0FC}' => each('•'),
        '\u{2215}' => each('/'),
        c if c.is_control() || ('\u{E000}'..='\u{F8FF}').contains(&c) => each('\u{FFFD}'),
        c => each(c),
    };
    match text {
        BfString::Char(c) => one(*c),
        BfString::String(s) => s.chars().for_each(one),
    }
}

impl Extractor<'_> {
    fn clip(&self) -> Area {
        *self.clips.last().unwrap_or(&self.bounds)
    }

    fn visible(&self) -> bool {
        self.groups.last().is_none_or(|&opacity| opacity > 0.02)
    }

    fn glyph(&mut self, mut new: Glyph) {
        // Vowels of Hebrew and Arabic belong to the line of their letter.
        if let Some(last) =
            self.page.glyphs.last().filter(|g| is_vowel(new.c) && (g.y - new.y).abs() < 0.7 * g.size)
        {
            (new.y, new.size, new.top, new.bottom) = (last.y, last.size, last.top, last.bottom);
        }
        // Bold is sometimes faked by writing twice, a hair apart.
        let twin = new.c != ' '
            && self.page.glyphs.iter().rev().take(80).any(|g| {
                g.c == new.c
                    && (g.x0 - new.x0).abs() < 0.12 * new.size
                    && (g.y - new.y).abs() < 0.12 * new.size
            });
        if !twin && self.page.glyphs.len() < MAX_GLYPHS {
            self.page.glyphs.push(new);
        }
    }

    fn shape(&mut self, path: &BezPath, transform: Affine, width: f64, filled: bool, color: u32) {
        let clip = self.clip();
        if self.page.shapes.len() + self.page.rules.len() > MAX_SHAPES || !self.visible() {
            return;
        }
        let straight = path.elements().iter().all(|e| !matches!(e, PathEl::CurveTo(..) | PathEl::QuadTo(..)));
        let mut add = |part: &BezPath| {
            let mut area = Area::of((transform * part).bounding_box());
            if !filled {
                area = area.grow(0.5 * width as f32);
            }
            let area = area.intersect(&clip);
            let (w, h) = (area.width(), area.height());
            if w < 0.0 || h < 0.0 || (w <= 0.05 && h <= 0.05) {
                return;
            }
            let white = color & 0xFF_FFFF == 0xFF_FFFF;
            if straight && w.min(h) <= 2.5 && w.max(h) >= 3.0 {
                if !white {
                    self.page.rules.push(area);
                }
            } else if filled && straight && part.elements().len() <= 6 {
                if !white {
                    self.page.fills.push(area);
                }
            } else if !white {
                self.page.shapes.push(area);
            }
        };
        // Tables are often one path with every line in it.
        let moves = path.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
        if straight && (2..=2000).contains(&moves) {
            let mut part = BezPath::new();
            for element in path.elements() {
                if matches!(element, PathEl::MoveTo(_)) && !part.elements().is_empty() {
                    add(&std::mem::take(&mut part));
                }
                part.push(*element);
            }
            add(&part);
        } else if straight && !filled && moves == 1 && path.elements().len() <= 6 {
            // The outline of a box is four lines.
            let mut at = None;
            let mut start = None;
            for element in path.elements() {
                let next = match element {
                    PathEl::MoveTo(p) => {
                        start = Some(*p);
                        Some(*p)
                    }
                    PathEl::LineTo(p) => Some(*p),
                    _ => start,
                };
                if let (Some(a), Some(b), false) = (at, next, matches!(element, PathEl::MoveTo(_))) {
                    let mut side = BezPath::new();
                    side.move_to(a);
                    side.line_to(b);
                    add(&side);
                }
                at = next;
            }
        } else {
            add(path);
        }
    }
}

fn rgb(paint: &Paint) -> u32 {
    match paint {
        Paint::Color(color) => {
            let [r, g, b, _] = color.to_rgba().to_rgba8();
            u32::from_be_bytes([0, r, g, b])
        }
        Paint::Pattern(_) => 0x80_8080,
    }
}

impl<'a> Device<'a> for Extractor<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, mode: &DrawMode) {
        if self.artifacts > 0 && self.page.shapes.len() > 5000 {
            return;
        }
        let (width, filled) = match mode {
            DrawMode::Fill(_) => (0.0, true),
            DrawMode::Stroke(s) => (s.line_width as f64, false),
            DrawMode::FillAndStroke(_, s) => (s.line_width as f64, true),
            DrawMode::Invisible => return,
        };
        let scale = props.transform.determinant().abs().sqrt();
        self.shape(path, props.transform, width * scale, filled, rgb(&props.paint));
    }

    fn push_clip_path(&mut self, path: &ClipPath) {
        let area = Area::of(path.path.bounding_box()).intersect(&self.clip());
        self.clips.push(area);
    }

    fn push_clip_rect(&mut self, rect: &Rect) {
        self.clips.push(Area::of(*rect).intersect(&self.clip()));
    }

    fn push_transparency_group(
        &mut self,
        opacity: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
        self.groups.push(opacity * self.groups.last().unwrap_or(&1.0));
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let glyphs = run.glyphs();
        let Some(first) = glyphs.first() else { return };
        let hidden = matches!(mode, DrawMode::Invisible);
        if run.writing_mode() == WritingMode::Vertical {
            self.page.vertical += glyphs.len();
        }
        let mut font = match &**first {
            PdfGlyph::Outline(g) => self.known.get(&g.identifier().font_key()).cloned().unwrap_or_default(),
            PdfGlyph::Type3(_) => Font::default(),
        };
        // An outline in the colour of the letters is a way to make them bold.
        font.bold |= matches!(mode, DrawMode::FillAndStroke(_, s) if s.line_width > 0.0);
        let math = font.math;
        let font = self.page.font(font);
        let clip = self.clip().grow(1.0);
        for (i, glyph) in glyphs.iter().enumerate() {
            let transform = props.transform * glyph.transform();
            let [a, b, c, d, _, _] = transform.as_coeffs();
            let at = transform * Point::ZERO;
            let size = (1000.0 * c.hypot(d)) as f32;
            let advance = match &**glyph {
                PdfGlyph::Outline(g) => g.advance_width().map(|w| (transform.as_coeffs()[0].hypot(b), w)),
                PdfGlyph::Type3(_) => None,
            };
            let advance = match advance {
                Some((scale, width)) => (scale * width as f64) as f32,
                // The next letter tells where this one ends.
                None => glyphs.get(i + 1).map_or(0.5 * size, |next| {
                    let next = props.transform * next.transform() * Point::ZERO;
                    Vec2::new(next.x - at.x, next.y - at.y).hypot() as f32
                }),
            };
            if !at.x.is_finite()
                || !at.y.is_finite()
                || !(0.5..2000.0).contains(&size)
                || !advance.is_finite()
            {
                continue;
            }
            if self.artifacts > 0 || !clip.contains(at.x as f32 + 0.3 * advance, at.y as f32 - 0.2 * size) {
                continue;
            }
            if !self.visible() {
                continue;
            }
            let mut text: smallvec::SmallVec<[char; 4]> = smallvec::SmallVec::new();
            match glyph.as_unicode() {
                Some(s) => characters(&s, |c| text.push(c)),
                None => text.push('\u{FFFD}'),
            }
            if text.is_empty() {
                continue;
            }
            if text.contains(&'\u{FFFD}') {
                self.page.unknown += 1;
            }
            let quarter = if b.abs() <= 0.1 * a.abs() && a > 0.0 {
                0
            } else if a.abs() <= 0.1 * b.abs() {
                // Pages count down, so a positive angle turns right.
                if b > 0.0 {
                    1
                } else {
                    3
                }
            } else if b.abs() <= 0.1 * a.abs() {
                2
            } else {
                4
            };
            if quarter != 0 {
                self.runs.extend(text.iter().enumerate().map(|(n, &glyph)| {
                    let step = advance / text.len() as f32;
                    Turned {
                        glyph,
                        at: at + shift(quarter, step * n as f32),
                        advance: step,
                        size,
                        font,
                        quarter,
                    }
                }));
                continue;
            }
            self.page.hidden += hidden as usize;
            let mut extent = (-ASCENT * size, DESCENT * size);
            if let (true, PdfGlyph::Outline(outline)) = (math || text[0] == '\u{FFFD}', &**glyph) {
                let ink = transform.transform_rect_bbox(outline.outline().bounding_box());
                if ink.height() > 0.0 {
                    extent = ((ink.y0 - at.y) as f32, (ink.y1 - at.y) as f32);
                }
            }
            let y = at.y as f32;
            for (c, x0, x1) in spread(&mut text, at.x as f32, advance) {
                self.glyph(Glyph {
                    c,
                    x0,
                    x1,
                    y,
                    size,
                    top: y + extent.0,
                    bottom: y + extent.1,
                    font,
                    link: 0,
                });
            }
        }
    }

    fn draw_image(&mut self, image: Image<'a, '_>, props: ImageDrawProps<'a>) {
        let order = self.pictures;
        self.pictures += 1;
        if !self.visible() {
            return;
        }
        let pixels = (image.width(), image.height());
        let full = props.transform.transform_rect_bbox(Rect::new(0.0, 0.0, pixels.0 as f64, pixels.1 as f64));
        let full = Area::of(full);
        let area = full.intersect(&self.clip());
        if area.width() <= 0.0 || area.height() <= 0.0 {
            return;
        }
        let [a, b, c, d, _, _] = props.transform.as_coeffs();
        let upright = a > 0.0 && d > 0.0 && b.abs() < 0.01 * a && c.abs() < 0.01 * d;
        let whole = area.size() > 0.97 * full.size();
        let stencil = matches!(image, Image::Stencil(_));
        self.page.pictures.push(Picture {
            area,
            order,
            key: image.cache_key(),
            pixels,
            plain: upright && whole && !stencil && props.soft_mask.is_none(),
            stencil,
        });
    }

    fn pop_clip(&mut self) {
        self.clips.pop();
    }

    fn pop_transparency_group(&mut self) {
        self.groups.pop();
    }

    fn begin_marked_content(&mut self, tag: &[u8], properties: Option<&Dict<'_>>) {
        let artifact = tag == b"Artifact";
        self.artifacts += artifact as usize;
        let says =
            properties.and_then(|p| p.get::<PdfString>(keys::ACTUAL_TEXT)).map(|s| super::document::text(&s));
        self.marks.push((artifact, self.page.glyphs.len(), says));
    }

    fn end_marked_content(&mut self) {
        let Some((artifact, start, says)) = self.marks.pop() else { return };
        self.artifacts -= artifact as usize;
        let Some(says) = says else { return };
        // What the file says these letters mean wins over the letters.
        let Some(shown) = self.page.glyphs.get(start..).filter(|g| !g.is_empty()) else { return };
        let first = shown[0];
        if shown.iter().any(|g| (first.y - g.y).abs() > 0.5 * first.size) {
            return;
        }
        let from = shown.iter().map(|g| g.x0).fold(f32::MAX, f32::min);
        let to = shown.iter().map(|g| g.x1).fold(f32::MIN, f32::max);
        let mut text = Vec::new();
        says.chars().for_each(|c| characters(&BfString::Char(c), |c| text.push(c)));
        self.page.glyphs.truncate(start);
        for (c, x0, x1) in spread(&mut text, from, to - from) {
            self.page.glyphs.push(Glyph { c, x0, x1, ..first });
        }
    }
}

/// Gives each character its part of the width they share. Vowels written over a
/// letter take none.
fn spread(text: &mut [char], mut x: f32, width: f32) -> impl Iterator<Item = (char, f32, f32)> + '_ {
    if text.iter().any(|c| is_rtl(*c)) {
        text.reverse();
    }
    let mark = |c: char| is_vowel(c);
    let wide = text.iter().filter(|c| !mark(**c)).count();
    let step = width / wide.max(1) as f32;
    text.iter().map(move |&c| {
        let from = x;
        if !mark(c) || wide == 0 {
            x += step;
        }
        (c, from, x)
    })
}

fn shift(quarter: u8, by: f32) -> Vec2 {
    match quarter {
        1 => Vec2::new(0.0, by as f64),
        2 => Vec2::new(-by as f64, 0.0),
        3 => Vec2::new(0.0, -by as f64),
        _ => Vec2::ZERO,
    }
}

pub fn is_rtl(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
}

/// Signs written over or under a letter in Hebrew and Arabic.
pub fn is_vowel(c: char) -> bool {
    is_rtl(c) && canonical_combining_class(c) != 0
}

/// TeX draws an accent and then the letter under it. Puts the two together.
pub fn join_accents(glyphs: &mut Vec<Glyph>) {
    let mark = |c: char| {
        Some(match c {
            '\u{B4}' | '\u{2CA}' | '\u{301}' => '\u{301}',
            '`' | '\u{2CB}' | '\u{300}' => '\u{300}',
            '^' | '\u{2C6}' | '\u{302}' => '\u{302}',
            '~' | '\u{2DC}' | '\u{303}' => '\u{303}',
            '\u{A8}' | '\u{308}' => '\u{308}',
            '\u{2C7}' | '\u{30C}' => '\u{30C}',
            '\u{B8}' | '\u{327}' => '\u{327}',
            '\u{2D8}' | '\u{306}' => '\u{306}',
            '\u{2DA}' | '\u{30A}' => '\u{30A}',
            '\u{AF}' | '\u{304}' => '\u{304}',
            '\u{2D9}' | '\u{307}' => '\u{307}',
            '\u{2DD}' | '\u{30B}' => '\u{30B}',
            _ => return None,
        })
    };
    let mut at = 0;
    while at < glyphs.len() {
        let accent = glyphs[at];
        let Some(combining) = mark(accent.c) else {
            at += 1;
            continue;
        };
        let middle = 0.5 * (accent.x0 + accent.x1);
        let over = |g: &Glyph| {
            g.c.is_alphabetic() && g.x0 < middle && middle < g.x1 && (g.y - accent.y).abs() < 0.6 * g.size
        };
        let target = [at + 1, at.wrapping_sub(1)].into_iter().find(|&i| glyphs.get(i).is_some_and(over));
        let joined = target.and_then(|i| {
            let base = match glyphs[i].c {
                'ı' => 'i',
                'ȷ' => 'j',
                c => c,
            };
            Some((i, compose(base, combining)?))
        });
        if let Some((i, c)) = joined {
            glyphs[i].c = c;
            glyphs.remove(at);
        } else {
            at += 1;
        }
    }
}
