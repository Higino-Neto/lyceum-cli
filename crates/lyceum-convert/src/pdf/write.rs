//! Puts the pages that [`layout`](crate::layout) made into a PDF file, with
//! what a reader expects around them: links, outline, structure and metadata.
use crate::book::{self, split_reference, Book, Direction};
use crate::images;
use crate::layout::fonts::Fonts;
use crate::layout::galley::{Draw, Item, Part, Run};
use crate::layout::shape::Shaper;
use crate::layout::style::{Capitals, Color, Line, Style};
use crate::layout::tree::{Role, Source};
use crate::layout::{Paper, Setting, Sheet};
use crate::pdf::tint::Tint;
use crate::util::path;
use crate::{Conversion, Error, Options, Warning};
use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::destination::{Destination, XyzDestination};
use krilla::geom::{PathBuilder, Point, Rect, Size, Transform};
use krilla::image::Image;
use krilla::metadata::{DateTime, Metadata, TextDirection};
use krilla::num::NormalizedF32;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::PageSettings;
use krilla::paint::{Fill, LineCap, Stroke, StrokeDash};
use krilla::surface::Surface;
use krilla::tagging::{
    Artifact, ArtifactType, ContentTag, Identifier, ListNumbering, Node, SpanTag, TableHeaderScope, Tag,
    TagGroup, TagTree,
};
use krilla::text::{Font, GlyphId, KrillaGlyph, Tag as Axis};
use krilla::{Document, SerializeSettings};
use krilla_svg::{SurfaceExt, SvgSettings};
use resvg::usvg;
use rustc_hash::{FxHashMap, FxHashSet};
use std::num::NonZeroU16;
use std::sync::Arc;

/// A picture ready to be drawn any number of times.
enum Picture {
    Pixels(Image),
    Drawing(Box<usvg::Tree>),
}

/// Where a chapter's pages start, and the places links lead to.
struct Places {
    starts: FxHashMap<String, (usize, f32)>,
    ids: FxHashMap<(String, Arc<str>), (usize, f32)>,
}

pub(crate) fn write(book: &Book, options: &Options) -> Result<Conversion, Error> {
    let paper = options.paper.checked();
    let setting = Setting::new(book, &paper, &options.fonts);
    let sheets = setting.sheets(book, &paper);
    paint(book, options, &setting, Set::Done(sheets), None)
}

/// Chapters set in pages: some are painted again later, others only once, and
/// need not outlive that.
pub(crate) enum Set<'a> {
    Kept(&'a [Sheet]),
    Done(Vec<Sheet>),
}

/// Pages already set, as a file. With `tint` it is made for a screen that shows
/// it at once: on coloured paper, and without what only a kept file needs.
pub(crate) fn paint(
    book: &Book,
    options: &Options,
    setting: &Setting,
    sheets: Set,
    tint: Option<Tint>,
) -> Result<Conversion, Error> {
    let paper = options.paper.checked();
    let mut warnings = losses(book);
    let (kept, mut done) = match sheets {
        Set::Kept(sheets) => (sheets, Vec::new()),
        Set::Done(sheets) => (&[][..], sheets),
    };
    let all = if done.is_empty() { kept } else { &done };
    let places = Places::new(book, all, &paper);
    let count = all.iter().map(Sheet::count).sum();

    let fonts = setting.shelf.open();
    let mut painter = Painter {
        book,
        paper: &paper,
        files: book.resources.iter().map(|r| (r.path.as_str(), &r.data)).collect(),
        fonts: FxHashMap::default(),
        set: &fonts,
        shaper: Shaper::new(&fonts),
        pictures: FxHashMap::default(),
        unreadable: FxHashSet::default(),
        blank: 0,
        places: &places,
        tree: Vec::new(),
        running: Running::new(book, options, &places, count),
        tint,
    };
    let mut document = match tint {
        None => Document::new(),
        Some(_) => Document::new_with(SerializeSettings {
            compress_content_streams: false,
            enable_tagging: false,
            xmp_metadata: false,
            ..SerializeSettings::default()
        }),
    };
    let mut number = 0;
    let mut shown = 0;
    let mut paint = |sheet: &Sheet| {
        if let Some((source, alt, size)) = &sheet.bleed {
            painter.whole_page(
                &mut document,
                source,
                alt,
                (*size, sheet.frame, sheet.covers),
                &sheet.behind,
            )?;
            shown += sheet.behind.iter().flat_map(|l| l.chars()).filter(|c| c.is_alphanumeric()).count();
            number += 1;
            return Ok(());
        }
        painter.sheet(&mut document, sheet, &mut number)
    };
    kept.iter().try_for_each(&mut paint)?;
    done.drain(..).try_for_each(|sheet| paint(&sheet))?;
    if number == 0 {
        // A book with nothing in it still is a file that opens.
        document.start_page_with(PageSettings::new(size(paper.width, paper.height)?)).finish();
    }
    let mut tree = TagTree::new().with_lang(Some(book.metadata.language().to_owned()).filter(|l| l != "und"));
    std::mem::take(&mut painter.tree).into_iter().for_each(|n| tree.push(n));
    document.set_tag_tree(tree);
    document.set_outline(outline(book, &places));
    document.set_metadata(metadata(book, options.timestamp));
    warnings.extend(painter.unreadable.iter().map(|p| Warning::UnreadableImage { path: p.to_string() }));
    if setting.hidden > shown {
        warnings.push(Warning::Removed { what: "hidden letters".into(), count: setting.hidden - shown });
    }
    if painter.blank > 0 {
        warnings.push(Warning::Unsupported { what: "letters that no font has".into(), count: painter.blank });
    }
    warnings.sort_by_key(|w| w.to_string());
    let data = document.finish().map_err(|_| Error::Internal("the PDF could not be put together"))?;
    Ok(Conversion { data, warnings, ..Conversion::default() })
}

/// What paper cannot show.
fn losses(book: &Book) -> Vec<Warning> {
    let mut media = 0;
    for chapter in &book.chapters {
        let doc = &chapter.document;
        let is_media =
            |n: &&book::Node| matches!(n, book::Node::Open(e) if matches!(doc.name(e), "video" | "audio"));
        media += doc.nodes().iter().filter(is_media).count();
    }
    let vertical = |css: &[u8]| memchr::memmem::find(css, b"vertical-rl").is_some();
    let sheets = book.resources.iter().filter(|r| r.is_stylesheet() && vertical(&r.data.bytes())).count();
    let mut out = vec![];
    if media > 0 {
        out.push(Warning::Removed { what: "videos and sounds".into(), count: media });
    }
    if sheets > 0 {
        out.push(Warning::Unsupported {
            what: "vertical writing, set in horizontal lines,".into(),
            count: sheets,
        });
    }
    out
}

fn size(width: f32, height: f32) -> Result<Size, Error> {
    Size::from_wh(width, height).ok_or(Error::Internal("the page has no size"))
}

impl Places {
    fn new(book: &Book, sheets: &[Sheet], paper: &Paper) -> Places {
        let mut places = Places { starts: FxHashMap::default(), ids: FxHashMap::default() };
        let total: usize = sheets.iter().map(Sheet::count).sum();
        let mut first = 0;
        for (chapter, sheet) in book.chapters.iter().zip(sheets) {
            let start = first.min(total.saturating_sub(1));
            places.starts.insert(chapter.path.clone(), (start, 0.0));
            for item in &sheet.galley.items {
                let Draw::Anchor(id) = &item.draw else { continue };
                let place = if sheet.bleed.is_some() || sheet.pages.is_empty() {
                    (start, 0.0)
                } else {
                    let page = sheet.page_of(item.top);
                    (start + page, (sheet.place(page, item.top, paper) - 8.0).max(0.0))
                };
                places.ids.entry((chapter.path.clone(), id.clone())).or_insert(place);
            }
            first += sheet.count();
        }
        places
    }

    fn locate(&self, href: &str) -> Option<(usize, f32)> {
        let (file, id) = split_reference(href)?;
        let exact = self.ids.get(&(file.to_owned(), id.into()));
        exact.or_else(|| self.starts.get(file)).copied()
    }

    fn find(&self, href: &str) -> Option<XyzDestination> {
        let (page, y) = self.locate(href)?;
        Some(XyzDestination::new(page, Point::from_xy(0.0, y)))
    }
}

impl Sheet {
    pub(crate) fn count(&self) -> usize {
        if self.bleed.is_some() {
            1
        } else {
            self.pages.len()
        }
    }

    /// The page that holds a height of the column.
    pub(crate) fn page_of(&self, y: f32) -> usize {
        self.pages.partition_point(|p| p.top <= y + 0.02).saturating_sub(1)
    }

    /// A height of the column as a height of its page.
    pub(crate) fn place(&self, page: usize, y: f32, paper: &Paper) -> f32 {
        let page = &self.pages[page];
        paper.margins[0] + (y - page.top + page.head.map_or(0.0, |h| h.1)) * self.scale
    }
}

struct Painter<'a> {
    book: &'a Book,
    paper: &'a Paper,
    files: FxHashMap<&'a str, &'a book::Blob>,
    set: &'a Fonts<'a>,
    shaper: Shaper<'a>,
    fonts: FxHashMap<u16, Option<Font>>,
    pictures: FxHashMap<Source, Option<Picture>>,
    unreadable: FxHashSet<Arc<str>>,
    /// Letters drawn as an empty box.
    blank: usize,
    places: &'a Places,
    tree: Vec<Node>,
    running: Running,
    tint: Option<Tint>,
}

/// The lines at the head and foot of the pages.
struct Running {
    header: String,
    footer: String,
    title: String,
    author: String,
    /// The first page of each section, with its title, in order.
    sections: Vec<(usize, String)>,
    pages: usize,
}

impl Running {
    fn new(book: &Book, options: &Options, places: &Places, pages: usize) -> Running {
        let mut sections: Vec<(usize, String)> = book
            .toc
            .iter()
            .filter(|e| e.level <= 2)
            .filter_map(|e| Some((places.locate(&e.href)?.0, e.title.clone())))
            .collect();
        sections.sort_by_key(|s| s.0);
        Running {
            header: options.header.clone().unwrap_or_default(),
            footer: options.footer.clone().unwrap_or_else(|| "{page}".into()),
            title: book.metadata.title.clone(),
            author: book.metadata.authors().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
            sections,
            pages,
        }
    }

    /// A line for the page numbered `number` from 1.
    fn fill(&self, template: &str, number: usize) -> String {
        if !template.contains('{') {
            return template.to_owned();
        }
        let at = self.sections.partition_point(|s| s.0 < number);
        let section = at.checked_sub(1).map_or("", |i| self.sections[i].1.as_str());
        template
            .replace("{title}", &self.title)
            .replace("{author}", &self.author)
            .replace("{section}", section)
            .replace("{pages}", &self.pages.to_string())
            .replace("{page}", &number.to_string())
            .trim()
            .to_owned()
    }
}

/// What an element holds, in reading order.
enum Held {
    Content(Identifier),
    Part(u32),
}

impl Painter<'_> {
    fn whole_page(
        &mut self,
        document: &mut Document,
        source: &Source,
        alt: &str,
        (picture, frame, covers): ((f32, f32), Option<(f32, f32)>, bool),
        behind: &[String],
    ) -> Result<(), Error> {
        let area = frame.unwrap_or(picture);
        let (across, down) = (area.0 / picture.0, area.1 / picture.1);
        let scale = if covers { across.max(down) } else { across.min(down) };
        let shown = (picture.0 * scale, picture.1 * scale);
        let corner = ((area.0 - shown.0) / 2.0, (area.1 - shown.1) / 2.0);
        let mut page = document.start_page_with(PageSettings::new(size(area.0, area.1)?));
        let mut surface = page.surface();
        self.background(&mut surface, area);
        let id = surface.start_tagged(ContentTag::Other);
        self.picture(&mut surface, source, corner, shown);
        surface.end_tagged();
        let words = (!behind.is_empty()).then(|| {
            let words = surface.start_tagged(ContentTag::Span(SpanTag::empty()));
            self.unseen(&mut surface, behind, area);
            surface.end_tagged();
            words
        });
        surface.finish();
        page.finish();
        let alt = if alt.trim().is_empty() { &self.book.metadata.title } else { alt };
        self.tree.push(TagGroup::with_children(Tag::Figure(Some(alt.to_owned())), vec![id.into()]).into());
        self.tree.extend(words.map(|w| TagGroup::with_children(Tag::P, vec![w.into()]).into()));
        Ok(())
    }

    /// Words to search for and to copy, spread over their page without being
    /// seen. Where each one was is not known.
    fn unseen(&mut self, surface: &mut Surface, lines: &[String], area: (f32, f32)) {
        let style = Style::default().inherited;
        let pitch = area.1 / (lines.len() as f32 + 1.0);
        for (i, line) in lines.iter().enumerate() {
            let mut parts = Vec::new();
            let choices = self.shaper.choices(&style).to_vec();
            self.shaper.split(line, &choices, |from, to, choice| parts.push((from, to, choice)));
            let shaped: Vec<_> = parts
                .into_iter()
                .map(|(from, to, font)| {
                    let shape = self.shaper.shape(&line[from..to], font.font, false, Capitals::Normal, true);
                    (font, line[from..to].to_owned(), shape)
                })
                .collect();
            let width: f32 = shaped.iter().map(|s| s.2.width).sum();
            let size = (0.8 * pitch).min(12.0).min(0.9 * area.0 / width.max(1.0)).max(0.5);
            let mut x = 0.05 * area.0;
            for (font, text, shape) in shaped {
                let run = Run { font, size, color: UNSEEN, text, glyphs: shape.glyphs.clone() };
                self.run(surface, &run, x, pitch * (i + 1) as f32, 1.0);
                x += shape.width * size;
            }
        }
    }

    fn sheet(&mut self, document: &mut Document, sheet: &Sheet, number: &mut usize) -> Result<(), Error> {
        let paper = *self.paper;
        let count = sheet.pages.len();
        let mut lists: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (i, item) in sheet.galley.items.iter().enumerate() {
            if matches!(item.draw, Draw::Nothing | Draw::Anchor(_)) || count == 0 {
                continue;
            }
            let first = sheet.page_of(item.top);
            lists[first].push(i);
            if matches!(item.draw, Draw::Fill { .. } | Draw::Stroke { .. }) {
                for (page, list) in lists.iter_mut().enumerate().skip(first + 1) {
                    if sheet.pages[page].top >= item.bottom - 0.05 {
                        break;
                    }
                    list.push(i);
                }
            }
        }
        let mut held: Vec<Vec<Held>> = Vec::new();
        held.resize_with(sheet.parts.len(), Vec::new);
        let mut linked = vec![false; sheet.parts.len()];
        for (index, list) in lists.iter().enumerate() {
            *number += 1;
            let mut page = document.start_page_with(PageSettings::new(size(paper.width, paper.height)?));
            let mut surface = page.surface();
            self.background(&mut surface, (paper.width, paper.height));
            let mut links: Vec<(Rect, &Arc<str>, u32)> = Vec::new();
            if let Some((head, room)) = sheet.pages[index].head {
                // The head of a table that goes on.
                let head = &sheet.galley.heads[head];
                surface
                    .start_tagged(ContentTag::Artifact(Artifact::with_kind(ArtifactType::PaginationOther)));
                let top = paper.margins[0] - head.top * sheet.scale;
                let _ = room;
                for item in &sheet.galley.items[head.items.clone()] {
                    let y = |y: f32| top + y * sheet.scale;
                    self.item(&mut surface, item, sheet, &y, (f32::MIN, f32::MAX));
                }
                surface.end_tagged();
            }
            let y = |y: f32| sheet.place(index, y, &paper);
            let limits = (sheet.pages[index].top, sheet.pages[index].bottom);
            // Content of one element that comes together shares one mark.
            let mut open: Option<(u32, bool)> = None;
            for &i in list {
                let item = &sheet.galley.items[i];
                if let Draw::Link { x, width, to } = &item.draw {
                    let x = paper.margins[3] + x * sheet.scale;
                    let rect = Rect::from_ltrb(x, y(item.top), x + width * sheet.scale, y(item.bottom));
                    links.extend(rect.map(|r| (r, to, item.part)));
                    continue;
                }
                let decor = matches!(item.draw, Draw::Fill { .. } | Draw::Stroke { .. });
                let key = if decor { (0, true) } else { (item.part, false) };
                if open != Some(key) {
                    if open.is_some() {
                        surface.end_tagged();
                    }
                    open = Some(key);
                    if decor {
                        surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(ArtifactType::Layout)));
                    } else {
                        let tag = match item.draw {
                            Draw::Text { .. } => ContentTag::Span(SpanTag::empty()),
                            _ => ContentTag::Other,
                        };
                        let id = surface.start_tagged(tag);
                        reach(&mut held, &mut linked, &sheet.parts, item.part);
                        held[item.part as usize].push(Held::Content(id));
                    }
                }
                self.item(&mut surface, item, sheet, &y, limits);
            }
            if open.is_some() {
                surface.end_tagged();
            }
            self.folio(&mut surface, *number);
            surface.finish();
            for (rect, to, part) in links {
                let target = match self.places.find(to) {
                    Some(place) => Target::Destination(Destination::Xyz(place)),
                    None if path::scheme(to).is_some() => {
                        Target::Action(Action::Link(LinkAction::new(to.to_string())))
                    }
                    None => continue,
                };
                let id =
                    page.add_tagged_annotation(Annotation::new_link(LinkAnnotation::new(rect, target), None));
                reach(&mut held, &mut linked, &sheet.parts, part);
                held[part as usize].push(Held::Content(id));
            }
            page.finish();
        }
        if held.first().is_some_and(|h| !h.is_empty()) {
            let node = group(&mut held, &sheet.parts, 0);
            self.tree.push(node);
        }
        Ok(())
    }

    /// Paper that is not white.
    fn background(&self, surface: &mut Surface, area: (f32, f32)) {
        let Some(tint) = self.tint.filter(|t| !t.is_white()) else { return };
        let mut path = PathBuilder::new();
        if let Some(rect) = Rect::from_ltrb(0.0, 0.0, area.0, area.1) {
            path.push_rect(rect);
        }
        let Some(path) = path.finish() else { return };
        surface.set_stroke(None);
        surface.set_fill(Some(fill(tint.paper)));
        surface.draw_path(&path);
    }

    fn colored(&self, color: Color) -> Color {
        self.tint.map_or(color, |t| t.color(color))
    }

    /// The lines at the head and foot of a page.
    fn folio(&mut self, surface: &mut Surface, number: usize) {
        let header = self.running.fill(&self.running.header, number);
        let footer = self.running.fill(&self.running.footer, number);
        let paper = *self.paper;
        let mut style = Style::default().inherited;
        style.size = (0.85 * paper.font_size).max(5.0);
        let lines = [
            (header, 0.5 * paper.margins[0] + 0.35 * style.size, paper.margins[0], ArtifactType::Header),
            (
                footer,
                paper.height - 0.5 * paper.margins[2] + 0.35 * style.size,
                paper.margins[2],
                ArtifactType::Footer,
            ),
        ];
        for (text, base, room, kind) in lines {
            if text.is_empty() || room < 1.6 * style.size {
                continue;
            }
            let choices = self.shaper.choices(&style).to_vec();
            let mut parts = Vec::new();
            self.shaper.split(&text, &choices, |from, to, choice| parts.push((from, to, choice)));
            let shaped: Vec<_> = parts
                .into_iter()
                .map(|(from, to, font)| {
                    let shape = self.shaper.shape(&text[from..to], font.font, false, Capitals::Normal, true);
                    (font, text[from..to].to_owned(), shape)
                })
                .collect();
            let width: f32 = shaped.iter().map(|s| s.2.width * style.size).sum();
            // A line wider than the text is cut down to it.
            let room = paper.width - paper.margins[1] - paper.margins[3];
            let scale = if width > room { room / width } else { 1.0 };
            let mut x = (paper.width - width * scale) / 2.0;
            let kind = if text.chars().all(|c| c.is_ascii_digit()) { ArtifactType::PageNumber } else { kind };
            surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(kind)));
            for (font, text, shape) in shaped {
                let size = style.size * scale;
                let run = Run { font, size, color: FOLIO, text, glyphs: shape.glyphs.clone() };
                self.run(surface, &run, x, base, 1.0);
                x += shape.width * size;
            }
            surface.end_tagged();
        }
    }

    fn item(
        &mut self,
        surface: &mut Surface,
        item: &Item,
        sheet: &Sheet,
        y: &dyn Fn(f32) -> f32,
        (first, last): (f32, f32),
    ) {
        let scale = sheet.scale;
        let left = |x: f32| self.paper.margins[3] + x * scale;
        match &item.draw {
            Draw::Text { x, base, run } => {
                let x = left(*x);
                self.run(surface, run, x, y(*base), scale)
            }
            Draw::Fill { x, width, color, radius } => {
                let (top, bottom) = (y(item.top.max(first)), y(item.bottom.min(last)));
                let (from, to) = (left(*x), left(*x + *width));
                if bottom <= top || to <= from {
                    return;
                }
                let radius = (radius * scale).min((bottom - top) / 2.0).min((to - from) / 2.0);
                let mut path = PathBuilder::new();
                if radius > 0.3 {
                    rounded(&mut path, (from, top, to, bottom), radius);
                } else if let Some(rect) = Rect::from_ltrb(from, top, to, bottom) {
                    path.push_rect(rect);
                }
                let Some(path) = path.finish() else { return };
                surface.set_stroke(None);
                surface.set_fill(Some(fill(self.colored(*color))));
                surface.draw_path(&path);
            }
            Draw::Stroke { x, width, color, line } => {
                let (top, bottom) = (y(item.top.max(first)), y(item.bottom.min(last)));
                let (from, to) = (left(*x), left(*x + *width));
                if bottom <= top || to <= from {
                    return;
                }
                stroke(surface, (from, top, to, bottom), self.colored(*color), *line);
            }
            Draw::Picture { x, width, source, .. } => {
                let at = (left(*x), y(item.top));
                self.picture(surface, source, at, (width * scale, (item.bottom - item.top) * scale));
            }
            Draw::Nothing | Draw::Link { .. } | Draw::Anchor(_) => {}
        }
    }

    fn run(&mut self, surface: &mut Surface, run: &Run, x: f32, base: f32, scale: f32) {
        let Some(font) = self.font(run.font.font) else { return };
        let size = run.size * scale;
        let glyphs: Vec<KrillaGlyph> = run
            .glyphs
            .iter()
            .map(|g| KrillaGlyph {
                glyph_id: GlyphId::new(g.id),
                text_range: g.start as usize..g.end as usize,
                x_advance: g.advance,
                x_offset: g.x,
                y_offset: g.y,
                y_advance: 0.0,
                location: None,
            })
            .collect();
        if glyphs.is_empty() || run.color.3 == 0 && run.color != UNSEEN {
            return;
        }
        if run.color != UNSEEN {
            self.blank += run.glyphs.iter().filter(|g| g.id == 0).count();
        }
        let color = if run.color == UNSEEN { UNSEEN } else { self.colored(run.color) };
        surface.set_fill(Some(fill(color)));
        surface.set_stroke(run.font.fake_bold.then(|| Stroke {
            paint: rgb::Color::new(color.0, color.1, color.2).into(),
            width: 0.035 * size,
            ..Stroke::default()
        }));
        if run.font.fake_italic {
            // Leaning around the base line.
            surface.push_transform(&Transform::from_row(1.0, 0.0, -0.2, 1.0, 0.2 * base, 0.0));
        }
        surface.draw_glyphs(Point::from_xy(x, base), &glyphs, font, &run.text, size, false);
        if run.font.fake_italic {
            surface.pop();
        }
        surface.set_stroke(None);
    }

    fn font(&mut self, number: u16) -> Option<Font> {
        if let Some(found) = self.fonts.get(&number) {
            return found.clone();
        }
        let source = self.set.source(number);
        let axes: Vec<(Axis, f32)> = self.set.list[number as usize]
            .weight_axis()
            .map(|weight| (Axis::new(b"wght"), weight))
            .into_iter()
            .collect();
        let data = krilla::Data::from(source.data.clone());
        let font = if axes.is_empty() {
            Font::new(data, source.index)
        } else {
            Font::new_variable(data, source.index, &axes)
        };
        self.fonts.insert(number, font.clone());
        font
    }

    fn picture(&mut self, surface: &mut Surface, source: &Source, at: (f32, f32), area: (f32, f32)) {
        if !self.pictures.contains_key(source) {
            let made = self.read(source);
            if let (None, Source::File(path)) = (&made, source) {
                self.unreadable.insert(path.clone());
            }
            self.pictures.insert(source.clone(), made);
        }
        let Some(Some(picture)) = self.pictures.get(source) else { return };
        let Some(size) = Size::from_wh(area.0, area.1) else { return };
        surface.push_transform(&Transform::from_translate(at.0, at.1));
        match picture {
            Picture::Pixels(image) => surface.draw_image(image.clone(), size),
            Picture::Drawing(tree) => {
                surface.draw_svg(tree, size, SvgSettings::default());
            }
        }
        surface.pop();
    }

    fn read(&self, source: &Source) -> Option<Picture> {
        let files = &self.files;
        let lookup = |href: &str| files.get(split_reference(href)?.0).map(|d| d.bytes());
        let drawing = |svg: &[u8]| {
            let tree = images::vector(svg, &lookup, None).ok()?;
            let Some(tint) = self.tint.filter(|t| t.is_dark() && Tint::is_lost(&tree)) else {
                return Some(Picture::Drawing(Box::new(tree)));
            };
            let inked = images::vector(svg, &lookup, Some(tint.ink_rules())).ok()?;
            if tint.is_still_lost(&inked) {
                return tint.ink_vector(&tree).map(Picture::Pixels);
            }
            Some(Picture::Drawing(Box::new(inked)))
        };
        let data = match source {
            Source::Drawing(svg) => return drawing(svg.as_bytes()),
            Source::File(path) => self.files.get(&**path)?.shared(),
        };
        let data = &data;
        let kind = crate::util::media::sniff(data);
        if kind == Some("image/svg+xml") || kind.is_none() && memchr::memmem::find(data, b"<svg").is_some() {
            return drawing(data);
        }
        // A picture larger than any page needs is an attack, or a mistake.
        let (width, height) = images::dimensions(data, kind?)?;
        if width * height > MOST_PIXELS {
            return None;
        }
        let shared = || krilla::Data::from(data.clone());
        let direct = match kind {
            _ if images::is_turned(data) => None,
            Some("image/jpeg") => Image::from_jpeg(shared(), true).ok(),
            Some("image/png") => Image::from_png(shared(), true).ok(),
            _ => None,
        };
        let direct = match self.tint.filter(|t| t.is_dark()) {
            Some(tint) if kind != Some("image/jpeg") => tint.ink_drawing(data).or(direct),
            _ => direct,
        };
        let image = direct.or_else(|| {
            let pixels = images::open(data).ok()?.to_rgba8();
            let (width, height) = pixels.dimensions();
            Some(Image::from_rgba8(pixels.into_raw(), width, height))
        })?;
        Some(Picture::Pixels(image))
    }
}

const FOLIO: Color = Color(90, 90, 90, 255);
/// 16 000 by 10 000: more than any printer prints on a page.
const MOST_PIXELS: f32 = 160e6;
/// Letters that are there only for programs.
const UNSEEN: Color = Color(0, 0, 0, 0);

fn fill(color: Color) -> Fill {
    Fill {
        paint: rgb::Color::new(color.0, color.1, color.2).into(),
        opacity: NormalizedF32::new(color.3 as f32 / 255.0).unwrap_or(NormalizedF32::ONE),
        ..Fill::default()
    }
}

/// A line along the longer side of a box.
fn stroke(surface: &mut Surface, (from, top, to, bottom): (f32, f32, f32, f32), color: Color, line: Line) {
    let across = to - from >= bottom - top;
    let thick = if across { bottom - top } else { to - from };
    let mut draw = |offset: f32, width: f32, dash: Option<StrokeDash>, cap: LineCap| {
        let mut path = PathBuilder::new();
        if across {
            path.move_to(from, top + offset);
            path.line_to(to, top + offset);
        } else {
            path.move_to(from + offset, top);
            path.line_to(from + offset, bottom);
        }
        let Some(path) = path.finish() else { return };
        surface.set_fill(None);
        surface.set_stroke(Some(Stroke {
            paint: rgb::Color::new(color.0, color.1, color.2).into(),
            width,
            dash,
            line_cap: cap,
            ..Stroke::default()
        }));
        surface.draw_path(&path);
        surface.set_stroke(None);
    };
    match line {
        Line::Double => {
            draw(thick / 6.0, thick / 3.0, None, LineCap::Butt);
            draw(thick * 5.0 / 6.0, thick / 3.0, None, LineCap::Butt);
        }
        Line::Dotted => {
            let dash = StrokeDash { array: vec![0.0, 2.0 * thick], offset: 0.0 };
            draw(thick / 2.0, thick, Some(dash), LineCap::Round);
        }
        Line::Dashed => {
            let dash = StrokeDash { array: vec![3.0 * thick, 2.0 * thick], offset: 0.0 };
            draw(thick / 2.0, thick, Some(dash), LineCap::Butt);
        }
        Line::None | Line::Solid => draw(thick / 2.0, thick, None, LineCap::Butt),
    }
}

fn rounded(path: &mut PathBuilder, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32) {
    // How far the handles of a curve are for it to look like a circle.
    let k = r * 0.448;
    path.move_to(x0 + r, y0);
    path.line_to(x1 - r, y0);
    path.cubic_to(x1 - k, y0, x1, y0 + k, x1, y0 + r);
    path.line_to(x1, y1 - r);
    path.cubic_to(x1, y1 - k, x1 - k, y1, x1 - r, y1);
    path.line_to(x0 + r, y1);
    path.cubic_to(x0 + k, y1, x0, y1 - k, x0, y1 - r);
    path.line_to(x0, y0 + r);
    path.cubic_to(x0, y0 + k, x0 + k, y0, x0 + r, y0);
    path.close();
}

/// Puts an element and those around it in their parents, at their first content.
fn reach(held: &mut [Vec<Held>], linked: &mut [bool], parts: &[Part], mut part: u32) {
    while part != 0 && !linked[part as usize] {
        linked[part as usize] = true;
        let parent = parts[part as usize].parent;
        held[parent as usize].push(Held::Part(part));
        part = parent;
    }
}

fn group(held: &mut [Vec<Held>], parts: &[Part], part: u32) -> Node {
    let children: Vec<Node> = std::mem::take(&mut held[part as usize])
        .into_iter()
        .map(|h| match h {
            Held::Content(id) => id.into(),
            Held::Part(inner) => group(held, parts, inner),
        })
        .collect();
    let level = |n: u8| NonZeroU16::new(n.max(1) as u16).unwrap_or(NonZeroU16::MIN);
    let with = |tag: krilla::tagging::TagKind, children| TagGroup::with_children(tag, children).into();
    match &parts[part as usize].role {
        None if part == 0 => with(Tag::Section.into(), children),
        None => with(Tag::P.into(), children),
        Some(role) => {
            let tag = match role {
                Role::Heading(n) => Tag::Hn(level(*n), None).into(),
                Role::Paragraph => Tag::P.into(),
                Role::List => Tag::L(ListNumbering::None).into(),
                Role::Item => Tag::LI.into(),
                Role::Quote => Tag::BlockQuote.into(),
                Role::Code => Tag::Code.into(),
                Role::Table => Tag::Table.into(),
                Role::Row => Tag::TR.into(),
                Role::HeaderCell => Tag::TH(TableHeaderScope::Both).into(),
                Role::Cell => Tag::TD.into(),
                Role::Caption => Tag::Caption.into(),
                Role::Figure(alt) => Tag::Figure(alt.clone()).into(),
                Role::Note => Tag::Note.into(),
            };
            with(tag, children)
        }
    }
}

fn outline(book: &Book, places: &Places) -> Outline {
    // Open entries, each with the level it is at.
    let mut open: Vec<(usize, OutlineNode)> = Vec::new();
    let mut outline = Outline::new();
    let mut close = |open: &mut Vec<(usize, OutlineNode)>, level: usize| {
        while open.last().is_some_and(|o| o.0 >= level) {
            let Some((_, node)) = open.pop() else { break };
            match open.last_mut() {
                Some((_, parent)) => parent.push_child(node),
                None => outline.push_child(node),
            }
        }
    };
    for entry in &book.toc {
        let Some(place) = places.find(&entry.href) else { continue };
        close(&mut open, entry.level);
        open.push((entry.level, OutlineNode::new(entry.title.clone(), place).with_open(entry.level == 1)));
    }
    close(&mut open, 0);
    outline
}

fn metadata(book: &Book, timestamp: u64) -> Metadata {
    let from = &book.metadata;
    let mut out = Metadata::new().producer("lyceum".into());
    if !from.title.is_empty() {
        out = out.title(from.title.clone());
    }
    let authors: Vec<String> = from.authors().map(|a| a.name.clone()).collect();
    if !authors.is_empty() {
        // As one: they would be joined by commas, which names can have.
        out = out.authors(vec![authors.join("; ")]);
    }
    if let Some(description) = &from.description {
        out = out.description(crate::util::text::plain(description));
    }
    if !from.subjects.is_empty() {
        out = out.keywords(from.subjects.clone());
    }
    if from.language() != "und" {
        out = out.language(from.language().to_owned());
    }
    if from.direction == Some(Direction::RightToLeft) {
        out = out.text_direction(TextDirection::RightToLeft);
    }
    if timestamp > 0 {
        out = out.creation_date(date(timestamp));
    }
    out
}

fn date(timestamp: u64) -> DateTime {
    // Days to a date of the Gregorian calendar, counting years from March.
    let days = (timestamp / 86_400) as i64 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + (month <= 2) as i64;
    let second = timestamp % 86_400;
    DateTime::new(year as u16)
        .month(month as u8)
        .day(day as u8)
        .hour((second / 3600) as u8)
        .minute((second / 60 % 60) as u8)
        .second((second % 60) as u8)
        .utc_offset_hour(0)
        .utc_offset_minute(0)
}
