//! SNB out: a file of plain lines for each part of the contents.
use crate::book::build::escape;
use crate::book::Book;
use crate::error::Error;
use crate::old::lines::{self, Bit, Line};
use crate::old::pml::write::deflate;
use std::fmt::Write;

const PIECE: usize = 32768;
const PICTURE: u32 = 0x0100_0000;
const TEXT: u32 = 0x4100_0000;

#[derive(Default)]
struct Chapter {
    title: String,
    body: String,
}

impl Chapter {
    /// Two wide spaces start a paragraph.
    fn text(&mut self, text: &mut String) {
        if !text.trim().is_empty() {
            let text = text.trim().replace("]]>", "]] >");
            let clean: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            let _ = write!(self.body, "<text><![CDATA[\u{3000}\u{3000}{clean}]]></text>\n");
        }
        text.clear();
    }

    fn line(&mut self, line: &Line, names: &[String]) {
        let mut text = String::new();
        for bit in &line.bits {
            match bit {
                Bit::Text(_, words) => text.push_str(words),
                Bit::Break => self.text(&mut text),
                Bit::Picture(file, _) => {
                    self.text(&mut text);
                    let _ = write!(self.body, "<img>{}</img>\n", names[*file]);
                }
                _ => {}
            }
        }
        self.text(&mut text);
    }
}

pub(crate) fn write(book: &Book, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let lines = lines::lines(&made);
    let names: Vec<String> = made
        .files
        .iter()
        .enumerate()
        .map(|(n, f)| {
            let kind = match f.0.rsplit('.').next() {
                Some("jpeg" | "jpg") => "jpg",
                Some("gif") => "gif",
                _ => "png",
            };
            format!("p{:04}.{kind}", n + 1)
        })
        .collect();
    let mut chapters = vec![Chapter::default()];
    for line in &lines.lines {
        let entry = line.bits.iter().find_map(|b| match b {
            Bit::Mark(mark) => lines.contents.iter().find(|c| c.2 == *mark),
            _ => None,
        });
        if let Some((_, title, _)) = entry {
            chapters.push(Chapter { title: title.clone(), body: String::new() });
        }
        if let Some(chapter) = chapters.last_mut() {
            chapter.line(line, &names);
        }
    }
    if !lines.notes.is_empty() {
        let mut notes = Chapter { title: "*".into(), body: String::new() };
        for (n, note) in lines.notes.iter().enumerate() {
            let mut label = format!("[{}]", n + 1);
            for line in note {
                let _ = write!(label, " {}", line.text());
            }
            notes.text(&mut label);
        }
        chapters.push(notes);
    }
    chapters.retain(|c| !c.body.is_empty() || !c.title.is_empty());
    let metadata = &book.metadata;
    if let Some(first) = chapters.first_mut().filter(|c| c.title.is_empty()) {
        first.title = metadata.title.clone();
    }

    let mut texts: Vec<(String, String)> = Vec::new();
    let mut contents = String::new();
    for (n, chapter) in chapters.iter().enumerate() {
        let (name, title) = (format!("c{:04}.snbc", n + 1), escape(&chapter.title));
        let _ = write!(contents, "<chapter src=\"{name}\">{title}</chapter>\n");
        let body = &chapter.body;
        texts.push((
            format!("snbc/{name}"),
            format!("<snbc><head><title>{title}</title></head><body>\n{body}</body></snbc>"),
        ));
    }
    let author: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    let cover = book.cover.as_ref().and_then(|_| {
        let first = lines.lines.iter().find(|l| l.says())?;
        first.bits.iter().find_map(|b| if let Bit::Picture(file, _) = b { names.get(*file) } else { None })
    });
    let mut facts = String::from("<book-snbf version=\"1.0\"><head>\n");
    for (key, value) in [
        ("name", metadata.title.as_str()),
        ("author", &author.join(" & ")),
        ("language", metadata.language()),
        ("rights", ""),
        ("publisher", metadata.publisher.as_deref().unwrap_or_default()),
        ("generator", "lyceum"),
        ("created", ""),
        ("abstract", metadata.description.as_deref().unwrap_or_default()),
        ("cover", cover.map_or("", String::as_str)),
    ] {
        let _ = write!(facts, "<{key}>{}</{key}>\n", escape(value));
    }
    facts.push_str("</head></book-snbf>");
    texts.push(("snbf/book.snbf".into(), facts));
    let count = chapters.len();
    texts.push((
        "snbf/toc.snbf".into(),
        format!("<toc-snbf><head><chapters>{count}</chapters></head><body>\n{contents}</body></toc-snbf>"),
    ));

    pack(names.iter().zip(&made.files).map(|(n, f)| (n, f.1.bytes())), texts, out)
}

/// Pictures in one stream and texts in another, both cut in pieces; after
/// them, where each piece is and in what piece each file starts.
fn pack<'a>(
    pictures: impl Iterator<Item = (&'a String, std::borrow::Cow<'a, [u8]>)>,
    texts: Vec<(String, String)>,
    out: &mut dyn std::io::Write,
) -> Result<(), Error> {
    let number = |value: usize| {
        u32::try_from(value).map(u32::to_be_bytes).map_err(|_| Error::TooLarge("the file would pass 4 GB"))
    };
    let (mut table, mut names) = (Vec::new(), Vec::new());
    let (mut binary, mut text) = (Vec::new(), Vec::new());
    // Stream, and place in it, of each file.
    let mut places: Vec<(bool, usize)> = Vec::new();
    let mut add = |name: &str, data: &[u8], kind: u32| -> Result<(), Error> {
        let stream = if kind == TEXT { &mut text } else { &mut binary };
        table.extend(kind.to_be_bytes());
        table.extend(number(names.len())?);
        table.extend(number(data.len())?);
        places.push((kind == TEXT, stream.len()));
        stream.extend_from_slice(data);
        names.extend_from_slice(name.as_bytes());
        names.push(0);
        Ok(())
    };
    for (name, data) in pictures {
        add(&format!("snbc/images/{name}"), &data, PICTURE)?;
    }
    for (name, data) in &texts {
        add(name, data.as_bytes(), TEXT)?;
    }
    table.extend(names);
    let packed_table = deflate(&table);
    let mut file = super::MAGIC.to_vec();
    for value in
        [0x8000, 0x00a3_a3a3, 0, places.len(), table.len(), packed_table.len(), binary.len(), text.len(), 0]
    {
        file.extend(number(value)?);
    }
    file.extend(packed_table);
    let mut blocks = Vec::new();
    let of_binary = binary.len().div_ceil(PIECE);
    for n in 0..of_binary {
        blocks.extend(number(file.len() + n * PIECE)?);
    }
    file.extend(binary);
    for piece in text.chunks(PIECE) {
        use std::io::Write;
        blocks.extend(number(file.len())?);
        let mut packer = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
        let packed = packer.write_all(piece).and_then(|()| packer.finish());
        file.extend(packed.map_err(|_| Error::Internal("a text did not compress"))?);
    }
    for (is_text, at) in places {
        blocks.extend(number(at / PIECE + if is_text { of_binary } else { 0 })?);
        blocks.extend(number(at % PIECE)?);
    }
    let blocks = deflate(&blocks);
    let at = file.len();
    file.extend_from_slice(&blocks);
    file.extend(number(blocks.len())?);
    file.extend(number(at)?);
    file.extend_from_slice(super::MAGIC);
    out.write_all(&file).map_err(Error::output)
}
