//! Where the text of a book starts, past cover, title page, contents and
//! the like, for readers that open a book there.
use super::{Book, Chapter};

/// Titles of pages that come before the text, in the languages the
/// converter knows. Compared in lower case, at the start of a title.
const FRONT: [&str; 34] = [
    "cover",
    "title page",
    "title",
    "half title",
    "copyright",
    "dedication",
    "contents",
    "table of contents",
    "epigraph",
    "imprint",
    "colophon",
    "also by",
    "praise",
    "capa",
    "folha de rosto",
    "rosto",
    "sumário",
    "índice",
    "dedicatória",
    "créditos",
    "ficha",
    "portada",
    "créditos",
    "couverture",
    "titre",
    "sommaire",
    "table des matières",
    "dédicace",
    "umschlag",
    "titel",
    "inhalt",
    "inhaltsverzeichnis",
    "widmung",
    "impressum",
];

fn is_front(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    FRONT.iter().any(|front| {
        title == *front || title.strip_prefix(front).is_some_and(|r| r.starts_with([' ', ':', '.']))
    })
}

/// A page with a picture and next to no text.
fn is_picture_page(chapter: &Chapter) -> bool {
    let doc = &chapter.document;
    doc.text_content(doc.body()).trim().chars().count() < 40
        && doc.descendants(doc.body()).any(|(_, e)| matches!(doc.name(e), "img" | "image" | "svg"))
}

impl Book {
    /// Where reading starts: what the book says, or else the first entry of
    /// the contents that is not front matter, or the first page of some
    /// length.
    pub fn reading_start(&self) -> Option<String> {
        if let Some(start) = &self.start {
            return Some(start.clone());
        }
        let first = self.chapters.iter().find(|c| !c.auxiliary)?;
        let listed = self.toc.iter().find(|entry| !is_front(&entry.title)).map(|entry| entry.href.clone());
        let lengthy = self
            .chapters
            .iter()
            .filter(|c| !c.auxiliary && !is_picture_page(c))
            .find(|c| c.document.text_content(c.document.body()).chars().count() > 1500)
            .map(|c| format!("/{}", c.path));
        let start = listed.or(lengthy)?;
        // The very first page says nothing a reader would not see anyway.
        (start.split('#').next() != Some(&format!("/{}", first.path))).then_some(start)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn front_matter() {
        assert!(super::is_front("Copyright"));
        assert!(super::is_front("Title Page"));
        assert!(super::is_front("Sumário"));
        assert!(!super::is_front("Chapter 1"));
        assert!(!super::is_front("Titanic days"));
        assert!(!super::is_front("Contentment"));
    }
}
