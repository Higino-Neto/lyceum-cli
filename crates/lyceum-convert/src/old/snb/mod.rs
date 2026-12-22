//! SNB, of the Shanda Bambook: chapters of plain paragraphs and pictures.
pub(super) mod write;

use super::{inflate, u32_at};
use crate::book::build::{escape, page};
use crate::book::pack::Pages;
use crate::book::Book;
use crate::error::Error;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::{encoding, path};
use rustc_hash::FxHashSet;
use std::io::Read;

pub(super) const MAGIC: &[u8] = b"SNBP000B";
const DAMAGED: Error = Error::Damaged("the contents of this book are damaged");
const LARGEST: usize = 1 << 28;
const TEXT: usize = 0x4000_0000;

type Files = Vec<(String, Vec<u8>)>;

/// All files by name, and whether none is cut short.
fn files(data: &[u8]) -> Option<(Files, bool)> {
    let count = u32_at(data, 20)?;
    let packed = u32_at(data, 28)?;
    let pictures_length = u32_at(data, 32)?;
    let (table, _) = inflate(data.get(44..44usize.checked_add(packed)?)?, LARGEST);
    let names = table.get(count.checked_mul(12)?..)?;
    let pictures = data.get(44 + packed..)?;
    let texts = pictures.get(pictures_length.min(pictures.len())..)?;
    // Pieces of 32 KB, each a stream of its own.
    let mut text = Vec::new();
    let mut unpack = bzip2::read::MultiBzDecoder::new(texts).take(LARGEST as u64);
    // Past the last piece comes the list of pieces, which is no error.
    let _ = unpack.read_to_end(&mut text);
    let (mut text_at, mut picture_at) = (0usize, 0usize);
    let mut out = Vec::new();
    let mut whole = true;
    for (n, name) in names.split(|b| *b == 0).take(count).enumerate() {
        let (kind, size) = (u32_at(&table, 12 * n)?, u32_at(&table, 12 * n + 8)?);
        let (from, at) =
            if kind & TEXT != 0 { (&text[..], &mut text_at) } else { (pictures, &mut picture_at) };
        let end = at.saturating_add(size);
        whole &= end <= from.len();
        let file = from.get(*at..end.min(from.len())).unwrap_or(&[]);
        out.push((String::from_utf8_lossy(name).to_lowercase(), file.to_vec()));
        *at = end;
    }
    Some((out, whole))
}

pub(super) fn read(data: &[u8], warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let (files, whole) = files(data).ok_or(Error::Damaged("the list of files of this book is damaged"))?;
    if !whole {
        warnings.push(Warning::Removed { what: "damaged end of the book".into(), count: 1 });
    }
    let text = |name: &str| files.iter().find(|f| f.0 == name).map(|f| encoding::decode(&f.1));
    let mut pages = Pages::default();
    if let Some(facts) = text("snbf/book.snbf") {
        let doc = parse_xml(&facts).map_err(|_| DAMAGED)?;
        let fact = |name: &str| {
            let (at, _) = doc.descendants(0).find(|(_, e)| doc.name(e) == name)?;
            Some(doc.text_content(at).trim().to_owned()).filter(|v| !v.is_empty())
        };
        pages.title = fact("name").unwrap_or_default();
        pages.authors.extend(fact("author"));
        pages.language = fact("language");
        pages.publisher = fact("publisher").unwrap_or_default();
        pages.description = fact("abstract").unwrap_or_default();
        pages.cover = fact("cover").map(|c| format!("snbc/images/{}", path::normalize(&c).to_lowercase()));
    }
    // Chapters in the order of the contents, then those it leaves out.
    let mut order: Vec<(String, Option<String>)> = Vec::new();
    if let Some(contents) = text("snbf/toc.snbf") {
        let doc = parse_xml(&contents).map_err(|_| DAMAGED)?;
        for (at, chapter) in doc.descendants(0).filter(|(_, e)| doc.name(e) == "chapter") {
            let Some(source) = doc.attribute(chapter, "src") else { continue };
            let (source, _) = source.split_once('#').unwrap_or((source, ""));
            order.push((
                format!("snbc/{}", source.to_lowercase()),
                Some(doc.text_content(at).trim().to_owned()),
            ));
        }
    }
    order.extend(files.iter().filter(|f| f.0.ends_with(".snbc")).map(|f| (f.0.clone(), None)));
    let mut seen = FxHashSet::default();
    for (name, title) in order {
        let target = format!("{}.xhtml", name.trim_end_matches(".snbc"));
        let known = files.iter().any(|f| f.0 == name);
        if let Some(title) = title.filter(|t| known && !t.is_empty()) {
            pages.contents.push((0, title, Some(target.clone())));
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        match text(&name).map(|chapter| body(&chapter, &files)) {
            Some(Some(chapter)) => {
                pages.order.push(target.clone());
                pages.files.push((target, chapter.into_bytes()));
            }
            Some(None) => warnings.push(Warning::Removed { what: "damaged chapter".into(), count: 1 }),
            None => {}
        }
    }
    if pages.order.is_empty() {
        return Err(Error::Damaged("this book has no chapters"));
    }
    pages.files.extend(files.into_iter().filter(|f| f.0.starts_with("snbc/images/")));
    crate::epub::read_archive(pages.archive(), warnings)
}

fn body(chapter: &str, files: &[(String, Vec<u8>)]) -> Option<String> {
    let doc = parse_xml(chapter).ok()?;
    let mut title = String::new();
    let mut body = String::new();
    for (at, element) in doc.descendants(0) {
        let text = doc.text_content(at);
        match doc.name(element) {
            "title" => title = text.trim().to_owned(),
            "text" => {
                // Two wide spaces are its indent, which a title has too.
                let line = text.trim_matches(|c: char| c.is_whitespace());
                if line.is_empty() {
                    continue;
                }
                if body.is_empty() && line == title {
                    body.push_str(&format!("<h1>{}</h1>\n", escape(line)));
                } else {
                    body.push_str(&format!("<p>{}</p>\n", escape(line)));
                }
            }
            "img" => {
                let name = text.trim().to_lowercase();
                // Some programs name a picture by its way from the chapter.
                let end = name.rsplit("..").next().unwrap_or(&name);
                let known = |n: &str| files.iter().any(|f| f.0.strip_prefix("snbc/images/") == Some(n));
                let similar = || {
                    let mut found =
                        files.iter().filter(|f| f.0.starts_with("snbc/images/") && f.0.ends_with(end));
                    found.next().map(|f| f.0["snbc/images/".len()..].to_owned())
                };
                let name = if known(&name) { name } else { similar().unwrap_or(name) };
                body.push_str(&format!("<p><img src=\"images/{}\" alt=\"\"/></p>\n", path::encode(&name)));
            }
            _ => {}
        }
    }
    Some(page(&title, None, None, &body))
}
