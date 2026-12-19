//! The fonts of a document and what their names tell.
use super::extract::settings;
use hayro::hayro_syntax::object::{Array, Dict, Name, Stream};
use hayro::hayro_syntax::Pdf;
use hayro_font::{CharCode, FontCache, FontGlyph};
use rustc_hash::{FxHashMap, FxHashSet};

/// What matters of a font to the text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Font {
    pub name: String,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub math: bool,
    pub small_caps: bool,
}

/// Fonts by the key of their program, which is what a drawn glyph knows.
pub type Fonts = FxHashMap<u128, Font>;

pub fn load(pdf: &Pdf) -> Fonts {
    let mut dicts = Vec::new();
    let mut seen = FxHashSet::default();
    for page in pdf.pages().iter() {
        collect(&page.resources().fonts, &page.resources().x_objects, 0, &mut seen, &mut dicts);
    }
    let cache = FontCache::new();
    let settings = settings();
    let mut fonts = Fonts::default();
    for dict in dicts {
        let Some(font) = cache.font(&dict, &settings.font_resolver, &settings.cmap_resolver) else {
            continue;
        };
        let code = CharCode { value: 65, len: if dict.contains_key(b"DescendantFonts") { 2 } else { 1 } };
        if let FontGlyph::Outline(glyph) = font.glyph(font.map_code(code), code) {
            fonts.insert(glyph.identifier().font_key(), describe(&dict));
        }
    }
    fonts
}

fn collect<'a>(
    fonts: &Dict<'a>,
    objects: &Dict<'a>,
    depth: usize,
    seen: &mut FxHashSet<(u32, i32)>,
    out: &mut Vec<Dict<'a>>,
) {
    let mut is_new = |id: Option<(u32, i32)>| id.is_none_or(|id| seen.insert(id));
    for name in fonts.keys() {
        if let Some(font) = fonts.get::<Dict>(&*name) {
            if is_new(font.obj_id().map(|i| (i.obj_number, i.gen_number))) && out.len() < 20_000 {
                out.push(font);
            }
        }
    }
    if depth >= 4 {
        return;
    }
    let mut inner = Vec::new();
    for name in objects.keys() {
        let Some(id) = objects.get_ref(&*name).map(|r| (r.obj_number, r.gen_number)) else { continue };
        if !is_new(Some(id)) {
            continue;
        }
        let Some(form) = objects.get::<Stream>(&*name) else { continue };
        let is_form = form.dict().get::<Name>(b"Subtype").is_some_and(|s| &*s == b"Form");
        inner.extend(form.dict().get::<Dict>(b"Resources").filter(|_| is_form));
    }
    for resources in inner {
        let part = |key: &[u8]| resources.get::<Dict>(key).unwrap_or_default();
        collect(&part(b"Font"), &part(b"XObject"), depth + 1, seen, out);
    }
}

fn describe(dict: &Dict) -> Font {
    let inner = dict.get::<Array>(b"DescendantFonts").and_then(|a| a.iter::<Dict>().next());
    let descriptor = dict.get::<Dict>(b"FontDescriptor");
    let descriptor = descriptor.or_else(|| inner?.get::<Dict>(b"FontDescriptor")).unwrap_or_default();
    let name =
        dict.get::<Name>(b"BaseFont").map_or(String::new(), |n| String::from_utf8_lossy(&n).into_owned());
    // "ABCDEF+Name" marks a subset.
    let name = match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 => rest.to_owned(),
        _ => name,
    };
    let flags = descriptor.get::<i32>(b"Flags").unwrap_or(0);
    let weight = descriptor.get::<f32>(b"FontWeight").unwrap_or(0.0);
    let angle = descriptor.get::<f32>(b"ItalicAngle").unwrap_or(0.0);
    let mut font = from_name(&name);
    font.bold |= weight >= 600.0 || flags & (1 << 18) != 0;
    font.italic |= !font.math && (flags & (1 << 6) != 0 || (4.0..40.0).contains(&angle.abs()));
    font.mono |= flags & 1 != 0 && !font.math;
    font.name = name;
    font
}

fn from_name(name: &str) -> Font {
    const MATH: [&str; 22] = [
        "cmmi", "cmsy", "cmex", "cmbsy", "cmmib", "msam", "msbm", "eufm", "rsfs", "euex", "eusm", "mtsy",
        "mtmi", "rmtmi", "lmmath", "stmary", "wasy", "txsy", "txex", "txmi", "pxsy", "pxmi",
    ];
    let lower = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let ends = |words: &[&str]| words.iter().any(|w| lower.ends_with(w));
    let math =
        MATH.iter().any(|m| lower.starts_with(m)) || has(&["math", "symbol", "mtextra", "mt-extra", "esint"]);
    Font {
        bold: has(&["bold", "black", "heavy", "semibd", "demi", "cmbx", "sfbx", "cmssbx", "mediital"])
            || ends(&["-bd", "-b", ",b", "-medi"]),
        italic: !math
            && (has(&["italic", "oblique", "cmti", "cmsl", "sfti", "cmbxti", "kursiv", "slanted"])
                || ends(&["-it", "-i", "ital", "-bi", "-mediital"])),
        mono: has(&["mono", "courier", "consol", "cmtt", "sftt", "typewriter", "menlo", "lmtt"]),
        small_caps: has(&["cmcsc", "smallcap", "small-cap", "smcap"]) || ends(&["sc", "-caps"]),
        math,
        name: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_names() {
        assert!(from_name("CMBX12").bold && from_name("Garamond-BoldItalic").italic);
        assert!(from_name("CMMI10").math && !from_name("CMMI10").italic);
        assert!(from_name("LMMono10-Regular").mono && from_name("CMCSC10").small_caps);
        assert_eq!(from_name("TimesNewRomanPSMT"), Font::default());
    }
}
