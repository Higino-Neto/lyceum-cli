//! Plain text and the light markup languages in.
mod aozora;
mod asciidoc;
mod markdown;
mod marks;
mod notebook;
mod org;
mod plain;
mod rst;
mod textile;
pub(crate) mod write;

use crate::book::build::{page, take_data_urls, Builder};
use crate::book::{Contents, Metadata};
use crate::error::Error;
use crate::report::Warning;
use crate::util::encoding;
use crate::util::input::Input;
use crate::util::zip::Archive;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Plain,
    Markdown,
    Textile,
    Rst,
    Asciidoc,
    Org,
    Notebook,
}

impl Kind {
    fn of(name: &str) -> Option<Kind> {
        Some(match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "txt" | "text" => Kind::Plain,
            "md" | "markdown" => Kind::Markdown,
            "textile" => Kind::Textile,
            "rst" | "rest" => Kind::Rst,
            "adoc" | "asciidoc" | "asc" => Kind::Asciidoc,
            "org" => Kind::Org,
            "ipynb" => Kind::Notebook,
            _ => return None,
        })
    }

    /// The language the first lines are surely written in.
    pub fn guess(head: &str) -> Kind {
        if org::looks_like(head) {
            Kind::Org
        } else if asciidoc::looks_like(head) {
            Kind::Asciidoc
        } else if rst::looks_like(head) {
            Kind::Rst
        } else if textile::looks_like(head) {
            Kind::Textile
        } else if looks_like_markdown(head) {
            Kind::Markdown
        } else {
            Kind::Plain
        }
    }
}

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
.box { margin: 1em 0; padding: 0.4em 1em; border-left: 0.2em solid #999; }
figure { margin: 1em 0; text-align: center; }
img { max-width: 100%; }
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
fn looks_like_markdown(head: &str) -> bool {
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
    kind: Kind,
    warnings: &mut Vec<Warning>,
) -> Result<crate::book::Book, Error> {
    if !input.head().starts_with(b"PK\x03\x04") {
        return make(input.bytes(), kind, Metadata::default(), None, input, warnings);
    }
    // The largest text in the archive is the book.
    let archive = Archive::open(input)?;
    let texts = archive.names().filter(|n| Kind::of(n).is_some());
    let texts = texts.filter_map(|n| Some((n.to_owned(), archive.read(n)?.data)));
    let (name, text) =
        texts.max_by_key(|(_, d)| d.len()).ok_or(Error::Damaged("the archive holds no text"))?;
    let named = Kind::of(&name).filter(|k| *k != Kind::Plain);
    // A TXTZ calls its text index.txt, whatever it is written in.
    let kind = named.unwrap_or_else(|| {
        if archive.find("metadata.opf").is_some() {
            Kind::guess(&head(&text))
        } else {
            kind
        }
    });
    let opf = archive.find("metadata.opf").and_then(|n| archive.read(n));
    let facts = opf.and_then(|f| crate::epub::opf_facts(&encoding::decode(&f.data), "metadata.opf"));
    let (metadata, cover) = facts.unwrap_or_default();
    let book = make(&text, kind, metadata, Some((&archive, &name)), input, warnings);
    let mut book = book?;
    if let Some(cover) = cover.and_then(|c| archive.read(&c)).filter(|_| book.cover.is_none()) {
        book.set_cover(&cover.data, warnings);
    }
    Ok(book)
}

fn state<N: AsRef<str>>(metadata: &mut Metadata, facts: &[(N, String)]) {
    for (name, value) in facts {
        metadata.set(name.as_ref(), value);
    }
}

fn make(
    data: &[u8],
    kind: Kind,
    known: Metadata,
    archive: Option<(&Archive, &str)>,
    input: &Input,
    warnings: &mut Vec<Warning>,
) -> Result<crate::book::Book, Error> {
    let text = encoding::decode_guessing(data);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut metadata = Metadata::default();
    let body = match kind {
        Kind::Markdown => {
            let (facts, rest) = markdown::front_matter(&text);
            state(&mut metadata, &facts);
            markdown::to_html(rest)
        }
        Kind::Plain => {
            state(&mut metadata, &plain::header_facts(&text));
            plain::to_html(&text)
        }
        Kind::Textile => textile::to_html(&text),
        Kind::Rst | Kind::Asciidoc => {
            let (body, facts) =
                if kind == Kind::Rst { rst::to_html(&text) } else { asciidoc::to_html(&text) };
            state(&mut metadata, &facts);
            body
        }
        Kind::Notebook => {
            let made = notebook::to_html(&text).ok_or(Error::Damaged("the notebook cannot be read"))?;
            state(&mut metadata, &made.1);
            made.0
        }
        Kind::Org => {
            state(&mut metadata, &org::facts(&text));
            org::to_html(&text)
        }
    };
    if body.trim().is_empty() {
        return Err(Error::Damaged("the file has no text"));
    }
    if known != Metadata::default() {
        metadata = known;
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
    if let Some((archive, name)) = archive {
        let folder = crate::util::path::folder(name).to_owned();
        let open = |path: &str| {
            archive.read(&crate::util::path::normalize(&format!("{folder}{path}"))).map(|f| f.data)
        };
        builder.gather("text/", &open, warnings);
    } else if let Some(nearby) = &input.nearby {
        builder.gather("text/", &*nearby.open, warnings);
    }
    builder.finish(Contents::FromTitles, warnings)
}
