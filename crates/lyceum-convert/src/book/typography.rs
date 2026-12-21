//! Quotes and dashes as a typesetter writes them, in the manner of the
//! book's language, or back to the plain ones of a keyboard.
use super::dom::{Document, Node};
use super::Book;
use rayon::prelude::*;

/// What to do with quotes, dashes and ellipses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Punctuation {
    /// As the book has them.
    #[default]
    Kept,
    /// Curly quotes, dashes and ellipses.
    Typographic,
    /// Straight quotes, hyphens and three dots.
    Plain,
}

/// Opening and closing marks for quotations and for quotations inside them.
struct Marks {
    double: (&'static str, &'static str),
    single: (&'static str, &'static str),
}

fn marks(language: &str) -> Marks {
    let lower = language.to_ascii_lowercase();
    let (main, region) = lower.split_once('-').unwrap_or((&lower, ""));
    match (main, region) {
        ("fr", _) => Marks { double: ("«\u{a0}", "\u{a0}»"), single: ("“", "”") },
        ("pt", "pt") | ("es", _) | ("it", _) | ("ru", _) => {
            Marks { double: ("«", "»"), single: ("“", "”") }
        }
        ("de", "ch") => Marks { double: ("«", "»"), single: ("‹", "›") },
        ("de", _) | ("cs", _) | ("sk", _) => Marks { double: ("„", "“"), single: ("‚", "‘") },
        ("pl", _) | ("ro", _) | ("hu", _) => Marks { double: ("„", "”"), single: ("‚", "’") },
        ("sv", _) | ("fi", _) => Marks { double: ("”", "”"), single: ("’", "’") },
        _ => Marks { double: ("“", "”"), single: ("‘", "’") },
    }
}

/// Elements whose text is code or must stay as typed.
fn is_verbatim(name: &str) -> bool {
    matches!(name, "pre" | "code" | "kbd" | "samp" | "tt" | "var" | "script" | "style" | "math" | "svg")
}

impl Book {
    pub fn set_punctuation(&mut self, punctuation: Punctuation) {
        if punctuation == Punctuation::Kept {
            return;
        }
        let language = self.metadata.language().to_owned();
        self.chapters.par_iter_mut().for_each(|chapter| {
            let doc = &mut chapter.document;
            let language = doc
                .element(0)
                .and_then(|root| doc.attribute(root, "lang").or_else(|| doc.attribute(root, "xml:lang")))
                .map_or(language.clone(), str::to_owned);
            match punctuation {
                Punctuation::Typographic => typeset(doc, &marks(&language)),
                Punctuation::Plain => flatten(doc),
                Punctuation::Kept => {}
            }
        });
    }
}

/// Text nodes outside code, each with the index of the block it is in, so
/// that a quote never pairs across paragraphs.
fn texts(doc: &Document) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut verbatim = 0usize;
    // For each open element: whether it is code, and whether it is a block.
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut block = 0;
    for (index, node) in doc.nodes().iter().enumerate() {
        match node {
            Node::Open(element) => {
                let name = doc.name(element);
                let code = is_verbatim(name);
                let boundary = super::dom::is_block(name) || name == "br";
                verbatim += usize::from(code);
                stack.push((code, boundary));
                block += usize::from(boundary);
            }
            Node::Close => {
                let (code, boundary) = stack.pop().unwrap_or_default();
                verbatim -= usize::from(code);
                block += usize::from(boundary);
            }
            Node::Text(_) if verbatim == 0 => out.push((index, block)),
            _ => {}
        }
    }
    out
}

fn text_of(doc: &Document, index: usize) -> &str {
    match &doc.nodes()[index] {
        Node::Text(text) => doc.text(text),
        _ => "",
    }
}

fn opens(before: Option<char>) -> bool {
    before.is_none_or(|c| c.is_whitespace() || "([{<—–-/«„‚“‘".contains(c))
}

fn typeset(doc: &mut Document, marks: &Marks) {
    let mut before: Option<char> = None;
    let mut current_block = usize::MAX;
    let mut edits = Vec::new();
    for (index, block) in texts(doc) {
        if block != current_block {
            before = None;
            current_block = block;
        }
        let text = text_of(doc, index);
        if !text.contains(['"', '\'', '-', '.']) {
            before = text.chars().last().or(before);
            continue;
        }
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len() + 8);
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let after = chars.get(i + 1).copied();
            match c {
                '"' => out.push_str(if opens(before) { marks.double.0 } else { marks.double.1 }),
                '\'' => {
                    let letter_before = before.is_some_and(char::is_alphanumeric);
                    let apostrophe = letter_before || after.is_some_and(|a| a.is_ascii_digit());
                    if apostrophe {
                        out.push('’');
                    } else if opens(before) {
                        out.push_str(marks.single.0);
                    } else {
                        out.push_str(marks.single.1);
                    }
                }
                '-' if after == Some('-') => {
                    // "--" and "---" are both a dash.
                    out.push('—');
                    i += 1;
                    if chars.get(i + 1) == Some(&'-') {
                        i += 1;
                    }
                }
                '-' if before == Some(' ') && after == Some(' ') => out.push('–'),
                '.' if after == Some('.') && chars.get(i + 2) == Some(&'.') => {
                    out.push('…');
                    i += 2;
                }
                _ => out.push(c),
            }
            before = out.chars().last();
            i += 1;
        }
        if out != text {
            edits.push((index, out));
        }
    }
    for (index, text) in edits {
        doc.set_text(index, &text);
    }
}

fn flatten(doc: &mut Document) {
    let mut edits = Vec::new();
    for (index, _) in texts(doc) {
        let text = text_of(doc, index);
        if text.is_ascii() {
            continue;
        }
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '“' | '”' | '„' | '«' | '»' | '″' => out.push('"'),
                '‘' | '’' | '‚' | '‹' | '›' | '′' => out.push('\''),
                '—' => out.push_str("--"),
                '–' => out.push('-'),
                '…' => out.push_str("..."),
                _ => out.push(c),
            }
        }
        if out != text {
            edits.push((index, out));
        }
    }
    for (index, text) in edits {
        doc.set_text(index, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::parse_content;

    fn run(body: &str, language: &str, punctuation: Punctuation) -> String {
        let source =
            format!("<html lang=\"{language}\"><head><title>t</title></head><body>{body}</body></html>");
        let mut doc = parse_content(source).unwrap().document;
        match punctuation {
            Punctuation::Typographic => typeset(&mut doc, &marks(language)),
            Punctuation::Plain => flatten(&mut doc),
            Punctuation::Kept => {}
        }
        doc.text_content(doc.body())
    }

    #[test]
    fn curls_quotes_by_language() {
        let body = "<p>\"Don't,\" she said -- 'it's <i>\"mine\"</i>'... in the '90s.</p><pre>x = \"a\"</pre>";
        assert_eq!(
            run(body, "en", Punctuation::Typographic),
            "“Don’t,” she said — ‘it’s “mine”’… in the ’90s.x = \"a\""
        );
        assert_eq!(run("<p>\"Oui\"</p>", "fr", Punctuation::Typographic), "«\u{a0}Oui\u{a0}»");
        assert_eq!(run("<p>\"Ja\"</p>", "de", Punctuation::Typographic), "„Ja“");
        assert_eq!(run("<p>\"Sim\"</p>", "pt-BR", Punctuation::Typographic), "“Sim”");
    }

    #[test]
    fn straightens_them_again() {
        assert_eq!(run("<p>“Don’t” — fine…</p>", "en", Punctuation::Plain), "\"Don't\" -- fine...");
    }
}
