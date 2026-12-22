//! The Palm database a MOBI file is, and the headers of its first record.
use super::decompress::Huffman;
use crate::book::{Contributor, Direction, Identifier, Metadata};
use crate::error::Error;
use crate::kf8::palmdoc;
use crate::util::text::collapse;
use encoding_rs::{UTF_8, WINDOWS_1252};

pub(super) fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_be_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

pub(super) fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// The records of the database.
pub(crate) struct Database<'a> {
    pub records: Vec<&'a [u8]>,
}

impl<'a> Database<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, Error> {
        let damaged = || Error::Damaged("the Palm database header is broken");
        let count = u16_at(data, 76).ok_or_else(damaged)?;
        let mut starts = Vec::with_capacity(count + 1);
        for i in 0..count {
            starts.push(u32_at(data, 78 + 8 * i).ok_or_else(damaged)?);
        }
        starts.push(data.len());
        let mut records = Vec::with_capacity(count);
        for pair in starts.windows(2) {
            // Offsets out of order or past the end: an empty record.
            let record = if pair[0] <= pair[1] { data.get(pair[0]..pair[1]).unwrap_or(&[]) } else { &[] };
            records.push(record);
        }
        if records.is_empty() {
            return Err(damaged());
        }
        Ok(Database { records })
    }

    pub fn record(&self, index: usize) -> &'a [u8] {
        self.records.get(index).copied().unwrap_or(&[])
    }
}

/// What the first record of a book (or of its KF8 half) says.
pub(super) struct Header {
    /// Index of this header's record in the database.
    pub base: usize,
    pub compression: usize,
    pub text_length: usize,
    pub text_records: usize,
    pub encryption: usize,
    pub utf8: bool,
    pub version: usize,
    /// Absolute record index of the first picture or other resource.
    pub first_resource: usize,
    pub huffman: Option<(usize, usize)>,
    pub extra_flags: usize,
    /// KF8: record of the flow table, and of the indexes.
    pub fdst: Option<usize>,
    pub ncx: Option<usize>,
    pub fragments: Option<usize>,
    pub skeletons: Option<usize>,
    exth_owned: Vec<(u32, Vec<u8>)>,
    pub full_name: String,
}

const NONE: usize = 0xffff_ffff;

impl Header {
    pub fn read(db: &Database, base: usize) -> Result<Header, Error> {
        let zero = db.record(base);
        let broken = || Error::Damaged("the MOBI header is broken");
        if zero.get(16..20) != Some(b"MOBI") {
            return Err(broken());
        }
        let field = |at: usize| u32_at(zero, at).filter(|v| *v != NONE);
        let header_length = u32_at(zero, 20).ok_or_else(broken)?;
        let within = |at: usize| at + 4 <= 16 + header_length;
        let relative = |at: usize| field(at).filter(|_| within(at)).map(|v| v + base);
        let compression = u16_at(zero, 0).ok_or_else(broken)?;
        let utf8 = u32_at(zero, 28) == Some(65001);
        let mut exth_owned = Vec::new();
        if field(0x80).is_some_and(|flags| flags & 0x40 != 0) {
            let at = 16 + header_length;
            if zero.get(at..at + 4) == Some(b"EXTH") {
                let count = u32_at(zero, at + 8).unwrap_or(0);
                let mut p = at + 12;
                for _ in 0..count.min(4096) {
                    let (Some(kind), Some(length)) = (u32_at(zero, p), u32_at(zero, p + 4)) else { break };
                    if length < 8 {
                        break;
                    }
                    let Some(data) = zero.get(p + 8..p + length) else { break };
                    exth_owned.push((kind as u32, data.to_vec()));
                    p += length;
                }
            }
        }
        let name_at = u32_at(zero, 0x54).unwrap_or(0);
        let name_length = u32_at(zero, 0x58).unwrap_or(0);
        let name_bytes = zero.get(name_at..name_at.saturating_add(name_length)).unwrap_or(&[]);
        let full_name = decode(name_bytes, utf8);
        let huffman = relative(0x70).zip(field(0x74).filter(|_| within(0x74)));
        Ok(Header {
            base,
            compression,
            text_length: u32_at(zero, 4).unwrap_or(0),
            text_records: u16_at(zero, 8).unwrap_or(0),
            encryption: u16_at(zero, 12).unwrap_or(0),
            utf8,
            version: field(0x24).unwrap_or(0),
            first_resource: relative(0x6c).unwrap_or(usize::MAX),
            huffman,
            extra_flags: if within(0xf2) { u16_at(zero, 0xf2).unwrap_or(0) } else { 0 },
            fdst: relative(0xc0).filter(|_| field(0x24).unwrap_or(0) >= 8),
            ncx: relative(0xf4),
            fragments: relative(0xf8),
            skeletons: relative(0xfc),
            exth_owned,
            full_name,
        })
    }

    /// Facts of one kind, as text.
    pub fn facts(&self, kind: u32) -> impl Iterator<Item = String> + '_ {
        let utf8 = self.utf8;
        self.exth_owned.iter().filter(move |e| e.0 == kind).map(move |e| collapse(&decode(&e.1, utf8)))
    }

    pub fn fact_number(&self, kind: u32) -> Option<usize> {
        let (_, data) = self.exth_owned.iter().find(|e| e.0 == kind)?;
        u32_at(data, 0)
    }

    /// The text of the book, decompressed.
    pub fn text(&self, db: &Database) -> Result<Vec<u8>, Error> {
        let huffman = match self.compression {
            1 | 2 => None,
            17480 => {
                let (first, count) =
                    self.huffman.ok_or(Error::Damaged("the dictionary of the text is missing"))?;
                Some(Huffman::new(&(first..first + count).map(|i| db.record(i)).collect::<Vec<_>>())?)
            }
            _ => return Err(Error::Damaged("the text is compressed in an unknown way")),
        };
        let mut huffman = huffman;
        let mut text = Vec::with_capacity(self.text_length.min(512 << 20));
        for index in self.base + 1..=self.base + self.text_records {
            let record = db.record(index);
            let record = &record[..record.len() - trailing(record, self.extra_flags).min(record.len())];
            match (self.compression, &mut huffman) {
                (1, _) => text.extend_from_slice(record),
                (2, _) => {
                    text.extend(palmdoc::decompress(record).ok_or(Error::Damaged("the text is damaged"))?)
                }
                (_, Some(huffman)) => huffman.unpack(record, &mut text)?,
                _ => unreachable!(),
            }
            if text.len() > 1 << 30 {
                return Err(Error::TooLarge("the text"));
            }
        }
        Ok(text)
    }

    pub fn decode(&self, bytes: &[u8]) -> String {
        decode(bytes, self.utf8)
    }

    pub fn metadata(&self) -> Metadata {
        let mut metadata = Metadata::default();
        let first = |kind| self.facts(kind).find(|f| !f.is_empty());
        metadata.title = first(503).unwrap_or_else(|| collapse(&self.full_name));
        for author in self.facts(100).filter(|a| !a.is_empty()) {
            for name in author.split(['&', ';']).map(str::trim).filter(|n| !n.is_empty()) {
                // Kindle files often store "Last, First".
                let (name, sort) = match name.split_once(", ") {
                    Some((last, given)) if !given.contains(',') => {
                        (format!("{given} {last}"), Some(name.to_owned()))
                    }
                    _ => (name.to_owned(), None),
                };
                metadata.contributors.push(Contributor { name, sort, role: "aut".into() });
            }
        }
        metadata.publisher = first(101);
        metadata.description = first(103).map(|d| crate::util::text::plain(&d));
        if let Some(isbn) = first(104) {
            metadata.identifiers.push(Identifier { scheme: "isbn".into(), value: isbn.replace('-', "") });
        }
        if let Some(asin) = first(113).or_else(|| first(504)) {
            metadata.identifiers.push(Identifier { scheme: "asin".into(), value: asin });
        }
        metadata.subjects = self.facts(105).filter(|s| !s.is_empty()).collect();
        metadata.published = first(106);
        metadata.rights = first(109);
        if let Some(language) = first(524) {
            metadata.languages.push(language);
        }
        if let Some(direction) = first(527) {
            metadata.direction = match direction.as_str() {
                "rtl" => Some(Direction::RightToLeft),
                "ltr" => Some(Direction::LeftToRight),
                _ => None,
            };
        }
        metadata.fixed_layout = first(122).is_some_and(|v| v == "true");
        metadata
    }
}

fn decode(bytes: &[u8], utf8: bool) -> String {
    let encoding = if utf8 { UTF_8 } else { WINDOWS_1252 };
    encoding.decode(bytes).0.into_owned()
}

/// Size of the notes after the text of a record, which each set bit of the
/// header's flags adds: sizes written backwards for bits 1 and up, and the
/// bytes of a broken character for bit 0.
fn trailing(record: &[u8], flags: usize) -> usize {
    let mut size = 0;
    for bit in (1..16).rev() {
        if flags & (1 << bit) == 0 {
            continue;
        }
        let end = record.len().saturating_sub(size);
        let mut value = 0usize;
        for (shift, at) in (end.saturating_sub(4)..end).rev().enumerate() {
            let byte = record[at] as usize;
            value |= (byte & 0x7f) << (7 * shift);
            if byte & 0x80 != 0 {
                break;
            }
        }
        size += value;
    }
    if flags & 1 != 0 {
        let at = record.len().saturating_sub(size + 1);
        size += (record.get(at).copied().unwrap_or(0) & 3) as usize + 1;
    }
    size
}

#[cfg(test)]
mod tests {
    use super::trailing;

    #[test]
    fn measures_trailing_entries() {
        // Text, then one multibyte note (2 bytes + count) and one sized entry of 3.
        let record = [b'a', b'b', b'x', b'y', 0x01, 0x10, 0x20, 0x83];
        assert_eq!(trailing(&record, 0b11), 3 + 2);
        assert_eq!(trailing(&record, 0), 0);
    }
}
