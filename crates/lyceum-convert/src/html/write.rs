//! One web page out, or a ZIP of it with its files (HTMLZ). Chapters
//! become sections of the page; their ids get the section's prefix, so
//! that ids alike in two chapters stay apart, and links follow.
use crate::book::{Book, Document, Element, Style};
use crate::error::Error;
use crate::markup::{write_nodes, Output, Rewrite};
use crate::util::text::{push_attribute, push_text};
use crate::util::zip::{write as zip, Packed};
use crate::util::{base64, path};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Packing {
    /// Pictures, fonts and styles inside the page.
    Single,
    /// A ZIP: `index.html`, `style.css`, the files and `metadata.opf`.
    Zipped,
}

struct Links<'b> {
    book: &'b Book,
    /// Section of each chapter, by path.
    sections: &'b FxHashMap<&'b str, usize>,
    section: usize,
    chapter_path: &'b str,
    packing: Packing,
}

impl Links<'_> {
    fn link(&self, value: &str) -> String {
        if !value.starts_with('/') {
            return value.to_owned();
        }
        let (target, fragment) = value[1..].split_once('#').unwrap_or((&value[1..], ""));
        if let Some(section) = self.sections.get(target) {
            return if fragment.is_empty() {
                format!("#c{section}")
            } else {
                format!("#c{section}-{fragment}")
            };
        }
        self.file(target).unwrap_or_default()
    }

    /// A file of the book, as the page refers to it.
    fn file(&self, target: &str) -> Option<String> {
        let resource = self.book.resources.iter().find(|r| r.path == target)?;
        Some(match self.packing {
            Packing::Single => {
                format!("data:{};base64,{}", resource.media_type, base64::encode(&resource.data.bytes()))
            }
            Packing::Zipped => path::encode(target),
        })
    }
}

impl<'d> Rewrite<'d> for Links<'_> {
    fn attribute(&mut self, element: &'d str, name: &'d str, value: &'d str, out: &mut Output) {
        match name {
            "id" => out.attribute("id", &format!("c{}-{value}", self.section)),
            "href" | "src" | "xlink:href" | "poster" => out.attribute(name, &self.link(value)),
            _ if name.starts_with("epub:") => {}
            _ => {
                let _ = element;
                out.attribute(name, value);
            }
        }
    }

    fn tag_end(&mut self, _element: &'d Element, _start: usize, _out: &mut Output) {}
}

/// A stylesheet with its `url(...)`s made to work from the page.
fn sheet(css: &str, from: &str, links: &Links) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("url(") {
        out.push_str(&rest[..at + 4]);
        rest = &rest[at + 4..];
        let end = rest.find(')').unwrap_or(rest.len());
        let raw = rest[..end].trim().trim_matches(['"', '\'']);
        let target = if raw.starts_with("data:") || path::scheme(raw).is_some() {
            raw.to_owned()
        } else {
            let (resolved, _) = path::resolve(from, raw);
            links.file(&resolved).unwrap_or_else(|| raw.to_owned())
        };
        out.push('"');
        out.push_str(&target.replace('"', "%22"));
        out.push('"');
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn write(
    book: &Book,
    packing: Packing,
    timestamp: u64,
    sink: &mut dyn std::io::Write,
) -> Result<(), Error> {
    let sections: FxHashMap<&str, usize> =
        book.chapters.iter().enumerate().map(|(i, c)| (c.path.as_str(), i)).collect();
    let metadata = &book.metadata;
    let mut out = Output::default();
    out.raw("<!DOCTYPE html>\n<html");
    if metadata.language() != "und" {
        push_attribute(&mut out.bytes, "lang", metadata.language());
    }
    out.raw(">\n<head>\n<meta charset=\"utf-8\"/>\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\n<title>");
    push_text(&mut out.bytes, &metadata.title);
    out.raw("</title>\n");
    for author in metadata.authors() {
        out.raw("<meta name=\"author\"");
        out.attribute("content", &author.name);
        out.raw("/>\n");
    }

    // Every stylesheet once, in the order chapters use them.
    let mut seen = Vec::new();
    let mut css = String::from("section.chapter { margin-bottom: 3em; }\n");
    let page_links = Links { book, sections: &sections, section: 0, chapter_path: "", packing };
    for chapter in &book.chapters {
        for style in &chapter.styles {
            let key = match style {
                Style::File(file) => file.clone(),
                Style::Embedded(text) => text.clone(),
            };
            if seen.contains(&key) {
                continue;
            }
            match style {
                Style::File(file) => {
                    if let Some(resource) = book.resources.iter().find(|r| &r.path == file) {
                        css.push_str(&sheet(&resource.data.text(), file, &page_links));
                        css.push('\n');
                    }
                }
                Style::Embedded(text) => {
                    css.push_str(&sheet(text, &chapter.path, &page_links));
                    css.push('\n');
                }
            }
            seen.push(key);
        }
    }
    match packing {
        Packing::Single => {
            out.raw("<style>\n");
            out.raw(&css.replace("</style", "<\\/style"));
            out.raw("</style>\n");
        }
        Packing::Zipped => out.raw("<link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n"),
    }
    out.raw("</head>\n<body>\n");
    // The contents, as a list readers of the page can use, and that this
    // library reads back.
    if !book.toc.is_empty() {
        out.raw("<nav role=\"doc-toc\" id=\"toc\">\n<ol>");
        let mut depth = 1;
        for (i, entry) in book.toc.iter().enumerate() {
            if i > 0 {
                if entry.level > depth {
                    out.raw("<ol>");
                } else {
                    out.raw("</li>");
                    for _ in entry.level..depth {
                        out.raw("</ol></li>");
                    }
                }
            }
            depth = entry.level.max(1);
            out.raw("<li><a");
            out.attribute("href", &page_links.link(&entry.href));
            out.raw(">");
            push_text(&mut out.bytes, &entry.title);
            out.raw("</a>");
        }
        out.raw("</li>");
        for _ in 1..depth {
            out.raw("</ol></li>");
        }
        out.raw("</ol>\n</nav>\n");
    }

    let order: Vec<usize> = (0..book.chapters.len())
        .filter(|&i| !book.chapters[i].auxiliary)
        .chain((0..book.chapters.len()).filter(|&i| book.chapters[i].auxiliary))
        .collect();
    for i in order {
        let chapter = &book.chapters[i];
        let doc: &Document = &chapter.document;
        let body = doc.body();
        let Some(element) = doc.element(body) else { continue };
        out.raw("<section class=\"chapter");
        if let Some(class) = doc.attribute(element, "class") {
            out.raw(" ");
            push_text(&mut out.bytes, class);
        }
        out.raw("\"");
        out.attribute("id", &format!("c{i}"));
        out.raw(">\n");
        let mut links = Links { book, sections: &sections, section: i, chapter_path: &chapter.path, packing };
        let _ = links.chapter_path;
        write_nodes(doc, body + 1..element.close as usize, &mut out, &mut links);
        out.raw("\n</section>\n");
    }
    out.raw("</body>\n</html>\n");

    match packing {
        Packing::Single => sink.write_all(&out.bytes).map_err(Error::output),
        Packing::Zipped => {
            let mut files = vec![
                Packed::deflated("index.html", out.bytes),
                Packed::deflated("style.css", css.into_bytes()),
                Packed::deflated("metadata.opf", crate::epub::metadata_opf(book, timestamp).into_bytes()),
            ];
            for resource in &book.resources {
                if resource.media_type.starts_with("image/") || resource.media_type.contains("font") {
                    files.push(Packed::stored(resource.path.clone(), resource.data.clone()));
                }
            }
            zip(&files, sink)
        }
    }
}
