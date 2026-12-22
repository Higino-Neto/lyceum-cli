//! Blocks under blocks: margins, borders, lists, floats and lines of text.
use super::galley::{Draw, Galley, Gap, Item, Part, Run};
use super::lines::{self, Kind, Line, ObjectSize, Piece, Setting};
use super::math;
use super::pictures::Pictures;
use super::shape::{Glyph, Shaper};
use super::style::{
    Align, Break, Kept, Length, Line as Stroke, LineHeight, Side, Style, Vertical, BOTTOM, LEFT, RIGHT, TOP,
};
use super::tree::{Block, Content, Object, Paragraph, Picture, Role};
use crate::book::Document;
use std::sync::Arc;

/// Costs of cutting a page where it would show.
const WIDOW: f32 = 120.0;
const TOGETHER: f32 = 160.0;
const HEADING: f32 = 1000.0;

/// Text between two lines, as a share of its size, when the book does not say.
const LEADING: f32 = 1.32;

/// What layout needs to know about the book and the page.
pub(crate) struct Context<'a> {
    pub shaper: Shaper<'a>,
    pub pictures: &'a Pictures,
    pub doc: &'a Document,
    /// Room for text on a page.
    pub page: (f32, f32),
    pub language: Option<Arc<str>>,
    pub parts: Vec<Part>,
}

struct Float {
    left: bool,
    x0: f32,
    x1: f32,
    top: f32,
    bottom: f32,
}

/// Something set in a line as if it were a letter.
pub(super) struct Inset {
    pub galley: Galley,
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

struct Bullet {
    text: String,
    style: Arc<Style>,
    /// Edge of the text it hangs from.
    edge: f32,
}

pub(super) struct Flow<'c, 'a> {
    pub context: &'c mut Context<'a>,
    pub out: Galley,
    /// End of what is already set.
    pub y: f32,
    /// Margins waiting to be merged: the largest, and the most negative.
    margin: (f32, f32),
    floats: Vec<Float>,
    /// Tops of open boxes, known when something is set in them.
    tops: Vec<Option<f32>>,
    /// Boxes to keep whole; true once something is in them.
    whole: Vec<bool>,
    pub keep: bool,
    forced: bool,
    /// No cut between a border and what it surrounds.
    glued: bool,
    bullet: Option<Bullet>,
    anchors: Vec<Arc<str>>,
    /// Style of the text a float stands in.
    around: Option<Arc<Style>>,
    pub part: u32,
}

impl<'c, 'a> Flow<'c, 'a> {
    pub fn new(context: &'c mut Context<'a>, part: u32) -> Self {
        Flow {
            context,
            out: Galley::default(),
            y: 0.0,
            margin: (0.0, 0.0),
            floats: Vec::new(),
            tops: Vec::new(),
            whole: Vec::new(),
            keep: false,
            forced: false,
            glued: true,
            bullet: None,
            anchors: Vec::new(),
            around: None,
            part,
        }
    }

    pub fn finish(mut self, keep_margin: bool) -> Galley {
        if keep_margin {
            self.y += self.margin.0 + self.margin.1;
        }
        for id in std::mem::take(&mut self.anchors) {
            let y = (self.y - 1.0).max(0.0);
            self.push(y, y, Draw::Anchor(id));
        }
        self.out.height = self.floats.iter().map(|f| f.bottom).fold(self.y, f32::max);
        self.out
    }

    pub fn push(&mut self, top: f32, bottom: f32, draw: Draw) {
        self.out.items.push(Item { top, bottom, part: self.part, draw });
    }

    fn add_margin(&mut self, margin: f32) {
        self.margin.0 = self.margin.0.max(margin);
        self.margin.1 = self.margin.1.min(margin);
    }

    /// Goes past the margins to where the next thing starts, which may be on a new page.
    pub fn settle(&mut self) -> f32 {
        let end = self.y;
        self.y += self.margin.0 + self.margin.1;
        self.margin = (0.0, 0.0);
        if !self.glued || self.forced {
            let together = self.whole.contains(&true);
            let cost = if self.keep {
                HEADING
            } else if together {
                TOGETHER
            } else {
                0.0
            };
            self.out.gaps.push(Gap { end, start: self.y, cost, forced: self.forced && end > 0.0 });
        }
        (self.keep, self.forced, self.glued) = (false, false, false);
        self.whole.iter_mut().for_each(|w| *w = true);
        let y = self.y;
        self.tops.iter_mut().for_each(|t| {
            t.get_or_insert(y);
        });
        for id in std::mem::take(&mut self.anchors) {
            self.push(y, y, Draw::Anchor(id));
        }
        y
    }

    /// Cuts the current line of floats off: what follows starts below them.
    fn clear(&mut self, side: Side) {
        let hit = |f: &&Float| match side {
            Side::None => false,
            Side::Left => f.left,
            Side::Right => !f.left,
            Side::Both => true,
        };
        let bottom = self.floats.iter().filter(hit).map(|f| f.bottom).fold(0.0, f32::max);
        if bottom > self.y + self.margin.0 + self.margin.1 {
            self.y = bottom;
            self.margin = (0.0, 0.0);
        }
    }

    fn room(&self, x: f32, width: f32, top: f32, bottom: f32) -> (f32, f32) {
        room(&self.floats, x, width, top, bottom)
    }

    pub fn block(&mut self, block: &Block, x: f32, width: f32) {
        let outer = self.part;
        if let Some(role) = &block.role {
            self.context.parts.push(Part { role: Some(role.clone()), parent: outer });
            self.part = self.context.parts.len() as u32 - 1;
        }
        self.anchors.extend(block.anchors.iter().cloned());
        if block.style.float != Side::None {
            self.float(block, x, width);
        } else {
            self.block_in_flow(block, x, width);
        }
        self.part = outer;
    }

    fn block_in_flow(&mut self, block: &Block, x: f32, width: f32) {
        let style = &block.style;
        if style.clear != Side::None {
            self.clear(style.clear);
        }
        self.forced |= style.break_before == Break::Always;
        self.keep |= style.break_before == Break::Avoid;
        let (mut left, mut right) = (style.margin[LEFT].or_zero(width), style.margin[RIGHT].or_zero(width));
        let edges: [f32; 4] = std::array::from_fn(|side| style.edge(side, width));
        let around = edges[LEFT] + edges[RIGHT];
        // Margins made for a large page leave some room for the text.
        let least = (0.35 * width).min(8.0 * style.inherited.size);
        if width - left.max(0.0) - right.max(0.0) - around < least {
            let shrink =
                ((width - around - least) / (left.max(0.0) + right.max(0.0)).max(0.01)).clamp(0.0, 1.0);
            left *= shrink;
            right *= shrink;
        }
        // Padding nested past the page leaves a sliver, never less.
        let mut inner = (width - left - right - around).max(1.0);
        let is_table = matches!(block.content, Content::Table(_));
        let boxed = |w: f32| if style.border_box { w - around } else { w };
        let mut wanted = style.width.of(width).map(boxed);
        if let Some(most) = style.max_width.of(width).map(boxed) {
            wanted = Some(wanted.unwrap_or(inner).min(most));
        }
        if let Some(least) = style.min_width.of(width).map(boxed) {
            wanted = wanted.map(|w| w.max(least));
        }
        if let Some(wanted) = wanted.filter(|w| !is_table && *w < inner && *w > 0.0) {
            let spare = inner - wanted;
            match (style.margin[LEFT], style.margin[RIGHT]) {
                (Length::Auto, Length::Auto) => left += spare / 2.0,
                (Length::Auto, _) => left += spare,
                (_, _) if style.inherited.rtl => left += spare,
                _ => {}
            }
            inner = wanted;
        }
        let box_x = x + left;
        self.add_margin(style.margin[TOP].or_zero(width));
        let whole = style.break_inside == Break::Avoid;
        self.tops.push(None);
        if whole {
            self.whole.push(false);
        }
        let hole = self.out.items.len();
        let decorated = style.background.is_some() || style.border.iter().any(|b| b.size() > 0.0);
        if decorated {
            self.push(0.0, 0.0, Draw::Nothing);
        }
        if edges[TOP] > 0.0 {
            self.settle();
            self.y += edges[TOP];
            self.glued = true;
        }
        if let Some(text) = &block.marker {
            let edge = if style.inherited.rtl { box_x + around + inner } else { box_x + edges[LEFT] };
            self.bullet = Some(Bullet { text: text.clone(), style: style.clone(), edge });
        }
        let content_x = box_x + edges[LEFT];
        let start = self.y;
        match &block.content {
            Content::Blocks(blocks) => {
                let outer = self.around.replace(block.style.clone());
                blocks.iter().for_each(|b| self.block(b, content_x, inner));
                self.around = outer;
            }
            Content::Text(text) => self.text(text, style, content_x, inner),
            Content::Table(table) => self.table(table, block, content_x, inner, left, right),
        }
        if let Some(bullet) = self.bullet.take().filter(|_| block.marker.is_some()) {
            // An item with nothing to hang the number from.
            self.settle();
            let base = self.y + 0.9 * style.inherited.size;
            self.hang(&bullet, base, (self.y, self.y + line_height(style)));
            self.y += line_height(style);
        }
        let height = style.height.of(f32::NAN).or(style.min_height.of(f32::NAN)).filter(|h| h.is_finite());
        if let Some(height) = height.filter(|h| *h > 0.0 && *h < 0.9 * self.context.page.1) {
            let empty = matches!(&block.content, Content::Blocks(b) if b.is_empty());
            let end = self.tops.last().copied().flatten().map_or(start, |t| t + edges[TOP]) + height;
            if empty {
                self.settle();
                self.y += height;
            } else if self.y < end {
                self.y = end;
            }
        }
        if edges[BOTTOM] > 0.0 {
            if self.tops.last().is_some_and(Option::is_none) {
                self.settle();
            }
            self.y += self.margin.0 + self.margin.1 + edges[BOTTOM];
            self.margin = (0.0, 0.0);
        }
        let top = self.tops.pop().flatten();
        if whole {
            self.whole.pop();
        }
        if let (true, Some(top)) = (decorated && style.inherited.visible, top) {
            self.decorate(hole, style, box_x, inner + around, top, self.y);
        }
        self.add_margin(style.margin[BOTTOM].or_zero(width));
        self.keep |= style.break_after == Break::Avoid;
        self.forced |= style.break_after == Break::Always;
    }

    /// Background and borders of a box, behind what is in it.
    pub fn decorate(&mut self, hole: usize, style: &Style, x: f32, width: f32, top: f32, bottom: f32) {
        if let Some(color) = style.background {
            let draw = Draw::Fill { x, width, color, radius: style.radius };
            self.out.items[hole] = Item { top, bottom, part: self.part, draw };
        }
        let all = style.border;
        for (side, border) in all.iter().enumerate().filter(|(_, b)| b.size() > 0.0) {
            let thick = border.size();
            let color = border.color.unwrap_or(style.inherited.color);
            if color.3 == 0 {
                continue;
            }
            let (x, width, top, bottom) = match side {
                TOP => (x, width, top, top + thick),
                BOTTOM => (x, width, bottom - thick, bottom),
                LEFT => (x, thick, top, bottom),
                _ => (x + width - thick, thick, top, bottom),
            };
            let draw = if border.line == Stroke::Solid {
                Draw::Fill { x, width, color, radius: 0.0 }
            } else {
                Draw::Stroke { x, width, color, line: border.line }
            };
            self.push(top, bottom, draw);
        }
    }

    /// Narrowest and widest a block can usefully be, margins included.
    pub fn extremes(&mut self, block: &Block, room: f32) -> (f32, f32) {
        let style = &block.style;
        let around = style.edge(LEFT, room) + style.edge(RIGHT, room);
        let outside =
            around + style.margin[LEFT].or_zero(room).max(0.0) + style.margin[RIGHT].or_zero(room).max(0.0);
        if let Length::Points(width) = style.width {
            let width = if style.border_box { (width - around).max(0.0) } else { width };
            return (width + outside, width + outside);
        }
        let (least, most) = match &block.content {
            Content::Text(text) => {
                let insets: Vec<ObjectSize> = text
                    .objects
                    .iter()
                    .map(|o| ObjectSize { width: self.object_extremes(o, room).1 })
                    .collect();
                let measured = lines::measure(&mut self.context.shaper, text, style, &insets);
                let (least, most) = measured.extremes();
                let floats = text.floats.iter().map(|f| self.extremes(f, room).1).sum::<f32>();
                (least, most + floats + style.inherited.indent.or_zero(0.0).max(0.0))
            }
            Content::Blocks(blocks) => blocks
                .iter()
                .map(|b| self.extremes(b, room))
                .fold((0.0f32, 0.0f32), |a, b| (a.0.max(b.0), a.1.max(b.1))),
            Content::Table(table) => self.table_extremes(table, style, room),
        };
        // Rounding must not break a line that was measured to fit.
        (least + outside + 0.1, most + outside + 0.1)
    }

    fn object_extremes(&mut self, object: &Object, room: f32) -> (f32, f32) {
        match object {
            Object::Picture(picture, style) => {
                let (width, _) = self.picture_size(picture, style, room);
                (width, width)
            }
            Object::Block(block) => self.extremes(block, room),
            _ => {
                let width = self.inset(object, room).width;
                (width, width)
            }
        }
    }

    /// A large first letter, made as tall as the lines beside it.
    fn initial(&mut self, block: &Block, x: f32, width: f32) -> bool {
        let Content::Text(text) = &block.content else { return false };
        let [span] = &text.spans[..] else { return false };
        let plain = block.style.border.iter().all(|b| b.size() == 0.0) && block.style.background.is_none();
        let short = text.objects.is_empty() && text.text.chars().count() <= 3;
        let Some(around) = self.around.as_ref().filter(|a| {
            plain
                && short
                && block.style.float == Side::Left
                && span.style.inherited.size > 1.7 * a.inherited.size
        }) else {
            return false;
        };
        let pitch = line_height(around);
        let capital = |flow: &mut Self, style: &Style| {
            let choice = flow.context.shaper.choices(&style.inherited)[0];
            flow.context.shaper.fonts.list[choice.font as usize].capital
        };
        let around = around.clone();
        let small = capital(self, &around) * around.inherited.size;
        let large = capital(self, &span.style);
        let lines = ((large * span.style.inherited.size - small) / pitch).round().clamp(1.0, 6.0) + 1.0;
        let size = ((lines - 1.0) * pitch + small) / large;
        let mut style = (*span.style).clone();
        style.inherited.size = size;
        style.inherited.indent = Length::ZERO;
        let style = Arc::new(style);
        let mut letter = Paragraph { text: text.text.clone(), ..Paragraph::default() };
        letter.spans.push(super::tree::Span { style: style.clone(), raise: 0.0, ..span.clone() });
        let measured = lines::measure(&mut self.context.shaper, &letter, &style, &[]);
        let wide: f32 = measured.pieces.iter().map(|p| p.width).sum();
        let top = self.settle();
        let (from, _) = self.room(x, width, top, top + pitch);
        let base = top + self.metrics(&around).0 + (lines - 1.0) * pitch;
        let line = Line { start: 0, end: measured.pieces.len(), hyphen: false, last: true };
        let bottom = top + lines * pitch;
        self.draw_line(&letter, &measured.pieces, &line, from, base, (top, bottom), None, &mut []);
        self.out.solids.push((top, bottom));
        let edge = from + wide + 0.08 * size;
        self.floats.push(Float { left: true, x0: from, x1: edge, top, bottom: bottom - 0.2 * pitch });
        self.glued = true;
        true
    }

    fn float(&mut self, block: &Block, x: f32, width: f32) {
        if self.initial(block, x, width) {
            return;
        }
        let style = &block.style;
        let outer = |side: usize| style.margin[side].or_zero(width);
        let around = style.edge(LEFT, width) + style.edge(RIGHT, width);
        let (_, natural) = self.extremes(block, width);
        let total = match style.width.of(width) {
            Some(w) if style.border_box => w + outer(LEFT) + outer(RIGHT),
            Some(w) => w + around + outer(LEFT) + outer(RIGHT),
            None => natural,
        };
        let total = total.min(width).max(1.0);
        let left = style.float == Side::Left;
        let pending = self.margin;
        let mut top = self.y + pending.0 + pending.1;
        top = self.floats.iter().map(|f| f.top).fold(top, f32::max);
        // Below those that leave no room.
        loop {
            let (from, to) = self.room(x, width, top, top + 1.0);
            if to - from >= total - 0.1 {
                break;
            }
            let next = self
                .floats
                .iter()
                .map(|f| f.bottom)
                .filter(|b| *b > top + 0.01)
                .fold(f32::INFINITY, f32::min);
            if !next.is_finite() {
                break;
            }
            top = next;
        }
        let (from, to) = self.room(x, width, top, top + 1.0);
        let at = if left { from } else { to - total };
        let mut plain = (**style).clone();
        plain.float = Side::None;
        plain.width = Length::Auto;
        plain.max_width = Length::Auto;
        let part = self.part;
        let anchors = std::mem::take(&mut self.anchors);
        let mut inner = Flow::new(self.context, part);
        inner.anchors = anchors;
        inner.framed(&block.content, &Arc::new(plain), total);
        let galley = inner.finish(true);
        let bottom = top + galley.height;
        self.out.append(galley, at, top, 1.0, false);
        self.out.solids.push((top, bottom));
        self.floats.push(Float { left, x0: at, x1: at + total, top, bottom });
    }

    /// Content in a box of its own: a float, a cell, a block inside a line.
    pub fn framed(&mut self, content: &Content, style: &Arc<Style>, width: f32) {
        let (left, right) = (style.margin[LEFT].or_zero(width), style.margin[RIGHT].or_zero(width));
        let edges: [f32; 4] = std::array::from_fn(|side| style.edge(side, width));
        let box_width = (width - left - right).max(1.0);
        let inner = (box_width - edges[LEFT] - edges[RIGHT]).max(1.0);
        self.add_margin(style.margin[TOP].or_zero(width));
        self.settle();
        let top = self.y;
        let hole = self.out.items.len();
        self.push(0.0, 0.0, Draw::Nothing);
        self.y += edges[TOP];
        self.glued = true;
        self.contents(content, style, left + edges[LEFT], inner);
        self.y += self.margin.0 + self.margin.1 + edges[BOTTOM];
        self.margin = (0.0, 0.0);
        let floats = self.floats.iter().map(|f| f.bottom).fold(0.0, f32::max);
        self.y = self.y.max(floats);
        if let Length::Points(height) = style.height {
            self.y = self.y.max(top + height.min(0.8 * self.context.page.1));
        }
        self.decorate(hole, style, left, box_width, top, self.y);
        self.add_margin(style.margin[BOTTOM].or_zero(width));
    }

    pub fn contents(&mut self, content: &Content, style: &Arc<Style>, x: f32, width: f32) {
        match content {
            Content::Blocks(blocks) => blocks.iter().for_each(|b| self.block(b, x, width)),
            Content::Text(text) => self.text(text, style, x, width),
            Content::Table(table) => {
                let block = Block {
                    style: style.clone(),
                    content: Content::Blocks(vec![]),
                    anchors: vec![],
                    marker: None,
                    role: None,
                };
                self.table(table, &block, x, width, 0.0, 0.0)
            }
        }
    }

    /// Width and height of a picture, never larger than the page.
    pub fn picture_size(&mut self, picture: &Picture, style: &Style, room: f32) -> (f32, f32) {
        let natural = self.context.pictures.size(&picture.source);
        let (natural_width, natural_height) = natural.unwrap_or((24.0, 24.0));
        let ratio = natural_height / natural_width.max(0.01);
        let page = self.context.page.1;
        let width = style.width.of(room).or(picture.width.of(room)).filter(|w| *w > 0.0);
        let points = |l: Length| match l {
            Length::Points(p) if p > 0.0 => Some(p),
            _ => None,
        };
        let height =
            points(style.height).or(if style.width == Length::Auto { points(picture.height) } else { None });
        let (mut w, mut h) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * ratio),
            (None, Some(h)) => (h / ratio.max(0.001), h),
            (None, None) => (natural_width, natural_height),
        };
        let mut fit = 1.0f32;
        let most_width = style.max_width.of(room).unwrap_or(room).min(room);
        let most_height = style.max_height.of(page).unwrap_or(page).min(0.97 * page);
        if w > most_width {
            fit = fit.min(most_width / w);
        }
        if h > most_height {
            fit = fit.min(most_height / h);
        }
        w *= fit;
        h *= fit;
        (w.max(0.5), h.max(0.5))
    }

    /// Lays out what stands in a line like a letter.
    fn inset(&mut self, object: &Object, room: f32) -> Inset {
        let part = self.part;
        match object {
            Object::Picture(picture, style) => {
                let (width, height) = self.picture_size(picture, style, room);
                let side = |s: usize| style.margin[s].or_zero(room).max(0.0) + style.edge(s, room);
                let mut galley = Galley::default();
                let part = match picture.alt.trim() {
                    "" => part,
                    _ => {
                        self.context
                            .parts
                            .push(Part { role: Some(Role::Figure(Some(picture.alt.clone()))), parent: part });
                        self.context.parts.len() as u32 - 1
                    }
                };
                let draw = Draw::Picture { x: side(LEFT), width, source: picture.source.clone() };
                galley.items.push(Item { top: side(TOP), bottom: side(TOP) + height, part, draw });
                galley.height = side(TOP) + height + side(BOTTOM);
                let ascent = galley.height;
                Inset { galley, width: side(LEFT) + width + side(RIGHT), ascent, descent: 0.0 }
            }
            Object::Block(block) => {
                let (least, most) = self.extremes(block, room);
                let style = &block.style;
                let outside = style.margin[LEFT].or_zero(room) + style.margin[RIGHT].or_zero(room);
                let width = match style.width.of(room) {
                    Some(w) if style.border_box => w + outside,
                    Some(w) => w + outside + style.edge(LEFT, room) + style.edge(RIGHT, room),
                    None => most.min(room).max(least),
                };
                let width = width.clamp(1.0, room.max(1.0));
                let mut inner = Flow::new(self.context, part);
                inner.framed(&block.content, style, width);
                let galley = inner.finish(true);
                // It stands on its last line.
                let base = galley.items.iter().rev().find_map(|i| match i.draw {
                    Draw::Text { base, .. } => Some(base),
                    _ => None,
                });
                let ascent = base.unwrap_or(galley.height);
                Inset { descent: galley.height - ascent, width, ascent, galley }
            }
            Object::Ruby(base, over, style) => self.ruby(base, over, style),
            Object::Math(index, style) => math::layout(self.context, *index, style, part),
        }
    }

    fn ruby(&mut self, base: &Paragraph, over: &Paragraph, style: &Arc<Style>) -> Inset {
        let part = self.part;
        let mut plain = Style::inside(style);
        plain.inherited.align = Align::Center;
        plain.inherited.indent = Length::ZERO;
        plain.inherited.line_height = LineHeight::Factor(1.0);
        let mut small = plain.clone();
        small.inherited.size *= 0.5;
        let width = |flow: &mut Self, text: &Paragraph, style: &Style| {
            lines::measure(&mut flow.context.shaper, text, style, &[]).extremes().1 + 0.1
        };
        let wide = width(self, base, &plain).max(width(self, over, &small));
        let mut inner = Flow::new(self.context, part);
        inner.text(over, &small, 0.0, wide);
        let above = inner.y;
        inner.text(base, &plain, 0.0, wide);
        let galley = inner.finish(false);
        let size = plain.inherited.size;
        let ascent = above + 0.85 * size;
        Inset { width: wide, ascent, descent: galley.height - ascent, galley }
    }

    fn hang(&mut self, bullet: &Bullet, base: f32, reach: (f32, f32)) {
        let mut text = Paragraph::default();
        text.text = bullet.text.clone();
        let mut style = (*bullet.style).clone();
        style.inherited.letter_spacing = 0.0;
        let style = Arc::new(style);
        text.spans.push(super::tree::Span {
            end: text.text.len(),
            style: style.clone(),
            link: None,
            raise: 0.0,
            background: None,
        });
        let measured = lines::measure(&mut self.context.shaper, &text, &style, &[]);
        let width: f32 = measured.pieces.iter().map(|p| p.width).sum();
        let away = 0.4 * style.inherited.size;
        let x = if style.inherited.rtl { bullet.edge + away } else { bullet.edge - away - width };
        let line = Line { start: 0, end: measured.pieces.len(), hyphen: false, last: true };
        self.draw_line(&text, &measured.pieces, &line, x, base, reach, None, &mut []);
    }

    pub fn text(&mut self, text: &Paragraph, style: &Style, x: f32, width: f32) {
        let start = self.settle();
        for float in &text.floats {
            self.block(float, x, width);
        }
        let outer_part = self.part;
        let insets: Vec<Inset> = text.objects.iter().map(|o| self.inset(o, width)).collect();
        let mut insets: Vec<Option<Inset>> = insets.into_iter().map(Some).collect();
        let sizes: Vec<ObjectSize> = insets.iter().flatten().map(|i| ObjectSize { width: i.width }).collect();
        let mut measured = lines::measure(&mut self.context.shaper, text, style, &sizes);
        let i = &style.inherited;
        let reach = 0.9 * width.max(0.0);
        let indent = i.indent.or_zero(width).clamp(-reach, reach);
        let pitch = line_height(style);
        // A line needs some room beside the floats.
        let least = measured.extremes().0.min(0.3 * width).max(3.0 * i.size).min(width);
        let mut y = start;
        loop {
            let (from, to) = self.room(x, width, y, y + pitch);
            let next =
                self.floats.iter().map(|f| f.bottom).filter(|b| *b > y + 0.01).fold(f32::INFINITY, f32::min);
            if to - from >= least || !next.is_finite() {
                break;
            }
            y = next;
        }
        self.y = y;
        let floating = self.floats.iter().any(|f| f.bottom > y + 0.01);
        let language = i.language.clone().or_else(|| self.context.language.clone());
        let language = lines::language(language.as_deref()).filter(|_| i.hyphens);
        let mut lines = {
            let widths = |line: usize| {
                let free = if floating {
                    let top = y + line as f32 * pitch;
                    let (from, to) = room(&self.floats, x, width, top, top + pitch);
                    to - from
                } else {
                    width
                };
                free - if line == 0 { indent } else { 0.0 }
            };
            let setting = Setting { justified: i.align == Align::Justify, widths: &widths, language };
            measured.lines(&mut self.context.shaper, text, &setting)
        };
        // Lines of code too long for the page get smaller letters before anything else.
        if i.spaces.kept == Kept::All && !i.spaces.wraps {
            let widest = measured.extremes().1;
            if widest > width + 0.1 {
                self.code(text, style, x, width, widest);
                return;
            }
        }
        measured.settle(&mut self.context.shaper, text, &mut lines);
        let pieces = std::mem::take(&mut measured.pieces);
        let count = lines.len();
        let strut = self.metrics(style);
        let mut anchors = text.anchors.iter().peekable();
        for (number, line) in lines.iter().enumerate() {
            let set = &pieces[line.start..line.end];
            let (mut ascent, mut descent) = strut;
            let only_objects = !set.is_empty() && set.iter().all(|p| matches!(p.kind, Kind::Object(_)));
            if only_objects {
                (ascent, descent) = (0.0, 0.0);
            }
            for piece in set {
                let span = &text.spans[piece.span];
                let (up, down) = match piece.kind {
                    Kind::Object(n) => {
                        let Some(inset) = insets.get(n).and_then(Option::as_ref) else { continue };
                        self.stand(inset, &text.objects[n], span.raise, strut)
                    }
                    _ if span.style.inherited.size <= i.size && span.raise == 0.0 => continue,
                    _ if span.style.inherited.size < 0.86 * i.size => continue,
                    _ => {
                        let (up, down) = self.metrics(&span.style);
                        (up + span.raise, down - span.raise)
                    }
                };
                ascent = ascent.max(up);
                descent = descent.max(down);
            }
            if number > 0 {
                let mut cost = 0.0;
                if number < i.orphans as usize || count - number < i.widows as usize {
                    cost += WIDOW;
                }
                if lines[number - 1].hyphen {
                    cost += 5.0;
                }
                if self.whole.contains(&true) {
                    cost += TOGETHER;
                }
                self.out.gaps.push(Gap { end: self.y, start: self.y, cost, forced: false });
            }
            let top = self.y;
            let bottom = top + ascent + descent;
            let base = top + ascent;
            let (mut from, mut to) = if floating { self.room(x, width, top, bottom) } else { (x, x + width) };
            if number == 0 {
                if i.rtl {
                    to -= indent
                } else {
                    from += indent
                }
                if let Some(bullet) = self.bullet.take() {
                    self.hang(&bullet, base, (top, bottom));
                }
            }
            let end = lines
                .get(number + 1)
                .map_or(usize::MAX, |l| pieces.get(l.start).map_or(usize::MAX, |p| p.start));
            while let Some((_, id)) = anchors.next_if(|a| a.0 < end || number + 1 == count) {
                self.push(top, top, Draw::Anchor(id.clone()));
            }
            let natural: f32 = set.iter().map(|p| p.width).sum::<f32>()
                + if line.hyphen { set.last().map_or(0.0, |p| 0.33 * p.size) } else { 0.0 };
            let slack = to - from - natural;
            let align = match i.align {
                Align::Justify if line.last => {
                    i.align_last.filter(|a| *a != Align::Justify).unwrap_or(Align::Start)
                }
                other => other,
            };
            let mut stretch = None;
            let at = match lines::side(align, i.rtl) {
                _ if (align == Align::Justify || i.align == Align::Justify && slack < 0.0)
                    && self.justify(set, slack, to - from, &mut stretch) =>
                {
                    from
                }
                Align::Right => from + slack,
                Align::Center => from + slack / 2.0,
                _ => from,
            };
            self.draw_line(text, &pieces, line, at, base, (top, bottom), stretch, &mut insets);
            self.y = bottom;
        }
        self.part = outer_part;
    }

    /// How much each space, or each letter, grows. False when the line is better left short.
    fn justify(&self, set: &[Piece], slack: f32, width: f32, stretch: &mut Option<Stretch>) -> bool {
        let spaces: f32 = set.iter().filter(|p| p.kind == Kind::Space).map(|p| p.width).sum();
        if spaces > 0.0 && slack < (4.0 * spaces).max(0.12 * width) {
            *stretch = Some(Stretch { factor: 1.0 + slack / spaces, between: 0.0 });
            return true;
        }
        // Scripts without spaces: the letters move apart.
        if set.len() > 6 && slack >= 0.0 && slack < 0.1 * width {
            *stretch = Some(Stretch { factor: 1.0, between: slack / (set.len() - 1) as f32 });
            return true;
        }
        false
    }

    /// Reach above and below the base of a line set in a style.
    fn metrics(&mut self, style: &Style) -> (f32, f32) {
        let choice = self.context.shaper.choices(&style.inherited)[0];
        let font = &self.context.shaper.fonts.list[choice.font as usize];
        let size = style.inherited.size;
        let (ascent, descent) = (font.ascent * size, font.descent * size);
        let half = (line_height(style) - ascent - descent) / 2.0;
        (ascent + half, descent + half)
    }

    /// Where an inset stands against the line.
    fn stand(&self, inset: &Inset, object: &Object, raise: f32, strut: (f32, f32)) -> (f32, f32) {
        let height = inset.ascent + inset.descent;
        let style = match object {
            Object::Picture(_, style) | Object::Ruby(_, _, style) | Object::Math(_, style) => style,
            Object::Block(block) => &block.style,
        };
        let size = style.inherited.size;
        let (ascent, descent) = match style.vertical {
            Vertical::Middle => (height / 2.0 + 0.22 * size, height / 2.0 - 0.22 * size),
            Vertical::Top => (strut.0, height - strut.0),
            Vertical::Bottom => (height - strut.1, strut.1),
            Vertical::Raised(length) => {
                let up = length.or_zero(line_height(style));
                (inset.ascent + up, inset.descent - up)
            }
            Vertical::Super => (inset.ascent + 0.35 * size, inset.descent - 0.35 * size),
            Vertical::Sub => (inset.ascent - 0.16 * size, inset.descent + 0.16 * size),
            Vertical::Baseline => (inset.ascent, inset.descent),
        };
        (ascent + raise, descent - raise)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_line(
        &mut self,
        text: &Paragraph,
        pieces: &[Piece],
        line: &Line,
        mut x: f32,
        base: f32,
        (top, bottom): (f32, f32),
        stretch: Option<Stretch>,
        insets: &mut [Option<Inset>],
    ) {
        let set = &pieces[line.start..line.end];
        let stretch = stretch.unwrap_or(Stretch { factor: 1.0, between: 0.0 });
        let order = lines::visual_order(set);
        let mut link: Option<(Arc<str>, f32)> = None;
        let mut i = 0;
        while i < order.len() {
            let first = &set[order[i]];
            let span = &text.spans[first.span];
            if link.as_ref().map(|l| &l.0) != span.link.as_ref() {
                self.end_link(&mut link, x, top, bottom);
                link = span.link.clone().map(|to| (to, x));
            }
            if let Kind::Object(number) = first.kind {
                if let Some(inset) = insets.get_mut(number).and_then(Option::take) {
                    let strut = self.metrics(&span.style);
                    let (ascent, _) = self.stand(&inset, &text.objects[number], span.raise, strut);
                    let width = inset.width;
                    self.out.append(inset.galley, x, base - ascent, 1.0, false);
                    x += width;
                }
                x += stretch.between;
                i += 1;
                continue;
            }
            // Pieces that one run can hold.
            let rtl = first.level.is_rtl();
            let mut last = i;
            while last + 1 < order.len() {
                let (a, b) = (&set[order[last]], &set[order[last + 1]]);
                let touching = if rtl { b.end == a.start } else { a.end == b.start };
                let same = touching
                    && b.span == first.span
                    && b.choice == first.choice
                    && b.size == first.size
                    && b.level == first.level
                    && !matches!(b.kind, Kind::Object(_));
                if !same {
                    break;
                }
                last += 1;
            }
            let start = order[i..=last].iter().map(|&p| set[p].start).min().unwrap_or(0);
            let end = order[i..=last].iter().map(|&p| set[p].end).max().unwrap_or(0);
            let style = &span.style.inherited;
            let mut run_text = text.text[start..end].to_owned();
            let count: usize = order[i..=last].iter().map(|&p| set[p].shape.glyphs.len()).sum();
            let mut glyphs: Vec<Glyph> = Vec::with_capacity(count);
            let from = x;
            for &p in &order[i..=last] {
                let piece = &set[p];
                let offset = (piece.start - start) as u32;
                let drawn =
                    if piece.kind == Kind::Space { piece.width * stretch.factor } else { piece.width };
                let letters = lines::clusters(&piece.shape).max(1) as f32;
                let extra = (drawn - piece.shape.width * piece.size) / piece.size / letters;
                let first_glyph = glyphs.len();
                glyphs.extend(piece.shape.glyphs.iter().map(|g| Glyph {
                    start: g.start + offset,
                    end: g.end + offset,
                    advance: if g.advance > 0.0 { g.advance + extra } else { g.advance },
                    ..*g
                }));
                if let Some(glyph) = glyphs[first_glyph..].last_mut() {
                    glyph.advance += stretch.between / piece.size;
                }
                x += drawn + stretch.between;
            }
            let ends_line = !rtl && last + 1 == order.len() || rtl && i == 0;
            if line.hyphen && ends_line && !run_text.ends_with('-') {
                let shape = self.context.shaper.shape(
                    "-",
                    first.choice.font,
                    false,
                    super::style::Capitals::Normal,
                    true,
                );
                let at = run_text.len() as u32;
                run_text.push('-');
                let added = shape.glyphs.iter().map(|g| Glyph { start: at, end: at + 1, ..*g });
                if rtl {
                    let width = shape.width * first.size;
                    glyphs.splice(0..0, added.collect::<Vec<_>>());
                    x += width;
                } else {
                    glyphs.extend(added);
                    x += shape.width * first.size;
                }
            }
            let base = base - span.raise;
            if let Some(color) = span.background {
                let size = style.size;
                self.push(
                    base - 0.82 * size,
                    base + 0.26 * size,
                    Draw::Fill { x: from, width: x - from, color, radius: 0.0 },
                );
            }
            let color = style.color;
            let font = &self.context.shaper.fonts.list[first.choice.font as usize];
            let (position, thickness) = font.underline;
            let x_height = font.x_height;
            let run = Run { font: first.choice, size: first.size, color, text: run_text, glyphs };
            self.push(top, bottom, Draw::Text { x: from, base, run: Arc::new(run) });
            let mut rule = |on: bool, up: f32| {
                if on {
                    let y = base - up * style.size;
                    let draw = Draw::Fill { x: from, width: x - from, color, radius: 0.0 };
                    self.push(y, y + thickness * style.size, draw);
                }
            };
            rule(style.underline, position);
            rule(style.strike, 0.5 * x_height + 0.5 * thickness);
            rule(style.overline, 0.8);
            i = last + 1;
        }
        self.end_link(&mut link, x, top, bottom);
    }

    fn end_link(&mut self, link: &mut Option<(Arc<str>, f32)>, x: f32, top: f32, bottom: f32) {
        if let Some((to, from)) = link.take() {
            if x > from {
                self.push(top, bottom, Draw::Link { x: from, width: x - from, to });
            }
        }
    }

    /// Code with lines longer than the page: smaller, and then folded.
    fn code(&mut self, text: &Paragraph, style: &Style, x: f32, width: f32, widest: f32) {
        let scale = (width / widest).max(0.72);
        let part = self.part;
        let bullet = self.bullet.take();
        let mut folded = style.clone();
        folded.inherited.spaces.wraps = true;
        let mut paragraph = Paragraph {
            text: text.text.clone(),
            spans: text.spans.clone(),
            objects: Vec::new(),
            anchors: text.anchors.clone(),
            floats: Vec::new(),
        };
        if !text.objects.is_empty() {
            paragraph.text = text.text.replace(super::tree::OBJECT, "\u{25a1}");
        }
        for span in &mut paragraph.spans {
            let mut own = (*span.style).clone();
            own.inherited.spaces.wraps = true;
            span.style = Arc::new(own);
        }
        let mut inner = Flow::new(self.context, part);
        inner.bullet = bullet;
        inner.text(&paragraph, &folded, 0.0, width / scale + 0.1);
        let galley = inner.finish(false);
        let height = galley.height * scale;
        let top = self.y;
        self.out.append(galley, x, top, scale, true);
        self.y += height;
    }
}

/// Room left by the floats between two heights.
fn room(floats: &[Float], x: f32, width: f32, top: f32, bottom: f32) -> (f32, f32) {
    let (mut left, mut right) = (x, x + width);
    for float in floats.iter().filter(|f| f.top < bottom - 0.01 && f.bottom > top + 0.01) {
        if float.left {
            left = left.max(float.x1);
        } else {
            right = right.min(float.x0);
        }
    }
    (left, right)
}

#[derive(Clone, Copy)]
struct Stretch {
    factor: f32,
    between: f32,
}

/// Distance between lines.
pub(super) fn line_height(style: &Style) -> f32 {
    let size = style.inherited.size;
    match style.inherited.line_height {
        LineHeight::Normal => LEADING * size,
        LineHeight::Factor(f) => (f * size).max(size),
        LineHeight::Points(p) => p.max(size),
    }
}
