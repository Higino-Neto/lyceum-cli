//! Stylesheets for Kindle. Publisher's rules are kept, except for what a Kindle
//! gets wrong: positioned boxes, absolute font sizes (which ignore the size the
//! reader chose), imports and references to files.
use super::resources::Embeds;
use crate::book::{Book, Chapter, Node, Resource, Style};
use crate::css::{self, Declaration, Editor};
use crate::util::path;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Imports inside imports.
const MAX_DEPTH: usize = 8;

/// Body text when the book does not say: 16 pixels.
const USUAL_SIZE: f64 = 12.0;

/// What is the same for every stylesheet of the book.
pub(super) struct Styles<'a> {
    pub embeds: &'a Embeds,
    sheets: FxHashMap<&'a str, &'a Resource>,
    /// Size of the body text, in points.
    base: f64,
}

/// The stylesheets of the book, ready, and which ones each chapter uses.
#[derive(Default)]
pub(super) struct Flows {
    pub sheets: Vec<String>,
    /// For each chapter, numbers of its sheets, from 0.
    pub used: Vec<Vec<usize>>,
    /// `vertical-rl` or `vertical-lr`, when the text runs that way.
    pub vertical: Option<&'static str>,
}

impl<'a> Styles<'a> {
    pub fn new(book: &'a Book, embeds: &'a Embeds) -> Self {
        let sheets =
            book.resources.iter().filter(|r| r.is_stylesheet()).map(|r| (r.path.as_str(), r)).collect();
        Styles { embeds, sheets, base: base_size(book) }
    }

    pub fn flows(&self, chapters: &[&'a Chapter]) -> Flows {
        let mut numbers: FxHashMap<(&str, &str), usize> = FxHashMap::default();
        let mut sources: Vec<(&str, &str)> = Vec::new();
        let mut used = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            let mut list: Vec<usize> = Vec::new();
            for style in &chapter.styles {
                // Relative references make the same text mean other things elsewhere.
                let source = match style {
                    Style::File(path) => (path.as_str(), ""),
                    Style::Embedded(css) => (path::folder(&chapter.path), css.as_str()),
                };
                let number = *numbers.entry(source).or_insert_with(|| {
                    sources.push(source);
                    sources.len() - 1
                });
                list.retain(|&n| n != number);
                list.push(number);
            }
            used.push(list);
        }
        let ready: Vec<(String, Option<&'static str>)> = sources
            .par_iter()
            .map(|&(place, css)| match self.sheets.get(place).filter(|_| css.is_empty()) {
                Some(sheet) => self.sheet(&String::from_utf8_lossy(&sheet.data), place, 0),
                None => self.sheet(css, &format!("{place}/style"), 0),
            })
            .collect();
        let vertical = ready.iter().find_map(|r| r.1);
        Flows { sheets: ready.into_iter().map(|r| r.0).collect(), used, vertical }
    }

    fn sheet(&self, css: &str, path: &str, depth: usize) -> (String, Option<&'static str>) {
        let mut kindle = Kindle { styles: self, path, depth, vertical: None };
        let out = css::edit(css, &mut kindle);
        (out, kindle.vertical)
    }

    /// The value of a `style` attribute.
    pub fn inline(&self, style: &str, path: &str) -> String {
        css::edit_inline(style, &mut Kindle { styles: self, path, depth: 0, vertical: None })
    }
}

struct Kindle<'a> {
    styles: &'a Styles<'a>,
    path: &'a str,
    depth: usize,
    vertical: Option<&'static str>,
}

impl Editor for Kindle<'_> {
    fn statement(&mut self, name: &str, prelude: &str) -> Option<String> {
        if name != "import" || self.depth >= MAX_DEPTH {
            return None;
        }
        let path = path::resolve(self.path, css::import_href(prelude)?).0;
        let sheet = self.styles.sheets.get(path.as_str())?;
        let (css, vertical) = self.styles.sheet(&String::from_utf8_lossy(&sheet.data), &path, self.depth + 1);
        self.vertical = self.vertical.or(vertical);
        let media = prelude.rsplit([')', '"', '\'']).next().unwrap_or("").trim();
        Some(if media.is_empty() { css } else { format!("@media {media} {{\n{css}}}") })
    }

    fn keeps(&self, name: &str, _: &str) -> bool {
        matches!(name, "media" | "font-face" | "page")
    }

    fn declarations(&mut self, selector: &str, list: &mut Vec<Declaration>) {
        let face = selector.starts_with("@font-face");
        list.retain_mut(|d| {
            let embed = |href: &str| {
                if href.starts_with("data:") {
                    return None;
                }
                self.styles.embeds.url(&path::resolve(self.path, href).0)
            };
            css::replace_urls(d, embed) && (face || keeps(d))
        });
        if face {
            if !list.iter().any(|d| d.name == "src") {
                list.clear();
            }
            return;
        }
        if selector.starts_with('@') {
            return;
        }
        let root = is_root(selector);
        relative_sizes(list, self.styles.base, root);
        if let Some(mode) =
            list.iter().find(|d| d.name.ends_with("writing-mode")).and_then(|d| vertical(&d.value))
        {
            if root {
                self.vertical = Some(mode);
            }
            if !list.iter().any(|d| d.name == "-webkit-writing-mode") {
                list.push(Declaration { name: "-webkit-writing-mode".into(), value: mode.into() });
            }
        }
    }
}

fn keeps(d: &Declaration) -> bool {
    let value = d.value.to_ascii_lowercase();
    match d.name.as_str() {
        // Out of the flow, boxes end up over the text.
        "position" => !["absolute", "fixed", "sticky"].iter().any(|p| value.starts_with(p)),
        "behavior" | "-moz-binding" => false,
        _ => !value.contains("expression(") && !value.contains("javascript:"),
    }
}

fn vertical(value: &str) -> Option<&'static str> {
    ["vertical-rl", "vertical-lr"].into_iter().find(|mode| value.to_ascii_lowercase().starts_with(mode))
}

fn is_root(selector: &str) -> bool {
    let name = |part: &str| part.trim().split(['.', '#', ':', '[']).next().unwrap_or("").to_ascii_lowercase();
    selector.split(',').all(|part| matches!(name(part).as_str(), "html" | "body") || part.trim() == ":root")
}

/// An absolute length in points, and what follows it.
fn points(value: &str) -> Option<(f64, &str)> {
    let digits = value.len() - value.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.').len();
    let number = value[..digits].parse::<f64>().ok()?;
    let rest = &value[digits..];
    let units = [("pt", 1.0), ("px", 0.75), ("pc", 12.0)];
    let unit = rest.get(..2)?.to_ascii_lowercase();
    let &(_, points) = units.iter().find(|u| u.0 == unit)?;
    Some((number * points, &rest[2..])).filter(|(_, after)| !after.starts_with(|c: char| c.is_alphanumeric()))
}

/// The same for the length that starts a value in `rem`.
fn rems(value: &str) -> Option<(f64, &str)> {
    let at = value.find("rem")?;
    Some((value[..at].parse::<f64>().ok()?, &value[at + 3..]))
}

fn rounded(number: f64) -> String {
    let text = format!("{number:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Makes font sizes relative to the body text, so that they follow the size the
/// reader chose, and line heights to the font. The size of the root goes away:
/// it is the one the reader chooses.
fn relative_sizes(list: &mut Vec<Declaration>, base: f64, root: bool) {
    // `font: italic 12pt/14pt serif` is split at the size.
    let shorthand = |value: &str| {
        let starts = value
            .char_indices()
            .filter(|&(i, c)| c.is_ascii_digit() && (i == 0 || value.as_bytes()[i - 1] == b' '));
        starts.map(|s| s.0).find(|&i| points(&value[i..]).is_some() || rems(&value[i..]).is_some())
    };
    let own_size = list.iter().rev().find_map(|d| match d.name.as_str() {
        "font-size" => Some(points(&d.value)?.0),
        "font" => Some(points(&d.value[shorthand(&d.value)?..])?.0),
        _ => None,
    });
    let em = |value: &str| {
        let (size, rest) = points(value).map(|(size, rest)| (size / base, rest)).or_else(|| rems(value))?;
        let size = if root { 1.0 } else { size.clamp(0.6, 3.0) };
        Some((format!("{}em", rounded(size)), rest.to_owned()))
    };
    let height = |value: &str| {
        let (size, rest) = points(value)?;
        let ratio = size / own_size.filter(|&s| s > 0.0).unwrap_or(base);
        Some((rounded(ratio.clamp(1.0, 3.0)), rest.to_owned()))
    };
    if root {
        list.retain(|d| d.name != "font-size");
    }
    for d in list {
        match d.name.as_str() {
            "font-size" => {
                if let Some((size, rest)) = em(&d.value) {
                    d.value = size + &rest;
                }
            }
            "line-height" => {
                if let Some((ratio, rest)) = height(&d.value) {
                    d.value = ratio + &rest;
                }
            }
            "font" => {
                let Some(at) = shorthand(&d.value) else { continue };
                let Some((size, rest)) = em(&d.value[at..]) else { continue };
                let rest = match rest.strip_prefix('/').and_then(height) {
                    Some((ratio, rest)) => format!("/{ratio}{rest}"),
                    None => rest,
                };
                d.value = format!("{}{size}{rest}", &d.value[..at]);
            }
            _ => {}
        }
    }
}

/// Collects the absolute font sizes of a stylesheet.
#[derive(Default)]
struct Sizes {
    /// Class (`.name`) or element each size applies to; empty for the root.
    found: Vec<(String, f64)>,
}

impl Editor for Sizes {
    fn declarations(&mut self, selector: &str, list: &mut Vec<Declaration>) {
        let mut sizes =
            list.iter().filter(|d| d.name == "font-size").filter_map(|d| Some(points(&d.value)?.0));
        let Some(size) = sizes.next_back().filter(|&s| s > 0.0 && !selector.starts_with('@')) else { return };
        for part in selector.split(',') {
            let target = part.trim().rsplit([' ', '>', '+', '~']).next().unwrap_or("");
            let target = target.split([':', '[', '#']).next().unwrap_or("");
            let key = match target.rsplit_once('.') {
                Some((_, class)) => format!(".{class}"),
                None if is_root(part) => String::new(),
                None => target.to_ascii_lowercase(),
            };
            self.found.push((key, size));
        }
    }
}

/// The font size most of the text has, in points.
fn base_size(book: &Book) -> f64 {
    let mut sizes = Sizes::default();
    for resource in book.resources.iter().filter(|r| r.is_stylesheet()) {
        css::edit(&String::from_utf8_lossy(&resource.data), &mut sizes);
    }
    for style in book.chapters.iter().flat_map(|c| &c.styles) {
        if let Style::Embedded(css) = style {
            css::edit(css, &mut sizes);
        }
    }
    let (root, sizes): (Vec<_>, Vec<_>) = sizes.found.into_iter().partition(|s| s.0.is_empty());
    let root = root.last().map_or(USUAL_SIZE, |r| r.1);
    if sizes.is_empty() {
        return root;
    }
    let count = |chapter: &Chapter| text_by_target(chapter);
    let merge = |mut a: FxHashMap<String, usize>, b: FxHashMap<String, usize>| {
        b.into_iter().for_each(|(key, count)| *a.entry(key).or_default() += count);
        a
    };
    let text = book.chapters.par_iter().map(count).reduce(FxHashMap::default, merge);
    let mut weights: Vec<(f64, usize)> = Vec::new();
    let mut sized = 0;
    for (target, size) in &sizes {
        let weight = text.get(target).copied().unwrap_or(0);
        sized += weight;
        match weights.iter_mut().find(|w| w.0 == *size) {
            Some(entry) => entry.1 += weight,
            None => weights.push((*size, weight)),
        }
    }
    // Text without a size of its own has that of the root.
    let total = text.get("").copied().unwrap_or(0);
    weights.push((root, total.saturating_sub(sized)));
    weights.into_iter().rev().max_by_key(|w| w.1).map_or(root, |w| w.0)
}

/// Amount of text right inside each element and class, and in all (under "").
fn text_by_target(chapter: &Chapter) -> FxHashMap<String, usize> {
    let doc = &chapter.document;
    // By element and class list: there are far fewer of these than elements.
    let mut counts: FxHashMap<(&str, &str), usize> = FxHashMap::default();
    let mut open = Vec::new();
    for node in doc.nodes() {
        match node {
            Node::Open(element) => open.push(element),
            Node::Close => drop(open.pop()),
            Node::Text(text) => {
                let Some(parent) = open.last() else { continue };
                let classes = doc.attribute(parent, "class").unwrap_or("");
                *counts.entry((doc.name(parent), classes)).or_default() += doc.text(text).trim().len();
            }
            Node::Removed => {}
        }
    }
    let mut out: FxHashMap<String, usize> = FxHashMap::default();
    for ((name, classes), count) in counts {
        let targets = classes.split_whitespace().map(|class| format!(".{class}"));
        for target in targets.chain([name.to_owned(), String::new()]) {
            *out.entry(target).or_default() += count;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized(selector: &str, css: &str) -> String {
        struct Run<'a>(&'a str);
        impl Editor for Run<'_> {
            fn declarations(&mut self, _: &str, list: &mut Vec<Declaration>) {
                relative_sizes(list, 10.0, is_root(self.0));
            }
        }
        css::edit_inline(css, &mut Run(selector))
    }

    #[test]
    fn makes_sizes_relative() {
        assert_eq!(sized("p", "font-size: 15pt; line-height: 18pt"), "font-size: 1.5em; line-height: 1.2");
        assert_eq!(sized("p", "font: italic 20px/30px Times 2"), "font: italic 1.5em/1.5 Times 2");
        assert_eq!(sized("p", "font-size: 8pt !important"), "font-size: 0.8em !important");
        assert_eq!(sized("p", "font-size: 1.2rem; line-height: 1.4"), "font-size: 1.2em; line-height: 1.4");
        assert_eq!(sized("p", "font-size: 90%; font: inherit"), "font-size: 90%; font: inherit");
        assert_eq!(sized("body.x, html", "font-size: 9pt; color: red"), "color: red");
        assert_eq!(sized("p", "font-size: é; font: 1é"), "font-size: é; font: 1é");
    }
}
