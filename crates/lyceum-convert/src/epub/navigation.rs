//! Table of contents and printed pages: EPUB 3 navigation documents and NCX.
use super::reference;
use crate::book::{Document, Element, PageMark, TocEntry};
use crate::markup::{parse_content, parse_xml};
use crate::util::text::{collapse, plain};

#[derive(Default)]
pub(super) struct Navigation {
    pub toc: Vec<TocEntry>,
    pub pages: Vec<PageMark>,
    /// Where the text starts, from the landmarks.
    pub start: Option<String>,
}

impl Navigation {
    /// Reads a navigation document.
    pub fn from_xhtml(source: String, path: &str) -> Navigation {
        let Some(content) = parse_content(source) else { return Navigation::default() };
        let doc = &content.document;
        let kind = |e: &Element| {
            doc.attribute(e, "epub:type").or(doc.attribute(e, "type")).unwrap_or("").to_ascii_lowercase()
        };
        let navs: Vec<_> =
            doc.descendants(0).filter(|(_, e)| doc.name(e) == "nav").map(|(i, e)| (i, kind(e))).collect();
        let find = |name: &str| navs.iter().find(|n| n.1.split_whitespace().any(|k| k == name)).map(|n| n.0);
        let list = |nav: usize| doc.descendants(nav).find(|(_, e)| doc.name(e) == "ol").map(|l| l.0);

        let mut reader = Reader { doc, path, navigation: Navigation::default() };
        let untyped = || navs.first().filter(|n| n.1.is_empty()).map(|n| n.0);
        if let Some(list) = find("toc").or_else(untyped).and_then(list) {
            reader.list(list, 1);
        }
        for (i, e) in find("page-list")
            .into_iter()
            .flat_map(|nav| doc.descendants(nav))
            .filter(|(_, e)| doc.name(e) == "a")
        {
            reader.page(collapse(&doc.text_content(i)), doc.attribute(e, "href").unwrap_or(""));
        }
        let start = find("landmarks").into_iter().flat_map(|nav| doc.descendants(nav)).find(|(_, e)| {
            doc.name(e) == "a" && kind(e).split_whitespace().any(|k| k == "bodymatter" || k == "text")
        });
        if let Some(href) = start.and_then(|(_, e)| doc.attribute(e, "href")).filter(|h| !h.is_empty()) {
            reader.navigation.start = Some(reference(path, href));
        }
        reader.navigation
    }

    /// Reads an NCX.
    pub fn from_ncx(source: &str, path: &str) -> Option<Navigation> {
        let doc = &parse_xml(source).ok()?;
        let mut reader = Reader { doc, path, navigation: Navigation::default() };
        if let Some(map) = doc.child(0, "navMap") {
            reader.points(map, 1);
        }
        for (target, e) in doc.child(0, "pageList").into_iter().flat_map(|list| doc.descendants(list)) {
            if doc.name(e) == "pageTarget" {
                let label = reader.label(target);
                let label =
                    if label.is_empty() { doc.attribute(e, "value").unwrap_or("").to_owned() } else { label };
                let source = reader.source(target).to_owned();
                reader.page(label, &source);
            }
        }
        Some(reader.navigation)
    }
}

struct Reader<'a> {
    doc: &'a Document,
    path: &'a str,
    navigation: Navigation,
}

impl Reader<'_> {
    fn entry(&mut self, title: String, href: &str, level: usize) {
        if !title.is_empty() {
            // Without a target, the entry stands for the first one it holds.
            let href = if href.is_empty() { String::new() } else { reference(self.path, href) };
            self.navigation.toc.push(TocEntry { title, href, level });
        }
    }

    fn page(&mut self, label: String, href: &str) {
        if !label.is_empty() && !href.is_empty() {
            self.navigation.pages.push(PageMark { label, href: reference(self.path, href) });
        }
    }

    fn list(&mut self, list: usize, level: usize) {
        let doc = self.doc;
        for (item, _) in doc.children(list).filter(|(_, e)| doc.name(e) == "li") {
            if let Some((i, e)) = doc.children(item).find(|(_, e)| matches!(doc.name(e), "a" | "span")) {
                let text = collapse(&doc.text_content(i));
                let picture =
                    || doc.descendants(i).find_map(|(_, e)| doc.attribute(e, "alt")).unwrap_or("").to_owned();
                let title = if text.is_empty() { picture() } else { text };
                self.entry(title, doc.attribute(e, "href").unwrap_or(""), level);
            }
            for (inner, _) in doc.children(item).filter(|(_, e)| doc.name(e) == "ol") {
                self.list(inner, level + 1);
            }
        }
    }

    fn label(&self, parent: usize) -> String {
        let label = self.doc.child(parent, "navLabel").and_then(|l| self.doc.child(l, "text"));
        label.map_or(String::new(), |t| plain(&self.doc.text_content(t)))
    }

    fn source(&self, parent: usize) -> &str {
        let content = self.doc.child(parent, "content").and_then(|c| self.doc.element(c));
        content.and_then(|e| self.doc.attribute(e, "src")).unwrap_or("")
    }

    fn points(&mut self, parent: usize, level: usize) {
        let doc = self.doc;
        for (point, _) in doc.children(parent).filter(|(_, e)| doc.name(e) == "navPoint") {
            let href = self.source(point).to_owned();
            self.entry(self.label(point), &href, level);
            self.points(point, level + 1);
        }
    }
}
