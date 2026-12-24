//! Sets a book in type: styles, lines, blocks and pages, without knowing what
//! file they will end in.
mod flow;
pub(crate) mod fonts;
pub(crate) mod galley;
mod lines;
mod math;
pub(crate) mod pages;
mod pictures;
pub(crate) mod shape;
pub(crate) mod style;
mod table;
pub(crate) mod tree;

use crate::book::{split_reference, Book, Chapter, Node};
use fonts::Shelf;
use galley::{Draw, Galley, Part};
use pages::Page;
use pictures::Pictures;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;
use style::{Sheets, Styled};
use tree::{Block, Content, Object, Source};

/// A page and how to fill it. Lengths are in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paper {
    pub width: f32,
    pub height: f32,
    /// Top, right, bottom, left.
    pub margins: [f32; 4],
    /// Size of the letters of the main text.
    pub font_size: f32,
}

impl Default for Paper {
    /// A5, the size of most printed books and of most tablets.
    fn default() -> Self {
        Paper { width: 419.53, height: 595.28, margins: [48.0, 48.0, 56.0, 48.0], font_size: 10.5 }
    }
}

impl Paper {
    /// Within what can be printed or read.
    pub(crate) fn checked(&self) -> Paper {
        let usual = Paper::default();
        let sane =
            |n: f32, least: f32, most: f32, or: f32| if n.is_finite() { n.clamp(least, most) } else { or };
        let width = sane(self.width, 72.0, 14_400.0, usual.width);
        let height = sane(self.height, 72.0, 14_400.0, usual.height);
        let margin =
            |side: usize, whole: f32| sane(self.margins[side], 0.0, 0.4 * whole, usual.margins[side]);
        Paper {
            width,
            height,
            margins: [margin(0, height), margin(1, width), margin(2, height), margin(3, width)],
            font_size: sane(self.font_size, 4.0, 72.0, usual.font_size),
        }
    }
}

/// A chapter cut into pages. Its lengths times `scale` are points.
pub(crate) struct Sheet {
    pub galley: Galley,
    pub pages: Vec<Page>,
    pub parts: Vec<Part>,
    pub scale: f32,
    /// A picture that takes the page whole, with the size of that page.
    pub bleed: Option<(Source, Arc<str>, (f32, f32))>,
    /// The picture covers its whole frame: a little of two sides is cut instead
    /// of leaving margins.
    pub covers: bool,
    /// The page to centre that picture on, when it is not to be the page itself.
    pub frame: Option<(f32, f32)>,
    /// The words of that picture, when a program read them.
    pub behind: Vec<String>,
}

/// Everything that stays the same for all chapters.
pub(crate) struct Setting {
    pub shelf: Shelf,
    pictures: Pictures,
    styled: Vec<Styled>,
    /// Ids that links lead to, by chapter.
    targets: Vec<FxHashSet<String>>,
    scale: f32,
    room: (f32, f32),
    language: Option<Arc<str>>,
    /// Letters kept out of sight, like the words behind a scanned page.
    pub hidden: usize,
}

impl Setting {
    pub fn new(book: &Book, paper: &Paper, supplied: &[Arc<Vec<u8>>]) -> Setting {
        Setting::justified(book, paper, supplied, None)
    }

    /// With the edges of the text as the reader wants them, if they say.
    pub fn justified(
        book: &Book,
        paper: &Paper,
        supplied: &[Arc<Vec<u8>>],
        justify: Option<bool>,
    ) -> Setting {
        let room = (
            (paper.width - paper.margins[1] - paper.margins[3]).max(36.0),
            (paper.height - paper.margins[0] - paper.margins[2]).max(36.0),
        );
        let sheets = Sheets::new(book, room);
        let styles = |chapter: &Chapter| {
            let mut styled = sheets.apply(chapter);
            if let Some(wanted) = justify {
                styled.justify(wanted);
            }
            styled
        };
        let styled: Vec<Styled> = book.chapters.par_iter().map(styles).collect();
        let letters = book.chapters.par_iter().zip(&styled).map(|(c, s)| letters(c, s));
        let (text, sizes, hidden) = letters.reduce(Default::default, |mut a, b| {
            a.0.extend(b.0);
            a.2 += b.2;
            for (size, count) in b.1 {
                *a.1.entry(size).or_default() += count;
            }
            a
        });
        // The size most letters have becomes the size asked for.
        let usual = sizes.iter().max_by_key(|s| (s.1, s.0)).map_or(style::MEDIUM, |s| *s.0 as f32 / 100.0);
        let scale = (paper.font_size / usual).clamp(0.2, 5.0);
        let files: FxHashMap<&str, &crate::book::Blob> =
            book.resources.iter().map(|r| (r.path.as_str(), &r.data)).collect();
        let resource = |path: &str| files.get(path).map(|d| d.shared());
        let faces = sheets.faces(book);
        let shelf = Shelf::new(&faces, resource, supplied, &text, &book.metadata.languages);
        Setting {
            shelf,
            pictures: Pictures::new(book),
            styled,
            targets: targets(book),
            scale,
            room: (room.0 / scale, room.1 / scale),
            language: book.metadata.languages.first().map(|l| l.as_str().into()),
            hidden,
        }
    }

    /// Chapters in order, empty ones with no pages.
    pub fn sheets(&self, book: &Book, paper: &Paper) -> Vec<Sheet> {
        let fonts = self.shelf.open();
        let numbers: Vec<usize> = (0..book.chapters.len()).collect();
        let one = |&number: &usize| self.sheet(&book.chapters[number], number, &fonts, book, paper);
        numbers.par_iter().map(one).collect()
    }

    fn sheet(
        &self,
        chapter: &Chapter,
        number: usize,
        fonts: &fonts::Fonts,
        book: &Book,
        paper: &Paper,
    ) -> Sheet {
        let body = tree::build(chapter, &self.styled[number], &self.targets[number]);
        let mut context = flow::Context {
            shaper: shape::Shaper::new(fonts),
            pictures: &self.pictures,
            doc: &chapter.document,
            page: self.room,
            language: self.language.clone(),
            parts: vec![Part { role: None, parent: 0 }],
        };
        let alone = only_picture(&body);
        let mut flow = flow::Flow::new(&mut context, 0);
        flow.block(&body, 0.0, self.room.0);
        let galley = flow.finish(false);
        let cover =
            |source: &Source| matches!(source, Source::File(p) if book.cover.as_deref() == Some(&**p));
        let mut bleed = None;
        if let Some((source, alt)) = alone {
            let whole =
                number == 0 || cover(&source) || book.metadata.fixed_layout || chapter.viewport.is_some();
            if let Some(size) = self.pictures.size(&source).filter(|s| whole && s.0 > 150.0 && s.1 > 150.0) {
                let height = paper.width * (size.1 / size.0).clamp(0.2, 5.0);
                bleed = Some((source, alt, (paper.width, height)));
            }
        }
        let behind = if bleed.is_some() { hidden_lines(chapter, &self.styled[number]) } else { vec![] };
        let empty = galley.items.iter().all(|i| matches!(i.draw, Draw::Anchor(_) | Draw::Nothing));
        let pages = if empty { vec![] } else { pages::cut(&galley, self.room.1) };
        Sheet {
            galley,
            pages,
            parts: context.parts,
            scale: self.scale,
            bleed,
            covers: false,
            frame: None,
            behind,
        }
    }
}

/// Text kept out of sight, line by line.
fn hidden_lines(chapter: &Chapter, styled: &Styled) -> Vec<String> {
    let doc = &chapter.document;
    let mut out = String::new();
    let mut open = vec![];
    for (index, node) in doc.nodes().iter().enumerate() {
        match node {
            Node::Open(_) => open.push(index),
            Node::Close => drop(open.pop()),
            Node::Text(text) => {
                let style = open.last().map(|&parent| styled.get(parent));
                if style.is_some_and(|s| s.is_hidden() && s.display != style::Display::None) {
                    out.push_str(doc.text(text));
                    out.push('\n');
                }
            }
            Node::Removed => {}
        }
    }
    let clean = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    out.lines().map(clean).filter(|l| !l.is_empty()).collect()
}

/// The picture of a chapter that holds nothing else.
fn only_picture(body: &Block) -> Option<(Source, Arc<str>)> {
    let mut at = body;
    loop {
        match &at.content {
            Content::Blocks(blocks) if blocks.len() == 1 => at = &blocks[0],
            Content::Text(text) => {
                let alone =
                    text.objects.len() == 1 && text.text.chars().count() == 1 && text.floats.is_empty();
                return match text.objects.first().filter(|_| alone)? {
                    Object::Picture(picture, _) => {
                        Some((picture.source.clone(), picture.alt.as_str().into()))
                    }
                    Object::Block(block) => only_picture(block),
                    _ => None,
                };
            }
            _ => return None,
        }
    }
}

/// Characters of a chapter, how many letters there are of each size, and how
/// many are hidden though not left out.
fn letters(chapter: &Chapter, styled: &Styled) -> (FxHashSet<char>, FxHashMap<u32, usize>, usize) {
    let doc = &chapter.document;
    let mut seen: FxHashSet<char> = FxHashSet::default();
    let mut sizes: FxHashMap<u32, usize> = FxHashMap::default();
    let mut hidden = 0;
    let mut open = vec![];
    for (index, node) in doc.nodes().iter().enumerate() {
        match node {
            Node::Open(_) => open.push(index),
            Node::Close => drop(open.pop()),
            Node::Text(text) => {
                let Some(&parent) = open.last() else { continue };
                let style = styled.get(parent);
                if style.is_hidden() {
                    if style.display != style::Display::None {
                        let text = doc.text(text);
                        hidden += text.chars().filter(|c| c.is_alphanumeric()).count();
                        seen.extend(text.chars().filter(|c| !c.is_ascii()));
                    }
                    continue;
                }
                let mut count = 0;
                let mut last = '\0';
                for c in doc.text(text).chars() {
                    count += !c.is_whitespace() as usize;
                    if c != last && !c.is_ascii() {
                        seen.insert(c);
                        seen.extend(c.to_uppercase());
                    }
                    last = c;
                }
                if count > 0 {
                    *sizes.entry((style.inherited.size * 100.0).round() as u32).or_default() += count;
                }
            }
            Node::Removed => {}
        }
    }
    (seen, sizes, hidden)
}

/// Ids that the book points to, for each chapter.
fn targets(book: &Book) -> Vec<FxHashSet<String>> {
    let numbers: FxHashMap<&str, usize> =
        book.chapters.iter().enumerate().map(|(i, c)| (c.path.as_str(), i)).collect();
    let mut out = vec![FxHashSet::default(); book.chapters.len()];
    let mut add = |href: &str| {
        if let Some((path, id)) = split_reference(href) {
            if let Some(&number) = numbers.get(path).filter(|_| !id.is_empty()) {
                out[number].insert(id.to_owned());
            }
        }
    };
    book.toc.iter().for_each(|e| add(&e.href));
    book.pages.iter().for_each(|p| add(&p.href));
    for chapter in &book.chapters {
        let doc = &chapter.document;
        for node in doc.nodes() {
            if let Node::Open(element) = node {
                doc.attributes(element)
                    .filter(|a| a.0 == "href" || a.0 == "xlink:href")
                    .for_each(|a| add(a.1));
            }
        }
    }
    out
}
