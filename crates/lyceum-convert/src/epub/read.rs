//! Opens an EPUB, whatever its state, as a [`Book`].
use super::fonts;
use super::navigation::Navigation;
use super::package::{self, Item, Package};
use crate::book::{Book, Chapter, Document, Node, Resource, Style};
use crate::error::Error;
use crate::markup::{parse_content, parse_xml, Content, RawStyle};
use crate::report::Warning;
use crate::util::{encoding, media, path, text, zip::Archive, zip::Unpacked};
use memchr::memmem;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

pub(crate) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let archive = Archive::open(data)?;
    let obfuscated = fonts::obfuscated(&archive)?;
    let package_path = package_path(&archive)?;
    let opf = archive.read(&package_path).ok_or(Error::Damaged("the package document is missing"))?;
    let Package { metadata, raw_identifiers, items, spine, cover } =
        package::parse(&encoding::decode(&opf.data), &package_path)?;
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
            fonts::reveal(&mut resource.data, scheme, &raw_identifiers);
            resource.media_type = media::resolve(&resource.media_type, &resource.path, &resource.data);
        }
    }
    let mut book =
        Book { metadata, chapters, resources, toc: navigation.toc, pages: navigation.pages, cover: None };
    book.link(&optional, warnings);
    book.cover = cover.and_then(|path| cover_picture(&book, &path));
    if book.metadata.title.is_empty() {
        book.metadata.title = book.chapters[0].title.clone();
    }
    if book.metadata.languages.is_empty() {
        let (language, guessed) = language(&book);
        if guessed {
            warnings.push(Warning::GuessedLanguage { language: language.clone() });
        }
        book.metadata.languages.extend(language);
    }
    Ok(book)
}

fn package_path(archive: &Archive) -> Result<String, Error> {
    let missing = Error::Damaged("this ZIP archive is not an EPUB");
    let container = archive.read("META-INF/container.xml").ok_or(missing.clone())?;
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
    archive: Archive<'a>,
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
        }
        navigation
    }

    fn chapters(&mut self, order: Vec<Planned>) -> Vec<Chapter> {
        let parse = |planned: &Planned| {
            let item = &self.items[planned.item];
            if item.is_content() {
                let file = self.archive.read(&item.path)?;
                return Some((parse_content(encoding::decode(&file.data))?, file.damaged));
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
        let loaded: Vec<Option<(Unpacked, String)>> =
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
            let media_type = media::resolve(&declared, &path, &file.data);
            resources.push(Resource { path, media_type, data: file.data });
        }
        self.add_unlisted(chapters, &mut resources);
        resources
    }

    /// The file of an item, or the one it names as its replacement.
    fn load(&self, item: &Item) -> Option<(Unpacked, String)> {
        let mut current = item;
        for _ in 0..8 {
            if let Some(file) = self.archive.read(&current.path) {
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
            }) || resources.iter().any(|r| r.is_stylesheet() && mentions(&r.data));
            if let Some(file) = self.archive.read(path).filter(|_| used) {
                let media_type = media::resolve("", path, &file.data);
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

/// The language most chapters declare, or else the one the text is in; also
/// says whether it is only a guess.
fn language(book: &Book) -> (Option<String>, bool) {
    let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
    for chapter in &book.chapters {
        let doc = &chapter.document;
        let declared = [0, doc.body()].into_iter().filter_map(|i| doc.element(i));
        let declared =
            declared.flat_map(|e| [doc.attribute(e, "lang"), doc.attribute(e, "xml:lang")]).flatten();
        if let Some(language) = declared.map(str::trim).find(|l| l.len() >= 2 && *l != "und") {
            *counts.entry(language).or_default() += 1;
        }
    }
    let declared = counts.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)));
    if let Some((language, _)) = declared {
        return (Some(language.to_owned()), false);
    }
    const SAMPLE: usize = 20_000;
    // Front matter is full of names and addresses: start in the middle.
    let (before, after) = book.chapters.split_at(book.chapters.len() / 2);
    let mut sample = String::new();
    for chapter in after.iter().chain(before) {
        push_sample(&chapter.document, &mut sample, SAMPLE);
        if sample.len() >= SAMPLE {
            break;
        }
    }
    let guess = whatlang::detect(&sample)
        .filter(|info| info.is_reliable())
        .map(|info| two_letters(info.lang().code()));
    (guess.map(str::to_owned), true)
}

fn push_sample(doc: &Document, sample: &mut String, limit: usize) {
    for node in doc.nodes() {
        if let Node::Text(t) = node {
            sample.push_str(&text::collapse(doc.text(t)));
            sample.push(' ');
            if sample.len() >= limit {
                return;
            }
        }
    }
}

/// BCP 47 wants the two-letter code where there is one.
fn two_letters(code: &'static str) -> &'static str {
    const CODES: &str = "afr af amh am arb ar aze az bel be ben bn bul bg cat ca ces cs cmn zh cym cy dan da deu de ell el eng en \
        epo eo est et fin fi fra fr guj gu heb he hin hi hrv hr hun hu hye hy ind id ita it jav jv jpn ja kan kn kat ka khm km \
        kor ko lat la lav lv lit lt mal ml mar mr mkd mk mya my nep ne nld nl nob nb ori or pan pa pes fa pol pl por pt ron ro \
        rus ru sin si slk sk slv sl sna sn spa es srp sr swe sv tam ta tel te tgl tl tha th tuk tk tur tr ukr uk urd ur uzb uz \
        vie vi yid yi zul zu";
    let mut words = CODES.split_whitespace();
    while let (Some(three), Some(two)) = (words.next(), words.next()) {
        if three == code {
            return two;
        }
    }
    code
}
