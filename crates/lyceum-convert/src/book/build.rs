//! A book put together from XHTML that a reader wrote, for formats that are
//! not made of XHTML files already.
use super::split::{Contents, LARGEST_CHAPTER};
use super::{Book, Chapter, Metadata, Resource, Style};
use crate::error::Error;
use crate::markup::{parse_content, RawStyle};
use crate::report::Warning;
use crate::util::text::{push_attribute, push_text};
use crate::util::{media, path};
use rustc_hash::FxHashSet;

pub(crate) struct Builder {
    pub book: Book,
    /// Chapters that stay only if something links to them, like notes.
    optional: FxHashSet<String>,
    removed: Vec<(String, usize)>,
}

impl Builder {
    pub fn new(metadata: Metadata) -> Self {
        Builder {
            book: Book { metadata, ..Book::default() },
            optional: FxHashSet::default(),
            removed: Vec::new(),
        }
    }

    /// Adds a whole XHTML document; its references are relative to `path`.
    pub fn chapter(&mut self, path: &str, source: String, auxiliary: bool, warnings: &mut Vec<Warning>) {
        self.add(path, source, auxiliary, true, warnings);
    }

    /// Adds a document this library wrote, maybe as HTML rather than XHTML.
    pub fn generated(&mut self, path: &str, source: String, warnings: &mut Vec<Warning>) {
        self.add(path, source, false, false, warnings);
    }

    fn add(
        &mut self,
        path: &str,
        source: String,
        auxiliary: bool,
        foreign: bool,
        warnings: &mut Vec<Warning>,
    ) {
        let Some(content) = parse_content(source) else {
            return warnings.push(Warning::DamagedFile { path: path.into() });
        };
        if content.repaired && foreign {
            warnings.push(Warning::RepairedMarkup { path: path.into() });
        }
        for (name, count) in content.removed {
            match self.removed.iter_mut().find(|r| r.0 == name) {
                Some(entry) => entry.1 += count,
                None => self.removed.push((name, count)),
            }
        }
        if auxiliary {
            self.optional.insert(path.to_owned());
        }
        let styles = content.styles.into_iter().map(|style| match style {
            RawStyle::Link(href) => Style::File(href),
            RawStyle::Embedded(css) => Style::Embedded(css),
        });
        self.book.chapters.push(Chapter {
            path: path.into(),
            title: content.title,
            auxiliary,
            viewport: content.viewport,
            layout: Vec::new(),
            styles: styles.collect(),
            document: content.document,
        });
    }

    /// Adds a file; its type comes from its bytes, else from its name.
    pub fn resource(&mut self, path: &str, data: impl Into<super::Blob>) {
        let declared = media::by_extension(path).unwrap_or("application/octet-stream");
        let data = data.into();
        let media_type = media::resolve(declared, path, &data.bytes());
        self.book.resources.push(Resource { path: path.into(), media_type, data });
    }

    /// Fetches the files the chapters name, and the pages they link to, and
    /// those these name in turn. Chapters lie in `folder`, in place of the
    /// folder of the source.
    pub fn gather(
        &mut self,
        folder: &str,
        open: &dyn Fn(&str) -> Option<Vec<u8>>,
        warnings: &mut Vec<Warning>,
    ) {
        const MOST: usize = 5000;
        let mut seen: FxHashSet<String> = self.book.chapters.iter().map(|c| c.path.clone()).collect();
        seen.extend(self.book.resources.iter().map(|r| r.path.clone()));
        let mut next = 0;
        while next < self.book.chapters.len() && seen.len() < MOST {
            let chapter = &self.book.chapters[next];
            let mut wanted: Vec<String> = Vec::new();
            let mut want = |from: &str, href: &str| {
                if !href.is_empty() && !href.starts_with('#') && path::scheme(href).is_none() {
                    wanted.push(path::resolve(from, href).0);
                }
            };
            for style in &chapter.styles {
                match style {
                    Style::File(href) => want(&chapter.path, href),
                    Style::Embedded(css) => {
                        crate::css::urls(css).iter().for_each(|u| want(&chapter.path, u));
                    }
                }
            }
            let doc = &chapter.document;
            for (_, element) in doc.descendants(0) {
                for (name, value) in doc.attributes(element) {
                    let page = doc.name(element) == "a";
                    let is_page = || {
                        media::by_extension(value.split('#').next().unwrap_or(""))
                            == Some("application/xhtml+xml")
                    };
                    if matches!(name, "src" | "xlink:href" | "poster" | "data")
                        || name == "href" && (!page || is_page())
                    {
                        want(&chapter.path, value);
                    }
                }
            }
            while let Some(file) = wanted.pop() {
                let Some(inside) = file.strip_prefix(folder).filter(|_| !seen.contains(&file)) else {
                    continue;
                };
                let Some(data) = open(inside) else {
                    seen.insert(file);
                    continue;
                };
                match media::by_extension(&file) {
                    Some("application/xhtml+xml") => {
                        self.chapter(&file, crate::util::encoding::decode_guessing(&data), false, warnings);
                    }
                    Some("text/css") => {
                        let css = crate::util::encoding::decode(&data);
                        let named = crate::css::urls(&css).into_iter().filter(|u| path::scheme(u).is_none());
                        wanted.extend(named.map(|u| path::resolve(&file, &u).0));
                        self.resource(&file, data);
                    }
                    _ => self.resource(&file, data),
                }
                seen.insert(file);
            }
            next += 1;
        }
    }

    /// Connects everything, cuts long chapters and, when the source had no
    /// contents of its own, finds them in the titles.
    pub fn finish(self, contents: Contents, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
        if self.book.chapters.is_empty() {
            return Err(Error::Damaged("the book has no readable content"));
        }
        warnings.extend(
            self.removed
                .into_iter()
                .map(|(what, count)| Warning::Removed { what: format!("<{what}>"), count }),
        );
        let mut book = self.book;
        book.link(&self.optional, warnings);
        book.restructure(LARGEST_CHAPTER, contents);
        if book.metadata.title.is_empty() {
            let first = book.toc.first().map(|e| e.title.clone());
            book.metadata.title = first.unwrap_or_default();
        }
        book.find_language(warnings);
        Ok(book)
    }
}

/// A whole XHTML document around `body`, which must be well-formed markup.
pub(crate) fn page(title: &str, language: Option<&str>, stylesheet: Option<&str>, body: &str) -> String {
    let mut out = Vec::with_capacity(body.len() + 400);
    out.extend_from_slice(
        b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" \
          xmlns:epub=\"http://www.idpf.org/2007/ops\"",
    );
    if let Some(language) = language.filter(|l| !l.is_empty()) {
        push_attribute(&mut out, "xml:lang", language);
        push_attribute(&mut out, "lang", language);
    }
    out.extend_from_slice(b"><head><title>");
    push_text(&mut out, title);
    out.extend_from_slice(b"</title>");
    if let Some(href) = stylesheet {
        out.extend_from_slice(b"<link rel=\"stylesheet\" type=\"text/css\"");
        push_attribute(&mut out, "href", href);
        out.extend_from_slice(b"/>");
    }
    out.extend_from_slice(b"</head><body>\n");
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"\n</body></html>");
    String::from_utf8(out).unwrap_or_default()
}

/// Text made safe for markup.
pub(crate) fn escape(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    push_text(&mut out, text);
    String::from_utf8(out).unwrap_or_default()
}

/// Text made safe for an attribute value, quotes included.
pub(crate) fn escape_attribute(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len() + 8);
    push_attribute(&mut out, "", text);
    // ` ="value"`: keep the value.
    String::from_utf8(out[3..out.len() - 1].to_vec()).unwrap_or_default()
}

/// Pictures written inside the markup as `data:` URLs become files of the
/// book named `{prefix}N.ext`; the markup refers to them by that name.
pub(crate) fn take_data_urls(source: &str, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find("data:") {
        let quote = rest[..at].chars().next_back();
        let Some(quote) = quote.filter(|q| matches!(q, '"' | '\'' | '(')) else {
            out.push_str(&rest[..at + 5]);
            rest = &rest[at + 5..];
            continue;
        };
        let close = if quote == '(' { ')' } else { quote };
        let Some(length) = rest[at..].find(close) else { break };
        let url = &rest[at..at + length];
        let picture = url
            .split_once(',')
            .filter(|(head, _)| head.starts_with("data:image/") && head.ends_with(";base64"))
            .and_then(|(_, data)| crate::util::base64::decode(&data.replace("&#10;", "")))
            .filter(|data| {
                media::sniff(data).is_some_and(|k| k.starts_with("image/"))
                    || url.starts_with("data:image/svg")
            });
        out.push_str(&rest[..at]);
        match picture {
            Some(data) => {
                let kind = media::sniff(&data).unwrap_or("image/svg+xml");
                let name = format!("{prefix}{}.{}", files.len() + 1, media::extension(kind));
                out.push_str(&name);
                files.push((name, data));
            }
            None => out.push_str(url),
        }
        rest = &rest[at + length..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_urls_become_files() {
        let mut files = Vec::new();
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let html = format!("<p>data: is text</p><img src=\"data:image/png;base64,{png}\"/><img src='data:text/plain;base64,aGk='/>");
        let out = take_data_urls(&html, "images/data-", &mut files);
        assert_eq!(
            out,
            "<p>data: is text</p><img src=\"images/data-1.png\"/><img src='data:text/plain;base64,aGk='/>"
        );
        assert_eq!(files.len(), 1);
    }
}
