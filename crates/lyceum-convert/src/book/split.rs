//! Chapters cut where a reader expects them, and contents found in the titles.
//!
//! Runs on a linked book, where every reference to a chapter is `/path#id`, so
//! moving a part of a chapter to a file of its own only changes the paths of
//! the references to the ids it holds.
use super::{Book, Chapter, Document, Element, Node, TocEntry};
use crate::layout::style::{Matcher, Places};
use crate::markup::{parse_content, write_nodes, Output, Rewrite};
use crate::util::text::collapse;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

/// Readers and devices slow down on longer files; some refuse them.
pub const LARGEST_CHAPTER: usize = 260 * 1024;

/// Where a book's own contents come from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Contents {
    /// The book has a list of its own: keep it.
    Own,
    /// No list, or only the chapters: find one in the titles.
    FromTitles,
}

/// Which elements are titles, and before which a new chapter starts. By
/// default the titles are `h1` to `h3`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Titles {
    /// Selectors of levels 1, 2 and 3.
    pub(crate) levels: [Option<Matcher>; 3],
    pub(crate) breaks: Option<Matcher>,
}

impl Titles {
    /// `None` when a selector cannot be read.
    pub fn set_level(&mut self, level: usize, selectors: &str) -> Option<()> {
        *self.levels.get_mut(level.checked_sub(1)?)? = Some(Matcher::parse(selectors)?);
        Some(())
    }

    pub fn set_breaks(&mut self, selectors: &str) -> Option<()> {
        self.breaks = Some(Matcher::parse(selectors)?);
        Some(())
    }

    fn is_custom(&self) -> bool {
        self.levels.iter().any(Option::is_some)
    }
}

/// Titles in one chapter.
struct Finder<'a> {
    titles: &'a Titles,
    places: Option<Places>,
}

impl<'a> Finder<'a> {
    fn new(titles: &'a Titles, doc: &Document) -> Self {
        let custom = titles.is_custom() || titles.breaks.is_some();
        Finder { titles, places: custom.then(|| Matcher::places(doc)) }
    }

    fn level(&self, doc: &Document, index: usize, element: &Element) -> Option<usize> {
        match &self.places {
            Some(places) if self.titles.is_custom() => {
                let found = self
                    .titles
                    .levels
                    .iter()
                    .position(|m| m.as_ref().is_some_and(|m| m.matches(doc, places, index)));
                found.map(|l| l + 1)
            }
            _ => heading_level(doc, element),
        }
    }

    fn breaks(&self, doc: &Document, index: usize) -> bool {
        match (&self.titles.breaks, &self.places) {
            (Some(breaks), Some(places)) => breaks.matches(doc, places, index),
            _ => false,
        }
    }
}

/// A chapter, cut in parts.
struct Plan {
    /// Ranges of the top-level elements of each part, in node indexes.
    parts: Vec<std::ops::Range<usize>>,
    /// The element that holds them: the body, or a lone wrapper inside it.
    holder: usize,
    /// Ids given to titles that had none.
    new_ids: FxHashMap<usize, String>,
}

impl Book {
    /// Cuts chapters larger than `largest` bytes, or holding many chapters of
    /// their own, before their titles; and finds the contents in the titles when
    /// asked to.
    pub(crate) fn restructure(&mut self, largest: usize, contents: Contents) {
        self.restructure_by(largest, contents, &Titles::default());
    }

    /// As [`Book::restructure`], with titles and breaks the reader chose.
    pub(crate) fn restructure_by(&mut self, largest: usize, contents: Contents, titles: &Titles) {
        if self.metadata.fixed_layout {
            return;
        }
        let wanted_titles = contents == Contents::FromTitles || titles.is_custom();
        let plans: Vec<Option<Plan>> =
            self.chapters.par_iter().map(|chapter| plan(chapter, largest, wanted_titles, titles)).collect();
        if plans.iter().all(Option::is_none) {
            return;
        }

        // New path of every id that moves, by old path.
        let mut moved: FxHashMap<String, FxHashMap<String, String>> = FxHashMap::default();
        let mut paths: Vec<Vec<String>> = Vec::with_capacity(plans.len());
        let mut taken: FxHashSet<String> = self
            .chapters
            .iter()
            .map(|c| c.path.to_lowercase())
            .chain(self.resources.iter().map(|r| r.path.to_lowercase()))
            .collect();
        for (chapter, plan) in self.chapters.iter().zip(&plans) {
            let Some(plan) = plan else {
                paths.push(vec![chapter.path.clone()]);
                continue;
            };
            let mut names = vec![chapter.path.clone()];
            let (stem, extension) = chapter.path.rsplit_once('.').unwrap_or((&chapter.path, "xhtml"));
            for n in 1..plan.parts.len() {
                let name = (0..)
                    .map(|k| {
                        if k == 0 {
                            format!("{stem}-{n}.{extension}")
                        } else {
                            format!("{stem}-{n}-{k}.{extension}")
                        }
                    })
                    .find(|p| !taken.contains(&p.to_lowercase()))
                    .unwrap_or_default();
                taken.insert(name.to_lowercase());
                names.push(name);
            }
            let doc = &chapter.document;
            let ids = moved.entry(chapter.path.clone()).or_default();
            for (part, range) in plan.parts.iter().enumerate().skip(1) {
                for index in range.clone() {
                    let Some(element) = doc.element(index) else { continue };
                    let id =
                        doc.attribute(element, "id").or_else(|| plan.new_ids.get(&index).map(String::as_str));
                    if let Some(id) = id {
                        ids.insert(id.to_owned(), names[part].clone());
                    }
                }
            }
            paths.push(names);
        }

        let mover = Mover { moved: &moved };
        let written: Vec<Option<Vec<Chapter>>> = self
            .chapters
            .par_iter()
            .zip(plans.par_iter())
            .zip(paths.par_iter())
            .map(|((chapter, plan), names)| match plan {
                Some(plan) => Some(cut(chapter, plan, names, &mover)),
                None if mover.touches(&chapter.document) => Some(vec![rewrite_whole(chapter, &mover)]),
                None => None,
            })
            .collect();
        let mut chapters = Vec::with_capacity(self.chapters.len());
        for (chapter, parts) in std::mem::take(&mut self.chapters).into_iter().zip(written) {
            match parts {
                Some(parts) => chapters.extend(parts),
                None => chapters.push(chapter),
            }
        }
        self.chapters = chapters;
        for entry in &mut self.toc {
            entry.href = mover.place(&entry.href);
        }
        for page in &mut self.pages {
            page.href = mover.place(&page.href);
        }
        if let Some(start) = &mut self.start {
            *start = mover.place(start);
        }
        if wanted_titles {
            self.contents_from_titles(titles);
        }
    }

    /// Contents made of the titles of the chapters, `h1` to `h3`, when there
    /// are more of those than entries in the contents.
    fn contents_from_titles(&mut self, titles: &Titles) {
        let mut entries: Vec<(usize, String, String)> = Vec::new();
        for chapter in self.chapters.iter().filter(|c| !c.auxiliary) {
            let doc = &chapter.document;
            let finder = Finder::new(titles, doc);
            for (index, element) in doc.descendants(doc.body()) {
                let Some(level) = finder.level(doc, index, element) else { continue };
                let Some(id) = heading_id(doc, index) else { continue };
                let title = collapse(&doc.text_content(index));
                if !title.is_empty() {
                    entries.push((level, title, format!("/{}#{id}", chapter.path)));
                }
            }
        }
        // Titles the reader named replace the book's own list.
        if entries.is_empty() || (entries.len() <= self.toc.len() && !titles.is_custom()) {
            return;
        }
        // The highest level used is the top, and none skips one below it.
        let top = entries.iter().map(|e| e.0).min().unwrap_or(1);
        let mut previous = 0;
        self.toc = entries
            .into_iter()
            .map(|(level, title, href)| {
                let level = (level + 1 - top).min(previous + 1).max(1);
                previous = level;
                TocEntry { title, href, level }
            })
            .collect();
    }
}

/// The id that leads to a title: its own, one inside it (`<h2><a
/// id="ch1"/>`), or its parent's when it opens the parent.
fn heading_id(doc: &Document, index: usize) -> Option<&str> {
    let element = doc.element(index)?;
    if let Some(id) = doc.attribute(element, "id") {
        return Some(id);
    }
    if let Some(id) = doc.descendants(index).find_map(|(_, e)| doc.attribute(e, "id")) {
        return Some(id);
    }
    // The nearest open element before it is its parent, if nothing but
    // space lies between them.
    let mut at = index;
    while at > 0 {
        at -= 1;
        match &doc.nodes()[at] {
            Node::Open(parent) => return doc.attribute(parent, "id"),
            Node::Text(text) if doc.text(text).trim().is_empty() => {}
            Node::Removed => {}
            _ => return None,
        }
    }
    None
}

fn heading_level(doc: &Document, element: &Element) -> Option<usize> {
    match doc.name(element) {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        _ => None,
    }
}

/// Where to cut a chapter; `None` to leave it whole.
fn plan(chapter: &Chapter, largest: usize, wanted_titles: bool, titles: &Titles) -> Option<Plan> {
    // Pages off the reading order must each be linked to: they stay whole.
    if chapter.viewport.is_some() || chapter.auxiliary {
        return None;
    }
    let doc = &chapter.document;
    let finder = Finder::new(titles, doc);
    let mut holder = doc.body();
    // A body that wraps everything in one element: cut inside it.
    loop {
        let mut children = doc.children(holder);
        match (children.next(), children.next()) {
            (Some((only, element)), None)
                if matches!(doc.name(element), "div" | "section" | "article" | "main") =>
            {
                if has_text_outside_elements(doc, holder) {
                    break;
                }
                holder = only;
            }
            _ => break,
        }
    }
    let top: Vec<(usize, &Element)> = doc.children(holder).collect();
    let size = |from: usize, to: usize| -> usize {
        doc.nodes()[from..to]
            .iter()
            .map(|n| match n {
                Node::Text(t) => doc.text(t).len(),
                Node::Open(_) => 24,
                _ => 0,
            })
            .sum()
    };
    let whole = top.first().map_or(0, |f| size(f.0, top.last().map_or(f.0, |l| l.1.close as usize + 1)));

    // Titles that open a new chapter: the highest level that appears twice.
    let levels: Vec<Option<usize>> = top.iter().map(|(i, e)| opening_level(doc, &finder, *i, e)).collect();
    let cut_level = (1..=3).find(|l| levels.iter().filter(|x| **x == Some(*l)).count() >= 2);
    let by_titles = cut_level.is_some() && (whole > largest / 4 || wanted_titles);

    let mut starts = vec![0];
    let mut running = 0;
    for (k, (index, element)) in top.iter().enumerate() {
        let here = size(*index, element.close as usize + 1);
        let title = (by_titles && k > 0 && levels[k].is_some_and(|l| Some(l) <= cut_level))
            || (k > 0 && finder.breaks(doc, *index));
        let full = running > 0 && running + here > largest;
        if title || full {
            starts.push(k);
            running = 0;
        }
        running += here;
    }
    let mut new_ids = FxHashMap::default();
    if wanted_titles {
        let ids: FxHashSet<&str> = doc.descendants(0).filter_map(|(_, e)| doc.attribute(e, "id")).collect();
        let mut n = 0;
        for (index, element) in doc.descendants(holder) {
            if finder.level(doc, index, element).is_some() && doc.attribute(element, "id").is_none() {
                let id = loop {
                    n += 1;
                    let id = format!("title-{n}");
                    if !ids.contains(id.as_str()) {
                        break id;
                    }
                };
                new_ids.insert(index, id);
            }
        }
    }
    if starts.len() < 2 && new_ids.is_empty() {
        return None;
    }
    let first = top.first()?.0;
    let end = doc.element(holder).map_or(first, |h| h.close as usize);
    let mut parts = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let from = if n == 0 { holder + 1 } else { top[start].0 };
        let to = starts.get(n + 1).map_or(end, |&next| top[next].0);
        parts.push(from..to);
    }
    Some(Plan { parts, holder, new_ids })
}

/// The level of the title that opens this element: a heading, or a section
/// whose first element is one.
fn opening_level(doc: &Document, finder: &Finder, index: usize, element: &Element) -> Option<usize> {
    finder.level(doc, index, element).or_else(|| {
        if !matches!(doc.name(element), "section" | "div" | "header") {
            return None;
        }
        let (child, first) = doc.children(index).next()?;
        opening_level(doc, finder, child, first)
    })
}

fn has_text_outside_elements(doc: &Document, parent: usize) -> bool {
    let end = doc.element(parent).map_or(parent, |e| e.close as usize);
    let mut at = parent + 1;
    while at < end {
        match &doc.nodes()[at] {
            Node::Text(t) if !doc.text(t).trim().is_empty() => return true,
            Node::Open(e) => at = e.close as usize,
            _ => {}
        }
        at += 1;
    }
    false
}

/// Changes the paths of references to ids that moved.
struct Mover<'a> {
    moved: &'a FxHashMap<String, FxHashMap<String, String>>,
}

impl Mover<'_> {
    /// Whether the document links to an id that moved.
    fn touches(&self, doc: &Document) -> bool {
        doc.attributes.iter().any(|a| {
            let value = doc.get(a.value);
            value.starts_with('/') && self.place(value) != value
        })
    }

    fn place(&self, href: &str) -> String {
        let Some((path, id)) = super::split_reference(href) else { return href.to_owned() };
        match self.moved.get(path).and_then(|ids| ids.get(id)) {
            Some(new) => format!("/{new}#{id}"),
            None => href.to_owned(),
        }
    }
}

struct Writer<'a, 'm> {
    mover: &'a Mover<'m>,
    new_ids: Option<&'a FxHashMap<usize, String>>,
    current: usize,
}

impl<'d> Rewrite<'d> for Writer<'_, '_> {
    fn element(&mut self, index: usize, _out: &mut Output) -> crate::markup::Step {
        self.current = index;
        crate::markup::Step::Write
    }

    fn attribute(&mut self, _element: &'d str, name: &'d str, value: &'d str, out: &mut Output) {
        if value.starts_with('/') && matches!(name, "href" | "src" | "xlink:href") {
            out.attribute(name, &self.mover.place(value));
        } else {
            out.attribute(name, value);
        }
    }

    fn tag_end(&mut self, _element: &'d Element, _start: usize, out: &mut Output) {
        if let Some(id) = self.new_ids.and_then(|ids| ids.get(&self.current)) {
            out.attribute("id", id);
        }
    }
}

/// The opening tag of an element, as written; with its id only if asked, as
/// an id can be in one part only.
fn open_tag(doc: &Document, index: usize, with_id: bool) -> String {
    let Some(element) = doc.element(index) else { return String::new() };
    let mut out = Output::default();
    out.raw("<");
    out.raw(doc.name(element));
    for (name, value) in doc.attributes(element) {
        if with_id || name != "id" {
            out.attribute(name, value);
        }
    }
    out.raw(">");
    String::from_utf8(out.bytes).unwrap_or_default()
}

fn document(doc: &Document, holder: usize, inner: &[u8], first: bool) -> String {
    let body = doc.body();
    // Every element from the body down to the holder, opened again around the part.
    let mut chain = Vec::new();
    let mut at = holder;
    while at != body && at != 0 {
        chain.push(at);
        at = parent_of(doc, at);
    }
    chain.reverse();
    let mut source = String::from(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"",
    );
    if let Some(html) = doc.element(0) {
        for (name, value) in doc.attributes(html) {
            if matches!(name, "lang" | "xml:lang" | "dir") {
                let mut out = Output::default();
                out.attribute(name, value);
                source.push_str(&String::from_utf8_lossy(&out.bytes));
            }
        }
    }
    source.push_str("><head><title></title></head>");
    source.push_str(&open_tag(doc, body, first));
    for &element in &chain {
        source.push_str(&open_tag(doc, element, first));
    }
    source.push_str(&String::from_utf8_lossy(inner));
    for &element in chain.iter().rev() {
        source.push_str("</");
        source.push_str(doc.element(element).map_or("div", |e| doc.name(e)));
        source.push('>');
    }
    source.push_str("</body></html>");
    source
}

fn parent_of(doc: &Document, index: usize) -> usize {
    (0..index).rev().find(|&i| doc.element(i).is_some_and(|e| e.close as usize > index)).unwrap_or(0)
}

fn cut(chapter: &Chapter, plan: &Plan, names: &[String], mover: &Mover) -> Vec<Chapter> {
    let doc = &chapter.document;
    let mut parts = Vec::with_capacity(plan.parts.len());
    for (n, range) in plan.parts.iter().enumerate() {
        let mut out = Output::default();
        let mut writer = Writer { mover, new_ids: Some(&plan.new_ids), current: 0 };
        write_nodes(doc, range.clone(), &mut out, &mut writer);
        let source = document(doc, plan.holder, &out.bytes, n == 0);
        let Some(content) = parse_content(source) else { continue };
        parts.push(Chapter {
            path: names[n].clone(),
            title: if n == 0 { chapter.title.clone() } else { String::new() },
            auxiliary: chapter.auxiliary,
            viewport: None,
            layout: if n == 0 { chapter.layout.clone() } else { Vec::new() },
            styles: chapter.styles.clone(),
            document: content.document,
        });
    }
    parts
}

/// A chapter left whole, with its links to moved ids changed.
fn rewrite_whole(chapter: &Chapter, mover: &Mover) -> Chapter {
    let doc = &chapter.document;
    let body = doc.body();
    let end = doc.element(body).map_or(body, |b| b.close as usize);
    let mut out = Output::default();
    write_nodes(doc, body + 1..end, &mut out, &mut Writer { mover, new_ids: None, current: 0 });
    let document = parse_content(self::document(doc, body, &out.bytes, true)).map(|c| c.document);
    Chapter {
        path: chapter.path.clone(),
        title: chapter.title.clone(),
        auxiliary: chapter.auxiliary,
        viewport: chapter.viewport.clone(),
        layout: chapter.layout.clone(),
        styles: chapter.styles.clone(),
        document: document.unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Style;

    fn chapter(path: &str, body: &str) -> Chapter {
        let source = format!("<html xmlns=\"http://www.w3.org/1999/xhtml\" lang=\"en\"><head><title>t</title></head><body class=\"b\">{body}</body></html>");
        Chapter {
            path: path.into(),
            title: "t".into(),
            auxiliary: false,
            viewport: None,
            layout: Vec::new(),
            styles: vec![Style::Embedded("p{}".into())],
            document: parse_content(source).unwrap().document,
        }
    }

    fn body_of(chapter: &Chapter) -> String {
        let doc = &chapter.document;
        let mut out = Output::default();
        let body = doc.body();
        write_nodes(
            doc,
            body + 1..doc.element(body).unwrap().close as usize,
            &mut out,
            &mut crate::markup::Plain,
        );
        String::from_utf8(out.bytes).unwrap()
    }

    #[test]
    fn cuts_at_titles_and_moves_links() {
        let one = chapter(
            "a.xhtml",
            "<div><h2>One</h2><p id=\"x\">a</p><h2>Two</h2><p id=\"y\">b</p><h2>Three</h2><p>c</p></div>",
        );
        let other = chapter("b.xhtml", "<p><a href=\"/a.xhtml#y\">to y</a></p>");
        let mut book = Book { chapters: vec![one, other], ..Book::default() };
        book.toc = vec![TocEntry { title: "A".into(), href: "/a.xhtml".into(), level: 1 }];
        book.restructure(LARGEST_CHAPTER, Contents::FromTitles);
        let paths: Vec<&str> = book.chapters.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["a.xhtml", "a-1.xhtml", "a-2.xhtml", "b.xhtml"]);
        assert_eq!(body_of(&book.chapters[1]), "<div><h2 id=\"title-2\">Two</h2><p id=\"y\">b</p></div>");
        assert_eq!(body_of(&book.chapters[3]), "<p><a href=\"/a-1.xhtml#y\">to y</a></p>");
        let toc: Vec<(&str, &str)> = book.toc.iter().map(|e| (e.title.as_str(), e.href.as_str())).collect();
        assert_eq!(
            toc,
            [("One", "/a.xhtml#title-1"), ("Two", "/a-1.xhtml#title-2"), ("Three", "/a-2.xhtml#title-3")]
        );
        let doc = &book.chapters[2].document;
        assert_eq!(doc.attribute(doc.element(doc.body()).unwrap(), "class"), Some("b"));
    }

    #[test]
    fn cuts_long_chapters_between_paragraphs() {
        let text = "<p>words and more words</p>".repeat(100);
        let mut book = Book { chapters: vec![chapter("a.xhtml", &text)], ..Book::default() };
        book.restructure(300, Contents::Own);
        assert!(book.chapters.len() > 5);
        let total: usize = book.chapters.iter().map(|c| body_of(c).matches("<p>").count()).sum();
        assert_eq!(total, 100);
    }

    #[test]
    fn leaves_short_chapters_alone() {
        let mut book = Book { chapters: vec![chapter("a.xhtml", "<h1>A</h1><p>x</p>")], ..Book::default() };
        book.restructure(LARGEST_CHAPTER, Contents::Own);
        assert_eq!(book.chapters.len(), 1);
    }
}
