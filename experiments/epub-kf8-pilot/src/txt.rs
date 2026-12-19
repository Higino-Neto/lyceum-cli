//! Plain text output: a paragraph per line, a blank line between blocks.
use crate::epub::{Book, Chapter};
use crate::text::is_space;
use crate::xml::Tok;
use rayon::prelude::*;

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address" | "article" | "aside" | "blockquote" | "caption" | "dd" | "div" | "dl" | "dt" | "figcaption" | "figure" | "footer" | "h1" | "h2" | "h3" | "h4"
            | "h5" | "h6" | "header" | "hr" | "li" | "main" | "nav" | "ol" | "p" | "pre" | "section" | "table" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" | "ul"
    )
}

fn chapter_text(chapter: &Chapter) -> String {
    let doc = &chapter.doc;
    let mut out = String::with_capacity(chapter.body.len() * 40);
    // Line breaks owed before the next word, and whether a space is owed too.
    let (mut breaks, mut blocks, mut space) = (0usize, false, false);
    let mut open: Vec<(bool, bool)> = Vec::new();
    let mut raw = 0;
    for tok in &doc.toks[chapter.body.clone()] {
        match tok {
            Tok::Open(e) => {
                let name = doc.local(e);
                let (block, style) = (is_block(name), name == "style");
                blocks |= block;
                raw += style as usize;
                breaks += (name == "br") as usize;
                open.push((block, style));
            }
            Tok::Close => {
                let (block, style) = open.pop().unwrap_or_default();
                blocks |= block;
                raw -= style as usize;
            }
            Tok::Text(span) if raw == 0 => {
                for (i, word) in doc.s(*span).split(is_space).enumerate() {
                    space |= i > 0;
                    if word.is_empty() {
                        continue;
                    }
                    if !out.is_empty() {
                        if blocks {
                            out.push_str("\r\n\r\n");
                        } else if breaks > 0 {
                            (0..breaks).for_each(|_| out.push_str("\r\n"));
                        } else if space {
                            out.push(' ');
                        }
                    }
                    (breaks, blocks, space) = (0, false, false);
                    out.push_str(word);
                }
            }
            _ => {}
        }
        if blocks {
            breaks = 0;
        }
    }
    if out.is_empty() { chapter.title.clone() } else { out }
}

pub fn build(book: &Book) -> Vec<u8> {
    let texts: Vec<String> = book.chapters.par_iter().map(chapter_text).collect();
    texts.join("\r\n\r\n\r\n").into_bytes()
}
