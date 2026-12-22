//! Plain text and Markdown in.
mod aozora;
mod markdown;
mod plain;
pub(crate) mod write;

use crate::book::build::{page, take_data_urls, Builder};
use crate::book::{Contents, Metadata};
use crate::error::Error;
use crate::report::Warning;
use crate::util::encoding;
use crate::util::input::Input;

const STYLE_PATH: &str = "styles/text.css";

/// Looks of a book made from text: that of a printed novel.
const STYLE: &str = "\
body { margin: 0 2%; }
p { margin: 0; text-indent: 1.4em; text-align: justify; }
h1, h2, h3 { text-align: center; page-break-before: always; margin: 2em 0 1.2em; line-height: 1.25; }
h1 + p, h2 + p, h3 + p, p.scene + p, p.first, blockquote p, li p { text-indent: 0; }
.subtitle { display: block; font-size: 0.8em; font-weight: normal; margin-top: 0.4em; }
p.scene { text-align: center; text-indent: 0; margin: 1em 0; }
p.verse { text-indent: 0; text-align: left; margin: 0 0 1em 2em; }
pre { white-space: pre-wrap; font-size: 0.9em; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #999; padding: 0.2em 0.5em; }
blockquote { margin: 1em 1.5em; }
";

/// The first few kilobytes as text, or nothing for a file that is not text.
pub(crate) fn head(data: &[u8]) -> String {
    let start = &data[..data.len().min(4096)];
    if encoding_rs::Encoding::for_bom(start).is_some() {
        return encoding::decode_guessing(start);
    }
    let zeros = start.iter().filter(|b| **b == 0).count();
    let controls = start
        .iter()
        .filter(|b| **b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | b'\x0c' | b'\x1b'))
        .count();
    if zeros > 0 || controls * 50 > start.len() {
        return String::new();
    }
    String::from_utf8_lossy(start).into_owned()
}

/// Enough Markdown in the first lines that it was surely written as such.
pub(crate) fn looks_like_markdown(head: &str) -> bool {
    let mut score = 0;
    let mut headings = 0;
    let mut fence = false;
    for line in head.lines() {
        let line = line.trim_end();
        if line.starts_with("```") || line.starts_with("~~~") {
            fence = true;
        }
        if line.starts_with("# ") || line.starts_with("## ") || line.starts_with("### ") {
            headings += 1;
        }
        if line.starts_with("> ") || line.starts_with("- [") || line.starts_with("| ") {
            score += 1;
        }
        if line.contains("](") && line.contains('[') {
            score += 2;
        }
        let emphasis = line.matches("**").count() >= 2 || line.matches('`').count() >= 2;
        if emphasis {
            score += 1;
        }
    }
    fence || headings >= 2 || (headings >= 1 && score >= 1) || score >= 4
}

pub(crate) fn read(
    input: &Input,
    markdown: bool,
    warnings: &mut Vec<Warning>,
) -> Result<crate::book::Book, Error> {
    let unzipped;
    let (data, markdown) = if input.head().starts_with(b"PK\x03\x04") {
        // The largest text in the archive is the book.
        let archive = crate::util::zip::Archive::open(input)?;
        let is_text = |n: &str| {
            let n = n.to_ascii_lowercase();
            n.ends_with(".txt") || n.ends_with(".md") || n.ends_with(".markdown")
        };
        let read: Vec<(String, Vec<u8>)> = archive
            .names()
            .filter(|n| is_text(n))
            .filter_map(|n| Some((n.to_owned(), archive.read(n)?.data)))
            .collect();
        let (name, text) = read
            .into_iter()
            .max_by_key(|(_, d)| d.len())
            .ok_or(Error::Damaged("the archive holds no text"))?;
        unzipped = text;
        let lower = name.to_ascii_lowercase();
        (&unzipped[..], markdown || lower.ends_with(".md") || lower.ends_with(".markdown"))
    } else {
        (input.bytes(), markdown)
    };
    let text = encoding::decode_guessing(data);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut metadata = Metadata::default();
    let body = if markdown {
        let (facts, rest) = markdown::front_matter(&text);
        for (name, value) in facts {
            metadata.set(&name, &value);
        }
        markdown::to_html(rest)
    } else {
        for (name, value) in plain::header_facts(&text) {
            metadata.set(name, &value);
        }
        plain::to_html(&text)
    };
    if body.trim().is_empty() {
        return Err(Error::Damaged("the file has no text"));
    }
    let mut pictures = Vec::new();
    let body = take_data_urls(&body, "../images/picture-", &mut pictures);
    let language = metadata.languages.first().cloned();
    let mut builder = Builder::new(metadata);
    builder.resource(STYLE_PATH, STYLE.as_bytes().to_vec());
    for (name, data) in pictures {
        builder.resource(name.trim_start_matches("../"), data);
    }
    let source = page("", language.as_deref(), Some("../styles/text.css"), &body);
    builder.generated("text/book.xhtml", source, warnings);
    builder.finish(Contents::FromTitles, warnings)
}
