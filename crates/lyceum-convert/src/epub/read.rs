//! Opens an EPUB, whatever its state, as a [`Book`].
use super::fonts;
use super::navigation::Navigation;
use super::package::{self, Item, Package};
use crate::book::{Book, Chapter, Node, PageMark, Resource, Style};
use crate::error::Error;
use crate::markup::{parse_content, parse_xml, Content, RawStyle};
use crate::report::Warning;
use crate::util::{encoding, input::Input, media, path, text, zip::Archive, zip::Left};
use memchr::memmem;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    if input.head().starts_with(b"PK") {
        return read_archive(Archive::open(input)?, warnings);
    }
    read_archive(loose(input)?, warnings)
}

/// A package document outside any archive, with the files it lists.
fn loose(input: &Input) -> Result<Archive, Error> {
    let Some(nearby) = &input.nearby else {
        return Err(Error::Damaged("an OPF file is read together with the files it lists"));
    };
    let opf = input.bytes().to_vec();
    let package = package::parse(&encoding::decode(&opf), &nearby.name)?;
    let mut files = vec![(nearby.name.clone(), opf)];
    for item in package.items {
        if let Some(data) = (nearby.open)(&item.path) {
            files.push((item.path, data));
        }
    }
    Ok(Archive::held(files))
}

/// The same for the files of an EPUB that came some other way.
pub(crate) fn read_archive(archive: Archive, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let obfuscated = fonts::obfuscated(&archive)?;
    let found = package_path(&archive)?;
    let (package_path, opf) = match archive.read(&found) {
        Some(opf) => (found, encoding::decode(&opf.data)),
        None => {
            // Cut short before its package document: the files that are left, in order.
            warnings.push(Warning::MissingFile { path: found });
            (
                "package.opf".to_owned(),
                rebuilt_package(&archive).ok_or(Error::Damaged("the package document is missing"))?,
            )
        }
    };
    let Package { metadata, raw_identifiers, items, spine, cover, start } =
        package::parse(&opf, &package_path)?;
    let mut source = Source { archive, items, warnings };

    let navigation = source.navigation();
    let mut order: Vec<Planned> = Vec::new();
    let mut seen = FxHashSet::default();
    for entry in spine {
        if seen.insert(source.items[entry.item].path.to_lowercase()) {
            order.push(Planned { item: entry.item, auxiliary: entry.auxiliary, layout: entry.layout });
        }
    }
    // Content the reading order forgot: a link may still lead to it.
    let mut optional = FxHashSet::default();
    let all_optional = order.is_empty();
    for (item, entry) in source.items.iter().enumerate() {
        if entry.is_content() && !entry.has("nav") && seen.insert(entry.path.to_lowercase()) {
            if !all_optional {
                optional.insert(entry.path.clone());
            }
            order.push(Planned { item, auxiliary: !all_optional, layout: Vec::new() });
        }
    }
    let chapters = source.chapters(order);
    if chapters.is_empty() {
        return Err(Error::Damaged("the book has no readable content"));
    }
    let mut resources = source.resources(&chapters);
    for resource in &mut resources {
        if let Some(&scheme) = obfuscated.get(&resource.path.to_lowercase()) {
            let mut data = resource.data.bytes().into_owned();
            fonts::reveal(&mut data, scheme, &raw_identifiers);
            resource.media_type = media::resolve(&resource.media_type, &resource.path, &data);
            resource.data = data.into();
        }
    }
    let mut book = Book {
        metadata,
        chapters,
        resources,
        toc: navigation.toc,
        pages: navigation.pages,
        cover: None,
        start: navigation.start.or(start),
    };
    if book.pages.is_empty() {
        book.pages = book.chapters.iter().flat_map(page_breaks).collect();
    }
    book.link(&optional, warnings);
    book.cover = cover.and_then(|path| cover_picture(&book, &path));
    if book.metadata.title.is_empty() {
        book.metadata.title = book.chapters[0].title.clone();
    }
    book.find_language(warnings);
    Ok(book)
}

/// Printed pages that are marked in the text, yet in no list.
fn page_breaks(chapter: &Chapter) -> Vec<PageMark> {
    let doc = &chapter.document;
    let mut marks = Vec::new();
    for (index, node) in doc.nodes().iter().enumerate() {
        let Node::Open(element) = node else { continue };
        let says = |name: &str, word: &str| {
            doc.attribute(element, name).is_some_and(|v| v.split_whitespace().any(|w| w == word))
        };
        if !says("epub:type", "pagebreak") && !says("role", "doc-pagebreak") {
            continue;
        }
        let Some(id) = doc.attribute(element, "id") else { continue };
        let text = text::collapse(&doc.text_content(index));
        let number = || id.trim_start_matches(|c: char| !c.is_ascii_digit()).to_owned();
        let named = ["aria-label", "title"].iter().find_map(|n| doc.attribute(element, n));
        let named = named.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        let label = named.unwrap_or_else(|| if text.is_empty() { number() } else { text });
        if !label.is_empty() && label.chars().count() <= 20 {
            let place = format!("/{}#{}", path::encode(&chapter.path), path::encode(id));
            marks.push(PageMark { label, href: place });
        }
    }
    marks
}

/// A package document listing the files of the archive, pages in the order
/// they lie in it; `None` when there are no pages.
fn rebuilt_package(archive: &Archive) -> Option<String> {
    let mut manifest = String::new();
    let mut spine = String::new();
    for (n, name) in archive.names_in_order().into_iter().enumerate() {
        let Some(kind) = crate::util::media::by_extension(name) else { continue };
        let href = path::encode(name).replace('&', "&amp;").replace('"', "&quot;");
        manifest.push_str(&format!("<item id=\"f{n}\" href=\"{href}\" media-type=\"{kind}\"/>"));
        if kind == "application/xhtml+xml" || kind == "text/html" {
            spine.push_str(&format!("<itemref idref=\"f{n}\"/>"));
        }
    }
    (!spine.is_empty()).then(|| {
        format!(
            "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\"><metadata/>\
             <manifest>{manifest}</manifest><spine>{spine}</spine></package>"
        )
    })
}

fn package_path(archive: &Archive) -> Result<String, Error> {
    let missing = Error::Damaged("this ZIP archive is not an EPUB");
    let Some(container) = archive.read("META-INF/container.xml") else {
        // Only the files of a book, or an EPUB that lost its first one.
        let mut packages: Vec<&str> =
            archive.names().filter(|n| n.to_ascii_lowercase().ends_with(".opf")).collect();
        packages.sort_by_key(|n| (n.matches('/').count(), n.len()));
        return packages.first().map(|p| (*p).to_owned()).ok_or(missing);
    };
    let doc = parse_xml(&encoding::decode(&container.data)).map_err(|_| missing.clone())?;
    let mut roots = doc.descendants(0).filter(|(_, e)| doc.name(e) == "rootfile");
    let package = roots.find(|(_, e)| {
        doc.attribute(e, "media-type").is_none_or(|t| t.trim() == "application/oebps-package+xml")
    });
    let path = package.and_then(|(_, e)| doc.attribute(e, "full-path")).ok_or(missing)?;
    Ok(path::resolve("", path.trim()).0)
}

struct Planned {
    item: usize,
    auxiliary: bool,
    layout: Vec<String>,
}

struct Source<'a> {
    archive: Archive,
    items: Vec<Item>,
    warnings: &'a mut Vec<Warning>,
}

impl Source<'_> {
    fn text(&self, path: &str) -> Option<String> {
        self.archive.read(path).map(|file| encoding::decode(&file.data))
    }

    /// The contents come from the EPUB 3 document, or else from the NCX.
    fn navigation(&self) -> Navigation {
        let mut navigation = Navigation::default();
        for item in self.items.iter().filter(|i| i.has("nav")).chain(self.items.iter().filter(|i| i.is_ncx()))
        {
            let Some(source) = self.text(&item.path) else { continue };
            let found = if item.is_ncx() {
                Navigation::from_ncx(&source, &item.path).unwrap_or_default()
            } else {
                Navigation::from_xhtml(source, &item.path)
            };
            if navigation.toc.is_empty() {
                navigation.toc = found.toc;
            }
            if navigation.pages.is_empty() {
                navigation.pages = found.pages;
            }
            if navigation.start.is_none() {
                navigation.start = found.start;
            }
        }
        navigation
    }

    fn chapters(&mut self, order: Vec<Planned>) -> Vec<Chapter> {
        let parse = |planned: &Planned| {
            let item = &self.items[planned.item];
            if item.is_content() {
                let file = self.archive.read(&item.path)?;
                let kobo = memmem::find(&file.data, b"koboSpan").is_some()
                    || memmem::find(&file.data, b"book-columns").is_some();
                let mut content = parse_content(encoding::decode(&file.data))?;
                if kobo {
                    super::kobo::strip(&mut content.document);
                    content
                        .styles
                        .retain(|s| !matches!(s, RawStyle::Embedded(css) if super::kobo::is_own_style(css)));
                }
                return Some((content, file.damaged));
            }
            // A picture in the reading order becomes a page that shows it.
            let picture = item.media_type.starts_with("image/") && self.archive.find(&item.path).is_some();
            let href = path::encode(item.path.rsplit('/').next().unwrap_or(""));
            let page = format!(
                "<html><head/><body><div><img src=\"{}\" alt=\"\"/></div></body></html>",
                href.replace('&', "&amp;")
            );
            picture.then(|| Some((parse_content(page)?, false))).flatten()
        };
        let parsed: Vec<Option<(Content, bool)>> = order.par_iter().map(parse).collect();
        let mut removed: Vec<(String, usize)> = Vec::new();
        let mut chapters = Vec::with_capacity(order.len());
        for (planned, parsed) in order.into_iter().zip(parsed) {
            let item = &self.items[planned.item];
            let Some((content, damaged)) = parsed else {
                self.warnings.push(Warning::MissingFile { path: item.path.clone() });
                continue;
            };
            if damaged {
                self.warnings.push(Warning::DamagedFile { path: item.path.clone() });
            }
            if content.repaired {
                self.warnings.push(Warning::RepairedMarkup { path: item.path.clone() });
            }
            for (name, count) in content.removed {
                match removed.iter_mut().find(|r| r.0 == name) {
                    Some(entry) => entry.1 += count,
                    None => removed.push((name, count)),
                }
            }
            let style = |style| match style {
                RawStyle::Link(href) => Style::File(href),
                RawStyle::Embedded(css) => Style::Embedded(css),
            };
            let path = if item.is_content() { item.path.clone() } else { format!("{}.xhtml", item.path) };
            chapters.push(Chapter {
                path,
                title: content.title,
                auxiliary: planned.auxiliary,
                viewport: content.viewport,
                layout: planned.layout,
                styles: content.styles.into_iter().map(style).collect(),
                document: content.document,
            });
        }
        self.warnings.extend(
            removed.into_iter().map(|(what, count)| Warning::Removed { what: format!("<{what}>"), count }),
        );
        chapters
    }

    fn resources(&mut self, chapters: &[Chapter]) -> Vec<Resource> {
        let used: FxHashSet<String> = chapters.iter().map(|c| c.path.to_lowercase()).collect();
        let wanted = |item: &Item| {
            let kind = item.media_type.to_ascii_lowercase();
            let machinery = ["javascript", "ecmascript", "smil", "page-template", "adobe-page-map"];
            !item.is_content() && !item.is_ncx() && !machinery.iter().any(|m| kind.contains(m))
        };
        let mut seen: FxHashSet<String> = FxHashSet::default();
        let mut listed: Vec<(String, &Item)> = Vec::new();
        for item in self.items.iter().filter(|i| wanted(i)) {
            if !used.contains(&item.path.to_lowercase()) && seen.insert(item.path.to_lowercase()) {
                listed.push((item.path.clone(), item));
            }
        }
        let loaded: Vec<Option<(Left, String)>> =
            listed.par_iter().map(|(_, item)| self.load(item)).collect();
        let mut resources = Vec::with_capacity(listed.len());
        for ((path, _), loaded) in listed.into_iter().zip(loaded) {
            let Some((file, declared)) = loaded else {
                self.warnings.push(Warning::MissingFile { path });
                continue;
            };
            if file.damaged {
                self.warnings.push(Warning::DamagedFile { path: path.clone() });
            }
            let media_type = media::resolve(&declared, &path, &file.head);
            resources.push(Resource { path, media_type, data: file.data });
        }
        self.add_unlisted(chapters, &mut resources);
        resources
    }

    /// The file of an item, or the one it names as its replacement.
    fn load(&self, item: &Item) -> Option<(Left, String)> {
        let mut current = item;
        for _ in 0..8 {
            if let Some(file) = self.archive.leave(&current.path) {
                return Some((file, current.media_type.clone()));
            }
            current = &self.items[current.fallback?];
        }
        None
    }

    /// Files that the book uses but forgot to list.
    fn add_unlisted(&self, chapters: &[Chapter], resources: &mut Vec<Resource>) {
        let mut known: FxHashSet<String> = self.items.iter().map(|i| i.path.to_lowercase()).collect();
        known.extend(chapters.iter().map(|c| c.path.to_lowercase()));
        let mut unlisted: Vec<&str> =
            self.archive.names().filter(|n| !known.contains(&n.to_lowercase())).collect();
        unlisted.retain(|n| {
            !n.starts_with("META-INF/") && media::by_extension(n).is_some_and(|t| !t.contains("html"))
        });
        unlisted.sort_unstable();
        for path in unlisted {
            let name = path.rsplit('/').next().unwrap_or(path).as_bytes();
            let mentions = |text: &[u8]| memmem::find(text, name).is_some();
            let used = chapters.iter().any(|c| {
                mentions(c.document.source.as_bytes())
                    || c.styles
                        .iter()
                        .any(|s| matches!(s, Style::File(s) | Style::Embedded(s) if mentions(s.as_bytes())))
            }) || resources.iter().any(|r| r.is_stylesheet() && mentions(&r.data.bytes()));
            if let Some(file) = self.archive.leave(path).filter(|_| used) {
                let media_type = media::resolve("", path, &file.head);
                resources.push(Resource { path: path.to_owned(), media_type, data: file.data });
            }
        }
    }
}

/// The cover picture, given its path or that of the page that shows it.
fn cover_picture(book: &Book, path: &str) -> Option<String> {
    let picture = |path: &str| {
        let found = book.resources.iter().find(|r| r.path.eq_ignore_ascii_case(path) && r.is_image());
        found.map(|r| r.path.clone())
    };
    if let Some(found) = picture(path) {
        return Some(found);
    }
    let doc = &book.chapters.iter().find(|c| c.path.eq_ignore_ascii_case(path))?.document;
    doc.descendants(0).find_map(|(_, e)| {
        let href = match doc.name(e) {
            "img" => doc.attribute(e, "src")?,
            "image" => doc.attribute(e, "xlink:href").or(doc.attribute(e, "href"))?,
            _ => return None,
        };
        picture(href.strip_prefix('/')?)
    })
}
