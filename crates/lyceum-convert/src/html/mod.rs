//! Web pages in: one HTML file, or a ZIP of pages with their pictures and
//! styles (HTMLZ). Pages are cut into chapters at their titles.
pub(crate) mod mhtml;
pub(crate) mod write;

use crate::book::build::{take_data_urls, Builder};
use crate::book::{Book, Contents, Metadata, TocEntry};
use crate::epub::opf_facts;
use crate::error::Error;
use crate::report::Warning;
use crate::util::{encoding, input::Input, path, zip::Archive};

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let head = input.head();
    if head.starts_with(b"PK") {
        return zipped(&Archive::open(input)?, warnings);
    }
    let source = encoding::decode_guessing(input.bytes());
    let metadata = facts(&source);
    let mut pictures = Vec::new();
    let source = take_data_urls(&source, "images/picture-", &mut pictures);
    let mut builder = Builder::new(metadata);
    for (name, data) in pictures {
        builder.resource(&name, data);
    }
    let name = input.nearby.as_ref().map_or("index.xhtml", |n| &n.name);
    builder.chapter(name, source, false, warnings);
    if let Some(nearby) = &input.nearby {
        builder.gather("", &*nearby.open, warnings);
    }
    let contents = take_contents(&mut builder);
    builder.finish(contents, warnings)
}

/// A list of contents the page marks as one (`<nav role="doc-toc">`), taken
/// out of the text to become the book's.
fn take_contents(builder: &mut Builder) -> Contents {
    let Some(chapter) = builder.book.chapters.first_mut() else { return Contents::FromTitles };
    let doc = &mut chapter.document;
    let Some(nav) = doc.descendants(0).find(|(_, e)| {
        doc.name(e) == "nav"
            && (doc.attribute(e, "role") == Some("doc-toc") || doc.attribute(e, "epub:type") == Some("toc"))
    }) else {
        return Contents::FromTitles;
    };
    let nav = nav.0;
    let mut entries = Vec::new();
    let mut depth = 0usize;
    let end = doc.element(nav).map_or(nav, |e| e.close as usize);
    let mut lists: Vec<usize> = Vec::new();
    for index in nav + 1..end {
        match doc.nodes()[index] {
            crate::book::Node::Open(e) if doc.name(&e) == "ol" || doc.name(&e) == "ul" => {
                depth += 1;
                lists.push(e.close as usize);
            }
            crate::book::Node::Open(e) if doc.name(&e) == "a" => {
                let Some(href) = doc.attribute(&e, "href") else { continue };
                let (target, fragment) = path::resolve(&chapter.path, href);
                let href =
                    if fragment.is_empty() { format!("/{target}") } else { format!("/{target}#{fragment}") };
                let title = crate::util::text::collapse(&doc.text_content(index));
                entries.push(TocEntry { title, href, level: depth.max(1) });
            }
            crate::book::Node::Close if lists.last() == Some(&index) => {
                lists.pop();
                depth -= 1;
            }
            _ => {}
        }
    }
    if entries.is_empty() {
        return Contents::FromTitles;
    }
    doc.remove(nav);
    builder.book.toc = entries;
    Contents::Own
}

fn is_page(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml")
}

pub(crate) fn zipped(archive: &Archive, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let mut names: Vec<&str> = archive.names().filter(|n| !n.ends_with('/')).collect();
    names.sort_unstable();
    let mut pages: Vec<&str> = names.iter().copied().filter(|n| is_page(n)).collect();
    // The main page first: index.html, else the one nearest the top.
    pages.sort_by_key(|n| {
        let file = n.rsplit('/').next().unwrap_or(n).to_ascii_lowercase();
        (!file.starts_with("index."), n.matches('/').count(), n.to_string())
    });
    let Some(main) = pages.first().copied() else {
        return Err(Error::Damaged("the archive holds no web page"));
    };
    let opf = names.iter().find(|n| n.to_ascii_lowercase().ends_with(".opf"));
    let opf = opf.and_then(|n| Some((n, archive.read(n)?)));
    let (metadata, cover) = match &opf {
        Some((name, file)) => opf_facts(&encoding::decode(&file.data), name).unwrap_or_default(),
        None => (Metadata::default(), None),
    };
    let mut builder = Builder::new(Metadata::default());
    for name in &names {
        if is_page(name) || opf.as_ref().is_some_and(|(o, _)| o == &name) {
            continue;
        }
        if let Some(file) = archive.leave(name) {
            if file.damaged {
                warnings.push(Warning::DamagedFile { path: (*name).into() });
            }
            builder.resource(&path::normalize(name), file.data);
        }
    }
    let mut first_facts = None;
    for name in &pages {
        let Some(file) = archive.read(name) else {
            warnings.push(Warning::MissingFile { path: (*name).into() });
            continue;
        };
        let source = encoding::decode_guessing(&file.data);
        if *name == main {
            first_facts = Some(facts(&source));
        }
        builder.chapter(&path::normalize(name), source, false, warnings);
    }
    builder.book.metadata =
        if metadata == Metadata::default() { first_facts.unwrap_or_default() } else { metadata };
    builder.book.cover = cover.filter(|c| builder.book.resources.iter().any(|r| &r.path == c));
    let contents = take_contents(&mut builder);
    builder.finish(contents, warnings)
}

/// What the head of a page says about it.
fn facts(source: &str) -> Metadata {
    let mut metadata = Metadata::default();
    let head_end =
        source.find("<body").or_else(|| source.find("<BODY")).unwrap_or(source.len().min(64 * 1024));
    let head = &source[..head_end];
    if let Some(title) = element_text(head, "title") {
        metadata.set("title", &title);
    }
    for (name, content) in meta_tags(head) {
        let field = match name.to_ascii_lowercase().as_str() {
            "author" | "dc.creator" | "dcterms.creator" => "author",
            "description" | "dc.description" => "description",
            "keywords" | "dc.subject" => "subjects",
            "dc.publisher" => "publisher",
            "dc.date" | "dcterms.issued" => "published",
            "dc.language" => "language",
            "dc.title" => "title",
            _ => continue,
        };
        metadata.set(field, &content);
    }
    if metadata.languages.is_empty() {
        if let Some(language) = html_language(head) {
            metadata.set("language", &language);
        }
    }
    metadata
}

fn element_text(source: &str, name: &str) -> Option<String> {
    let lower = source.to_ascii_lowercase();
    let start = lower.find(&format!("<{name}"))?;
    let open_end = start + lower[start..].find('>')? + 1;
    let close = open_end + lower[open_end..].find(&format!("</{name}"))?;
    let text = crate::util::text::plain(&source[open_end..close]);
    Some(text).filter(|t| !t.is_empty())
}

/// `<meta name="…" content="…">` pairs, in order.
fn meta_tags(head: &str) -> Vec<(String, String)> {
    let lower = head.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = lower[at..].find("<meta") {
        let start = at + found;
        let Some(length) = lower[start..].find('>') else { break };
        let tag = &head[start..start + length];
        if let (Some(name), Some(content)) = (attribute(tag, "name"), attribute(tag, "content")) {
            out.push((name, crate::util::text::plain(&content)));
        }
        at = start + length;
    }
    out
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    loop {
        let at = from + lower[from..].find(name)?;
        from = at + name.len();
        let before = lower[..at].chars().next_back();
        let rest = lower[from..].trim_start();
        if !before.is_some_and(char::is_whitespace) || !rest.starts_with('=') {
            continue;
        }
        let value_start = tag.len() - rest.len() + 1;
        let value = tag[value_start..].trim_start();
        let quote = value.chars().next()?;
        return Some(if matches!(quote, '"' | '\'') {
            value[1..].split(quote).next()?.to_owned()
        } else {
            value.split(|c: char| c.is_whitespace() || c == '/').next()?.to_owned()
        });
    }
}

fn html_language(head: &str) -> Option<String> {
    let lower = head.to_ascii_lowercase();
    let at = lower.find("<html")?;
    let end = at + lower[at..].find('>')?;
    attribute(&head[at..end], "lang")
        .or_else(|| attribute(&head[at..end], "xml:lang"))
        .filter(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_head() {
        let page = "<html lang='pt-BR'><head><title>Dom Casmurro</title><meta name=\"author\" content=\"Machado de Assis\">\
                    <META NAME=keywords CONTENT=\"romance, clássico\"></head><body><h1>I</h1></body></html>";
        let metadata = facts(page);
        assert_eq!(metadata.title, "Dom Casmurro");
        assert_eq!(metadata.contributors[0].name, "Machado de Assis");
        assert_eq!(metadata.subjects, ["romance", "clássico"]);
        assert_eq!(metadata.language(), "pt-BR");
    }

    #[test]
    fn cuts_a_long_page_at_its_titles() {
        let body: String = (1..=5)
            .map(|n| format!("<h2>Chapter {n}</h2>{}", "<p>Some words here.</p>".repeat(3000)))
            .collect();
        let page = format!("<!DOCTYPE html><html><head><title>Book</title></head><body>{body}</body></html>");
        let book = read(&Input::memory(page.as_bytes()), &mut Vec::new()).unwrap();
        assert_eq!(book.chapters.len(), 5);
        assert_eq!(book.toc.len(), 5);
        assert_eq!(book.toc[2].title, "Chapter 3");
    }
}
