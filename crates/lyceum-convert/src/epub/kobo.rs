//! What Kobo readers add to an EPUB (KEPUB): every sentence and picture in a
//! numbered `koboSpan`, and the body inside two divs that their layout uses.
use super::write::Relative;
use crate::book::{Document, Element, Namespace};
use crate::markup::{write_nodes, Output, Rewrite, Step};

pub(super) const STYLE: &str =
    "<style type=\"text/css\" class=\"kobostylehacks\">div#book-inner { margin-top: 0; margin-bottom: 0; }</style>\n";

/// Elements that start a new paragraph of spans.
fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "dt"
            | "dd"
            | "td"
            | "th"
            | "blockquote"
            | "pre"
            | "figcaption"
            | "caption"
            | "section"
            | "article"
            | "aside"
            | "header"
            | "footer"
            | "figure"
            | "table"
            | "tr"
            | "ul"
            | "ol"
            | "dl"
            | "body"
    )
}

/// Elements whose text must not be cut into spans.
fn is_closed(element: &Element, name: &str) -> bool {
    element.namespace != Namespace::Html
        || matches!(
            name,
            "script" | "style" | "title" | "rt" | "rp" | "textarea" | "select" | "option" | "time"
        )
}

/// Writes the body with its spans and the two divs.
pub(super) fn body(doc: &Document, body: usize, out: &mut Output, relative: Relative) {
    let Some(element) = doc.element(body) else { return };
    out.raw("<body");
    for (name, value) in doc.attributes(element) {
        out.attribute(name, value);
    }
    out.raw(">\n<div id=\"book-columns\"><div id=\"book-inner\">");
    let mut spans = Spans { doc, relative, paragraph: 0, segment: 0, closed_until: 0, at: 0 };
    write_nodes(doc, body + 1..element.close as usize, out, &mut spans);
    out.raw("</div></div>\n</body>");
}

struct Spans<'d, 'r> {
    doc: &'d Document,
    relative: Relative<'r>,
    paragraph: usize,
    segment: usize,
    /// Text before this node index is inside an element that takes no spans.
    closed_until: usize,
    at: usize,
}

impl Spans<'_, '_> {
    fn open(&mut self, out: &mut Output) {
        if self.paragraph == 0 {
            self.paragraph = 1;
        }
        self.segment += 1;
        out.raw("<span class=\"koboSpan\" id=\"kobo.");
        out.raw(&self.paragraph.to_string());
        out.raw(".");
        out.raw(&self.segment.to_string());
        out.raw("\">");
    }
}

impl<'d> Rewrite<'d> for Spans<'d, '_> {
    fn position(&mut self, index: usize) {
        self.at = index;
    }

    fn element(&mut self, index: usize, out: &mut Output) -> Step {
        let doc = self.doc;
        let Some(element) = doc.element(index) else { return Step::Write };
        if index < self.closed_until {
            return Step::Write;
        }
        let name = doc.name(element);
        if is_closed(element, name) {
            self.closed_until = element.close as usize;
            return Step::Write;
        }
        if is_block(name) {
            self.paragraph += 1;
            self.segment = 0;
        }
        if name == "img" {
            self.open(out);
            out.raw("<img");
            for (key, value) in doc.attributes(element) {
                self.relative.attribute(name, key, value, out);
            }
            out.raw("/></span>");
            return Step::Skip;
        }
        Step::Write
    }

    fn attribute(&mut self, element: &'d str, name: &'d str, value: &'d str, out: &mut Output) {
        self.relative.attribute(element, name, value, out);
    }

    fn text(&mut self, text: &str, out: &mut Output) {
        if self.at < self.closed_until || text.trim().is_empty() {
            return out.text(text);
        }
        for sentence in sentences(text) {
            if sentence.trim().is_empty() {
                out.text(sentence);
                continue;
            }
            self.open(out);
            out.text(sentence);
            out.raw("</span>");
        }
    }
}

/// Pieces of text that each end a sentence, with the spaces after it.
fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let ends = matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？');
        if !ends {
            continue;
        }
        // Closing quotes and brackets stay with their sentence.
        let mut end = at + c.len_utf8();
        while let Some(&(next_at, next)) = chars.peek() {
            if matches!(
                next,
                '.' | '!' | '?' | '…' | '"' | '\'' | '”' | '’' | '»' | ')' | ']' | '」' | '』' | '）'
            ) {
                end = next_at + next.len_utf8();
                chars.next();
            } else {
                break;
            }
        }
        let cjk = matches!(c, '。' | '！' | '？');
        let spaced = chars.peek().is_some_and(|&(_, next)| next.is_whitespace());
        if !(spaced || cjk) {
            continue;
        }
        while let Some(&(next_at, next)) = chars.peek() {
            if next.is_whitespace() {
                end = next_at + next.len_utf8();
                chars.next();
            } else {
                break;
            }
        }
        out.push(&text[start..end]);
        start = end;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// Takes the Kobo additions out of a chapter, for reading a KEPUB as a plain
/// EPUB: spans and the two divs go, what they held stays.
/// The rule that comes with the divs, and nothing else.
pub(super) fn is_own_style(css: &str) -> bool {
    css.trim() == "div#book-inner { margin-top: 0; margin-bottom: 0; }"
}

pub(super) fn strip(doc: &mut Document) {
    let added: Vec<usize> = doc
        .descendants(0)
        .filter(|(_, e)| {
            let name = doc.name(e);
            let id = doc.attribute(e, "id").unwrap_or("");
            (name == "span" && (doc.attribute(e, "class") == Some("koboSpan") || id.starts_with("kobo.")))
                || (name == "div" && matches!(id, "book-columns" | "book-inner"))
        })
        .map(|(i, _)| i)
        .collect();
    for index in added {
        doc.unwrap(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::parse_content;

    #[test]
    fn cuts_sentences() {
        assert_eq!(sentences("One. Two! \"Three?\" Four"), ["One. ", "Two! ", "\"Three?\" ", "Four"]);
        assert_eq!(sentences("Mr.Smith 3.14 ok."), ["Mr.Smith 3.14 ok."]);
        assert_eq!(sentences("一。二。"), ["一。", "二。"]);
    }

    #[test]
    fn spans_sentences_and_pictures_but_not_drawings() {
        let source = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title></head><body class=\"c\">\
                      <h1>Title</h1><p>One. Two.</p><p><img src=\"/a.png\" alt=\"\"/></p>\
                      <svg xmlns=\"http://www.w3.org/2000/svg\"><text>no</text></svg><p>After</p></body></html>";
        let doc = parse_content(source.into()).unwrap().document;
        let mut out = Output::default();
        body(&doc, doc.body(), &mut out, Relative { from: "text/c.xhtml" });
        let html = String::from_utf8(out.bytes).unwrap();
        assert!(html.starts_with("<body class=\"c\">\n<div id=\"book-columns\"><div id=\"book-inner\"><h1><span class=\"koboSpan\" id=\"kobo.1.1\">Title</span></h1>"), "{html}");
        assert!(html.contains("<p><span class=\"koboSpan\" id=\"kobo.2.1\">One. </span><span class=\"koboSpan\" id=\"kobo.2.2\">Two.</span></p>"));
        assert!(
            html.contains("<span class=\"koboSpan\" id=\"kobo.3.1\"><img src=\"../a.png\" alt=\"\"/></span>")
        );
        assert!(html.contains("<text>no</text>"));
        assert!(html.contains("<p><span class=\"koboSpan\" id=\"kobo.4.1\">After</span></p>"));

        let again = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>t</title></head>{html}</html>"
        );
        let mut doc = parse_content(again).unwrap().document;
        strip(&mut doc);
        let mut out = Output::default();
        let body = doc.body();
        write_nodes(
            &doc,
            body..doc.element(body).unwrap().close as usize + 1,
            &mut out,
            &mut crate::markup::Plain,
        );
        let plain = String::from_utf8(out.bytes).unwrap();
        assert!(
            plain.contains("<h1>Title</h1><p>One. Two.</p><p><img src=\"../a.png\" alt=\"\"/></p>"),
            "{plain}"
        );
    }
}
