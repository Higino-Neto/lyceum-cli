//! Colours of a book on paper that is not white.
use crate::images;
use crate::layout::style::Color;
use krilla::image::Image;
use resvg::{tiny_skia, usvg};

/// The colours of the paper and of what is written on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tint {
    pub paper: Color,
    pub ink: Color,
}

/// Longest side, in pixels, of a drawing made anew.
const DRAWN: f32 = 1200.0;
/// The brightest channel of a dark dot.
const DARK: u8 = 140;
/// The same, only to know what is in it.
const LOOKED_AT: f32 = 200.0;

impl Tint {
    pub fn is_white(&self) -> bool {
        self.paper == Color(255, 255, 255, 255)
    }

    pub fn is_dark(&self) -> bool {
        light(self.paper) < light(self.ink)
    }

    /// Greys go from the ink to the paper. Colours stay themselves, as light
    /// as it takes to be seen.
    pub fn color(&self, color: Color) -> Color {
        let Color(r, g, b, a) = color;
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        let level = light(color);
        if most - least < 24 {
            let mix = |ink: u8, paper: u8| (ink as f32 + (paper as f32 - ink as f32) * level).round() as u8;
            return Color(
                mix(self.ink.0, self.paper.0),
                mix(self.ink.1, self.paper.1),
                mix(self.ink.2, self.paper.2),
                a,
            );
        }
        if !self.is_dark() {
            let on = |c: u8, paper: u8| (c as u16 * paper as u16 / 255) as u8;
            return Color(on(r, self.paper.0), on(g, self.paper.1), on(b, self.paper.2), a);
        }
        // Dark becomes light and light becomes dark, of the same hue.
        let wanted = light(self.paper) + (light(self.ink) - light(self.paper)) * (1.0 - level);
        let channel = |c: u8| {
            let c = c as f32 / 255.0;
            let moved = if wanted > level {
                c + (1.0 - c) * (wanted - level) / (1.0 - level).max(0.01)
            } else {
                c * wanted / level.max(0.01)
            };
            (moved.clamp(0.0, 1.0) * 255.0).round() as u8
        };
        Color(channel(r), channel(g), channel(b), a)
    }

    /// Black drawings on nothing would be lost on dark paper: they are drawn in
    /// ink. `None` for any other picture.
    pub fn ink_drawing(&self, data: &[u8]) -> Option<Image> {
        let picture = images::open(data).ok()?;
        if !picture.color().has_alpha() {
            return None;
        }
        let pixels = picture.to_rgba8();
        let (width, height) = pixels.dimensions();
        self.ink(pixels.into_raw(), width, height)
    }

    /// The same for vector drawings, which stay so: rules that write in ink what
    /// is black. Books of mathematics have thousands of them.
    pub fn ink_rules(&self) -> String {
        let ink = format!("#{:02x}{:02x}{:02x}", self.ink.0, self.ink.1, self.ink.2);
        // What names no colour is black, by inheritance from the root.
        let mut rules = format!("svg {{ fill: {ink}; color: {ink} }}\n");
        for name in ["fill", "stroke"] {
            for black in ["#000", "#000000", "black", "rgb(0,0,0)", "rgb(0%,0%,0%)"] {
                rules.push_str(&format!("[{name}=\"{black}\"] {{ {name}: {ink} }}\n"));
            }
        }
        rules
    }

    /// Whether a drawing is in black on nothing, seen from afar.
    pub fn is_lost(tree: &usvg::Tree) -> bool {
        rendered(tree, LOOKED_AT, f32::MAX).is_some_and(|(pixels, ..)| is_drawing(&pixels, DARK))
    }

    /// Whether the rules left a drawing in black: darker than the ink itself.
    pub fn is_still_lost(&self, tree: &usvg::Tree) -> bool {
        let ink = self.ink.0.max(self.ink.1).max(self.ink.2) as f32 * 0.8;
        rendered(tree, LOOKED_AT, f32::MAX)
            .is_some_and(|(pixels, ..)| is_drawing(&pixels, DARK.min(ink as u8)))
    }

    /// A drawing that has its colours where no rule reaches them, in pixels.
    pub fn ink_vector(&self, tree: &usvg::Tree) -> Option<Image> {
        let (pixels, width, height) = rendered(tree, DRAWN, 4.0)?;
        self.ink(pixels, width, height)
    }

    fn ink(&self, mut pixels: Vec<u8>, width: u32, height: u32) -> Option<Image> {
        if !is_drawing(&pixels, DARK) {
            return None;
        }
        for p in pixels.as_chunks_mut::<4>().0 {
            let new = self.color(Color(p[0], p[1], p[2], p[3]));
            *p = [new.0, new.1, new.2, new.3];
        }
        Some(Image::from_rgba8(pixels, width, height))
    }
}

/// The pixels of a drawing with its longest side at most `side`.
fn rendered(tree: &usvg::Tree, side: f32, most: f32) -> Option<(Vec<u8>, u32, u32)> {
    let size = tree.size();
    let scale = (side / size.width().max(size.height())).min(most);
    let (width, height) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
    let mut canvas = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(tree, tiny_skia::Transform::from_scale(scale, scale), &mut canvas.as_mut());
    let pixels = canvas.pixels().iter().flat_map(|p| {
        let p = p.demultiply();
        [p.red(), p.green(), p.blue(), p.alpha()]
    });
    Some((pixels.collect(), width, height))
}

/// Dark lines on nothing, without colours.
fn is_drawing(pixels: &[u8], limit: u8) -> bool {
    let (mut empty, mut seen, mut dark, mut colorful) = (0usize, 0usize, 0usize, 0usize);
    for p in pixels.as_chunks::<4>().0 {
        if p[3] < 32 {
            empty += 1;
            continue;
        }
        seen += 1;
        let (most, least) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        dark += (most < limit) as usize;
        colorful += (most - least > 40) as usize;
    }
    seen > 0 && empty * 5 > seen && dark * 10 > seen * 6 && colorful * 20 < seen
}

fn light(color: Color) -> f32 {
    (0.299 * color.0 as f32 + 0.587 * color.1 as f32 + 0.114 * color.2 as f32) / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_in_black_become_ink_and_others_stay() {
        let night = Tint { paper: Color(24, 24, 27, 255), ink: Color(212, 212, 216, 255) };
        let read = |body: &str, rules: Option<String>| {
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='80' height='40' {body}</svg>");
            images::vector(svg.as_bytes(), &|_| None, rules).unwrap()
        };
        for black in [
            "><path d='M5 5h30v5h-30z'/>",
            "fill='#000'><path d='M5 5h30v5h-30z'/>",
            "><g fill='black' stroke='#000000'><path d='M5 5h30v5h-30z'/></g>",
            "><path fill='none' stroke='currentColor' stroke-width='6' d='M5 5h30'/>",
        ] {
            assert!(Tint::is_lost(&read(black, None)), "{black}");
            for tint in [night, Tint { ink: Color(110, 110, 110, 255), ..night }] {
                assert!(!tint.is_still_lost(&read(black, Some(tint.ink_rules()))), "{black}");
            }
        }
        assert!(!Tint::is_lost(&read("><path fill='#c00' d='M5 5h30v5h-30z'/>", None)));
        // Out of reach of the rules, so drawn in pixels.
        let styled = read("><path style='fill:#000' d='M5 5h30v5h-30z'/>", Some(night.ink_rules()));
        assert!(night.is_still_lost(&styled) && night.ink_vector(&styled).is_some());
    }

    #[test]
    fn text_is_seen_on_any_paper() {
        let night = Tint { paper: Color(24, 24, 27, 255), ink: Color(212, 212, 216, 255) };
        assert_eq!(night.color(Color::BLACK), night.ink);
        assert_eq!(night.color(Color(255, 255, 255, 255)), night.paper);
        for color in [Color(0, 0, 139, 255), Color(120, 0, 0, 255), Color(0, 90, 0, 255)] {
            assert!(light(night.color(color)) > 0.5, "{color:?} is lost: {:?}", night.color(color));
        }
        let sepia = Tint { paper: Color(244, 236, 216, 255), ink: Color(70, 52, 38, 255) };
        assert!(light(sepia.color(Color(0, 0, 139, 255))) < 0.3);
    }
}
