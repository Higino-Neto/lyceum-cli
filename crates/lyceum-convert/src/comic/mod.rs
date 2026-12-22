//! Comic archives (CBZ): a ZIP of pictures, one per page, in the order of
//! their names, with ComicInfo.xml for the facts. Becomes a fixed-layout
//! book, a page per picture.
use crate::book::build::{escape_attribute, page, Builder};
use crate::book::{Book, Contents, Contributor, Direction, Identifier, Metadata, Series, TocEntry};
use crate::error::Error;
use crate::images;
use crate::markup::parse_xml;
use crate::report::Warning;
use crate::util::text::collapse;
use crate::util::{encoding, input::Input, media, zip::Archive};
use std::cmp::Ordering;

const STYLE_PATH: &str = "styles/comic.css";
const STYLE: &str = "\
html, body { margin: 0; padding: 0; }
.page { margin: 0; padding: 0; overflow: hidden; }
.page img { display: block; width: 100%; height: 100%; margin: 0; }
";

const PICTURE_EXTENSIONS: [&str; 6] = ["jpg", "jpeg", "png", "gif", "webp", "bmp"];

fn is_picture(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    !file.starts_with('.')
        && !lower.starts_with("__macosx/")
        && file.rsplit_once('.').is_some_and(|(_, e)| PICTURE_EXTENSIONS.contains(&e))
}

/// Whether a ZIP holds pictures and nothing to read: a comic.
pub(crate) fn is_comic(names: &[String]) -> bool {
    let pictures = names.iter().filter(|n| is_picture(n)).count();
    let text = names.iter().any(|n| {
        let n = n.to_ascii_lowercase();
        n.ends_with(".html") || n.ends_with(".xhtml") || n.ends_with(".htm") || n.ends_with(".opf")
    });
    pictures > 0 && !text
}

/// Names compared as people do: `page2` before `page10`.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let digits = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
                let (m, n) = (digits(a), digits(b));
                let trim = |s: &[u8]| s.iter().skip_while(|&&c| c == b'0').count();
                let (ta, tb) = (trim(&a[..m]), trim(&b[..n]));
                let order = ta.cmp(&tb).then_with(|| a[m - ta..m].cmp(&b[n - tb..n])).then(m.cmp(&n));
                if order != Ordering::Equal {
                    return order;
                }
                (a, b) = (&a[m..], &b[n..]);
            }
            (Some(x), Some(y)) => {
                let order = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                (a, b) = (&a[1..], &b[1..]);
            }
        }
    }
}

pub(crate) fn read(input: &Input, warnings: &mut Vec<Warning>) -> Result<Book, Error> {
    let archive = Archive::open(input)?;
    let mut names: Vec<String> = archive.names().filter(|n| is_picture(n)).map(str::to_owned).collect();
    if names.is_empty() {
        return Err(Error::Damaged("the archive holds no pictures"));
    }
    names.sort_by(|a, b| natural(a, b));
    let info = archive
        .names()
        .find(|n| n.rsplit('/').next().is_some_and(|f| f.eq_ignore_ascii_case("comicinfo.xml")))
        .and_then(|n| archive.read(n))
        .map(|file| encoding::decode(&file.data));
    let (metadata, front_cover) = info.as_deref().map(comic_info).unwrap_or_default();

    let mut builder = Builder::new(Metadata::default());
    builder.resource(STYLE_PATH, STYLE.as_bytes().to_vec());
    let mut pages = Vec::new();
    for name in &names {
        let Some(file) = archive.leave(name) else {
            warnings.push(Warning::DamagedFile { path: name.clone() });
            continue;
        };
        if file.damaged {
            warnings.push(Warning::DamagedFile { path: name.clone() });
        }
        let Some(kind) = media::sniff(&file.head).filter(|k| k.starts_with("image/")) else { continue };
        let Some((width, height)) = images::dimensions(&file.data.bytes(), kind) else {
            warnings.push(Warning::DamagedFile { path: name.clone() });
            continue;
        };
        let number = pages.len() + 1;
        let picture = format!("images/page{number:04}.{}", media::extension(kind));
        builder.resource(&picture, file.data);
        pages.push((name.clone(), picture, width.round() as u32, height.round() as u32));
    }
    if pages.is_empty() {
        return Err(Error::Damaged("no picture of the archive could be read"));
    }

    let language = metadata.languages.first().cloned();
    let mut toc = Vec::new();
    let mut folder = None;
    for (index, (name, picture, width, height)) in pages.iter().enumerate() {
        let path = format!("text/page{:04}.xhtml", index + 1);
        let style = format!("width: {width}px; height: {height}px");
        let body = format!(
            "<div class=\"page\" style=\"{}\"><img src=\"../{}\" alt=\"\"/></div>",
            escape_attribute(&style),
            escape_attribute(picture)
        );
        let title = format!("{}", index + 1);
        builder.generated(
            &path,
            page(&title, language.as_deref(), Some("../styles/comic.css"), &body),
            warnings,
        );
        if let Some(chapter) = builder.book.chapters.last_mut() {
            chapter.viewport = Some(format!("width={width}, height={height}"));
        }
        // A folder per chapter, when there are several.
        let parent = name.rsplit_once('/').map(|(p, _)| p.to_owned());
        if parent != folder {
            let title = parent.as_deref().and_then(|p| p.rsplit('/').next()).unwrap_or("").to_owned();
            toc.push(TocEntry { title, href: format!("/{path}"), level: 1 });
            folder = parent;
        }
    }
    if toc.len() < 2 || toc.iter().any(|e| e.title.is_empty()) {
        toc.clear();
    }
    let cover = front_cover.and_then(|i| pages.get(i)).unwrap_or(&pages[0]).1.clone();
    builder.book.cover = Some(cover);
    builder.book.metadata = metadata;
    builder.book.metadata.fixed_layout = true;
    if toc.is_empty() {
        let title = builder.book.metadata.title.clone();
        let title = if title.is_empty() { "1".to_owned() } else { title };
        toc.push(TocEntry { title, href: "/text/page0001.xhtml".into(), level: 1 });
    }
    builder.book.toc = toc;
    builder.finish(Contents::Own, warnings)
}

/// The facts of ComicInfo.xml, and the index of the page that is the cover.
fn comic_info(xml: &str) -> (Metadata, Option<usize>) {
    let mut metadata = Metadata::default();
    let Ok(doc) = parse_xml(xml) else { return (metadata, None) };
    let field = |name: &str| {
        doc.children(0)
            .find(|(_, e)| doc.name(e).eq_ignore_ascii_case(name))
            .map(|(i, _)| collapse(&doc.text_content(i)))
            .filter(|t| !t.is_empty())
    };
    let series = field("Series");
    let number = field("Number").or_else(|| field("Volume"));
    metadata.title = match (field("Title"), &series, &number) {
        (Some(title), _, _) => title,
        (None, Some(series), Some(number)) => format!("{series} {number}"),
        (None, Some(series), None) => series.clone(),
        _ => String::new(),
    };
    if let Some(name) = series {
        metadata.series = Some(Series { name, position: number });
    }
    for (tag, role) in [
        ("Writer", "aut"),
        ("Penciller", "ill"),
        ("Inker", "ill"),
        ("Colorist", "clr"),
        ("CoverArtist", "cov"),
        ("Editor", "edt"),
    ] {
        for name in field(tag).iter().flat_map(|v| v.split(',')).map(str::trim).filter(|n| !n.is_empty()) {
            if !metadata.contributors.iter().any(|c| c.name == name && c.role == role) {
                metadata.contributors.push(Contributor {
                    name: name.to_owned(),
                    sort: None,
                    role: role.into(),
                });
            }
        }
    }
    metadata.publisher = field("Publisher");
    metadata.description = field("Summary");
    if let Some(year) = field("Year").filter(|y| y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit())) {
        let part = |name| field(name).and_then(|v| v.parse::<u8>().ok()).filter(|v| (1..=31).contains(v));
        metadata.published = Some(match (part("Month"), part("Day")) {
            (Some(m), Some(d)) => format!("{year}-{m:02}-{d:02}"),
            (Some(m), None) => format!("{year}-{m:02}"),
            _ => year,
        });
    }
    if let Some(language) = field("LanguageISO") {
        metadata.languages.push(language);
    }
    for subject in ["Genre", "Tags"].iter().filter_map(|t| field(t)) {
        metadata
            .subjects
            .extend(subject.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned));
    }
    if let Some(gtin) = field("GTIN") {
        let digits: String = gtin.chars().filter(char::is_ascii_digit).collect();
        let scheme = if digits.len() == 13 && (digits.starts_with("978") || digits.starts_with("979")) {
            "isbn"
        } else {
            ""
        };
        metadata.identifiers.push(Identifier { scheme: scheme.into(), value: digits });
    }
    if field("Manga").is_some_and(|m| m.eq_ignore_ascii_case("YesAndRightToLeft")) {
        metadata.direction = Some(Direction::RightToLeft);
    }
    let cover = doc
        .descendants(0)
        .filter(|(_, e)| doc.name(e) == "Page")
        .find(|(_, e)| doc.attribute(e, "Type") == Some("FrontCover"))
        .and_then(|(_, e)| doc.attribute(e, "Image")?.parse().ok());
    (metadata, cover)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_names_as_people_do() {
        let mut names = vec!["p10.jpg", "p2.jpg", "P1.jpg", "p02b.jpg", "a/p3.jpg"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["a/p3.jpg", "P1.jpg", "p2.jpg", "p02b.jpg", "p10.jpg"]);
    }

    #[test]
    fn reads_comic_info() {
        let xml = "<?xml version=\"1.0\"?><ComicInfo><Series>Rua</Series><Number>3</Number>\
                   <Writer>Ana, Rui</Writer><Penciller>Ana</Penciller><Year>2020</Year><Month>4</Month>\
                   <LanguageISO>pt</LanguageISO><Manga>YesAndRightToLeft</Manga>\
                   <Pages><Page Image=\"1\" Type=\"FrontCover\"/></Pages></ComicInfo>";
        let (m, cover) = comic_info(xml);
        assert_eq!(m.title, "Rua 3");
        assert_eq!(m.series, Some(Series { name: "Rua".into(), position: Some("3".into()) }));
        assert_eq!(m.authors().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Ana", "Rui"]);
        assert_eq!(m.published.as_deref(), Some("2020-04"));
        assert_eq!(m.direction, Some(Direction::RightToLeft));
        assert_eq!(cover, Some(1));
    }
}
