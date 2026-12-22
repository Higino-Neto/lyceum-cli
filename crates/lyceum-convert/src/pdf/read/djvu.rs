//! DjVu: scanned pages in layers, most with the text recognised on them. The
//! words come with their places, as the letters of a PDF do.
use super::document::Link;
use super::extract::{Glyph, Picture as PagePicture};
use super::*;
use crate::book::Contributor;
use crate::util::text::collapse;
use djvu_rs::annotation::{AreaRect, Shape};
use djvu_rs::djvu_render::{render_pixmap, RenderOptions};
use djvu_rs::pdf::{djvu_to_pdf, PdfOptions};
use djvu_rs::{DjVuBookmark, DjVuDocument, DjVuPage, Rotation, TextZone, TextZoneKind};

pub(crate) fn is_djvu(data: &[u8]) -> bool {
    data.starts_with(b"AT&TFORM") && data.get(12..15).is_some_and(|kind| kind == b"DJV")
}

fn open(data: &[u8]) -> Result<DjVuDocument, Error> {
    let document = catch_unwind(|| DjVuDocument::parse(data));
    let document = document.ok().and_then(Result::ok).filter(|d| d.page_count() > 0);
    document.ok_or(Error::Damaged("this DjVu file cannot be opened"))
}

/// The pages as they are, as a PDF. Letters keep the size they were scanned
/// at; the paper behind them, and pages never taken apart, need less.
pub(crate) fn printed(data: &[u8]) -> Result<Vec<u8>, Error> {
    let document = open(data)?;
    let options = PdfOptions::default().with_dpi(200).with_mrc(true).with_ccitt_g4(true);
    let made = catch_unwind(AssertUnwindSafe(|| djvu_to_pdf(&document, &options)));
    made.ok().and_then(Result::ok).ok_or(Error::Damaged("a page of this DjVu file cannot be drawn"))
}

/// Pixels of the page to a point, and its size in points, as it is seen.
fn measures(page: &DjVuPage) -> (f32, f32, f32) {
    let scale = f32::from(page.dpi().clamp(25, 6000)) / 72.0;
    let (width, height) = (f32::from(page.width()) / scale, f32::from(page.height()) / scale);
    match page.rotation() {
        Rotation::Ccw90 | Rotation::Cw90 => (scale, height, width),
        _ => (scale, width, height),
    }
}

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let document = open(data)?;
    let names = names(&document);
    let numbers: Vec<usize> = (0..document.page_count()).collect();
    let read = |&number: &usize| {
        let work = || document.page(number).ok().map(|page| one_page(page, number, &names));
        catch_unwind(AssertUnwindSafe(work)).ok().flatten()
    };
    let read: Vec<_> = numbers.par_iter().map(read).collect();
    let broken = read.iter().filter(|p| p.is_none()).count();
    if broken > 0 {
        warnings.push(Warning::DamagedPages { count: broken });
    }
    let (pages, targets): (Vec<Page>, Vec<Vec<Target>>) =
        read.into_iter().map(Option::unwrap_or_default).unzip();
    let mut outline = Vec::new();
    outline_of(document.bookmarks(), 0, &names, &mut outline);
    let gathered = Gathered { metadata: metadata(&document), targets, pages, labels: None, outline };
    assemble(gathered, &document, warnings)
}

fn metadata(document: &DjVuDocument) -> Metadata {
    let Some(found) = document.metadata().ok().flatten() else { return Metadata::default() };
    let field = |value: Option<String>| value.map(|v| collapse(&v)).filter(|v| !v.is_empty());
    let person = |name| Contributor { name, role: "aut".into(), ..Contributor::default() };
    Metadata {
        title: field(found.title).unwrap_or_default(),
        contributors: field(found.author).map(person).into_iter().collect(),
        description: field(found.subject),
        publisher: field(found.publisher),
        published: field(found.year),
        ..Metadata::default()
    }
}

/// Pages by the names links call them by.
fn names(document: &DjVuDocument) -> FxHashMap<String, usize> {
    let mut out = FxHashMap::default();
    let listed = document.component_directory().unwrap_or_default();
    for (number, entry) in listed.into_iter().filter(|e| e.kind == 'P').enumerate() {
        out.entry(entry.id).or_insert(number);
        out.entry(entry.title).or_insert(number);
    }
    out
}

fn target(url: &str, from: usize, names: &FxHashMap<String, usize>) -> Option<Target> {
    let Some(place) = url.strip_prefix('#') else {
        let web = url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:");
        return web.then(|| Target::Web(url.to_owned()));
    };
    let number = || place.trim_start_matches(['+', '-']).parse::<usize>().ok();
    let page = match place.as_bytes().first()? {
        _ if names.contains_key(place) => names[place],
        b'+' => from.checked_add(number()?)?,
        b'-' => from.saturating_sub(number()?),
        _ => number()?.checked_sub(1)?,
    };
    Some(Target::Inside(Place { page, y: 0.0 }))
}

fn outline_of(
    bookmarks: &[DjVuBookmark],
    level: usize,
    names: &FxHashMap<String, usize>,
    out: &mut Vec<OutlineItem>,
) {
    for bookmark in bookmarks {
        if let Some(Target::Inside(place)) = target(&bookmark.url, 0, names) {
            out.push(OutlineItem { title: collapse(&bookmark.title), place, level });
        }
        outline_of(&bookmark.children, level + 1, names, out);
    }
}

fn one_page(page: &DjVuPage, number: usize, names: &FxHashMap<String, usize>) -> (Page, Vec<Target>) {
    let (scale, width, height) = measures(page);
    let whole = Area::new(0.0, 0.0, width, height);
    let picture = PagePicture { area: whole, order: 0, key: number as u128, plain: false };
    let mut out =
        Page { width, height, pictures: vec![picture], fonts: vec![Default::default()], ..Page::default() };
    let seen = ((width * scale).round() as u32, (height * scale).round() as u32);
    if let Some(layer) = page.text_layer_at_size(seen.0, seen.1).ok().flatten() {
        let mut lines = Vec::new();
        layer.zones.iter().for_each(|z| gather(z, scale, &mut lines));
        let sizes: Vec<f32> = lines.iter().map(|l| l.2).collect();
        let usual = lines::median(sizes);
        for (words, baseline, size) in lines {
            // Letters measured on paper are never twice the same.
            let size = if (size / usual - 1.0).abs() < 0.2 { usual } else { size };
            set(&words, baseline, size, &mut out.glyphs);
        }
        out.hidden = out.glyphs.len();
    }
    let mut targets = Vec::new();
    if page.rotation() == Rotation::None {
        let mut links = Vec::new();
        for area in page.hyperlinks().unwrap_or_default() {
            let (Shape::Rect(r) | Shape::Oval(r) | Shape::Text(r)) = &area.shape else { continue };
            let Some(target) = target(&area.url, number, names) else { continue };
            links.push(Link { area: placed(r, scale, height), target });
        }
        mark_links(&mut out, &links);
        targets = links.into_iter().map(|l| l.target).collect();
    }
    (out, targets)
}

/// Links are measured from the bottom of the page.
fn placed(r: &AreaRect, scale: f32, height: f32) -> Area {
    let (x, y) = (r.x as f32 / scale, r.y as f32 / scale);
    let (w, h) = (r.width as f32 / scale, r.height as f32 / scale);
    Area::new(x, height - y - h, x + w, height - y)
}

type Word<'z> = (&'z str, Area);

/// The lines inside a zone, each with its baseline and the size of its letters.
fn gather<'z>(zone: &'z TextZone, scale: f32, out: &mut Vec<(Vec<Word<'z>>, f32, f32)>) {
    let words_here = zone.kind == TextZoneKind::Line
        || zone.children.iter().any(|c| matches!(c.kind, TextZoneKind::Word | TextZoneKind::Character));
    if !words_here && !zone.children.is_empty() {
        return zone.children.iter().for_each(|c| gather(c, scale, out));
    }
    let area = |z: &TextZone| {
        let (x, y) = (z.rect.x as f32 / scale, z.rect.y as f32 / scale);
        Area::new(x, y, x + z.rect.width as f32 / scale, y + z.rect.height as f32 / scale)
    };
    let mut words: Vec<Word> = Vec::new();
    if zone.children.iter().all(|c| c.kind == TextZoneKind::Word) && !zone.children.is_empty() {
        words.extend(zone.children.iter().map(|w| (bare(&w.text), area(w))));
    } else {
        // Lines without places for their words share the space evenly.
        let whole = area(zone);
        let lines: Vec<&str> = zone.text.lines().filter(|l| !bare(l).is_empty()).collect();
        let step = whole.height() / lines.len().max(1) as f32;
        for (i, line) in lines.iter().enumerate() {
            let top = whole.y0 + i as f32 * step;
            let area = Area::new(whole.x0, top, whole.x1, top + 0.8 * step);
            if lines.len() == 1 {
                words.push((bare(line), whole));
            } else {
                out.extend(measured(vec![(bare(line), area)]));
            }
        }
    }
    words.retain(|w| !w.0.is_empty() && w.1.width() > 0.0 && w.1.height() > 0.0);
    // Without lines, a word further left and lower starts one.
    while !words.is_empty() {
        let turn = words
            .windows(2)
            .position(|p| zone.kind != TextZoneKind::Line && p[1].1.x0 < p[0].1.x0 && p[1].1.y0 > p[0].1.y0);
        let rest = words.split_off(turn.map_or(words.len(), |t| t + 1));
        out.extend(measured(std::mem::replace(&mut words, rest)));
    }
}

/// Without the marks that part lines and columns inside the text.
fn bare(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c.is_control())
}

/// The box around a word tells its baseline and size by the letters in it.
fn measured(words: Vec<Word>) -> Option<(Vec<Word>, f32, f32)> {
    const BELOW: f32 = 0.21;
    let hangs = |w: &str| w.contains(|c: char| "gjpqyçQ,;()[]{}|/$§".contains(c));
    let rises = |w: &str| {
        w.contains(|c: char| c.is_uppercase() || c.is_ascii_digit() || "bdfhklß()[]{}|/!?“”\"'«".contains(c))
            || w.chars().any(|c| !c.is_ascii() && c.is_alphabetic())
    };
    let letters = |w: &str| w.chars().filter(|c| c.is_alphanumeric()).count();
    let sizes = words.iter().filter(|w| letters(w.0) > 0).map(|(text, area)| {
        let parts = if rises(text) { 0.70 } else { 0.47 } + if hangs(text) { BELOW } else { 0.0 };
        area.height() / parts
    });
    let mut size = lines::median(sizes.collect());
    if size <= 0.0 {
        size = words.iter().map(|w| w.1.height()).fold(0.0, f32::max);
    }
    let size = size.clamp(2.0, 400.0);
    let bottoms = words.iter().filter(|w| letters(w.0) > 0 || words.len() == 1);
    let bottoms = bottoms.map(|(text, area)| area.y1 - if hangs(text) { BELOW * size } else { 0.0 });
    let baseline = lines::median(bottoms.collect());
    (baseline > 0.0).then_some((words, baseline, size))
}

fn set(words: &[Word], y: f32, size: f32, out: &mut Vec<Glyph>) {
    let mut last: Option<f32> = None;
    let mut put = |c, x0, x1| {
        let (top, bottom) = (y - 0.72 * size, y + 0.22 * size);
        out.push(Glyph { c, x0, x1, y, size, top, bottom, font: 0, link: 0 });
    };
    for (text, area) in words {
        if let Some(end) = last {
            put(' ', end, area.x0.max(end));
        }
        let step = area.width() / text.chars().count() as f32;
        for (i, c) in text.chars().enumerate().filter(|c| !c.1.is_control()) {
            put(c, area.x0 + i as f32 * step, area.x0 + (i + 1) as f32 * step);
        }
        last = Some(area.x1);
    }
}

impl Drawer for DjVuDocument {
    fn areas(&self, number: usize, list: &[(Area, Wanted)]) -> Vec<(Key, Option<render::Picture>)> {
        const DOTS: f32 = 200.0 / 72.0;
        let work = || {
            let (dots, picture) = drawn(self.page(number).ok()?, DOTS)?;
            let picture = image::DynamicImage::ImageRgba8(picture);
            let part = |area: &Area| {
                let at = |v: f32| (v.max(0.0) * dots).round() as u32;
                picture.crop_imm(at(area.x0), at(area.y0), at(area.width()), at(area.height()))
            };
            Some(list.iter().map(|(a, _)| (key(number, a), render::encode(part(a)))).collect::<Vec<_>>())
        };
        let lost = || list.iter().map(|(a, _)| (key(number, a), None)).collect();
        catch_unwind(AssertUnwindSafe(work)).ok().flatten().unwrap_or_else(lost)
    }

    fn cover(&self, height: f32) -> Option<Vec<u8>> {
        let work = || {
            let page = self.page(0).ok()?;
            let (_, picture) = drawn(page, height / measures(page).2)?;
            crate::images::jpeg(&image::DynamicImage::ImageRgba8(picture), 85).ok()
        };
        catch_unwind(AssertUnwindSafe(work)).ok().flatten()
    }
}

/// A page drawn with some dots to a point, or all it has; and how many they are.
fn drawn(page: &DjVuPage, dots: f32) -> Option<(f32, image::RgbaImage)> {
    let own = measures(page).0;
    let share = (dots / own).min(1.0);
    let side = |v: u16| ((f32::from(v) * share).round() as u32).max(1);
    let options = RenderOptions::new(side(page.width()), side(page.height())).with_permissive(true);
    let drawn = render_pixmap(page, &options).ok()?;
    Some((share * own, image::RgbaImage::from_raw(drawn.width, drawn.height, drawn.data)?))
}
