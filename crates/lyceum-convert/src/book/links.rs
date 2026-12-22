//! Connects the files of a book, and repairs or drops what leads nowhere.
use super::{Book, Chapter, Document, Element, Namespace, Node, Resource, Style, TocEntry};
use crate::css::{self, Declaration};
use crate::markup::clean_id;
use crate::report::Warning;
use crate::util::path;
use crate::util::text::collapse;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

/// Where a path leads, found whatever its case.
struct Index<'a> {
    files: FxHashMap<String, File<'a>>,
    ids: Vec<FxHashSet<&'a str>>,
}

#[derive(Clone, Copy)]
enum File<'a> {
    Chapter(usize, &'a str),
    Resource(&'a str),
}

impl<'a> Index<'a> {
    fn new(chapters: &'a [Chapter], resources: &'a [Resource]) -> Self {
        let mut files = FxHashMap::default();
        for resource in resources {
            files.insert(resource.path.to_lowercase(), File::Resource(&resource.path));
        }
        for (i, chapter) in chapters.iter().enumerate() {
            files.insert(chapter.path.to_lowercase(), File::Chapter(i, &chapter.path));
        }
        let ids = chapters.par_iter().map(|c| ids(&c.document).collect()).collect();
        Index { files, ids }
    }

    fn file(&self, from: &str, href: &str) -> Option<(File<'a>, String)> {
        let (path, fragment) = path::resolve(from, href.trim());
        Some((*self.files.get(&path.to_lowercase())?, fragment))
    }

    /// Canonical reference to a place in a chapter, and the chapter's number.
    fn place(&self, from: &str, href: &str) -> Option<(usize, String)> {
        let (File::Chapter(index, path), fragment) = self.file(from, href)? else { return None };
        let id = clean_id(&fragment);
        Some((
            index,
            if self.ids[index].contains(&*id) { format!("/{path}#{id}") } else { format!("/{path}") },
        ))
    }

    fn resource(&self, from: &str, href: &str) -> Option<&'a str> {
        match self.file(from, href)?.0 {
            File::Resource(path) => Some(path),
            File::Chapter(..) => None,
        }
    }
}

fn ids(doc: &Document) -> impl Iterator<Item = &str> {
    doc.nodes().iter().filter_map(|node| match node {
        Node::Open(element) => doc.attribute(element, "id"),
        _ => None,
    })
}

enum Edit {
    Value { attribute: usize, value: String },
    Drop { node: usize, attribute: &'static str },
    Replace { node: usize, text: String },
}

/// What one chapter needs, found without changing it.
#[derive(Default)]
struct Plan {
    edits: Vec<Edit>,
    reached: FxHashSet<usize>,
    broken_links: usize,
    missing_media: usize,
}

struct Planner<'a> {
    index: &'a Index<'a>,
    chapter: &'a Chapter,
    plan: Plan,
}

/// Links that mean something outside the book.
fn is_web_link(href: &str) -> bool {
    path::scheme(href).is_some_and(|scheme| {
        let scheme = scheme.to_ascii_lowercase();
        !matches!(scheme.as_str(), "javascript" | "vbscript" | "file" | "data" | "blob" | "about" | "kindle")
    })
}

impl Planner<'_> {
    fn run(mut self) -> Plan {
        let doc = &self.chapter.document;
        let mut seen = FxHashSet::default();
        for (node, item) in doc.nodes().iter().enumerate() {
            let Node::Open(element) = item else { continue };
            if element.attribute_count == 0 {
                continue;
            }
            for attribute in Document::attribute_range(element) {
                let span = doc.attributes[attribute];
                let value = doc.get(span.value);
                match doc.get(span.name) {
                    "id" if !seen.insert(value) => self.plan.edits.push(Edit::Drop { node, attribute: "id" }),
                    "href" => self.reference(node, element, attribute, "href", value),
                    "xlink:href" => self.reference(node, element, attribute, "xlink:href", value),
                    "src" => self.media(node, element, attribute, "src", value),
                    "poster" => match self.index.resource(&self.chapter.path, value) {
                        Some(path) => self.set(attribute, format!("/{path}")),
                        None => self.plan.edits.push(Edit::Drop { node, attribute: "poster" }),
                    },
                    "style" if value.contains("url(") => {
                        let mut editor =
                            Repair { index: self.index, path: &self.chapter.path, broken: false };
                        let value = css::edit_inline(value, &mut editor);
                        if editor.broken {
                            self.set(attribute, value);
                        }
                    }
                    _ => {}
                }
            }
        }
        self.plan
    }

    fn set(&mut self, attribute: usize, value: String) {
        self.plan.edits.push(Edit::Value { attribute, value });
    }

    fn reference(
        &mut self,
        node: usize,
        element: &Element,
        attribute: usize,
        name: &'static str,
        value: &str,
    ) {
        let tag = self.chapter.document.name(element);
        if !matches!(tag, "a" | "area") {
            let local = element.namespace != Namespace::Html && value.starts_with('#');
            if !local {
                self.media(node, element, attribute, name, value);
            }
            return;
        }
        if is_web_link(value) {
            if value.contains(char::is_whitespace) {
                self.set(attribute, value.split_whitespace().collect::<Vec<_>>().join("%20"));
            }
            return;
        }
        let place = Some(value).filter(|v| path::scheme(v).is_none());
        match place.and_then(|href| self.index.place(&self.chapter.path, href)) {
            Some((chapter, href)) => {
                self.plan.reached.insert(chapter);
                self.set(attribute, href);
            }
            None => {
                self.plan.broken_links += !value.trim().is_empty() as usize;
                self.plan.edits.push(Edit::Drop { node, attribute: name });
            }
        }
    }

    fn media(&mut self, node: usize, element: &Element, attribute: usize, name: &'static str, value: &str) {
        let doc = &self.chapter.document;
        if value.trim_start().get(..11).is_some_and(|v| v.eq_ignore_ascii_case("data:image/")) {
            return;
        }
        if path::scheme(value).is_none() {
            if let Some(path) = self.index.resource(&self.chapter.path, value) {
                let fragment = value.split_once('#').filter(|_| element.namespace == Namespace::Svg);
                let fragment = fragment.map_or(String::new(), |f| format!("#{}", f.1));
                return self.set(attribute, format!("/{path}{fragment}"));
            }
        }
        self.plan.missing_media += 1;
        let tag = doc.name(element);
        self.plan.edits.push(match tag {
            // These may hold other sources, and text to show instead.
            "audio" | "video" => Edit::Drop { node, attribute: name },
            _ => Edit::Replace { node, text: doc.attribute(element, "alt").unwrap_or("").to_owned() },
        });
    }
}

/// Drops the `url(...)` and `@import` of a stylesheet that lead nowhere.
struct Repair<'a> {
    index: &'a Index<'a>,
    path: &'a str,
    broken: bool,
}

impl Repair<'_> {
    fn url(&mut self, href: &str) -> Option<String> {
        if path::scheme(href).is_some_and(|s| s.eq_ignore_ascii_case("data")) || href.starts_with('#') {
            return Some(href.to_owned());
        }
        let found = Some(href).filter(|h| path::scheme(h).is_none());
        let found = found.and_then(|href| self.index.resource(self.path, href));
        let fixed = found.map(|target| path::relative(self.path, target));
        // "./a.png" and "a.png" are both fine; only a changed name is a repair.
        self.broken |=
            fixed.as_ref().is_none_or(|f| path::resolve(self.path, f) != path::resolve(self.path, href));
        fixed
    }
}

impl css::Editor for Repair<'_> {
    fn statement(&mut self, name: &str, prelude: &str) -> Option<String> {
        if name != "import" {
            return Some(format!("@{name} {prelude};"));
        }
        let href = css::import_href(prelude)?;
        let fixed = self.url(href)?;
        Some(format!("@import {};", prelude.replacen(href, &fixed, 1)))
    }

    fn declarations(&mut self, _: &str, list: &mut Vec<Declaration>) {
        list.retain_mut(|d| css::replace_urls(d, |href| self.url(href)));
    }
}

impl Book {
    /// Resolves every reference, as the model promises. Until now they are as
    /// the source wrote them, relative to their own file; `toc` and `pages`
    /// hold `/path#id`. Chapters in `optional` stay only if something links to
    /// them.
    pub(crate) fn link(&mut self, optional: &FxHashSet<String>, warnings: &mut Vec<Warning>) {
        let index = Index::new(&self.chapters, &self.resources);
        let plans: Vec<Plan> = self
            .chapters
            .par_iter()
            .map(|chapter| Planner { index: &index, chapter, plan: Plan::default() }.run())
            .collect();
        let mut reached: FxHashSet<usize> = plans.iter().flat_map(|p| p.reached.iter().copied()).collect();

        let mut broken = plans.iter().map(|p| p.broken_links).sum::<usize>();
        let place = |href: &str| index.place("", href);
        let toc = link_toc(std::mem::take(&mut self.toc), &place, &mut reached, &mut broken);
        self.start = self.start.take().and_then(|start| place(&start)).map(|(_, href)| href);
        self.pages.retain_mut(|page| match place(&page.href) {
            Some((_, href)) => {
                page.href = href;
                true
            }
            None => false,
        });

        let sheets: Vec<Option<String>> =
            self.resources.par_iter().map(|r| repair_sheet(r, &index)).collect();
        let styles: Vec<Vec<Option<String>>> =
            self.chapters.iter().map(|c| chapter_styles(c, &index, warnings)).collect();
        drop(index);

        for (resource, css) in self.resources.iter_mut().zip(sheets) {
            if let Some(css) = css {
                resource.data = css.into();
            }
        }
        for (chapter, fixed) in self.chapters.iter_mut().zip(styles) {
            let mut fixed = fixed.into_iter();
            chapter.styles.retain_mut(|style| match (style, fixed.next().flatten()) {
                (Style::File(path), Some(found)) => {
                    *path = found;
                    true
                }
                (Style::Embedded(css), Some(found)) => {
                    *css = found;
                    true
                }
                (_, None) => false,
            });
        }
        let missing = plans.iter().map(|p| p.missing_media).sum::<usize>();
        self.chapters
            .par_iter_mut()
            .zip(plans)
            .for_each(|(chapter, plan)| apply(&mut chapter.document, plan.edits));
        self.toc = toc;
        self.name_chapters();

        let mut number = 0;
        self.chapters.retain_mut(|chapter| {
            let linked = reached.contains(&number);
            number += 1;
            // Readers cannot get to a page off the main order that nothing links to.
            let keep = linked || !optional.contains(&chapter.path);
            chapter.auxiliary &= linked;
            keep
        });
        if broken > 0 {
            warnings.push(Warning::BrokenLinks { count: broken });
        }
        if missing > 0 {
            warnings.push(Warning::MissingMedia { count: missing });
        }
    }

    /// Chapters take their title from the contents, and the contents, when the
    /// book has none, from the chapters.
    fn name_chapters(&mut self) {
        let mut listed: FxHashMap<&str, &str> = FxHashMap::default();
        for entry in &self.toc {
            let path = super::split_reference(&entry.href).map_or("", |r| r.0);
            listed.entry(path).or_insert(&entry.title);
        }
        let book_title = &self.metadata.title;
        let mut own_titles = Vec::with_capacity(self.chapters.len());
        for chapter in &mut self.chapters {
            let heading = first_heading(&chapter.document);
            let head = Some(std::mem::take(&mut chapter.title)).filter(|t| !t.is_empty() && t != book_title);
            let own = listed.get(chapter.path.as_str()).map(|t| (*t).to_owned()).or(heading).or(head);
            chapter.title = own.clone().unwrap_or_else(|| book_title.clone());
            own_titles.push(own);
        }
        if self.toc.is_empty() {
            let entry = |chapter: &Chapter, title: &str| TocEntry {
                title: title.to_owned(),
                href: format!("/{}", chapter.path),
                level: 1,
            };
            let named = self.chapters.iter().zip(&own_titles).filter(|(c, _)| !c.auxiliary);
            self.toc = named.filter_map(|(c, title)| Some(entry(c, title.as_ref()?))).collect();
            if self.toc.is_empty() {
                self.toc = self.chapters.first().map(|c| entry(c, book_title)).into_iter().collect();
            }
        }
    }
}

fn first_heading(doc: &Document) -> Option<String> {
    let is_heading = |e: &Element| matches!(doc.name(e).as_bytes(), [b'h', b'1'..=b'6']);
    let mut headings = doc.descendants(doc.body()).filter(|(_, e)| is_heading(e));
    headings.find_map(|(i, _)| Some(collapse(&doc.text_content(i))).filter(|t| !t.is_empty()))
}

/// Entries that only group others take the place of the first one they hold.
fn link_toc(
    source: Vec<TocEntry>,
    place: &dyn Fn(&str) -> Option<(usize, String)>,
    reached: &mut FxHashSet<usize>,
    broken: &mut usize,
) -> Vec<TocEntry> {
    let places: Vec<Option<(usize, String)>> = source.iter().map(|e| place(&e.href)).collect();
    let mut toc: Vec<TocEntry> = Vec::with_capacity(source.len());
    // Source levels of the entries around this one.
    let mut open: Vec<usize> = Vec::new();
    for (i, entry) in source.iter().enumerate() {
        let inner = (i + 1..source.len()).take_while(|&j| source[j].level > entry.level);
        let Some((chapter, href)) =
            places[i].clone().or_else(|| inner.filter_map(|j| places[j].clone()).next())
        else {
            *broken += 1;
            continue;
        };
        while open.last().is_some_and(|&level| level >= entry.level) {
            open.pop();
        }
        open.push(entry.level);
        reached.insert(chapter);
        toc.push(TocEntry { title: entry.title.clone(), href, level: open.len() });
    }
    toc
}

/// Canonical styles of a chapter; `None` for those to drop.
fn chapter_styles(chapter: &Chapter, index: &Index, warnings: &mut Vec<Warning>) -> Vec<Option<String>> {
    let fix = |style: &Style| match style {
        Style::File(href) => {
            let found = index.resource(&chapter.path, href).map(str::to_owned);
            if found.is_none() {
                let missing = Warning::MissingFile { path: path::resolve(&chapter.path, href).0 };
                if !warnings.contains(&missing) {
                    warnings.push(missing);
                }
            }
            found
        }
        Style::Embedded(css) if css.trim().is_empty() => None,
        Style::Embedded(css) => {
            let mut editor = Repair { index, path: &chapter.path, broken: false };
            let fixed = css::edit(css, &mut editor);
            Some(if editor.broken { fixed } else { css.clone() })
        }
    };
    chapter.styles.iter().map(fix).collect()
}

/// The stylesheet without its broken references, if it has any.
fn repair_sheet(resource: &Resource, index: &Index) -> Option<String> {
    if !resource.is_stylesheet() {
        return None;
    }
    let css = resource.data.text();
    let mut editor = Repair { index, path: &resource.path, broken: false };
    let fixed = css::edit(&css, &mut editor);
    (editor.broken || !css::is_closed(&css)).then_some(fixed)
}

fn apply(doc: &mut Document, edits: Vec<Edit>) {
    // Dropping an attribute moves those after it, so values go first.
    let (values, others): (Vec<Edit>, Vec<Edit>) =
        edits.into_iter().partition(|e| matches!(e, Edit::Value { .. }));
    for edit in values.into_iter().chain(others) {
        match edit {
            Edit::Value { attribute, value } => doc.set_value(attribute, &value),
            Edit::Drop { node, attribute } => doc.remove_attribute(node, attribute),
            Edit::Replace { node, text } => doc.replace(node, &text),
        }
    }
}
