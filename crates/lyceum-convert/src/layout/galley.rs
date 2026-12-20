//! What layout produces: one long column, with the places where it may be cut.
use super::fonts::Choice;
use super::shape::Glyph;
use super::style::{Color, Line};
use super::tree::{Role, Source};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Galley {
    pub items: Vec<Item>,
    pub gaps: Vec<Gap>,
    /// Stretches no cut may cross, besides what `gaps` already knows.
    pub solids: Vec<(f32, f32)>,
    /// Table heads, to repeat on every page the table reaches.
    pub heads: Vec<Head>,
    pub height: f32,
}

/// A place to cut: what is above ends at `end`, what is below starts at `start`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Gap {
    pub end: f32,
    pub start: f32,
    pub cost: f32,
    pub forced: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Head {
    /// Items of the head.
    pub items: std::ops::Range<usize>,
    pub top: f32,
    pub bottom: f32,
    /// Where the table ends.
    pub until: f32,
}

#[derive(Clone)]
pub(crate) struct Item {
    pub top: f32,
    pub bottom: f32,
    /// Number of the [`Part`] of the document it belongs to.
    pub part: u32,
    pub draw: Draw,
}

#[derive(Clone)]
pub(crate) enum Draw {
    /// Place kept for something behind what follows.
    Nothing,
    Text {
        x: f32,
        base: f32,
        run: Arc<Run>,
    },
    /// Cut at the end of a page and continued on the next.
    Fill {
        x: f32,
        width: f32,
        color: Color,
        radius: f32,
    },
    /// A line along the longer side of the box.
    Stroke {
        x: f32,
        width: f32,
        color: Color,
        line: Line,
    },
    Picture {
        x: f32,
        width: f32,
        source: Source,
    },
    Link {
        x: f32,
        width: f32,
        to: Arc<str>,
    },
    Anchor(Arc<str>),
}

/// Letters of one font on one line. Advances are in ems.
pub(crate) struct Run {
    pub font: Choice,
    pub size: f32,
    pub color: Color,
    pub text: String,
    pub glyphs: Vec<Glyph>,
}

/// An element as the reader would name it.
pub(crate) struct Part {
    pub role: Option<Role>,
    pub parent: u32,
}

impl Galley {
    /// Adds another galley at a place of this one.
    pub fn append(&mut self, other: Galley, dx: f32, dy: f32, scale: f32, cuts: bool) {
        self.items.extend(other.items.into_iter().map(|mut item| {
            item.top = item.top * scale + dy;
            item.bottom = item.bottom * scale + dy;
            match &mut item.draw {
                Draw::Nothing | Draw::Anchor(_) => {}
                Draw::Text { x, base, run } => {
                    *x = *x * scale + dx;
                    *base = *base * scale + dy;
                    if scale != 1.0 {
                        let smaller = Run {
                            size: run.size * scale,
                            text: run.text.clone(),
                            glyphs: run.glyphs.clone(),
                            ..**run
                        };
                        *run = Arc::new(smaller);
                    }
                }
                Draw::Fill { x, width, .. }
                | Draw::Stroke { x, width, .. }
                | Draw::Picture { x, width, .. }
                | Draw::Link { x, width, .. } => {
                    *x = *x * scale + dx;
                    *width *= scale;
                }
            }
            item
        }));
        if cuts {
            let gap = |g: Gap| Gap { end: g.end * scale + dy, start: g.start * scale + dy, ..g };
            self.gaps.extend(other.gaps.into_iter().map(gap));
            self.solids.extend(other.solids.into_iter().map(|s| (s.0 * scale + dy, s.1 * scale + dy)));
        }
    }
}
