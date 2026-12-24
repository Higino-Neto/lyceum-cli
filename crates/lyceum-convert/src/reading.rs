//! A book open for reading: the same pages as a PDF, set again whenever the
//! reader changes how they look, without losing the place.
//!
//! Pages change with every look, so a place in the book is told by its text:
//! a chapter, and how many letters and digits of it come before. Hyphens, line
//! ends and spaces, which change from one look to another, do not count.
use crate::book::{Appearance, Book, Resource};
use crate::layout::galley::Draw;
use crate::layout::style::Color;
use crate::layout::{Paper, Setting, Sheet};
use crate::pdf::{self, Tint};
use crate::{Error, Format, Options, Warning};
use rayon::prelude::*;
use std::fmt;
use std::str::FromStr;

/// A colour: red, green, blue.
pub type Rgb = [u8; 3];

/// What the text is set in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Typeface {
    /// What the book asks for.
    #[default]
    Own,
    /// One that comes with the library.
    Serif,
    Sans,
    /// One of those given to [`Reading::open`], by number.
    Given(usize),
}

/// How the reader wants the pages.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub sheet: Paper,
    pub typeface: Typeface,
    /// Times the size of the letters; the book's own when not given.
    pub line_height: Option<f32>,
    /// Both edges of the text straight, or only the left one. Titles and verse
    /// in the centre stay there.
    pub justify: Option<bool>,
    pub paper: Rgb,
    pub ink: Rgb,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            sheet: Paper::default(),
            typeface: Typeface::Own,
            line_height: None,
            justify: None,
            paper: [255; 3],
            ink: [0; 3],
        }
    }
}

impl Look {
    /// Whether the pages of the other look are the same but for the colours.
    fn is_set_like(&self, other: &Look) -> bool {
        let plain = |look: &Look| Look { paper: [255; 3], ink: [0; 3], ..look.clone() };
        plain(self) == plain(other)
    }

    fn rules(&self, faces: &str) -> String {
        const TEXT: &str = "body,div,p,li,dd,dt,blockquote,section,article,td,span,a";
        let mut out = String::new();
        let family = match self.typeface {
            Typeface::Own => None,
            Typeface::Serif => Some("serif".to_owned()),
            Typeface::Sans => Some("sans-serif".to_owned()),
            Typeface::Given(number) => Some(format!("{}, serif", family(number))),
        };
        if let Some(family) = family {
            out.push_str(faces);
            // Code keeps its letters all of one width.
            out.push_str(&format!(
                "*{{font-family:{family} !important}}pre,code,kbd,samp,tt,pre *,code *{{font-family:monospace !important}}"
            ));
        }
        if let Some(height) = self.line_height.filter(|h| h.is_finite()) {
            let height = height.clamp(1.0, 3.0);
            out.push_str(&format!("{TEXT}{{line-height:{height} !important}}"));
        }
        out
    }
}

/// A font to offer besides those of the library: regular, italic, bold and
/// bold italic files.
pub type Family = [&'static [u8]; 4];

fn family(number: usize) -> String {
    format!("reader-{number}")
}

/// A place in the text that is the same whatever the look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub chapter: usize,
    /// Letters and digits of the chapter before it.
    pub letters: usize,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}", self.chapter, self.letters)
    }
}

impl FromStr for Place {
    type Err = ();

    fn from_str(text: &str) -> Result<Place, ()> {
        let (chapter, letters) = text.split_once(':').ok_or(())?;
        Ok(Place { chapter: chapter.parse().map_err(drop)?, letters: letters.parse().map_err(drop)? })
    }
}

/// A line on a page. Pages count from 0; heights are in points from the top.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub page: usize,
    pub top: f32,
    pub bottom: f32,
}

/// A line of the pages, enough to go from places to pages and back without the
/// book. Pages with no text have one too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub place: Place,
    pub spot: Spot,
}

/// A piece of a line, and the letters of the chapter before it.
struct Mark {
    letters: usize,
    /// From the first of the chapter.
    page: u32,
    top: f32,
    bottom: f32,
}

/// Where the text of a chapter is.
struct Track {
    first: usize,
    count: usize,
    marks: Vec<Mark>,
    letters: usize,
    /// Letters of the chapters before.
    before: usize,
}

struct Pages {
    look: Look,
    setting: Setting,
    sheets: Vec<Sheet>,
    tracks: Vec<Track>,
    count: usize,
}

pub struct Reading {
    book: Book,
    warnings: Vec<Warning>,
    /// Which resource holds the reader's style.
    style: usize,
    faces: String,
    pages: Option<Pages>,
}

impl Reading {
    pub fn open(data: &[u8], named: Option<Format>, families: &[Family]) -> Result<Reading, Error> {
        let (mut book, warnings) = crate::read_as(data, named)?;
        let mut faces = String::new();
        for (number, files) in families.iter().enumerate() {
            for (i, file) in files.iter().enumerate() {
                let path = book.free_path(&format!("fonts/{}-{i}", family(number)), "ttf");
                faces.push_str(&format!(
                    "@font-face{{font-family:{};font-style:{};font-weight:{};src:url(\"/{path}\")}}",
                    family(number),
                    if i % 2 == 1 { "italic" } else { "normal" },
                    if i >= 2 { "bold" } else { "normal" },
                ));
                book.resources.push(Resource {
                    path,
                    media_type: "font/ttf".into(),
                    data: file.to_vec().into(),
                });
            }
        }
        // An empty style in every chapter, filled again for each look.
        book.restyle(&Appearance { extra: "/**/".into(), ..Appearance::default() });
        let style = book.resources.len() - 1;
        Ok(Reading { book, warnings, style, faces, pages: None })
    }

    pub fn book(&self) -> &Book {
        &self.book
    }

    /// What was lost when the book was opened.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Sets the pages as asked and gives them as a PDF.
    pub fn set(&mut self, look: &Look) -> Result<Vec<u8>, Error> {
        let sheet = look.sheet.checked();
        let look = Look { sheet, ..look.clone() };
        match &mut self.pages {
            Some(pages) if pages.look.is_set_like(&look) => pages.look = look.clone(),
            _ => {
                self.book.resources[self.style].data = look.rules(&self.faces).into();
                let setting = Setting::justified(&self.book, &sheet, &[], look.justify);
                let mut sheets = setting.sheets(&self.book, &sheet);
                frame(&mut sheets, &sheet);
                let (tracks, count) = follow(&sheets, &sheet);
                self.pages = Some(Pages { look: look.clone(), setting, sheets, tracks, count });
            }
        }
        let Some(pages) = &self.pages else { return Err(Error::Internal("no pages were set")) };
        let options = Options { paper: sheet, ..Options::default() };
        let color = |c: Rgb| Color(c[0], c[1], c[2], 255);
        let tint = Tint { paper: color(look.paper), ink: color(look.ink) };
        Ok(pdf::paint(&self.book, &options, &pages.setting, pdf::Set::Kept(&pages.sheets), Some(tint))?.data)
    }

    pub fn page_count(&self) -> usize {
        self.pages.as_ref().map_or(0, |p| p.count.max(1))
    }

    /// Whether the pages are pictures, as in a comic, with little or no text to
    /// set: a page of credits does not make a novel.
    pub fn is_pictures(&self) -> bool {
        self.pages.as_ref().is_some_and(|p| {
            let pictures = p.sheets.iter().filter(|s| s.bleed.is_some()).count();
            pictures > 0 && pictures * 10 >= p.count * 8
        })
    }

    /// The first line that ends below a height of a page.
    pub fn place(&self, page: usize, height: f32) -> Place {
        let Some(pages) = &self.pages else { return Place::default() };
        let holds = |t: &Track| page < t.first + t.count;
        let Some(chapter) = pages.tracks.iter().position(holds) else { return Place::default() };
        let track = &pages.tracks[chapter];
        let here = track.marks.iter().filter(|m| track.first + m.page as usize == page);
        let below = here.clone().filter(|m| m.bottom > height).min_by_key(|m| m.letters);
        let mark = below.or_else(|| here.max_by_key(|m| m.letters));
        Place { chapter, letters: mark.map_or(0, |m| m.letters) }
    }

    /// Every line, in reading order.
    pub fn lines(&self) -> Vec<Line> {
        let mut out: Vec<Line> = vec![];
        for (chapter, track) in self.pages.iter().flat_map(|p| p.tracks.iter().enumerate()) {
            let mut marks = track.marks.iter().peekable();
            let mut letters = 0;
            for page in 0..track.count as u32 {
                let page_of_book = track.first + page as usize;
                let mut last: Option<Spot> = None;
                while let Some(mark) = marks.next_if(|m| m.page <= page) {
                    letters = mark.letters;
                    let spot = Spot { page: page_of_book, top: mark.top, bottom: mark.bottom };
                    // Pieces side by side are one line.
                    if last.is_none_or(|l| (l.bottom - spot.bottom).abs() > 0.5 * (spot.bottom - spot.top)) {
                        out.push(Line { place: Place { chapter, letters }, spot });
                        last = Some(spot);
                    }
                }
                if last.is_none() {
                    out.push(Line {
                        place: Place { chapter, letters },
                        spot: Spot { page: page_of_book, ..Spot::default() },
                    });
                }
            }
        }
        out
    }

    /// Where a place is on the pages as they are now.
    pub fn find(&self, place: Place) -> Spot {
        let Some(pages) = &self.pages else { return Spot::default() };
        let last = pages.count.saturating_sub(1);
        let Some(track) = pages.tracks.get(place.chapter) else { return Spot::default() };
        let at = track.marks.partition_point(|m| m.letters <= place.letters);
        let Some(mark) = at.checked_sub(1).map(|i| &track.marks[i]) else {
            return Spot { page: track.first.min(last), ..Spot::default() };
        };
        Spot { page: (track.first + mark.page as usize).min(last), top: mark.top, bottom: mark.bottom }
    }

    /// For each page, the page of a printed edition its text would be on, the
    /// first being 1. The same words are on the same printed page whatever the look, so
    /// pages read can be counted and compared.
    pub fn printed_pages(&self) -> Vec<u32> {
        let Some(pages) = &self.pages else { return vec![] };
        let total: usize = pages.tracks.iter().map(|t| t.letters).sum();
        if self.is_pictures() || total == 0 {
            return (1..=pages.count.max(1) as u32).collect();
        }
        // Spaces and punctuation are about a fifth of a text.
        let characters = total as u64 * 5 / 4;
        let printed = crate::kf8::usual_count(characters, self.book.metadata.language()).max(1);
        let mut out = Vec::with_capacity(pages.count);
        let mut letters = 0;
        for track in &pages.tracks {
            let mut marks = track.marks.iter().peekable();
            for page in 0..track.count as u32 {
                while let Some(mark) = marks.next_if(|m| m.page <= page) {
                    if mark.page == page {
                        letters = track.before + mark.letters;
                        break;
                    }
                }
                out.push((letters as u64 * printed / total as u64 + 1).min(printed) as u32);
            }
        }
        out
    }
}

/// Pages of one size, so that the next one is always where it is expected.
/// Pictures that fill a page are centred on the sheet of the text; in a comic,
/// on one with the shape most of its pages have. Double pages keep theirs.
fn frame(sheets: &mut [Sheet], paper: &Paper) {
    let mut heights: Vec<f32> = sheets.iter().filter_map(|s| s.bleed.as_ref().map(|b| b.2 .1)).collect();
    let texts: usize = sheets.iter().filter(|s| s.bleed.is_none()).map(Sheet::count).sum();
    heights.sort_unstable_by(f32::total_cmp);
    let comic = heights.len() >= 4 * texts.max(1);
    let Some(usual) = heights.get(heights.len() / 2).copied() else { return };
    let height = if comic { usual } else { paper.height };
    for (number, sheet) in sheets.iter_mut().enumerate() {
        let Some((_, _, size)) = &sheet.bleed else { continue };
        let wide = size.1 < 0.8 * size.0;
        // The cover fills its page when their shapes are close.
        let difference = size.1 / size.0 * paper.width / height;
        sheet.covers = number == 0 && !comic && (0.85..=1.18).contains(&difference);
        sheet.frame = (!(comic && wide)).then_some((paper.width, height));
    }
}

fn follow(sheets: &[Sheet], paper: &Paper) -> (Vec<Track>, usize) {
    let mut tracks: Vec<Track> = sheets.par_iter().map(|sheet| track(sheet, paper)).collect();
    let (mut first, mut before) = (0, 0);
    for track in &mut tracks {
        (track.first, track.before) = (first, before);
        first += track.count;
        before += track.letters;
    }
    (tracks, first)
}

fn track(sheet: &Sheet, paper: &Paper) -> Track {
    let mut track = Track { first: 0, count: sheet.count(), marks: vec![], letters: 0, before: 0 };
    if sheet.bleed.is_some() || sheet.pages.is_empty() {
        return track;
    }
    for item in &sheet.galley.items {
        let letters = match &item.draw {
            Draw::Text { run, .. } => run.text.chars().filter(|c| c.is_alphanumeric()).count(),
            Draw::Picture { .. } => 1,
            _ => continue,
        };
        if letters == 0 {
            continue;
        }
        let page = sheet.page_of(item.top);
        track.marks.push(Mark {
            letters: track.letters,
            page: page as u32,
            top: sheet.place(page, item.top, paper),
            bottom: sheet.place(page, item.bottom, paper),
        });
        track.letters += letters;
    }
    track
}

#[cfg(test)]
mod tests {
    use super::*;

    fn novel() -> String {
        let mut text = String::from("<html><body>");
        for chapter in 0..4 {
            text.push_str(&format!("<h1>Chapter {chapter}</h1>"));
            for paragraph in 0..60 {
                text.push_str(&format!(
                    "<p>Paragraph {paragraph} of an extraordinarily uncomplicated story, whose \
                     characters nevertheless misunderstand everything, unquestionably and \
                     repeatedly, until nobody remembers how it began.</p>"
                ));
            }
        }
        text + "</body></html>"
    }

    fn look(size: f32) -> Look {
        Look { sheet: Paper { font_size: size, ..Paper::default() }, ..Look::default() }
    }

    /// Widths that differ by a rounding once stopped the whole program.
    #[test]
    fn captions_and_floats_fit_at_any_size() {
        let html = "<table><caption>A caption about as wide as the table it is over, or wider</caption>\
                    <tr><td>One cell</td><td>Another, a little longer</td></tr></table>\
                    <table style='margin:auto'><caption>Short</caption><tr><td>1</td><td><div style='float:left;\
                    width:50%'>F</div>2</td></tr></table>";
        let mut reading = Reading::open(html.as_bytes(), Some(Format::Html), &[]).unwrap();
        for tenths in 60..300 {
            reading.set(&look(tenths as f32 / 10.0)).unwrap();
        }
    }

    #[test]
    fn a_place_survives_any_look() {
        let mut reading = Reading::open(novel().as_bytes(), Some(Format::Html), &[]).unwrap();
        reading.set(&look(10.0)).unwrap();
        let few = reading.page_count();
        let place = reading.place(few / 2, 200.0);
        let spot = reading.find(place);
        assert_eq!((spot.page, reading.place(spot.page, spot.top + 1.0)), (few / 2, place));
        let printed = reading.printed_pages();
        assert_eq!(printed.len(), few);

        for other in [
            look(18.0),
            Look { typeface: Typeface::Sans, line_height: Some(2.0), ..look(13.0) },
            Look { justify: Some(false), ..look(9.0) },
        ] {
            reading.set(&other).unwrap();
            let there = reading.find(place);
            // The line found is the one with that letter.
            let start = reading.place(there.page, there.top + 0.5);
            assert!(start.chapter == place.chapter && start.letters <= place.letters);
            assert!(place.letters - start.letters < 90, "{place} became {start}");
            let lines = reading.lines();
            let line = lines.iter().rfind(|l| l.place <= place).unwrap();
            assert_eq!((line.spot.page, line.place), (there.page, start));
            let now = reading.printed_pages();
            assert!(now[there.page].abs_diff(printed[few / 2]) <= 1);
            assert_eq!(now.last(), printed.last());
        }
        // And back, to the very same line.
        reading.set(&look(10.0)).unwrap();
        assert_eq!(reading.find(place), spot);
    }

    #[test]
    fn colours_do_not_move_the_text() {
        let mut reading = Reading::open(novel().as_bytes(), Some(Format::Html), &[]).unwrap();
        reading.set(&look(11.0)).unwrap();
        let spot = reading.find(Place { chapter: 0, letters: 5000 });
        let night = Look { paper: [20; 3], ink: [220; 3], ..look(11.0) };
        assert!(reading.set(&night).unwrap().starts_with(b"%PDF"));
        assert_eq!(reading.find(Place { chapter: 0, letters: 5000 }), spot);
    }
}
