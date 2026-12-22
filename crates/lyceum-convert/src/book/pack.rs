//! A book that came as loose pages, put together as the files of an EPUB for
//! the reader of those.
use super::build::{escape, escape_attribute};
use crate::util::{media, path, zip::Archive};
use rustc_hash::FxHashMap;
use std::fmt::Write;

#[derive(Default)]
pub(crate) struct Pages {
    pub title: String,
    pub authors: Vec<String>,
    pub publisher: String,
    pub description: String,
    pub language: Option<String>,
    pub cover: Option<String>,
    /// Paths of the pages, in reading order.
    pub order: Vec<String>,
    /// Depth, title and target of each entry of the contents; no target if it
    /// only holds others.
    pub contents: Vec<(usize, String, Option<String>)>,
    /// Numbers of the printed pages, and where each starts.
    pub numbers: Vec<(String, String)>,
    /// Where the text starts.
    pub start: Option<String>,
    /// Pages turn from right to left.
    pub backwards: bool,
    /// ISBN or other names of the edition: scheme and value.
    pub identifiers: Vec<(String, String)>,
    pub files: Vec<(String, Vec<u8>)>,
}

pub(crate) const PACKAGE: &str = "lyceum-package.opf";
const CONTENTS: &str = "lyceum-contents.ncx";

impl Pages {
    pub fn archive(self) -> Archive {
        let mut opf = String::from(
            "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"2.0\"><metadata \
             xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:opf=\"http://www.idpf.org/2007/opf\">",
        );
        let facts = [
            ("title", &self.title),
            ("publisher", &self.publisher),
            ("description", &self.description),
            ("language", self.language.as_ref().unwrap_or(&String::new())),
        ]
        .map(|(n, v)| (n, v.clone()));
        let authors = self.authors.iter().map(|a| ("creator", a.clone()));
        for (name, value) in facts.into_iter().chain(authors).filter(|f| !f.1.trim().is_empty()) {
            let _ = write!(opf, "<dc:{name}>{}</dc:{name}>", escape(&value));
        }
        for (scheme, value) in &self.identifiers {
            let (scheme, value) = (escape_attribute(scheme), escape(value));
            let _ = write!(opf, "<dc:identifier opf:scheme=\"{scheme}\">{value}</dc:identifier>");
        }
        let places: FxHashMap<String, usize> =
            self.files.iter().enumerate().map(|(i, f)| (f.0.to_lowercase(), i)).collect();
        let place = |name: &str| places.get(&name.to_lowercase()).copied();
        if let Some(cover) = self.cover.as_deref().and_then(place) {
            let _ = write!(opf, "<meta name=\"cover\" content=\"f{cover}\"/>");
        }
        opf.push_str("</metadata><manifest>");
        let _ = write!(
            opf,
            "<item id=\"contents\" href=\"{CONTENTS}\" media-type=\"application/x-dtbncx+xml\"/>"
        );
        for (i, (name, data)) in self.files.iter().enumerate() {
            let declared = media::by_extension(name).unwrap_or("application/octet-stream");
            let kind = media::resolve(declared, name, data);
            let href = escape_attribute(&path::encode(name));
            let _ = write!(opf, "<item id=\"f{i}\" href=\"{href}\" media-type=\"{kind}\"/>");
        }
        let turn = if self.backwards { " page-progression-direction=\"rtl\"" } else { "" };
        let _ = write!(opf, "</manifest><spine toc=\"contents\"{turn}>");
        for at in self.order.iter().filter_map(|p| place(p)) {
            let _ = write!(opf, "<itemref idref=\"f{at}\"/>");
        }
        opf.push_str("</spine>");
        if let Some(start) = &self.start {
            let start = escape_attribute(start);
            let _ = write!(opf, "<guide><reference type=\"text\" title=\"\" href=\"{start}\"/></guide>");
        }
        opf.push_str("</package>");

        let mut ncx =
            String::from("<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\"><navMap>");
        let mut open = 0;
        for (i, (depth, title, target)) in self.contents.iter().enumerate() {
            // One entry can only lie one step inside the one before it.
            let depth = (*depth).min(open);
            ncx.push_str(&"</navPoint>".repeat(open - depth));
            open = depth + 1;
            // What only holds others leads to the first of them that is a page.
            let target = target.as_ref().or_else(|| self.contents[i + 1..].iter().find_map(|c| c.2.as_ref()));
            let target = target.map_or("", String::as_str);
            let _ = write!(
                ncx,
                "<navPoint id=\"n{i}\"><navLabel><text>{}</text></navLabel><content src=\"{}\"/>",
                escape(title),
                escape_attribute(target)
            );
        }
        ncx.push_str(&"</navPoint>".repeat(open));
        ncx.push_str("</navMap>");
        if !self.numbers.is_empty() {
            ncx.push_str("<pageList>");
            for (label, target) in &self.numbers {
                let (label, target) = (escape(label), escape_attribute(target));
                let _ = write!(
                    ncx,
                    "<pageTarget type=\"normal\"><navLabel><text>{label}</text></navLabel><content src=\"{target}\"/></pageTarget>"
                );
            }
            ncx.push_str("</pageList>");
        }
        ncx.push_str("</ncx>");

        let mut files = self.files;
        files.push((PACKAGE.to_owned(), opf.into_bytes()));
        files.push((CONTENTS.to_owned(), ncx.into_bytes()));
        Archive::held(files)
    }
}
