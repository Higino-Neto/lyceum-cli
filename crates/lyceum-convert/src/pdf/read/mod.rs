//! PDF in.
//!
//! A PDF says where each letter goes, not what it belongs to. Each step here
//! turns drawing back into writing: letters to lines (`lines`), what repeats
//! around them out (`furniture`), lines to paragraphs (`blocks`), pages to
//! chapters (`structure`), all to HTML (`html`). `tables`, `figures` and
//! `formulas` take from the page what is not running text.
mod blocks;
pub(crate) mod djvu;
mod document;
mod extract;
mod figures;
mod fonts;
mod formulas;
mod furniture;
mod html;
mod lines;
mod render;
mod structure;
mod tables;

use crate::book::{Book, Chapter, Metadata, PageMark, Resource, Style, TocEntry};
use crate::error::Error;
use crate::markup::parse_content;
use crate::report::Warning;
use crate::util::input::Input;
use crate::util::text::push_text;
use blocks::{Block, Content, Habits};
use document::{Directory, OutlineItem, Place, Target};
use extract::{Area, Page};
use hayro::hayro_interpret::InterpreterCache;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use html::{key, Key};
use lines::Line;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Pages one worker takes at a time; they share fonts.
const CHUNK: usize = 16;

pub fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let pdf = Pdf::new(input.keep()).map_err(|e| match e {
        // The library keeps the kinds of this to itself; it says them.
        LoadPdfError::Decryption(why) if why.to_string().contains("password") => Error::Locked,
        LoadPdfError::Decryption(_) => Error::Protected,
        LoadPdfError::Invalid => Error::Damaged("this PDF cannot be opened"),
    })?;
    if pdf.pages().is_empty() {
        return Err(Error::Damaged("this PDF has no pages"));
    }
    let directory = Directory::new(&pdf);
    let metadata = directory.metadata();
    let targets = targets(&pdf, &directory);
    let pages = extract_pages(&pdf, &targets, warnings);
    let labels = directory.labels();
    let outline = directory.outline();
    let gathered = Gathered { metadata, targets, pages, labels, outline };
    assemble(gathered, &pdf, warnings)
}

/// All that a file of pages says, before anything is made of it.
struct Gathered {
    metadata: Metadata,
    /// The links of each page.
    targets: Vec<Vec<Target>>,
    pages: Vec<Page>,
    /// The number of each page, if the file knows it.
    labels: Option<Vec<String>>,
    outline: Vec<OutlineItem>,
}

/// What can draw the pages of a file.
trait Drawer: Sync {
    fn areas(&self, page: usize, list: &[(Area, Wanted)]) -> Vec<(Key, Option<render::Picture>)>;
    /// The first page, as a JPEG some pixels high.
    fn cover(&self, height: f32) -> Option<Vec<u8>>;
}

fn assemble(gathered: Gathered, drawer: &dyn Drawer, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let Gathered { mut metadata, targets, pages, labels, outline } = gathered;
    let scans: Vec<bool> = pages.iter().map(figures::is_scan).collect();
    let pictured = pages
        .iter()
        .zip(&scans)
        .map(|(p, scan)| is_unreadable(p) || (*scan && (p.glyphs.len() < 100 || figures::is_garbled(p))));
    let pictured: Vec<bool> = pictured.collect();
    report(&pages, &scans, &pictured, warnings);

    let Parsed { mut blocks, habits, words, printed } = parse(pages, &scans, &pictured);
    let labels = labels.unwrap_or_else(|| complete(printed));
    blocks.iter_mut().enumerate().for_each(|(i, b)| b.id = i);
    let entries = structure::titles(&mut blocks, &outline, &habits, scans.len());
    let blocks = blocks::gather_verse(blocks, &habits);
    // Blocks moved again: find the entries once more by the titles they mark.
    let entries = relocate(entries, &blocks);

    let images = draw(drawer, &blocks, warnings);
    if metadata.title.is_empty() {
        metadata.title = first_title(&blocks);
    }
    let (sections, places) = structure::sections(blocks, &entries, &metadata.title);
    if sections.is_empty() {
        return Err(Error::Damaged("no page of this PDF has any content"));
    }

    let mut anchors: FxHashMap<(usize, usize), String> = FxHashMap::default();
    let mut toc = Vec::new();
    for (n, entry) in entries.iter().enumerate() {
        let place = places[entry.block.min(places.len() - 1)];
        let id = anchors.entry(place).or_insert_with(|| format!("title-{}", n + 1)).clone();
        toc.push(TocEntry {
            title: entry.title.clone(),
            href: format!("{}#{id}", path(place.0)),
            level: entry.level,
        });
    }
    let destinations = Destinations::new(&sections);
    // In order, so that the names are always the same.
    let wanted: BTreeSet<(usize, usize)> =
        targets.iter().flatten().filter_map(|t| destinations.find(t)).collect();
    for place in wanted {
        let next = anchors.len() + 1;
        anchors.entry(place).or_insert_with(|| format!("place-{next}"));
    }
    let links = html::hrefs(&targets, |target| match target {
        Target::Web(url) => Some(url.clone()),
        Target::Inside(_) => {
            let place = destinations.find(target)?;
            Some(format!("{}#{}", file_name(place.0), anchors.get(&place)?))
        }
    });
    let names = images.names;
    let scope = html::Scope {
        habits: &habits,
        images: &names,
        links: &links,
        labels: &labels,
        words: &words,
        anchors: &anchors,
    };
    let written: Vec<(String, Vec<(usize, String)>)> =
        sections.par_iter().enumerate().map(|(i, s)| html::write(s, i, &scope)).collect();

    let mut book = Book { metadata, toc, resources: images.files, cover: images.cover, ..Book::default() };
    book.resources.push(Resource {
        path: "styles/book.css".into(),
        media_type: "text/css".into(),
        data: html::style(&habits).into(),
    });
    let mut next_page = 0;
    for (i, (body, marks)) in written.into_iter().enumerate() {
        let title = &sections[i].title;
        let mut head = Vec::new();
        push_text(&mut head, title);
        let head = String::from_utf8(head).unwrap_or_default();
        let source = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>{head}</title></head><body>\n{body}</body></html>"
        );
        let content = parse_content(source).ok_or(Error::Internal("a chapter came out empty"))?;
        for (page, id) in marks {
            // A blank page counts too; it is where the next one starts.
            for label in labels.iter().take(page + 1).skip(next_page) {
                book.pages.push(PageMark { label: label.clone(), href: format!("{}#{id}", path(i)) });
            }
            next_page = next_page.max(page + 1);
        }
        book.chapters.push(Chapter {
            path: path(i),
            title: title.clone(),
            auxiliary: false,
            viewport: None,
            layout: Vec::new(),
            styles: vec![Style::File("../styles/book.css".into())],
            document: content.document,
        });
    }
    if let Some(last) = book.pages.last().map(|p| p.href.clone()) {
        let rest = labels.iter().skip(next_page);
        book.pages.extend(rest.map(|l| PageMark { label: l.clone(), href: last.clone() }));
    }
    book.link(&FxHashSet::default(), warnings);
    book.find_language(warnings);
    Ok(book)
}

fn file_name(section: usize) -> String {
    format!("{:04}.xhtml", section + 1)
}

fn path(section: usize) -> String {
    format!("text/{}", file_name(section))
}

fn targets(pdf: &Pdf, directory: &Directory) -> Vec<Vec<Target>> {
    pdf.pages().iter().map(|p| directory.links(p).into_iter().map(|l| l.target).collect()).collect()
}

/// Reads all pages, with the link each letter belongs to.
fn extract_pages(pdf: &Pdf, targets: &[Vec<Target>], warnings: &mut Vec<Warning>) -> Vec<Page> {
    let known = fonts::load(pdf);
    let numbers: Vec<usize> = (0..pdf.pages().len()).collect();
    let read = |chunk: &[usize]| {
        let mut cache = InterpreterCache::new();
        let directory = Directory::new(pdf);
        let one = |&number: &usize| {
            let page = &pdf.pages()[number];
            // A hostile file may find a mistake in the interpreter: it costs a page, not the book.
            let done = catch_unwind(AssertUnwindSafe(|| extract::extract(page, &cache, &known)));
            let Ok(mut content) = done else {
                cache = InterpreterCache::new();
                let (width, height) = page.render_dimensions();
                return (Page { width, height, ..Page::default() }, true);
            };
            content.glyphs.shrink_to_fit();
            if !targets[number].is_empty() {
                mark_links(&mut content, &directory.links(page));
            }
            (content, false)
        };
        let mut one = one;
        chunk.iter().map(&mut one).collect::<Vec<_>>()
    };
    let pages: Vec<(Page, bool)> = numbers.par_chunks(CHUNK).flat_map_iter(read).collect();
    let broken = pages.iter().filter(|p| p.1).count();
    if broken > 0 {
        warnings.push(Warning::DamagedPages { count: broken });
    }
    pages.into_iter().map(|p| p.0).collect()
}

fn mark_links(page: &mut Page, links: &[document::Link]) {
    for glyph in &mut page.glyphs {
        let (x, y) = (0.5 * (glyph.x0 + glyph.x1), glyph.y - 0.25 * glyph.size);
        let link = links.iter().position(|l| l.area.contains(x, y));
        glyph.link = link.map_or(0, |l| (l + 1).min(u16::MAX as usize) as u16);
    }
}

/// Letters without a meaning, or written downwards: only the picture is true.
fn is_unreadable(page: &Page) -> bool {
    let letters = page.glyphs.iter().filter(|g| g.c != ' ').count();
    page.vertical > 20 && page.vertical > letters / 3 || page.unknown * 4 > letters && letters > 20
}

fn report(pages: &[Page], scans: &[bool], pictured: &[bool], warnings: &mut Vec<Warning>) {
    let count = |test: &dyn Fn(usize) -> bool| (0..pages.len()).filter(|&i| test(i)).count();
    let recognised = count(&|i| scans[i] && !pictured[i]);
    let as_pictures = count(&|i| pictured[i]);
    let unknown: usize = pages.iter().zip(pictured).filter(|p| !p.1).map(|p| p.0.unknown).sum();
    if as_pictures > 0 {
        warnings.push(Warning::PagesAsPictures { count: as_pictures });
    }
    if recognised > 0 {
        warnings.push(Warning::RecognisedText { pages: recognised });
    }
    if unknown > 0 {
        warnings.push(Warning::UnknownLetters { count: unknown });
    }
}

struct Parsed {
    blocks: Vec<Block>,
    habits: Habits,
    words: html::Words,
    /// Numbers printed on the pages.
    printed: Vec<Option<String>>,
}

fn parse(mut pages: Vec<Page>, scans: &[bool], pictured: &[bool]) -> Parsed {
    let ignored = figures::decoration(&pages);
    let mut lines: Vec<Vec<Line>> = pages
        .par_iter()
        .zip(pictured)
        .map(|(p, skip)| if *skip { Vec::new() } else { lines::lines(p) })
        .collect();
    let habits = {
        // A mirror undoes itself.
        lines.iter_mut().for_each(|l| blocks::mirror(l));
        let habits = Habits::of(&lines);
        lines.iter_mut().for_each(|l| blocks::mirror(l));
        habits
    };

    // What is not text leaves the page first; its letters would confuse the rest.
    let objects: Vec<Vec<Block>> = pages
        .par_iter_mut()
        .zip(&mut lines)
        .enumerate()
        .map(|(i, (page, lines))| {
            if pictured[i] {
                let whole = vec![whole_page(page, i)];
                page.glyphs = Vec::new();
                return whole;
            }
            let before = page.glyphs.len();
            let mut found = Vec::new();
            for table in tables::take(page, lines) {
                found.push(Block::object(
                    Content::Table { table: table.table, caption: None },
                    i,
                    table.area,
                ));
            }
            if !scans[i] {
                for figure in figures::take(page, lines, &habits, &ignored) {
                    let content = Content::Figure {
                        area: figure.area,
                        caption: None,
                        formula: None,
                        picture: figure.picture,
                    };
                    found.push(Block::object(content, i, figure.area));
                }
            }
            if page.glyphs.len() != before {
                *lines = lines::lines(page);
            }
            // Of the page, only its lines and strokes are needed from here on.
            page.glyphs = Vec::new();
            found
        })
        .collect();
    let is_bar = |r: &&Area| r.width() > r.height() && (3.0..200.0).contains(&r.width());
    let bars: Vec<Vec<Area>> =
        pages.iter().map(|p| p.rules.iter().filter(is_bar).copied().collect()).collect();
    let heights: Vec<f32> = pages.iter().map(|p| p.height).collect();
    let printed = furniture::remove(&mut lines, &heights);
    let mut words = html::Words::default();
    lines.iter().flatten().for_each(|l| words.add(&l.text()));

    let blocks: Vec<Vec<Block>> = lines
        .into_par_iter()
        .zip(objects)
        .enumerate()
        .map(|(i, (lines, objects))| page_blocks(i, lines, objects, &bars[i], &habits, heights[i]))
        .collect();
    let blocks = structure::join_pages(blocks.into_iter().flatten().collect(), &habits);
    Parsed { blocks, habits, words, printed }
}

fn whole_page(page: &Page, number: usize) -> Block {
    let area = Area::new(0.0, 0.0, page.width, page.height);
    let alone = match page.pictures.as_slice() {
        [one]
            if one.plain
                && one.area.size() > 0.5 * area.size()
                && page.glyphs.len() <= page.hidden
                && page.shapes.is_empty() =>
        {
            Some(one.order)
        }
        _ => None,
    };
    let mut block =
        Block::object(Content::Figure { area, caption: None, formula: None, picture: alone }, number, area);
    block.whole = true;
    block
}

fn page_blocks(
    number: usize,
    mut lines: Vec<Line>,
    objects: Vec<Block>,
    bars: &[Area],
    habits: &Habits,
    height: f32,
) -> Vec<Block> {
    lines.iter_mut().for_each(|l| l.page = number);
    blocks::drop_caps(&mut lines, habits);
    let (lines, formulas) = formulas::take(lines, bars, habits);
    // Each object goes before the first line of its column that is below it.
    let mut stops: Vec<(usize, Block)> = Vec::new();
    for formula in formulas {
        let number_line = formula.number.map(|text| {
            let span = lines::Span {
                text,
                look: lines::Look::default(),
                area: formula.area,
                size: formula.size,
                font: 0,
                link: 0,
                drawn: false,
                apart: false,
            };
            vec![Line { spans: vec![span], page: number, ..Line::default() }]
        });
        let content = Content::Figure {
            area: formula.area,
            caption: number_line,
            formula: Some(formula.text),
            picture: None,
        };
        let mut block = Block::object(content, number, formula.area);
        block.size = formula.size;
        stops.push((formula.at, block));
    }
    let mut claims: Vec<Option<(usize, f32)>> =
        objects.iter().map(|o| find_caption(&lines, object_area(o)?)).collect();
    for i in 0..claims.len() {
        // A caption has one figure, the nearest.
        let better = |c: &(usize, f32)| {
            (0..claims.len()).any(|o| o != i && claims[o].is_some_and(|d| d.0 == c.0 && (d.1, o) < (c.1, i)))
        };
        if claims[i].as_ref().is_some_and(better) {
            claims[i] = None;
        }
    }
    for (mut object, claim) in objects.into_iter().zip(claims) {
        let Some(area) = object_area(&object) else { continue };
        if let Some((start, _)) = claim {
            take_caption(&mut object, &lines, area, start);
        }
        let beside = |l: &Line| l.column.x0 < area.x1 && l.column.x1 > area.x0;
        let below = lines.iter().position(|l| beside(l) && l.baseline > 0.5 * (area.y0 + area.y1));
        let at = below.or_else(|| lines.iter().rposition(beside).map(|i| i + 1));
        let at = at.unwrap_or_else(|| {
            lines
                .iter()
                .position(|l| l.baseline > area.y0 && l.column.x0 >= area.x0 - 5.0)
                .unwrap_or(lines.len())
        });
        stops.push((at, object));
    }
    let captions: FxHashSet<(u32, u32)> = stops.iter().flat_map(|s| caption_lines(&s.1)).collect();
    stops.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.y.total_cmp(&b.1.y)));
    let mut out = Vec::new();
    let mut from = 0;
    let text = |from: usize, to: usize, out: &mut Vec<Block>| {
        let mut kept: Vec<Line> =
            lines[from..to].iter().filter(|l| !captions.contains(&line_key(l))).cloned().collect();
        out.extend(blocks::blocks(&mut kept, habits, number));
    };
    for (at, object) in stops {
        text(from, at.max(from), &mut out);
        from = at.max(from);
        out.push(object);
    }
    text(from, lines.len(), &mut out);
    structure::mark_notes(&mut out, habits, height);
    out
}

fn line_key(line: &Line) -> (u32, u32) {
    (line.area.x0.to_bits(), line.baseline.to_bits())
}

fn caption_lines(block: &Block) -> Vec<(u32, u32)> {
    match &block.content {
        Content::Figure { caption: Some(lines), formula: None, .. }
        | Content::Table { caption: Some(lines), .. } => lines.iter().map(line_key).collect(),
        _ => Vec::new(),
    }
}

fn object_area(block: &Block) -> Option<Area> {
    match &block.content {
        Content::Figure { area, .. } => Some(*area),
        Content::Table { table, .. } => {
            let lines = table.rows.iter().flatten().flat_map(|c| &c.lines);
            lines.map(|l| l.area).reduce(|a, b| a.union(&b))
        }
        _ => None,
    }
}

/// The lines right below (or above) that start with a word like "Figure 2".
fn find_caption(lines: &[Line], area: Area) -> Option<(usize, f32)> {
    let beside = |l: &Line| l.area.x0 < area.x1 + 5.0 && l.area.x1 > area.x0 - 5.0;
    let distance = |(i, l): (usize, &Line)| {
        if !beside(l) || !figures::is_caption(&l.text()) {
            return None;
        }
        let below = l.area.y0 - area.y1;
        let above = area.y0 - l.area.y1;
        if (-4.0..3.5 * l.size).contains(&below) {
            Some((i, below.max(0.0)))
        } else {
            (-4.0..9.0 * l.size).contains(&above).then_some((i, above.max(0.0) + 2.0 * l.size))
        }
    };
    lines.iter().enumerate().filter_map(distance).min_by(|a, b| a.1.total_cmp(&b.1))
}

fn take_caption(object: &mut Block, lines: &[Line], area: Area, start: usize) {
    let first = &lines[start];
    let above = first.baseline < area.y0;
    let mut end = start + 1;
    while end < lines.len() && end - start < 14 {
        let (before, line) = (&lines[end - 1], &lines[end]);
        let gap = line.baseline - before.baseline;
        let same = line.column_index == first.column_index && (line.size - first.size).abs() < 0.4;
        if !same || gap > 1.45 * first.size || gap < 0.0 || (above && line.baseline > area.y0) {
            break;
        }
        end += 1;
    }
    let found = Some(lines[start..end].to_vec());
    match &mut object.content {
        Content::Figure { caption, .. } | Content::Table { caption, .. } => *caption = found,
        _ => {}
    }
}

/// Pages without a printed number take the one their neighbours imply.
fn complete(printed: Vec<Option<String>>) -> Vec<String> {
    let number = |label: &Option<String>| label.as_ref()?.parse::<i64>().ok();
    let known: Vec<(i64, i64)> =
        printed.iter().enumerate().filter_map(|(i, l)| Some((i as i64, number(l)?))).collect();
    let mut labels = Vec::with_capacity(printed.len());
    for (i, label) in printed.iter().enumerate() {
        let i = i as i64;
        let next = known.partition_point(|k| k.0 < i);
        let implied = [next.checked_sub(1), Some(next)].into_iter().flatten().filter_map(|k| known.get(k));
        let implied = implied.min_by_key(|k| (k.0 - i).abs()).map(|k| k.1 + i - k.0).filter(|n| *n > 0);
        let before_first = known.first().is_some_and(|k| i < k.0) && implied.is_none();
        labels.push(match (label, implied) {
            (Some(label), _) => label.clone(),
            (None, Some(n)) => n.to_string(),
            (None, None) if before_first => document::roman(i as usize + 1),
            (None, None) => (i + 1).to_string(),
        });
    }
    labels
}

/// Finds the titles again after blocks were joined.
fn relocate(entries: Vec<structure::Entry>, blocks: &[Block]) -> Vec<structure::Entry> {
    let mut seen: FxHashMap<usize, usize> = FxHashMap::default();
    for (i, block) in blocks.iter().enumerate() {
        seen.insert(block.id, i);
    }
    entries
        .into_iter()
        .map(|e| structure::Entry { block: seen.get(&e.block).copied().unwrap_or(0), ..e })
        .collect()
}

fn first_title(blocks: &[Block]) -> String {
    let large =
        blocks.iter().take_while(|b| b.page < 3).filter(|b| !b.lines().is_empty() && b.text().len() < 200);
    let title = large.max_by(|a, b| a.size.total_cmp(&b.size).then(b.y.total_cmp(&a.y))).map(Block::text);
    title.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default()
}

/// A place on a page, and the block that is there.
type Spot = (f32, f32, (usize, usize));

/// Finds the block a place falls in.
struct Destinations<'s> {
    /// For each page: top of the block, its size, its section and position.
    pages: FxHashMap<usize, Vec<Spot>>,
    sections: &'s [structure::Section],
}

impl<'s> Destinations<'s> {
    fn new(sections: &'s [structure::Section]) -> Self {
        let mut pages: FxHashMap<usize, Vec<_>> = FxHashMap::default();
        for (s, section) in sections.iter().enumerate() {
            for (b, block) in section.blocks.iter().enumerate() {
                pages.entry(block.page).or_default().push((block.y, block.size, (s, b)));
            }
        }
        Destinations { pages, sections }
    }

    fn find(&self, target: &Target) -> Option<(usize, usize)> {
        let Target::Inside(Place { page, y }) = target else { return None };
        // A page without a block of its own is in the middle of one from before.
        let mut at = *page;
        while !self.pages.contains_key(&at) {
            at = at.checked_sub(1)?;
        }
        let on_page = &self.pages[&at];
        if at < *page {
            return on_page.last().map(|b| b.2);
        }
        let below = on_page.iter().find(|b| b.0 + b.1.max(8.0) >= *y);
        let place = below.or(on_page.last())?.2;
        debug_assert!(place.0 < self.sections.len());
        Some(place)
    }
}

struct Images {
    files: Vec<Resource>,
    names: FxHashMap<Key, String>,
    cover: Option<String>,
}

enum Wanted {
    Own(usize),
    Drawn { formula: bool },
}

/// Draws or copies every picture the blocks ask for.
fn draw(drawer: &dyn Drawer, blocks: &[Block], warnings: &mut Vec<Warning>) -> Images {
    let mut wanted: FxHashMap<usize, Vec<(Area, Wanted)>> = FxHashMap::default();
    for block in blocks {
        for line in block.lines() {
            for span in line.spans.iter().filter(|s| s.drawn) {
                wanted.entry(line.page).or_default().push((span.area, Wanted::Drawn { formula: true }));
            }
        }
        if let Content::Figure { area, formula, picture, .. } = &block.content {
            let kind = picture.map_or(Wanted::Drawn { formula: formula.is_some() }, Wanted::Own);
            wanted.entry(block.page).or_default().push((*area, kind));
        }
    }
    // The cover is the first page as it looks.
    const COVER_HEIGHT: f32 = 1400.0;
    let mut pages: Vec<(usize, Vec<(Area, Wanted)>)> = wanted.into_iter().collect();
    pages.sort_by_key(|p| p.0);
    let one = |(number, list): &(usize, Vec<(Area, Wanted)>)| drawer.areas(*number, list);
    let mut drawn: Vec<(Key, Option<render::Picture>)> = pages.par_iter().flat_map_iter(one).collect();
    let cover = {
        let own = drawn.iter().position(|d| d.0 == key(0, &Area::default()) && d.1.is_some());
        match own {
            Some(i) => Some(drawn[i].0),
            None => drawer.cover(COVER_HEIGHT).map(|data| {
                let key = (usize::MAX, 0, 0);
                drawn.push((key, Some(render::Picture { data, media_type: "image/jpeg" })));
                key
            }),
        }
    };
    let mut images = Images { files: Vec::new(), names: FxHashMap::default(), cover: None };
    let mut known: FxHashMap<u64, String> = FxHashMap::default();
    let mut missing = 0;
    for (key, picture) in drawn {
        let Some(picture) = picture else {
            missing += 1;
            continue;
        };
        // The same picture on many pages is one file.
        let hash = {
            use std::hash::Hasher;
            let mut hasher = rustc_hash::FxHasher::default();
            hasher.write(&picture.data);
            hasher.finish()
        };
        let name = known.entry(hash).or_insert_with(|| {
            let extension = if picture.media_type == "image/jpeg" { "jpg" } else { "png" };
            let path = match key.0 {
                usize::MAX => format!("images/cover.{extension}"),
                page => format!("images/page-{}-{}.{extension}", page + 1, images.files.len() + 1),
            };
            images.files.push(Resource {
                path: path.clone(),
                media_type: picture.media_type.into(),
                data: picture.data.into(),
            });
            path
        });
        images.names.insert(key, name.clone());
    }
    images.cover = cover.and_then(|k| images.names.get(&k).cloned());
    if missing > 0 {
        warnings.push(Warning::MissingMedia { count: missing });
    }
    images
}

/// Pixels to a point: formulas are small and need to stay sharp.
const FORMULA_SCALE: f32 = 4.0;
const FIGURE_SCALE: f32 = 2.8;

impl Drawer for Pdf {
    fn areas(&self, page: usize, list: &[(Area, Wanted)]) -> Vec<(Key, Option<render::Picture>)> {
        let work = || draw_page(&self.pages()[page], page, list);
        catch_unwind(AssertUnwindSafe(work)).unwrap_or_default()
    }

    fn cover(&self, height: f32) -> Option<Vec<u8>> {
        let page = &self.pages()[0];
        let (width, tall) = page.render_dimensions();
        let area = Area::new(0.0, 0.0, width, tall);
        let jpeg = |picture| crate::images::jpeg(&picture, 85).ok();
        let work = || render::areas(page, &[area], (height / tall).min(4.0), jpeg).pop()??;
        catch_unwind(AssertUnwindSafe(work)).ok().flatten()
    }
}

fn draw_page<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    number: usize,
    list: &[(Area, Wanted)],
) -> Vec<(Key, Option<render::Picture>)> {
    let mut out = Vec::new();
    let own: Vec<(usize, Area)> =
        list.iter().filter_map(|(a, w)| if let Wanted::Own(i) = w { Some((*i, *a)) } else { None }).collect();
    let mut redraw = Vec::new();
    if !own.is_empty() {
        let orders: Vec<usize> = own.iter().map(|o| o.0).collect();
        for (found, (_, area)) in render::pictures(page, &orders).into_iter().zip(&own) {
            match found {
                Some(picture) => out.push((key(number, area), Some(picture))),
                None => redraw.push(*area),
            }
        }
    }
    for formulas in [true, false] {
        let drawn =
            list.iter().filter(|(_, w)| matches!(w, Wanted::Drawn { formula } if *formula == formulas));
        let mut areas: Vec<Area> = drawn.map(|l| l.0).collect();
        if !formulas {
            areas.append(&mut redraw);
        }
        let scale = if formulas { FORMULA_SCALE } else { FIGURE_SCALE };
        let pictures = render::areas(page, &areas, scale, render::encode);
        out.extend(areas.iter().zip(pictures).map(|(a, p)| (key(number, a), p.flatten())));
    }
    out
}

/// Each page of a PDF drawn, `scale` pixels to a point, cut to what is
/// drawn on it; `None` for a blank page.
pub(crate) fn drawn_pages(data: Vec<u8>, scale: f32) -> Vec<Option<image::RgbaImage>> {
    let Ok(pdf) = Pdf::new(data) else { return Vec::new() };
    pdf.pages()
        .iter()
        .map(|page| {
            let (width, height) = page.render_dimensions();
            let whole = extract::Area { x0: 0.0, y0: 0.0, x1: width, y1: height };
            render::areas(page, &[whole], scale, |drawn| ink(&drawn.into_rgba8())).pop()??
        })
        .collect()
}

/// The part of a picture that is not white, with a pixel of white around.
fn ink(picture: &image::RgbaImage) -> Option<image::RgbaImage> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in picture.enumerate_pixels() {
        if pixel.0[..3].iter().any(|c| *c < 245) {
            (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x), bottom.max(y));
        }
    }
    if left > right {
        return None;
    }
    let (left, top) = (left.saturating_sub(1), top.saturating_sub(1));
    let width = (right + 2).min(picture.width()) - left;
    let height = (bottom + 2).min(picture.height()) - top;
    Some(image::imageops::crop_imm(picture, left, top, width, height).to_image())
}
