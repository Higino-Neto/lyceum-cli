//! Kindle's index records (INDX) and the strings they point to (CNCX).
use rustc_hash::FxHashMap;

const HEADER: usize = 192;

/// Offsets are 16 bits; some room is left for the offset table.
const LIMIT: usize = 0x10000 - 0x400;

const NONE: u32 = u32::MAX;

/// Writes a number in groups of seven bits, the last one marked.
pub(super) fn number(value: u32, out: &mut Vec<u8>) {
    for shift in [28, 21, 14, 7] {
        if value >> shift > 0 {
            out.push((value >> shift & 0x7f) as u8);
        }
    }
    out.push(value as u8 | 0x80);
}

pub(super) fn put(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

pub(super) fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

/// Strings kept apart from the entries.
#[derive(Default)]
pub(super) struct Strings {
    records: Vec<Vec<u8>>,
    offsets: FxHashMap<String, u32>,
}

impl Strings {
    pub fn add(&mut self, text: &str) -> u32 {
        if let Some(&offset) = self.offsets.get(text) {
            return offset;
        }
        let mut entry = Vec::with_capacity(text.len() + 2);
        number(text.len() as u32, &mut entry);
        entry.extend_from_slice(text.as_bytes());
        if self.records.last().is_none_or(|r| !r.is_empty() && r.len() + entry.len() > LIMIT) {
            self.records.push(Vec::new());
        }
        let record = self.records.len() - 1;
        let offset = (record * 0x10000 + self.records[record].len()) as u32;
        self.records[record].extend(entry);
        self.offsets.insert(text.to_owned(), offset);
        offset
    }

    pub fn into_records(mut self) -> Vec<Vec<u8>> {
        self.records.iter_mut().for_each(pad);
        self.records
    }
}

pub(super) struct Entry {
    /// At most 255 bytes.
    pub label: String,
    /// Which tags the values are for.
    pub control: u8,
    pub values: Vec<u32>,
}

/// A value of an entry: its number, how many it takes, and its control bits.
pub(super) type Tag = [u8; 3];

/// Writes an index: a record about it, then those with the entries.
pub(super) fn write(tags: &[Tag], entries: &[Entry], strings: usize) -> Vec<Vec<u8>> {
    let mut records = vec![Vec::new()];
    // Last label and number of entries of each record.
    let mut summary: Vec<(&str, u16)> = Vec::new();
    let mut entries_left = entries;
    while !entries_left.is_empty() || records.len() == 1 {
        let mut record = vec![0; HEADER];
        let mut offsets: Vec<u16> = Vec::new();
        for entry in entries_left {
            let start = record.len();
            record.push(entry.label.len() as u8);
            record.extend_from_slice(entry.label.as_bytes());
            record.push(entry.control);
            entry.values.iter().for_each(|&value| number(value, &mut record));
            if !offsets.is_empty() && record.len() + 2 * offsets.len() + 16 > LIMIT {
                record.truncate(start);
                break;
            }
            offsets.push(start as u16);
        }
        let (taken, rest) = entries_left.split_at(offsets.len());
        summary.extend(taken.last().map(|last| (last.label.as_str(), taken.len() as u16)));
        entries_left = rest;
        finish(&mut record, &offsets);
        put(&mut record, 12, 1);
        put(&mut record, 24, offsets.len() as u32);
        put(&mut record, 28, NONE);
        put(&mut record, 32, NONE);
        records.push(record);
    }

    let mut first = vec![0; HEADER];
    first.extend_from_slice(b"TAGX");
    first.extend_from_slice(&(16 + 4 * tags.len() as u32).to_be_bytes());
    first.extend_from_slice(&1u32.to_be_bytes());
    tags.iter().for_each(|t| first.extend_from_slice(&[t[0], t[1], t[2], 0]));
    first.extend_from_slice(&[0, 0, 0, 1]);
    let mut offsets = Vec::new();
    for (label, count) in summary {
        offsets.push(first.len() as u16);
        first.push(label.len() as u8);
        first.extend_from_slice(label.as_bytes());
        first.extend_from_slice(&count.to_be_bytes());
    }
    finish(&mut first, &offsets);
    let fields = [
        (16, 2),
        (24, records.len() as u32 - 1),
        (28, 65001),
        (32, NONE),
        (36, entries.len() as u32),
        (52, strings as u32),
        (180, HEADER as u32),
    ];
    fields.into_iter().for_each(|(at, value)| put(&mut first, at, value));
    records[0] = first;
    records
}

/// Adds what both kinds of record share: magic, sizes and offset table.
fn finish(record: &mut Vec<u8>, offsets: &[u16]) {
    pad(record);
    record[..4].copy_from_slice(b"INDX");
    put(record, 4, HEADER as u32);
    let table = record.len() as u32;
    put(record, 20, table);
    record.extend_from_slice(b"IDXT");
    offsets.iter().for_each(|o| record.extend_from_slice(&o.to_be_bytes()));
    pad(record);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers() {
        let bytes = |value| {
            let mut out = Vec::new();
            number(value, &mut out);
            out
        };
        assert_eq!(bytes(0), [0x80]);
        assert_eq!(bytes(0x11111), [0x04, 0x22, 0x91]);
        assert_eq!(bytes(u32::MAX), [0x0f, 0x7f, 0x7f, 0x7f, 0xff]);
        assert_eq!(bytes(1 << 14), [1, 0, 0x80]);
    }

    #[test]
    fn splits_long_indexes() {
        let entries: Vec<Entry> =
            (0..20_000).map(|i| Entry { label: format!("{i:010}"), control: 1, values: vec![i] }).collect();
        let records = write(&[[1, 1, 1]], &entries, 0);
        assert!(records.len() > 3 && records.iter().all(|r| r.len() < 0x10000));
    }
}
