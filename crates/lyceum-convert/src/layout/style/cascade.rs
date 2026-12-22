//! Collects the rules of a book and gives each element its style.
use super::parse::{parse, Change, Context};
use super::selector::{places, Compound, Place, Pseudo, Selector};
/// What decides between two rules, the weightiest first.
type Rank = (bool, bool, u16, u16, u16, usize, u32);

use super::{Align, Border, Display, Line, Marker, Side, Style};
use crate::book::{Book, Chapter, Document, Node, Style as Source};
use crate::css::{self, Declaration, Editor};
use crate::util::path;
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Imports inside imports.
const MAX_DEPTH: usize = 8;

struct Rule {
    selector: Selector,
    changes: Arc<[Change]>,
}

/// One stylesheet, read.
#[derive(Default)]
struct Sheet {
    rules: Vec<Rule>,
    faces: Vec<Face>,
    /// Rules that may apply, by the most telling part of their selectors.
    by_id: FxHashMap<String, Vec<u32>>,
    by_class: FxHashMap<String, Vec<u32>>,
    by_tag: FxHashMap<String, Vec<u32>>,
    others: Vec<u32>,
}

/// An `@font-face` that points into the book.
#[derive(Clone, Debug)]
pub(crate) struct Face {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub path: String,
}

/// Every stylesheet of a book, read once.
pub(crate) struct Sheets<'a> {
    files: FxHashMap<&'a str, &'a crate::book::Blob>,
    usual: Arc<Sheet>,
    read: FxHashMap<&'a str, Arc<Sheet>>,
    page: (f32, f32),
}

/// The styles of one document, by node.
pub(crate) struct Styled {
    styles: Vec<Option<Arc<Style>>>,
    /// Styles of `::before`, `::after` and `::first-letter`.
    generated: FxHashMap<(u32, Pseudo), Arc<Style>>,
}

impl Styled {
    pub fn get(&self, index: usize) -> &Arc<Style> {
        self.styles[index].as_ref().expect("only elements have a style")
    }

    /// Text with straight edges or with a ragged right one, as the reader wants
    /// it; what is centred or set to the right stays so.
    pub fn justify(&mut self, wanted: bool) {
        for style in self.styles.iter_mut().flatten() {
            let align = style.inherited.align;
            let new = match (wanted, align) {
                (true, Align::Start | Align::Left) => Align::Justify,
                (false, Align::Justify) => Align::Start,
                _ => continue,
            };
            Arc::make_mut(style).inherited.align = new;
        }
    }

    pub fn before(&self, index: usize) -> Option<&Arc<Style>> {
        self.generated.get(&(index as u32, Pseudo::Before))
    }

    pub fn after(&self, index: usize) -> Option<&Arc<Style>> {
        self.generated.get(&(index as u32, Pseudo::After))
    }

    pub fn first_letter(&self, index: usize) -> Option<&Arc<Style>> {
        self.generated.get(&(index as u32, Pseudo::FirstLetter))
    }
}

struct Collector<'a> {
    files: &'a FxHashMap<&'a str, &'a crate::book::Blob>,
    path: String,
    depth: usize,
    page: (f32, f32),
    sheet: Sheet,
}

impl Collector<'_> {
    fn read(&mut self, css: &str) {
        css::edit(css, self);
    }
}

impl Editor for Collector<'_> {
    fn statement(&mut self, name: &str, prelude: &str) -> Option<String> {
        if name == "import" && self.depth < MAX_DEPTH {
            let target = path::resolve(&self.path, css::import_href(prelude)?).0;
            let data = self.files.get(target.as_str())?;
            let outer = std::mem::replace(&mut self.path, target);
            self.depth += 1;
            let media = prelude.rsplit([')', '"', '\'']).next().unwrap_or("").trim().to_owned();
            if applies(&media, self.page) {
                self.read(&data.text());
            }
            self.depth -= 1;
            self.path = outer;
        }
        None
    }

    fn keeps(&self, name: &str, prelude: &str) -> bool {
        match name {
            "media" => applies(prelude, self.page),
            "supports" => !prelude.trim_start().to_ascii_lowercase().starts_with("not"),
            "layer" | "font-face" => true,
            _ => false,
        }
    }

    fn declarations(&mut self, selector: &str, list: &mut Vec<Declaration>) {
        if selector.starts_with("@font-face") {
            self.sheet.faces.extend(self.face(list));
        }
        if selector.starts_with('@') {
            return;
        }
        let changes: Arc<[Change]> = parse(list).into();
        if changes.is_empty() {
            return;
        }
        for one in split_selectors(selector) {
            if let Some(selector) = Selector::parse(one) {
                self.sheet.rules.push(Rule { selector, changes: changes.clone() });
            }
        }
    }
}

impl Collector<'_> {
    fn face(&self, list: &[Declaration]) -> Option<Face> {
        let get = |name: &str| list.iter().rev().find(|d| d.name == name).map(|d| d.value.trim());
        let mut path = None;
        for part in css::split_commas(get("src")?) {
            let mut source = Declaration { name: "src".into(), value: part.to_owned() };
            css::replace_urls(&mut source, |href| {
                let target = path::resolve(&self.path, href).0;
                if path.is_none() && self.files.contains_key(target.as_str()) {
                    path = Some(target);
                }
                None
            });
        }
        let weight = get("font-weight").unwrap_or("400");
        Some(Face {
            family: get("font-family")?.trim_matches(['"', '\'']).trim().to_lowercase(),
            bold: weight.starts_with("bold") || weight.parse::<u16>().is_ok_and(|w| w >= 600),
            italic: get("font-style").is_some_and(|s| s.starts_with("italic") || s.starts_with("oblique")),
            path: path?,
        })
    }
}

fn split_selectors(list: &str) -> Vec<&str> {
    css::split_commas(list)
}

/// Whether a media query describes a printed page of this size.
fn applies(query: &str, page: (f32, f32)) -> bool {
    let query = query.to_ascii_lowercase();
    if query.trim().is_empty() {
        return true;
    }
    query.split(',').any(|one| {
        one.split(" and ").all(|part| {
            let part = part.trim().trim_start_matches("only ").trim();
            let Some(feature) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) else {
                return matches!(part, "all" | "print" | "screen");
            };
            let (name, value) = feature.split_once(':').unwrap_or((feature, ""));
            let value = value.trim();
            let number: f32 = value.trim_end_matches(|c: char| c.is_alphabetic()).parse().unwrap_or(0.0);
            let pixels = if value.ends_with("em") { number * 16.0 } else { number };
            match name.trim() {
                "min-width" | "min-device-width" => page.0 / 0.75 >= pixels,
                "max-width" | "max-device-width" => page.0 / 0.75 <= pixels,
                "min-height" | "min-device-height" => page.1 / 0.75 >= pixels,
                "max-height" | "max-device-height" => page.1 / 0.75 <= pixels,
                "orientation" => value == "portrait",
                "prefers-color-scheme" => value == "light",
                _ => false,
            }
        })
    })
}

impl Sheet {
    fn index(mut self) -> Sheet {
        for (number, rule) in self.rules.iter().enumerate() {
            let Compound { tag, id, classes, .. } = rule.selector.subject();
            let list = if let Some(id) = id {
                self.by_id.entry(id.clone()).or_default()
            } else if let Some(class) = classes.first() {
                self.by_class.entry(class.clone()).or_default()
            } else if let Some(tag) = tag {
                self.by_tag.entry(tag.clone()).or_default()
            } else {
                &mut self.others
            };
            list.push(number as u32);
        }
        self
    }

    /// Rules that apply to an element, as `(important, order, weight, number)` to sort by.
    fn find<'s>(
        &'s self,
        doc: &Document,
        places: &[Place],
        index: usize,
        hit: &mut impl FnMut(&'s Rule, u32),
    ) {
        let Some(element) = doc.element(index) else { return };
        let mut test = |list: &[u32]| {
            for &number in list {
                let rule = &self.rules[number as usize];
                if rule.selector.matches(doc, places, index) {
                    hit(rule, number);
                }
            }
        };
        test(&self.others);
        if let Some(list) = self.by_tag.get(doc.name(element)) {
            test(list);
        }
        if !self.by_class.is_empty() {
            for class in doc.attribute(element, "class").unwrap_or("").split_ascii_whitespace() {
                if let Some(list) = self.by_class.get(class) {
                    test(list);
                }
            }
        }
        if !self.by_id.is_empty() {
            if let Some(list) = doc.attribute(element, "id").and_then(|id| self.by_id.get(id)) {
                test(list);
            }
        }
    }
}

impl<'a> Sheets<'a> {
    pub fn new(book: &'a Book, page: (f32, f32)) -> Self {
        let files: FxHashMap<&str, &crate::book::Blob> =
            book.resources.iter().map(|r| (r.path.as_str(), &r.data)).collect();
        let mut sheets = Sheets { files, usual: Arc::default(), read: FxHashMap::default(), page };
        sheets.usual = Arc::new(sheets.sheet(include_str!("default.css"), ""));
        for resource in book.resources.iter().filter(|r| r.is_stylesheet()) {
            let sheet = sheets.sheet(&resource.data.text(), &resource.path);
            sheets.read.insert(&resource.path, Arc::new(sheet));
        }
        sheets
    }

    fn sheet(&self, css: &str, path: &str) -> Sheet {
        let mut collector = Collector {
            files: &self.files,
            path: path.to_owned(),
            depth: 0,
            page: self.page,
            sheet: Sheet::default(),
        };
        collector.read(css);
        collector.sheet.index()
    }

    /// Fonts the book brings, in order.
    pub fn faces(&self, book: &Book) -> Vec<Face> {
        let mut faces: Vec<Face> = Vec::new();
        for resource in book.resources.iter().filter(|r| r.is_stylesheet()) {
            faces.extend(self.read[resource.path.as_str()].faces.iter().cloned());
        }
        for chapter in &book.chapters {
            for style in &chapter.styles {
                if let Source::Embedded(css) = style {
                    if css.contains("font-face") {
                        faces.extend(self.sheet(css, &chapter.path).faces);
                    }
                }
            }
        }
        faces
    }

    pub fn apply(&self, chapter: &Chapter) -> Styled {
        let doc = &chapter.document;
        let mut sheets: Vec<Arc<Sheet>> = vec![self.usual.clone()];
        for style in &chapter.styles {
            match style {
                Source::File(path) => sheets.extend(self.read.get(path.as_str()).cloned()),
                Source::Embedded(css) => sheets.push(Arc::new(self.sheet(css, &chapter.path))),
            }
        }
        let places = places(doc);
        let mut out = Styled { styles: vec![None; doc.nodes().len()], generated: FxHashMap::default() };
        let start = Style::default();
        let mut root_size = start.inherited.size;
        let mut found: Vec<(Pseudo, Rank, &Rule)> = Vec::new();
        // Most elements are like another before them: the same rules in the
        // same place. They share one style.
        type Like = (usize, Vec<(u8, bool, usize, u32)>);
        type Made = (Arc<Style>, Vec<(Pseudo, Arc<Style>)>);
        let mut made: FxHashMap<Like, Made> = FxHashMap::default();
        for (index, node) in doc.nodes().iter().enumerate() {
            let Node::Open(element) = node else { continue };
            let parent = match index {
                0 => None,
                _ => out.styles[places[index].parent as usize].clone(),
            };
            let parent = parent.as_deref().unwrap_or(&start);
            found.clear();
            for (order, sheet) in sheets.iter().enumerate() {
                sheet.find(doc, &places, index, &mut |rule, number| {
                    let (a, b, c) = rule.selector.weight;
                    for important in [false, true] {
                        if rule.changes.iter().any(|c| c.important == important) {
                            // The book's rules go over the usual ones whatever their weight.
                            let key = (important, order > 0, a, b, c, order, number);
                            found.push((rule.selector.pseudo, key, rule));
                        }
                    }
                });
            }
            found.sort_by_key(|f| (f.0 as u8, f.1));
            let alone = index == 0
                || matches!(doc.name(element), "td" | "th")
                || doc.attributes(element).any(|(name, _)| {
                    matches!(name, "style" | "lang" | "xml:lang" | "hidden" | "aria-hidden" | "type")
                });
            let like = (!alone).then(|| {
                let above =
                    out.styles[places[index].parent as usize].as_ref().map_or(0, |s| Arc::as_ptr(s) as usize);
                let rules = found.iter().map(|(pseudo, rank, _)| (*pseudo as u8, rank.0, rank.5, rank.6));
                (above, rules.collect::<Vec<_>>())
            });
            if let Some((style, generated)) = like.as_ref().and_then(|like| made.get(like)) {
                out.styles[index] = Some(style.clone());
                let generated =
                    generated.iter().map(|(pseudo, style)| ((index as u32, *pseudo), style.clone()));
                out.generated.extend(generated);
                continue;
            }
            let own = doc.attribute(element, "style").map(inline).unwrap_or_default();
            let context = Context { parent, root_size, page: self.page };
            let mut style = Style::inside(parent);
            if let Some(language) =
                doc.attribute(element, "lang").or_else(|| doc.attribute(element, "xml:lang"))
            {
                style.inherited.language = Some(language.into());
            }
            compute(
                &mut style,
                &context,
                found.iter().filter(|f| f.0 == Pseudo::None).map(|f| (f.1 .0, f.2)),
                &own,
            );
            attributes(&mut style, doc, &places, index);
            if index == 0 {
                root_size = style.inherited.size;
            }
            let context = Context { parent: &style, root_size, page: self.page };
            let mut generated = Vec::new();
            for pseudo in [Pseudo::Before, Pseudo::After, Pseudo::FirstLetter] {
                if found.iter().all(|f| f.0 != pseudo) {
                    continue;
                }
                let mut inner = Style::inside(&style);
                compute(
                    &mut inner,
                    &context,
                    found.iter().filter(|f| f.0 == pseudo).map(|f| (f.1 .0, f.2)),
                    &[],
                );
                let shown = inner.display != Display::None
                    && !inner.out_of_flow
                    && (pseudo == Pseudo::FirstLetter
                        || inner.content.as_ref().is_some_and(|c| !c.is_empty()));
                if shown {
                    let inner = Arc::new(inner);
                    generated.push((pseudo, inner.clone()));
                    out.generated.insert((index as u32, pseudo), inner);
                }
            }
            let style = Arc::new(style);
            if let Some(like) = like {
                made.insert(like, (style.clone(), generated));
            }
            out.styles[index] = Some(style);
        }
        out
    }
}

fn inline(style: &str) -> Vec<Change> {
    struct List(Vec<Change>);
    impl Editor for List {
        fn declarations(&mut self, _: &str, list: &mut Vec<Declaration>) {
            self.0 = parse(list);
        }
    }
    let mut list = List(Vec::new());
    css::edit_inline(style, &mut list);
    list.0
}

fn compute<'r>(
    style: &mut Style,
    context: &Context,
    rules: impl Iterator<Item = (bool, &'r Rule)> + Clone,
    own: &[Change],
) {
    for sizes in [true, false] {
        for important in [false, true] {
            for (_, rule) in rules.clone().filter(|r| r.0 == important) {
                let wanted = rule.changes.iter().filter(|c| c.important == important && c.sets_size == sizes);
                wanted.for_each(|c| c.apply(style, context));
            }
            let wanted = own.iter().filter(|c| c.important == important && c.sets_size == sizes);
            wanted.for_each(|c| c.apply(style, context));
        }
    }
    if style.float != Side::None && style.is_floating_inline() {
        style.display = Display::Block;
    }
}

impl Style {
    fn is_floating_inline(&self) -> bool {
        matches!(self.display, Display::Inline | Display::InlineBlock)
    }
}

/// What a few attributes still say about layout.
fn attributes(style: &mut Style, doc: &Document, places: &[Place], index: usize) {
    let styled = style.border.iter().any(|b| b.size() > 0.0);
    let Some(element) = doc.element(index) else { return };
    let hidden = doc.attribute(element, "hidden").is_some()
        || doc.attribute(element, "aria-hidden") == Some("true") && style.transparent;
    if hidden {
        style.display = Display::None;
    }
    let get = |index: usize, name: &str| doc.element(index).and_then(|e| doc.attribute(e, name));
    match doc.name(element) {
        "ol" | "li" if doc.attribute(element, "type").is_some() => {
            style.inherited.marker = match doc.attribute(element, "type") {
                Some("a") => Marker::LowerAlpha,
                Some("A") => Marker::UpperAlpha,
                Some("i") => Marker::LowerRoman,
                Some("I") => Marker::UpperRoman,
                Some("1") => Marker::Decimal,
                _ => style.inherited.marker,
            }
        }
        "td" | "th" if !styled => {
            let mut at = index;
            while at != 0 && doc.element(at).is_some_and(|e| doc.name(e) != "table") {
                at = places[at].parent as usize;
            }
            if get(at, "border").is_some_and(|b| !matches!(b.trim(), "0" | "none")) {
                style.border = [Border { width: 0.5, line: Line::Solid, color: None }; 4];
            }
        }
        _ => {}
    }
}
