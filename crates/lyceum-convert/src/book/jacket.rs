//! A page at the start that shows what is known of the book: title,
//! authors, series, publisher, subjects and description.
use super::{Book, Chapter, Style};
use crate::markup::parse_content;

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Words of the page, by language.
fn words(language: &str) -> (&'static str, &'static str) {
    match language.split('-').next().unwrap_or("") {
        "pt" => ("por", "Sobre o livro"),
        "es" => ("por", "Sobre el libro"),
        "fr" => ("par", "À propos du livre"),
        "de" => ("von", "Über das Buch"),
        _ => ("by", "About the book"),
    }
}

const STYLE: &str = ".jacket{text-align:center;margin:2em 1em}.jacket h1{font-size:1.8em;margin:0 0 .3em}\
.jacket .series{font-variant:small-caps;letter-spacing:.05em;margin:0 0 1em}\
.jacket .authors{font-style:italic;font-size:1.2em;margin:0 0 1.2em}\
.jacket .facts,.jacket .subjects{font-size:.85em;margin:.3em 0}\
.jacket hr{width:30%;margin:1.5em auto}.jacket .description{text-align:justify}\
.jacket .description p{margin:0 0 .8em;text-indent:0}";

impl Book {
    /// Puts the page after the cover, or first.
    pub(crate) fn add_jacket(&mut self) {
        let m = &self.metadata;
        let (by, about) = words(m.language());
        let mut body = String::from("<div class=\"jacket\">");
        body.push_str(&format!("<h1>{}</h1>", escape(if m.title.is_empty() { "—" } else { &m.title })));
        if let Some(series) = &m.series {
            let position = series.position.as_deref().map(|p| format!(" · {p}")).unwrap_or_default();
            body.push_str(&format!("<p class=\"series\">{}{}</p>", escape(&series.name), escape(&position)));
        }
        let authors: Vec<&str> = m.authors().map(|a| a.name.as_str()).collect();
        if !authors.is_empty() {
            body.push_str(&format!("<p class=\"authors\">{by} {}</p>", escape(&authors.join(", "))));
        }
        let year = m.published.as_deref().map(|d| d.get(..4).unwrap_or(d));
        let facts: Vec<&str> = [m.publisher.as_deref(), year].into_iter().flatten().collect();
        if !facts.is_empty() {
            body.push_str(&format!("<p class=\"facts\">{}</p>", escape(&facts.join(" · "))));
        }
        if !m.subjects.is_empty() {
            body.push_str(&format!("<p class=\"subjects\">{}</p>", escape(&m.subjects.join(" · "))));
        }
        if let Some(description) = m.description.as_deref().filter(|d| !d.trim().is_empty()) {
            body.push_str(&format!("<hr/><div class=\"description\" aria-label=\"{about}\">"));
            // Descriptions often come as markup: only its text is kept.
            let text = parse_content(format!("<html><body>{description}</body></html>"))
                .map(|c| c.document.text_content(c.document.body()))
                .unwrap_or_else(|| description.to_owned());
            for paragraph in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
                body.push_str(&format!("<p>{}</p>", escape(paragraph)));
            }
            body.push_str("</div>");
        }
        body.push_str("</div>");
        let language = m.language().to_owned();
        let source = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\" lang=\"{language}\"><head><title>{about}</title></head><body>{body}</body></html>"
        );
        let Some(content) = parse_content(source) else { return };
        let path = self.free_path("text/jacket", "xhtml");
        let chapter = Chapter {
            path,
            title: about.into(),
            auxiliary: false,
            viewport: None,
            layout: Vec::new(),
            styles: vec![Style::Embedded(STYLE.into())],
            document: content.document,
        };
        let after_cover = self.cover.as_deref().is_some_and(|cover| {
            self.chapters.first().is_some_and(|c| {
                let doc = &c.document;
                doc.text_content(doc.body()).trim().is_empty()
                    && doc
                        .descendants(0)
                        .any(|(_, e)| doc.attributes(e).any(|(_, v)| v == format!("/{cover}")))
            })
        });
        self.chapters.insert(usize::from(after_cover), chapter);
    }
}
