//! The fonts a book is set in: its own, the ones that come with this library
//! and, for letters neither has, the ones of the machine or of the caller.
use super::style::{Face as Declared, Family, Inherited};
use rustc_hash::FxHashSet;
use rustybuzz::ttf_parser::{self, name_id, Tag};
use std::sync::Arc;

/// The bytes of every font at hand, to be kept while [`Fonts`] lives.
pub(crate) struct Shelf {
    pub fonts: Vec<Source>,
    /// Blocks of 256 characters whose marks the bundled fonts lack: there all
    /// letters come from another font, not only those with marks.
    incomplete: FxHashSet<u32>,
}

pub(crate) struct Source {
    pub data: Arc<Vec<u8>>,
    pub index: u32,
    /// Lower case; empty for a font that only fills gaps.
    family: String,
    bold: bool,
    italic: bool,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Book,
    Serif,
    Sans,
    Mono,
    Math,
    Filler,
}

macro_rules! bundled {
    ($($file:literal $kind:ident $bold:literal $italic:literal,)*) => {
        &[$((include_bytes!(concat!("../../fonts/", $file)), Kind::$kind, $bold, $italic)),*]
    };
}

const BUNDLED: &[(&[u8], Kind, bool, bool)] = bundled! {
    "LibertinusSerif-Regular.otf" Serif false false,
    "LibertinusSerif-Italic.otf" Serif false true,
    "LibertinusSerif-Bold.otf" Serif true false,
    "LibertinusSerif-BoldItalic.otf" Serif true true,
    "LibertinusSans-Regular.otf" Sans false false,
    "LibertinusSans-Italic.otf" Sans false true,
    "LibertinusSans-Bold.otf" Sans true false,
    "JetBrainsMonoNL-Regular.ttf" Mono false false,
    "JetBrainsMonoNL-Bold.ttf" Mono true false,
    "LibertinusMath-Regular.otf" Math false false,
};

/// A font ready to shape with. Measures are in ems.
pub(crate) struct Font<'a> {
    pub face: rustybuzz::Face<'a>,
    pub source: usize,
    pub scale: f32,
    pub ascent: f32,
    pub descent: f32,
    pub x_height: f32,
    /// Height of capital letters.
    pub capital: f32,
    pub underline: (f32, f32),
    small_capitals: bool,
    weight_axis: Option<f32>,
}

/// A font and what must be imitated because the family lacks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Choice {
    pub font: u16,
    pub fake_bold: bool,
    pub fake_italic: bool,
}

pub(crate) struct Fonts<'a> {
    pub list: Vec<Font<'a>>,
    shelf: &'a Shelf,
}

impl Shelf {
    /// `text` holds every character of the book.
    pub fn new(
        declared: &[Declared],
        resource: impl Fn(&str) -> Option<Arc<Vec<u8>>>,
        supplied: &[Arc<Vec<u8>>],
        text: &FxHashSet<char>,
        languages: &[String],
    ) -> Shelf {
        let mut fonts = Vec::new();
        for face in declared {
            let Some(data) = resource(&face.path).and_then(opened) else { continue };
            let source = Source {
                data,
                index: 0,
                family: face.family.clone(),
                bold: face.bold,
                italic: face.italic,
                kind: Kind::Book,
            };
            if usable(&source) {
                fonts.push(source);
            }
        }
        for &(data, kind, bold, italic) in BUNDLED {
            let data = Arc::new(data.to_vec());
            fonts.push(Source { data, index: 0, family: String::new(), bold, italic, kind });
        }
        let mut shelf = Shelf { fonts, incomplete: FxHashSet::default() };
        let mut missing: Vec<char> = text.iter().copied().filter(|c| needs_glyph(*c)).collect();
        missing.sort_unstable();
        shelf.remove_known(&mut missing);
        let marks = missing.iter().filter(|c| unicode_normalization::char::is_combining_mark(**c));
        shelf.incomplete = marks.map(|c| *c as u32 >> 8).filter(|b| *b > 3).collect();
        for data in supplied {
            if missing.is_empty() {
                break;
            }
            let before = missing.len();
            shelf.fonts.push(filler(data.clone(), 0, false));
            shelf.remove_known(&mut missing);
            if missing.len() == before {
                shelf.fonts.pop();
            }
        }
        #[cfg(feature = "system-fonts")]
        shelf.fill_from_system(&mut missing, languages);
        #[cfg(not(feature = "system-fonts"))]
        let _ = languages;
        shelf
    }

    fn remove_known(&self, missing: &mut Vec<char>) {
        for source in &self.fonts {
            if missing.is_empty() {
                return;
            }
            if let Ok(face) = ttf_parser::Face::parse(&source.data, source.index) {
                missing.retain(|&c| face.glyph_index(c).is_none());
            }
        }
    }

    /// Adds fonts of the machine until no letter is missing or none helps.
    #[cfg(feature = "system-fonts")]
    fn fill_from_system(&mut self, missing: &mut Vec<char>, languages: &[String]) {
        use resvg::usvg::fontdb;
        let mut rounds = 0;
        while !missing.is_empty() && rounds < 12 {
            rounds += 1;
            let database = crate::images::fonts();
            let mut best: Option<(f32, fontdb::ID)> = None;
            // A large alphabet is told by a sample of it.
            let step = missing.len().div_ceil(400);
            let sample: Vec<char> = missing.iter().copied().step_by(step).collect();
            for info in database.faces() {
                if info.weight.0 > 500 || info.weight.0 < 300 || info.style != fontdb::Style::Normal {
                    continue;
                }
                let known = database.with_face_data(info.id, |data, index| {
                    let face = ttf_parser::Face::parse(data, index).ok()?;
                    Some(sample.iter().filter(|&&c| face.glyph_index(c).is_some()).count())
                });
                let known = known.flatten().unwrap_or(0);
                if known == 0 {
                    continue;
                }
                let name = info.families.first().map_or("", |f| f.0.as_str());
                let score = known as f32 * preference(name, languages);
                if best.is_none_or(|b| score > b.0) {
                    best = Some((score, info.id));
                }
            }
            let Some((_, id)) = best else { return };
            let Some(source) =
                database.with_face_data(id, |data, index| filler(Arc::new(data.to_vec()), index, false))
            else {
                return;
            };
            self.fonts.push(source);
            let before = missing.len();
            self.remove_known(missing);
            if missing.len() == before {
                self.fonts.pop();
                return;
            }
        }
    }

    pub fn open(&self) -> Fonts<'_> {
        let list = self.fonts.iter().enumerate().filter_map(|(i, s)| Font::new(s, i)).collect();
        Fonts { list, shelf: self }
    }
}

fn filler(data: Arc<Vec<u8>>, index: u32, bold: bool) -> Source {
    Source { data, index, family: String::new(), bold, italic: false, kind: Kind::Filler }
}

/// Among fonts that know the same letters, those made for books and for the language.
#[cfg(feature = "system-fonts")]
fn preference(name: &str, languages: &[String]) -> f32 {
    let name = name.to_lowercase();
    let mut score = 1.0;
    for (word, factor) in [
        ("serif", 1.2),
        ("noto", 1.15),
        ("naskh", 1.2),
        ("mono", 0.5),
        ("emoji", 0.8),
        ("ui", 0.8),
        ("condensed", 0.7),
        ("kufi", 0.8),
        ("nastaliq", 0.7),
        ("symbol", 0.9),
    ] {
        if name.contains(word) {
            score *= factor;
        }
    }
    if name.contains("cjk") {
        let wanted = languages.iter().find_map(|l| match l.get(..2)? {
            "ja" => Some(" jp"),
            "ko" => Some(" kr"),
            "zh" if l.contains("TW") || l.contains("Hant") || l.contains("HK") => Some(" tc"),
            "zh" => Some(" sc"),
            _ => None,
        });
        score *= if name.ends_with(wanted.unwrap_or(" jp")) { 1.2 } else { 0.9 };
    }
    score
}

/// Characters that show something.
fn needs_glyph(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !is_invisible(c)
}

/// Joiners, marks of direction and variation selectors: shaping uses them, no font needs them.
pub(crate) fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0100}'..='\u{e01ef}')
}

/// The bytes of an OpenType font, out of its WOFF wrapping.
fn opened(data: Arc<Vec<u8>>) -> Option<Arc<Vec<u8>>> {
    match data.get(..4)? {
        b"wOFF" => unwrap_woff(&data).map(Arc::new),
        _ => Some(data),
    }
}

fn unwrap_woff(data: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let word = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let count = u16::from_be_bytes(data.get(12..14)?.try_into().ok()?);
    let flavor = data.get(4..8)?;
    let power = (count.max(1)).ilog2();
    let range = 16u16 << power;
    let mut out = Vec::with_capacity(word(16)?.min(64 << 20) as usize);
    out.extend_from_slice(flavor);
    for n in [count, range, power as u16, (count * 16).wrapping_sub(range)] {
        out.extend_from_slice(&n.to_be_bytes());
    }
    let mut body = Vec::new();
    let start = 12 + 16 * count as usize;
    for i in 0..count as usize {
        let entry = 44 + 20 * i;
        let (offset, packed, full) =
            (word(entry + 4)? as usize, word(entry + 8)? as usize, word(entry + 12)? as usize);
        let bytes = data.get(offset..offset.checked_add(packed)?)?;
        out.extend_from_slice(data.get(entry..entry + 4)?);
        out.extend_from_slice(&word(entry + 16)?.to_be_bytes());
        out.extend_from_slice(&((start + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(full as u32).to_be_bytes());
        if packed == full {
            body.extend_from_slice(bytes);
        } else {
            flate2::read::ZlibDecoder::new(bytes).take(64 << 20).read_to_end(&mut body).ok()?;
        }
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }
    out.append(&mut body);
    Some(out)
}

/// Whether a font has what is needed to measure and to embed it.
fn usable(source: &Source) -> bool {
    let Ok(face) = ttf_parser::Face::parse(&source.data, source.index) else { return false };
    let outlines =
        face.tables().glyf.is_some() || face.tables().cff.is_some() || face.tables().cff2.is_some();
    outlines
        && face.number_of_glyphs() > 1
        && (' '..'\u{ffff}').any(|c| face.glyph_index(c).is_some_and(|g| g.0 > 0))
}

impl<'a> Font<'a> {
    fn new(source: &'a Source, number: usize) -> Option<Self> {
        let mut face = rustybuzz::Face::from_slice(&source.data, source.index)?;
        let weight = rustybuzz::ttf_parser::Tag::from_bytes(b"wght");
        let weight_axis = face
            .variation_axes()
            .into_iter()
            .find(|a| a.tag == weight)
            .map(|a| 400f32.clamp(a.min_value, a.max_value));
        if let Some(value) = weight_axis {
            face.set_variations(&[rustybuzz::Variation { tag: weight, value }]);
        }
        let scale = 1.0 / face.units_per_em() as f32;
        let (mut ascent, mut descent) = (face.ascender() as f32 * scale, -face.descender() as f32 * scale);
        // Fonts that say nothing, or nonsense.
        if !(0.3..2.0).contains(&ascent) || !(0.0..1.5).contains(&descent) {
            (ascent, descent) = (0.9, 0.25);
        }
        let x_height = face.x_height().filter(|h| *h > 0).map_or(0.45, |h| h as f32 * scale);
        let capital = face.capital_height().filter(|h| *h > 0).map_or(0.66, |h| h as f32 * scale);
        let underline = face.underline_metrics().map_or((-0.1, 0.05), |m| {
            (m.position as f32 * scale, (m.thickness as f32 * scale).clamp(0.02, 0.1))
        });
        let small_capitals = face
            .tables()
            .gsub
            .is_some_and(|t| t.features.into_iter().any(|f| f.tag == Tag::from_bytes(b"smcp")));
        Some(Font {
            face,
            source: number,
            scale,
            ascent,
            descent,
            x_height,
            capital,
            underline,
            small_capitals,
            weight_axis,
        })
    }

    pub fn has(&self, c: char) -> bool {
        self.face.glyph_index(c).is_some_and(|g| g.0 > 0)
    }

    /// The weight to draw a variable font with.
    pub fn weight_axis(&self) -> Option<f32> {
        self.weight_axis
    }

    pub fn has_small_capitals(&self) -> bool {
        self.small_capitals
    }

    pub fn math(&self) -> Option<ttf_parser::math::Table<'a>> {
        self.face.tables().math
    }

    #[allow(dead_code)]
    pub fn name(&self) -> Option<String> {
        self.face.names().into_iter().find(|n| n.name_id == name_id::POST_SCRIPT_NAME)?.to_string()
    }
}

impl Fonts<'_> {
    /// Fonts for a style, the preferred first. Each letter takes the first that has it.
    pub fn choose(&self, style: &Inherited) -> Vec<Choice> {
        let bold = style.weight >= 600;
        let mut out: Vec<Choice> = Vec::new();
        let mut add = |fits: &dyn Fn(&Source) -> bool, whole: bool| {
            let candidates = self.list.iter().enumerate().filter(|(_, f)| fits(&self.shelf.fonts[f.source]));
            let rank =
                |source: &Source| (source.italic != style.italic) as u8 * 2 + (source.bold != bold) as u8;
            let mut ranked: Vec<(u8, usize)> =
                candidates.map(|(i, f)| (rank(&self.shelf.fonts[f.source]), i)).collect();
            ranked.sort_unstable();
            ranked.truncate(if whole { usize::MAX } else { 1 });
            for (_, i) in ranked {
                let source = &self.shelf.fonts[self.list[i].source];
                let choice = Choice {
                    font: i as u16,
                    fake_bold: bold && !source.bold && source.kind != Kind::Math,
                    fake_italic: style.italic && !source.italic && source.kind != Kind::Math,
                };
                if out.iter().all(|c| c.font != choice.font) {
                    out.push(choice);
                }
            }
        };
        let mut last = Kind::Serif;
        for family in style.families.iter() {
            match family {
                // The same family may come in parts, each with some of the letters.
                Family::Named(name) => add(&|s| s.kind == Kind::Book && s.family == *name, true),
                Family::Serif => last = Kind::Serif,
                Family::Sans => last = Kind::Sans,
                Family::Mono => last = Kind::Mono,
            }
            if !matches!(family, Family::Named(_)) {
                break;
            }
        }
        add(&|s| s.kind == last, false);
        for kind in [Kind::Serif, Kind::Sans, Kind::Math, Kind::Mono] {
            add(&|s| s.kind == kind, false);
        }
        add(&|s| s.kind == Kind::Filler, true);
        out
    }

    /// Whether a font can set a letter, with the marks it may come with.
    pub fn knows(&self, choice: Choice, c: char) -> bool {
        let font = &self.list[choice.font as usize];
        font.has(c)
            && (!self.shelf.incomplete.contains(&(c as u32 >> 8))
                || matches!(self.shelf.fonts[font.source].kind, Kind::Book | Kind::Filler))
    }

    pub fn math_font(&self) -> Option<u16> {
        self.list.iter().position(|f| self.shelf.fonts[f.source].kind == Kind::Math).map(|i| i as u16)
    }

    pub fn source(&self, font: u16) -> &Source {
        &self.shelf.fonts[self.list[font as usize].source]
    }
}
