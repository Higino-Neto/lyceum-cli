//! Compares a finished AZW3 with the model it came from.
use super::kindle::Kindle;
use lyceum_convert::book::{split_reference, Chapter, Namespace, Node};
use lyceum_convert::Book;

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#160;", "\u{a0}")
        .replace("&amp;", "&")
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = tag.split_once(&format!(" {name}=\""))?;
    rest.split('"').next()
}

/// Text and links of the body of a finished chapter. Checks that tags match.
fn scan(html: &str) -> (String, Vec<&str>) {
    let body = &html[html.find("<body").unwrap()..html.rfind("</html>").unwrap()];
    let (mut text, mut links, mut open) = (String::new(), Vec::new(), Vec::new());
    for piece in body.split('<').skip(1) {
        let (tag, after) = piece.split_once('>').unwrap();
        let name = tag.trim_start_matches('/').split([' ', '/']).next().unwrap();
        if tag.starts_with('/') {
            assert_eq!(open.pop(), Some(name));
        } else if !tag.ends_with('/') {
            open.push(name);
        }
        if matches!(name, "a" | "area") && !tag.starts_with('/') {
            links.extend(attribute(tag, "href"));
        }
        text.push_str(after);
    }
    assert!(open.is_empty());
    (unescape(&text), links)
}

/// The same from the model, without what a Kindle keeps elsewhere or cannot show.
fn expected(chapter: &Chapter) -> (String, Vec<&str>) {
    let doc = &chapter.document;
    let (mut text, mut links) = (String::new(), Vec::new());
    let mut skip = 0;
    let mut path = Vec::new();
    for node in &doc.nodes()[doc.body()..] {
        match node {
            Node::Open(e) => {
                let hidden = (e.namespace == Namespace::Svg) || matches!(doc.name(e), "audio" | "video");
                path.push(hidden);
                skip += hidden as usize;
                if skip == 0 && matches!(doc.name(e), "a" | "area") {
                    links.extend(doc.attribute(e, "href"));
                }
            }
            Node::Close => skip -= path.pop().unwrap_or(false) as usize,
            Node::Text(t) if skip == 0 => text.push_str(doc.text(t)),
            _ => {}
        }
    }
    (text, links)
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect()
}

/// Checks that a place is the element the reference names, or the chapter's start.
fn leads_to(
    kindle: &Kindle,
    chapters: &[&Chapter],
    reference: &str,
    (chapter, text): (usize, &str),
    start: bool,
) {
    let (path, id) = split_reference(reference).unwrap();
    assert_eq!(chapters[chapter].path, path, "{reference}");
    if id.is_empty() {
        assert!(start, "{reference}");
        return;
    }
    let tag = text.split('>').next().unwrap();
    let body = kindle.chapters[chapter].html.split_once("<body").unwrap().1.split('>').next().unwrap();
    let id = id.replace('&', "&amp;");
    let inside_drawing =
        tag.starts_with("<img") && attribute(tag, "src").is_some_and(|s| s.starts_with("kindle:"));
    let found = attribute(tag, "id") == Some(&id) || attribute(body, "id") == Some(&id) || inside_drawing;
    assert!(found, "{reference} leads to {tag}");
}

/// Panics at the first difference.
pub fn kindle_matches(book: &Book, kindle: &Kindle) {
    let mut chapters: Vec<&Chapter> = book.chapters.iter().collect();
    chapters.sort_by_key(|c| c.auxiliary);
    assert_eq!(kindle.chapters.len(), chapters.len());
    for (chapter, written) in chapters.iter().zip(&kindle.chapters) {
        let (text, links) = scan(&written.html);
        let (expected_text, expected_links) = expected(chapter);
        assert!(squeeze(&text) == squeeze(&expected_text), "text of {}", chapter.path);
        assert_eq!(links.len(), expected_links.len(), "links of {}", chapter.path);
        for (link, reference) in links.iter().zip(expected_links) {
            if split_reference(reference).is_none() {
                assert_eq!(unescape(link), reference);
                continue;
            }
            let start = link.ends_with(":off:0000000000");
            leads_to(kindle, &chapters, reference, kindle.follow(link), start);
        }
        for piece in written.html.split("kindle:embed:").skip(1) {
            let number = usize::from_str_radix(&piece[..4], 32).unwrap();
            assert!(!kindle.resource(number).starts_with(b"FONT"));
        }
        for piece in written.html.split("kindle:flow:").skip(1) {
            let number = usize::from_str_radix(&piece[..4], 32).unwrap();
            assert_eq!(
                kindle.flows[number - 1].starts_with("<svg"),
                piece[4..].starts_with("?mime=image/svg+xml")
            );
        }
    }
    assert_eq!(kindle.contents.len(), book.toc.len());
    // The index goes level by level; following the parents gives the order back.
    let mut left: Vec<usize> = (0..kindle.contents.len()).collect();
    let mut open: Vec<usize> = Vec::new();
    for entry in &book.toc {
        open.truncate(entry.level - 1);
        let next = left.iter().position(|&i| kindle.contents[i].parent == open.last().copied()).unwrap();
        let number = left.remove(next);
        let found = &kindle.contents[number];
        assert_eq!((found.title.as_str(), found.depth), (entry.title.as_str(), entry.level - 1));
        assert_eq!(kindle.fragments[found.fragment].position + found.offset, found.position);
        leads_to(kindle, &chapters, &entry.href, kindle.at(found.fragment, found.offset), found.offset == 0);
        open.push(number);
    }
}
