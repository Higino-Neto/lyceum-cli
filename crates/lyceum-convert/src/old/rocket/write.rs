//! RB out: old HTML, a file for each part that starts on a new page.
use crate::book::Book;
use crate::error::Error;
use crate::images;
use crate::old::pml::write::deflate;
use memchr::memmem;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

const HEAD: usize = 0x128;
const PIECE: usize = 4096;
const BREAK: &[u8] = b"<mbp:pagebreak/>";
const PACKED: u32 = 8;
const FACTS: u32 = 2;

/// Pieces of 4 KB, each a stream of its own.
fn pack(text: &[u8]) -> Vec<u8> {
    let pieces: Vec<Vec<u8>> = text
        .par_chunks(PIECE)
        .map(|piece| {
            let mut packed = deflate(piece);
            // No piece looks back farther than its 4 KB, and the device has
            // no memory for the usual window: this says 8 KB.
            packed[..2].copy_from_slice(&[0x58, 0x85]);
            packed
        })
        .collect();
    let mut out = (pieces.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    pieces.iter().for_each(|p| out.extend_from_slice(&(p.len() as u32).to_le_bytes()));
    out.extend(pieces.into_iter().flatten());
    out
}

/// Pictures by the name of their file, not their number of five digits.
fn pictured(page: &str) -> String {
    let mut parts = page.split("recindex=\"");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (number, rest) = part.split_at_checked(5).unwrap_or(("", part));
        out.push_str(&format!("src=\"p{number}.png{rest}"));
    }
    out
}

pub(crate) fn write(book: &Book, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let (text, links) = crate::kf8::mobi6::markup(&made);
    // Files begin after each new page.
    let mut starts = vec![0];
    starts.extend(memmem::find_iter(&text, BREAK).map(|at| at + BREAK.len()));
    let file = |at: usize| starts.partition_point(|s| *s <= at).saturating_sub(1);
    let name = |n: usize| if n == 0 { "index.html".to_owned() } else { format!("part{n:04}.html") };

    // What is put in the text, by where: names of places and addresses.
    let mut marks: Vec<usize> = links.iter().filter_map(|l| l.1).collect();
    marks.sort_unstable();
    marks.dedup();
    let marked: FxHashMap<usize, usize> = marks.iter().enumerate().map(|(n, at)| (*at, n)).collect();
    // A place before a new page is the start of what comes after it.
    let after = |at: usize| if text[at..].starts_with(BREAK) { at + BREAK.len() } else { at };
    const BLANK: usize = "filepos=".len();
    let mut edits: Vec<(usize, usize, String)> =
        marks.iter().enumerate().map(|(n, at)| (after(*at), 0, format!("<a name=\"p{n}\"></a>"))).collect();
    for (at, to) in &links {
        let href =
            to.map_or(String::new(), |to| format!("href=\"{}#p{}\"", name(file(after(to))), marked[&to]));
        edits.push((at - BLANK, BLANK + 10, href));
    }
    edits.sort_by_key(|e| (e.0, e.1));

    let mut pages = Vec::new();
    let mut edits = edits.into_iter().peekable();
    for (n, start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).map_or(text.len(), |next| next - BREAK.len());
        let mut page = b"<html><head><title>".to_vec();
        page.extend(crate::book::build::escape(&book.metadata.title).into_bytes());
        page.extend(b"</title></head><body>");
        let mut at = *start;
        while let Some((place, length, words)) = edits.next_if(|e| e.0 <= end) {
            page.extend_from_slice(&text[at..place.max(at)]);
            page.extend(words.into_bytes());
            at = place + length;
        }
        page.extend_from_slice(&text[at.min(end)..end]);
        page.extend(b"</body></html>");
        pages.push(page);
    }

    // Pictures are named by number, and letters outside of ASCII too.
    let pictures: Vec<Option<Vec<u8>>> =
        made.files.par_iter().map(|f| images::palette_png(&f.1.bytes(), 1600, usize::MAX).ok()).collect();
    let pages: Vec<Vec<u8>> = pages
        .into_par_iter()
        .map(|page| {
            let page = pictured(&String::from_utf8_lossy(&page));
            let mut out = Vec::with_capacity(page.len());
            for c in page.chars() {
                if c.is_ascii() {
                    out.push(c as u8);
                } else {
                    out.extend(format!("&#{};", u32::from(c)).into_bytes());
                }
            }
            out
        })
        .collect();

    let metadata = &book.metadata;
    let author: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    let mut facts = String::from("TYPE=2\n");
    let known = [
        ("TITLE", metadata.title.as_str()),
        ("AUTHOR", &author.join(" & ")),
        ("PUBLISHER", metadata.publisher.as_deref().unwrap_or_default()),
        ("ISBN", metadata.identifier("isbn").unwrap_or_default()),
        ("GENERATOR", "lyceum"),
        ("PARSE", "1"),
        ("OUTPUT", "1"),
        ("BODY", "index.html"),
    ];
    for (key, value) in known.iter().filter(|k| !k.1.is_empty()) {
        facts.push_str(&format!("{key}={}\n", value.replace(['\r', '\n'], " ")));
    }
    let facts = encoding_rs::WINDOWS_1252.encode(&facts).0.into_owned();
    let mut files = vec![("info.info".to_owned(), facts, FACTS)];
    files.extend(pages.iter().enumerate().map(|(n, page)| (name(n), pack(page), PACKED)));
    let pictures = pictures.into_iter().enumerate().filter_map(|(n, p)| Some((n, p?)));
    files.extend(pictures.map(|(n, data)| (format!("p{:05}.png", n + 1), data, 0)));

    let table = 4 + 44 * files.len();
    let size = HEAD + table + files.iter().map(|f| f.1.len()).sum::<usize>();
    let number = |value: usize| {
        u32::try_from(value).map(u32::to_le_bytes).map_err(|_| Error::TooLarge("the file would pass 4 GB"))
    };
    let mut head = super::MAGIC.to_vec();
    head.resize(HEAD, 0);
    head[4..10].copy_from_slice(b"\x02\0NUVO");
    head[24..28].copy_from_slice(&number(HEAD)?);
    head[28..32].copy_from_slice(&number(size)?);
    head.extend(number(files.len())?);
    let mut at = HEAD + table;
    for (name, data, kind) in &files {
        let mut entry = name.clone().into_bytes();
        entry.resize(32, 0);
        entry.extend(number(data.len())?);
        entry.extend(number(at)?);
        entry.extend(kind.to_le_bytes());
        head.extend(entry);
        at += data.len();
    }
    out.write_all(&head).map_err(Error::output)?;
    files.iter().try_for_each(|f| out.write_all(&f.1)).map_err(Error::output)
}
