//! PML out, and what eReader makes of it.
use crate::book::{Blob, Book};
use crate::docx::made::Look;
use crate::error::Error;
use crate::images;
use crate::kf8::header::{self, Piece as Record};
use crate::old::lines::{self, Bit, Line, Lines};
use crate::util::zip::{self, Packed};
use encoding_rs::WINDOWS_1252;
use flate2::{write::ZlibEncoder, Compression};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::fmt::Write;

struct Writer<'l> {
    out: String,
    lines: &'l Lines<'l>,
    names: Vec<String>,
    /// Entries of the contents by the mark they lead to, not yet written.
    waiting: FxHashMap<&'l str, (usize, &'l str)>,
    /// Entry of the contents for each place written: level, title, place.
    chapters: Vec<(usize, String, usize)>,
    /// Names of places, and where each is.
    places: Vec<(String, usize)>,
}

/// Text in letters of any system.
fn push(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\u{ad}' => out.push_str("\\-"),
            ' '..='~' => out.push(c),
            _ if c.is_control() => out.push(' '),
            _ => {
                let mut letter = [0; 4];
                let (bytes, _, missing) = WINDOWS_1252.encode(c.encode_utf8(&mut letter));
                let _ = match (&bytes[..], u32::from(c)) {
                    ([byte], _) if !missing => write!(out, "\\a{byte:03}"),
                    (_, code @ ..=0xffff) => write!(out, "\\U{code:04x}"),
                    _ => write!(out, "?"),
                };
            }
        }
    }
}

/// A name with only letters and digits.
fn name(mark: &str) -> String {
    mark.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

impl<'l> Writer<'l> {
    fn line(&mut self, line: &'l Line<'l>, plain: bool) {
        if line.page && !plain && !self.out.is_empty() {
            self.out.push_str("\\p");
        }
        if line.rule {
            self.out.push_str("\\w=\"100%\"\n");
            return;
        }
        // Entries of the contents that are not titles have a mark of theirs.
        let marks =
            line.bits.iter().filter_map(|b| if let Bit::Mark(m) = b { Some(m.as_str()) } else { None });
        let entries: Vec<(usize, &str)> = marks.filter_map(|m| self.waiting.remove(m)).collect();
        let title = line.title.filter(|_| !plain && line.says());
        for (n, (level, title_there)) in entries.iter().enumerate() {
            if title.is_none() || n > 0 {
                self.out.push_str(&format!("\\C{}=\"", (*level).min(4)));
                push(&mut self.out, &title_there.replace('"', "'"));
                self.out.push('"');
            }
            self.chapters.push(((*level).min(4), (*title_there).to_owned(), self.out.len()));
        }
        let mut ends = String::new();
        if !plain {
            match line.align {
                "center" => self.out.push_str("\\c"),
                "right" => self.out.push_str("\\r"),
                _ if line.left > 0 && title.is_none() => {
                    let share = (line.left * 100 / 9000).clamp(5, 50);
                    let _ = write!(self.out, "\\T=\"{share}%\"");
                }
                _ => {}
            }
        }
        if let Some(level) = title {
            let level = entries.first().map_or(usize::from(level) - 1, |e| e.0).min(4);
            let _ = write!(self.out, "\\X{level}");
            let _ = write!(ends, "\\X{level}");
        }
        for bit in &line.bits {
            match bit {
                Bit::Text(look, text) => self.text(look, text, title.is_some()),
                Bit::Break if title.is_some() => self.out.push(' '),
                Bit::Break => self.out.push('\n'),
                Bit::Picture(file, ..) => {
                    if let Some(name) = self.names.get(*file).filter(|n| !n.is_empty()) {
                        let _ = write!(self.out, "\\m=\"{name}\"");
                    }
                }
                Bit::Link(to) => {
                    let _ = write!(self.out, "\\q=\"#{}\"", name(to));
                }
                Bit::Call(note) => {
                    let _ = write!(self.out, "\\Fn=\"note{}\"", note + 1);
                }
                Bit::LinkEnd => {
                    // Both kinds end as they began.
                    let link = self.out.rfind("\\q=\"").unwrap_or(0);
                    let call = self.out.rfind("\\Fn=\"").unwrap_or(0);
                    self.out.push_str(if link > call { "\\q" } else { "\\Fn" });
                }
                Bit::Mark(mark) => {
                    let mark = name(mark);
                    self.places.push((mark.clone(), self.out.len()));
                    let _ = write!(self.out, "\\Q=\"{mark}\"");
                }
            }
        }
        self.out.push_str(&ends);
        if !plain {
            // The mark of the line goes on a line of its own.
            match line.align {
                "center" => self.out.push_str("\n\\c"),
                "right" => self.out.push_str("\n\\r"),
                _ => {}
            }
        }
        self.out.push('\n');
        if !plain && (title.is_some() || line.before >= 120 || line.first <= 0 && line.left == 0) {
            self.out.push('\n');
        }
    }

    fn text(&mut self, look: &Look, text: &str, title: bool) {
        let marks = [
            (look.bold && !title, "\\B"),
            (look.italic, "\\i"),
            (look.underline, "\\u"),
            (look.strike, "\\o"),
            (look.small_caps, "\\k"),
            (look.raised > 0, "\\Sp"),
            (look.raised < 0, "\\Sb"),
            (look.size >= 32 && !title, "\\l"),
        ];
        let marks: Vec<&str> = marks.iter().filter(|m| m.0 && !text.trim().is_empty()).map(|m| m.1).collect();
        marks.iter().for_each(|m| self.out.push_str(m));
        push(&mut self.out, text);
        marks.iter().rev().for_each(|m| self.out.push_str(m));
    }
}

struct Text {
    text: String,
    notes: Vec<String>,
    chapters: Vec<(usize, String, usize)>,
    places: Vec<(String, usize)>,
}

fn text(lines: &Lines, names: Vec<String>) -> Text {
    let mut w = Writer {
        out: String::new(),
        lines,
        names,
        waiting: FxHashMap::default(),
        chapters: Vec::new(),
        places: Vec::new(),
    };
    for (depth, title, mark) in &w.lines.contents {
        w.waiting.entry(mark).or_insert((*depth, title));
    }
    lines.lines.iter().for_each(|l| w.line(l, false));
    let text = std::mem::take(&mut w.out);
    // Notes are apart from the text, and nothing can lead into them.
    let (chapters, places) = (std::mem::take(&mut w.chapters), std::mem::take(&mut w.places));
    let notes = lines.notes.iter().map(|note| {
        note.iter().for_each(|l| w.line(l, true));
        std::mem::take(&mut w.out)
    });
    Text { text, notes: notes.collect(), chapters, places }
}

/// Pictures as this format takes them, named by their number; none for those
/// that cannot be read.
fn pictures(
    files: &[(String, Blob)],
    cover: Option<usize>,
    edge: u32,
    bytes: usize,
) -> Vec<(String, Vec<u8>)> {
    let each = files.par_iter().enumerate().map(|(n, (_, data))| {
        let made = images::palette_png(&data.bytes(), edge, bytes).ok().filter(|p| p.len() <= bytes);
        let name = if cover == Some(n) { "cover.png".to_owned() } else { format!("p{:04}.png", n + 1) };
        made.map_or_else(Default::default, |data| (name, data))
    });
    each.collect()
}

fn cover(book: &Book, lines: &Lines) -> Option<usize> {
    book.cover.as_ref()?;
    let first = lines.lines.iter().find(|l| l.says())?;
    first.bits.iter().find_map(|b| if let Bit::Picture(file, ..) = b { Some(*file) } else { None })
}

/// The markup by itself, or with its pictures in a ZIP.
pub(crate) fn write(book: &Book, zipped: bool, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let lines = lines::lines(&made);
    let files =
        if zipped { pictures(&made.files, cover(book, &lines), 1600, usize::MAX) } else { Vec::new() };
    let Text { text, notes, .. } = text(&lines, files.iter().map(|f| f.0.clone()).collect());
    let author: Vec<&str> = book.metadata.authors().map(|a| a.name.as_str()).collect();
    let mut all = String::from("\\vTITLE=\"");
    push(&mut all, &book.metadata.title.replace('"', "'"));
    all.push_str("\"\nAUTHOR=\"");
    push(&mut all, &author.join(" & ").replace('"', "'"));
    all.push_str("\"\\v\n");
    all.push_str(&text);
    for (n, note) in notes.iter().enumerate() {
        let _ = write!(all, "<footnote id=\"note{}\">\n{}\n</footnote>\n", n + 1, note.trim_end());
    }
    if !zipped {
        return out.write_all(all.as_bytes()).map_err(Error::output);
    }
    let mut packed = vec![Packed::deflated("index.pml", all.into_bytes())];
    let files = files.into_iter().filter(|f| !f.0.is_empty());
    packed.extend(files.map(|(name, data)| Packed::stored(format!("index_img/{name}"), data)));
    zip::write(&packed, out)
}

/// Bytes of text in a page of eReader.
const PAGE: usize = 8192;
/// A record holds 64 KB, with a head before each picture.
const PICTURE_HEAD: usize = 62;

pub(in crate::old) fn deflate(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut packer = ZlibEncoder::new(Vec::new(), Compression::best());
    let _ = packer.write_all(data);
    packer.finish().unwrap_or_default()
}

/// Pieces that end with a line, or at least not inside a mark.
fn pages(text: &str) -> Vec<&[u8]> {
    let mut rest = text.as_bytes();
    let mut pages = Vec::new();
    while rest.len() > PAGE {
        let piece = &rest[..PAGE];
        let line = memchr::memrchr(b'\n', piece).map(|n| n + 1).filter(|n| *n > PAGE / 2);
        // Between words of no mark: a space has none before it on the line.
        let end = line.or_else(|| memchr::memrchr(b' ', piece).map(|n| n + 1)).unwrap_or(PAGE);
        pages.push(&rest[..end]);
        rest = &rest[end..];
    }
    pages.push(rest);
    pages
}

pub(crate) fn ereader(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let lines = lines::lines(&made);
    let files = pictures(&made.files, cover(book, &lines), 800, 65505 - PICTURE_HEAD);
    let made_text = text(&lines, files.iter().map(|f| f.0.clone()).collect());
    let pages = pages(&made_text.text);
    let packed: Vec<Vec<u8>> = pages.par_iter().map(|p| deflate(p)).collect();

    let mut records: Vec<Vec<u8>> = vec![Vec::new()];
    records.extend(packed);
    let mut head = vec![0; 132];
    let mut put = |at: usize, value: usize| -> Result<(), Error> {
        let value = u16::try_from(value).map_err(|_| Error::TooLarge("the book needs too many records"))?;
        head[at..at + 2].copy_from_slice(&value.to_be_bytes());
        Ok(())
    };
    let place = |at: usize, words: String| [&(at as u32).to_be_bytes()[..], words.as_bytes(), &[0]].concat();
    put(0, 10)?;
    put(6, 25152)?;
    put(12, records.len())?;
    put(14, made_text.chapters.len())?;
    put(32, records.len())?;
    put(34, 2560)?;
    for (level, title, at) in &made_text.chapters {
        let mut words = "    ".repeat(*level);
        push(&mut words, title);
        records.push(place(*at, words));
    }
    put(22, made_text.places.len())?;
    put(42, records.len())?;
    records.extend(made_text.places.into_iter().map(|(name, at)| place(at, name)));
    let files: Vec<_> = files.into_iter().filter(|f| !f.0.is_empty()).collect();
    put(20, files.len())?;
    put(40, records.len())?;
    for (name, data) in files {
        let mut record = b"PNG ".to_vec();
        record.extend_from_slice(name.as_bytes());
        record.resize(PICTURE_HEAD, 0);
        let (width, height) = images::dimensions(&data, "image/png").unwrap_or_default();
        record[58..60].copy_from_slice(&(width as u16).to_be_bytes());
        record[60..62].copy_from_slice(&(height as u16).to_be_bytes());
        record.extend(data);
        records.push(record);
    }
    put(24, 1)?;
    put(44, records.len())?;
    let metadata = &book.metadata;
    let author: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    let publisher = metadata.publisher.clone().unwrap_or_default();
    let isbn = metadata.identifier("isbn").unwrap_or_default().to_owned();
    let mut facts = Vec::new();
    for fact in [metadata.title.clone(), author.join(" & "), String::new(), publisher, isbn] {
        facts.extend_from_slice(&WINDOWS_1252.encode(&fact).0);
        facts.push(0);
    }
    records.push(facts);
    for at in [36, 38, 48, 50, 52] {
        put(at, records.len())?;
    }
    if !made_text.notes.is_empty() {
        put(28, made_text.notes.len())?;
        records.push((1..=made_text.notes.len()).flat_map(|n| format!("note{n}\0").into_bytes()).collect());
        records.extend(made_text.notes.iter().map(|n| deflate(n.trim_end().as_bytes())));
        put(50, records.len())?;
        put(52, records.len())?;
    }
    records.push(pages.iter().flat_map(|p| (p.len() as u16).to_be_bytes()).collect());
    records.push(b"MeTaInFo\0".to_vec());
    records[0] = head;
    let records: Vec<Record> = records.iter().map(|r| Record::Bytes(r)).collect();
    let name = header::file_name(metadata);
    header::database(b"PNRdPPrs", &name, 0, timestamp, &records, out)
}
