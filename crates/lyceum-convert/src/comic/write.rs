//! A comic out: the pictures of a book in reading order, with ComicInfo.xml.
use crate::book::{Book, Direction, Node};
use crate::error::Error;
use crate::markup::Output;
use crate::report::Warning;
use crate::util::media;
use crate::util::zip::{Packed, Writer};
use rustc_hash::{FxHashMap, FxHashSet};
use std::io::Write;

pub(crate) fn write(book: &Book, out: &mut dyn Write, warnings: &mut Vec<Warning>) -> Result<(), Error> {
    let places: FxHashMap<&str, usize> =
        book.resources.iter().enumerate().map(|(i, r)| (r.path.as_str(), i)).collect();
    let mut seen = FxHashSet::default();
    let mut order = Vec::new();
    let mut words = 0;
    let mut add = |path: &str| {
        let path = path.trim_start_matches('/');
        if let Some(&i) = places.get(path).filter(|&&i| seen.insert(i)) {
            order.push(i);
        }
    };
    // The cover opens the book, also where no page shows it.
    let shown_first = book.chapters.first().is_some_and(|c| c.viewport.is_some());
    if let Some(cover) = book.cover.as_deref().filter(|_| !shown_first) {
        add(cover);
    }
    for chapter in &book.chapters {
        let doc = &chapter.document;
        for node in &doc.nodes()[doc.body()..] {
            match node {
                Node::Open(element) => {
                    let source = match doc.name(element) {
                        "img" => doc.attribute(element, "src"),
                        "image" => doc.attribute(element, "xlink:href").or(doc.attribute(element, "href")),
                        _ => None,
                    };
                    if let Some(source) = source {
                        add(&crate::util::path::decode(source));
                    }
                }
                Node::Text(text) => words += doc.text(text).split_whitespace().count(),
                _ => {}
            }
        }
    }
    let is_page = |i: &usize| matches!(&*book.resources[*i].media_type, t if t.starts_with("image/") && t != "image/svg+xml");
    let drawings = order.iter().filter(|i| !is_page(i)).count();
    order.retain(is_page);
    if order.is_empty() {
        return Err(Error::Unfit("a comic is made of pictures, and this book has none"));
    }
    if words > 0 {
        warnings.push(Warning::Removed {
            what: "words of text, which a comic cannot hold,".into(),
            count: words,
        });
    }
    if drawings > 0 {
        warnings.push(Warning::Removed { what: "vector drawings".into(), count: drawings });
    }
    let digits = order.len().to_string().len().max(3);
    let mut archive = Writer::new(out);
    archive.add(&Packed::deflated("ComicInfo.xml", info(book, order.len())))?;
    let numbered: Vec<(usize, usize)> = order.into_iter().enumerate().collect();
    archive.add_all(
        &numbered,
        |(_, i)| book.resources[*i].data.weight(),
        |(number, i)| {
            let resource = &book.resources[*i];
            let name = format!("{:0digits$}.{}", number + 1, media::extension(&resource.media_type));
            Packed::stored(name, resource.data.clone())
        },
    )?;
    archive.finish()
}

/// The facts of the book, in the order the schema of ComicInfo asks for.
fn info(book: &Book, pages: usize) -> Vec<u8> {
    let metadata = &book.metadata;
    let names = |roles: &[&str]| {
        let names = metadata.contributors.iter().filter(|c| roles.contains(&c.role.as_str()));
        names.map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
    };
    let mut date = metadata.published.as_deref().unwrap_or("").split(['-', 'T']);
    let mut number =
        || date.next().and_then(|d| d.parse::<u32>().ok()).map_or(String::new(), |n| n.to_string());
    let (year, month, day) = (number(), number(), number());
    let series = metadata.series.as_ref();
    let fields = [
        ("Title", metadata.title.clone()),
        ("Series", series.map_or(String::new(), |s| s.name.clone())),
        ("Number", series.and_then(|s| s.position.clone()).unwrap_or_default()),
        ("Summary", metadata.description.as_deref().map(crate::util::text::plain).unwrap_or_default()),
        ("Year", year),
        ("Month", month),
        ("Day", day),
        ("Writer", names(&["aut"])),
        ("Penciller", names(&["ill", "art"])),
        ("Colorist", names(&["clr"])),
        ("CoverArtist", names(&["cov"])),
        ("Editor", names(&["edt"])),
        ("Publisher", metadata.publisher.clone().unwrap_or_default()),
        ("Genre", metadata.subjects.join(", ")),
        ("PageCount", pages.to_string()),
        ("LanguageISO", Some(metadata.language()).filter(|l| *l != "und").unwrap_or("").to_owned()),
        (
            "Manga",
            if metadata.direction == Some(Direction::RightToLeft) {
                "YesAndRightToLeft".into()
            } else {
                String::new()
            },
        ),
        ("GTIN", metadata.identifier("isbn").unwrap_or("").to_owned()),
    ];
    let mut out = Output::default();
    out.raw("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xmlns:xsd=\"http://www.w3.org/2001/XMLSchema\">\n");
    for (name, value) in fields.iter().filter(|f| !f.1.is_empty()) {
        out.raw(&format!("  <{name}>"));
        out.text(value);
        out.raw(&format!("</{name}>\n"));
    }
    out.raw("</ComicInfo>\n");
    out.bytes
}
