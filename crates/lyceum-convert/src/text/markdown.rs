//! Markdown, with the common extensions: tables, notes, struck text, task
//! lists, and facts about the book in a block at the top.
use pulldown_cmark::{html, Options, Parser};

/// Facts from a `---` block at the very top (title, author, language,
/// date, description, tags), and the text after it.
pub(super) fn front_matter(text: &str) -> (Vec<(String, String)>, &str) {
    let Some(rest) = text.strip_prefix("---\n") else { return (Vec::new(), text) };
    let Some(end) = rest.find("\n---\n").or_else(|| rest.find("\n...\n")) else { return (Vec::new(), text) };
    let mut facts = Vec::new();
    for line in rest[..end].lines() {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim().trim_matches(['"', '\'']).trim();
        let value = value.trim_start_matches('[').trim_end_matches(']');
        if value.is_empty() {
            continue;
        }
        let field = match name.trim().to_ascii_lowercase().as_str() {
            "title" => "title",
            "author" | "authors" => "author",
            "lang" | "language" => "language",
            "date" => "published",
            "description" | "abstract" => "description",
            "tags" | "keywords" | "subject" => "subjects",
            "publisher" => "publisher",
            "isbn" => "isbn",
            _ => continue,
        };
        facts.push((field.to_owned(), value.to_owned()));
    }
    (facts, &rest[end + 5..])
}

pub(super) fn to_html(text: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_HEADING_ATTRIBUTES;
    let mut out = String::with_capacity(text.len() * 5 / 4);
    html::push_html(&mut out, Parser::new_ext(text, options));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_facts_and_text() {
        let (facts, rest) = front_matter("---\ntitle: \"A Book\"\nauthor: Ana\nfoo: bar\n---\n# One\n");
        assert_eq!(facts, [("title".into(), "A Book".into()), ("author".into(), "Ana".into())]);
        assert_eq!(rest, "# One\n");
        assert!(to_html("| a | b |\n|---|---|\n| 1 | 2 |\n").contains("<table>"));
        assert!(to_html("x[^1]\n\n[^1]: note").contains("footnote"));
    }
}
