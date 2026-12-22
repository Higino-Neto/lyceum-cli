//! The first record, which describes the book, and the file around the records.
use super::index::{pad, put};
use super::palmdoc::RECORD;
use super::{base32, id_of};
use crate::book::Blob;
use crate::book::{Direction, Metadata};
use crate::error::Error;
use std::io::Write;

pub(super) const NONE: u32 = u32::MAX;
pub(super) const UTF8: u32 = 65001;

/// Seconds from 1904, when Palm's time starts, to 1970.
const EPOCH: u64 = 2_082_844_800;

/// What the first record says about the others.
pub(super) struct Map {
    pub text_length: u32,
    pub text_records: usize,
    pub fragments: usize,
    pub skeletons: usize,
    pub contents: usize,
    /// `None` without pictures or fonts.
    pub resources: Option<usize>,
    pub resource_count: usize,
    /// FDST, then FLIS and FCIS at the two numbers after DATP.
    pub flows: usize,
    pub flow_count: usize,
    pub cover: Option<usize>,
    pub thumbnail: Option<usize>,
    pub has_fonts: bool,
    pub vertical: Option<&'static str>,
    /// Size of fixed-layout pages, which readers then show whole.
    pub resolution: Option<(u32, u32)>,
}

/// The name a library knows the book by.
pub(super) fn asin(metadata: &Metadata) -> String {
    let known =
        metadata.identifier("asin").or_else(|| metadata.identifiers.first().map(|i| i.value.as_str()));
    known.map_or_else(|| format!("{:08x}", book_id(metadata)), str::to_owned)
}

pub(crate) fn book_id(metadata: &Metadata) -> u32 {
    let authors: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    id_of(&format!("{}\0{}", metadata.title, authors.join("\0")))
}

#[derive(Default)]
pub(super) struct Extended {
    bytes: Vec<u8>,
    count: u32,
}

impl Extended {
    fn add(&mut self, kind: u32, value: &[u8]) {
        if !value.is_empty() {
            self.count += 1;
            self.bytes.extend_from_slice(&kind.to_be_bytes());
            self.bytes.extend_from_slice(&(value.len() as u32 + 8).to_be_bytes());
            self.bytes.extend_from_slice(value);
        }
    }

    pub fn text(&mut self, kind: u32, value: &str) {
        self.add(kind, value.trim().as_bytes());
    }

    pub fn number(&mut self, kind: u32, value: usize) {
        self.add(kind, &(value as u32).to_be_bytes());
    }

    pub fn finish(self) -> Vec<u8> {
        let mut out = b"EXTH".to_vec();
        out.extend_from_slice(&(self.bytes.len() as u32 + 12).to_be_bytes());
        out.extend_from_slice(&self.count.to_be_bytes());
        out.extend(self.bytes);
        pad(&mut out);
        out
    }
}

/// The facts any library shows.
pub(super) fn describe(out: &mut Extended, metadata: &Metadata) {
    metadata.authors().for_each(|author| out.text(100, &author.name));
    let facts = [
        (101, &metadata.publisher),
        (103, &metadata.description),
        (106, &metadata.published),
        (109, &metadata.rights),
    ];
    for (kind, value) in facts {
        out.text(kind, value.as_deref().unwrap_or(""));
    }
    out.text(104, metadata.identifier("isbn").unwrap_or(""));
    metadata.subjects.iter().for_each(|subject| out.text(105, subject));
    out.text(108, "lyceum-convert");
    if let Some(identifier) = metadata.identifiers.first() {
        out.text(112, &format!("{}:{}", identifier.scheme, identifier.value));
    }
    out.text(113, &asin(metadata));
}

fn extended(metadata: &Metadata, title: &str, map: &Map) -> Vec<u8> {
    let mut out = Extended::default();
    describe(&mut out, metadata);
    out.number(125, map.resource_count);
    if let Some(cover) = map.cover {
        out.number(201, cover);
        out.text(129, &format!("kindle:embed:{}", base32(cover as u32 + 1, 4)));
    }
    if let Some(thumbnail) = map.thumbnail {
        out.number(202, thumbnail);
    }
    // The version of the maker's program that readers expect.
    for (kind, value) in [(204, 201), (205, 2), (206, 9), (207, 0)] {
        out.number(kind, value);
    }
    out.text(535, "0730-890adc2");
    out.text(501, "EBOK");
    out.text(503, title);
    let language = metadata.language().split('-').next().unwrap_or("").to_lowercase();
    out.text(524, if language == "und" { "" } else { &language });
    let right_to_left = match metadata.direction {
        Some(direction) => direction == Direction::RightToLeft,
        None => {
            map.vertical == Some("vertical-rl")
                || matches!(
                    language.as_str(),
                    "ar" | "he" | "fa" | "ur" | "yi" | "ps" | "sd" | "ug" | "dv" | "ckb"
                )
        }
    };
    out.text(525, map.vertical.unwrap_or(if right_to_left { "horizontal-rl" } else { "" }));
    out.text(527, if right_to_left { "rtl" } else { "" });
    if let Some((width, height)) = map.resolution {
        out.text(122, "true");
        out.text(126, &format!("{width}x{height}"));
        // Pages zoom by panel only when the maker says so.
        out.text(132, "false");
    }
    // Says that the fonts of the publisher are there to be used.
    out.text(528, if map.has_fonts { "true" } else { "" });
    out.finish()
}

/// Windows number of the language.
pub(super) fn locale(language: &str) -> u32 {
    let language = language.to_ascii_lowercase();
    match language.as_str() {
        "pt-pt" => return 0x816,
        "en-gb" => return 0x809,
        "zh-tw" | "zh-hant" => return 0x404,
        _ => {}
    }
    match language.split('-').next().unwrap_or("") {
        "pt" => 0x416,
        "es" => 0xc0a,
        "fr" => 0x40c,
        "de" => 0x407,
        "it" => 0x410,
        "nl" => 0x413,
        "ja" => 0x411,
        "zh" => 0x804,
        "ko" => 0x412,
        "ru" => 0x419,
        "ar" => 0x401,
        "hi" => 0x439,
        "pl" => 0x415,
        "tr" => 0x41f,
        "sv" => 0x41d,
        "la" => 0x476,
        _ => 0x409,
    }
}

pub(super) fn first_record(metadata: &Metadata, map: &Map) -> Vec<u8> {
    const HEADER: usize = 280;
    let title = title(metadata);
    let extended = extended(metadata, title, map);
    let mut out = vec![0; HEADER];
    out[1] = 2; // PalmDoc compression
    put(&mut out, 4, map.text_length);
    out[8..10].copy_from_slice(&(map.text_records as u16).to_be_bytes());
    out[10..12].copy_from_slice(&(RECORD as u16).to_be_bytes());
    out[16..20].copy_from_slice(b"MOBI");
    // Indexes and records a KF8 book has no use for.
    for at in (40..80).step_by(4).chain([164, 168, 224, 232, 236, 256, 260, 264, 272]) {
        put(&mut out, at, NONE);
    }
    let fields = [
        (20, HEADER as u32 - 16),
        (24, 2), // a book
        (28, UTF8),
        (32, book_id(metadata)),
        (36, 8), // file version
        (80, map.fragments as u32),
        (84, (HEADER + extended.len()) as u32),
        (88, title.len() as u32),
        (92, locale(metadata.language())),
        (104, 8), // version needed
        (108, map.resources.map_or(NONE, |r| r as u32)),
        (128, 0x50), // there is an EXTH
        (192, map.flows as u32),
        (196, map.flow_count as u32),
        (200, map.flows as u32 + 3),
        (204, 1),
        (208, map.flows as u32 + 2),
        (212, 1),
        (240, 3), // each text record ends with two notes
        (244, map.contents as u32),
        (248, map.fragments as u32),
        (252, map.skeletons as u32),
    ];
    fields.into_iter().for_each(|(at, value)| put(&mut out, at, value));
    out.extend(extended);
    out.extend_from_slice(title.as_bytes());
    out.extend_from_slice(&[0, 0]);
    pad(&mut out);
    out
}

pub(super) fn title(metadata: &Metadata) -> &str {
    if metadata.title.is_empty() {
        "Untitled"
    } else {
        &metadata.title
    }
}

/// The short name inside the file.
pub(crate) fn file_name(metadata: &Metadata) -> String {
    let mut name: String = title(metadata).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    while name.len() > 31 {
        name.pop();
    }
    name
}

/// A record: bytes at hand, or a file of the book, taken out when its turn comes.
pub(crate) enum Piece<'a> {
    Bytes(&'a [u8]),
    File(&'a Blob),
}

impl Piece<'_> {
    fn len(&self) -> usize {
        match self {
            Piece::Bytes(data) => data.len(),
            Piece::File(blob) => blob.len(),
        }
    }
}

/// Puts the records in a Palm database.
pub(crate) fn database(
    kind: &[u8; 8],
    name: &str,
    id: u32,
    timestamp: u64,
    records: &[Piece],
    sink: &mut dyn Write,
) -> Result<(), Error> {
    let count =
        u16::try_from(records.len()).map_err(|_| Error::TooLarge("the book needs too many records"))?;
    let start = 80 + 8 * records.len();
    let size = start + records.iter().map(|r| r.len()).sum::<usize>();
    if size > u32::MAX as usize {
        return Err(Error::TooLarge("the file would pass 4 GB"));
    }
    let mut out = Vec::with_capacity(start);
    out.extend_from_slice(name.as_bytes());
    out.resize(start, 0);
    let date = (timestamp + EPOCH) as u32;
    put(&mut out, 36, date);
    put(&mut out, 40, date);
    out[60..68].copy_from_slice(kind);
    put(&mut out, 68, id);
    out[76..78].copy_from_slice(&count.to_be_bytes());
    let mut at = start;
    for (i, record) in records.iter().enumerate() {
        put(&mut out, 78 + 8 * i, at as u32);
        put(&mut out, 82 + 8 * i, i as u32 + 1);
        at += record.len();
    }
    sink.write_all(&out).map_err(Error::output)?;
    for record in records {
        let written = match record {
            Piece::Bytes(data) => sink.write_all(data),
            Piece::File(blob) => {
                let data = blob.bytes();
                if data.len() != blob.len() {
                    return Err(Error::Damaged("the source could not be read to the end"));
                }
                sink.write_all(&data)
            }
        };
        written.map_err(Error::output)?;
    }
    Ok(())
}
