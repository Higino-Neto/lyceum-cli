//! ZIP archives in memory: what EPUB needs, hardened against hostile files.
use crate::error::Error;
use crate::util::path;
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use memchr::memmem;
use rustc_hash::FxHashMap;

/// Unpacked size a whole archive may declare.
const MAX_UNPACKED: u64 = 4 << 30;
/// Deflate cannot pack better than this, so a larger claim is false.
const MAX_RATIO: usize = 1032;

#[derive(Clone, Copy)]
struct Entry {
    method: u16,
    crc: u32,
    packed: usize,
    size: usize,
    offset: usize,
}

pub struct Archive<'a> {
    data: &'a [u8],
    entries: FxHashMap<String, Entry>,
    /// Lower-case name to name: many books get the case of their links wrong.
    folded: FxHashMap<String, String>,
}

/// A file taken out of an archive.
pub struct Unpacked {
    pub data: Vec<u8>,
    /// The bytes do not match their checksum.
    pub damaged: bool,
}

fn u16_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u32_at(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, Error> {
        let archive = Self::directory(data)
            .or_else(|| Self::scan(data))
            .ok_or(Error::Damaged("the ZIP archive is incomplete or corrupt"))?;
        if archive.entries.values().map(|e| e.size as u64).sum::<u64>() > MAX_UNPACKED {
            return Err(Error::TooLarge("the archive unpacks to more than 4 GiB"));
        }
        Ok(archive)
    }

    fn directory(data: &'a [u8]) -> Option<Self> {
        let tail = data.len().saturating_sub(22 + 0xffff);
        let end = tail + memmem::rfind(&data[tail..], b"PK\x05\x06")?;
        let (count, size, start) =
            (u16_at(data, end + 10)?, u32_at(data, end + 12)?, u32_at(data, end + 16)?);
        // Bytes put before the archive (a mail header, a script) shift every offset.
        let shift = end.checked_sub(size)?.checked_sub(start)?;
        let mut at = start + shift;
        let mut archive = Archive { data, entries: FxHashMap::default(), folded: FxHashMap::default() };
        for _ in 0..count {
            if data.get(at..at + 4)? != b"PK\x01\x02" {
                return None;
            }
            let (name, extra, comment) =
                (u16_at(data, at + 28)?, u16_at(data, at + 30)?, u16_at(data, at + 32)?);
            let entry = Entry {
                method: u16_at(data, at + 10)? as u16,
                crc: u32_at(data, at + 16)? as u32,
                packed: u32_at(data, at + 20)?,
                size: u32_at(data, at + 24)?,
                offset: u32_at(data, at + 42)? + shift,
            };
            let name_bytes = data.get(at + 46..at + 46 + name)?;
            if !name_bytes.ends_with(b"/") {
                let path = path::normalize(&String::from_utf8_lossy(name_bytes));
                archive.folded.entry(path.to_lowercase()).or_insert_with(|| path.clone());
                archive.entries.insert(path, entry);
            }
            at += 46 + name + extra + comment;
        }
        Some(archive)
    }

    /// The files of an archive whose directory at the end is lost, as a cut
    /// download leaves it: found from the header before each one.
    fn scan(data: &'a [u8]) -> Option<Self> {
        let mut archive = Archive { data, entries: FxHashMap::default(), folded: FxHashMap::default() };
        let mut at = memmem::find(data, b"PK\x03\x04")?;
        // One file from its header; `None` where the cut falls, ending the walk.
        let mut one = |at: usize| -> Option<Option<usize>> {
            let (name, extra) = (u16_at(data, at + 26)?, u16_at(data, at + 28)?);
            let start = at + 30 + name + extra;
            let flags = u16_at(data, at + 6)?;
            let next = memmem::find(data.get(start..)?, b"PK\x03\x04").map(|n| start + n);
            let declared = u32_at(data, at + 18)?;
            // Sizes written after the data, or cut short: up to the next file.
            let room = next.unwrap_or(data.len()) - start;
            let packed = if flags & 8 != 0 || declared > room { room } else { declared };
            let entry = Entry {
                method: u16_at(data, at + 8)? as u16,
                crc: u32_at(data, at + 14)? as u32,
                packed,
                size: u32_at(data, at + 22)?.max(packed),
                offset: at,
            };
            if let Some(name_bytes) = data.get(at + 30..at + 30 + name).filter(|n| !n.ends_with(b"/")) {
                let path = path::normalize(&String::from_utf8_lossy(name_bytes));
                archive.folded.entry(path.to_lowercase()).or_insert_with(|| path.clone());
                archive.entries.entry(path).or_insert(entry);
            }
            Some(next)
        };
        while let Some(Some(next)) = one(at) {
            at = next;
        }
        (!archive.entries.is_empty()).then_some(archive)
    }

    /// The names in the order the files lie in the archive.
    pub fn names_in_order(&self) -> Vec<&str> {
        let mut names: Vec<(&str, usize)> =
            self.entries.iter().map(|(n, e)| (n.as_str(), e.offset)).collect();
        names.sort_by_key(|n| n.1);
        names.into_iter().map(|n| n.0).collect()
    }

    /// The exact name of a file asked for with any case.
    pub fn find(&self, path: &str) -> Option<&str> {
        match self.entries.get_key_value(path) {
            Some((name, _)) => Some(name),
            None => self.folded.get(&path.to_lowercase()).map(String::as_str),
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    pub fn read(&self, path: &str) -> Option<Unpacked> {
        let entry = self.entries.get(self.find(path)?)?;
        let header = entry.offset;
        let start =
            header + 30 + u16_at(self.data, header.checked_add(26)?)? + u16_at(self.data, header + 28)?;
        let packed = self.data.get(start..start.checked_add(entry.packed)?)?;
        let data = match entry.method {
            0 => packed.to_vec(),
            8 if entry.size <= packed.len().saturating_mul(MAX_RATIO) => inflate(packed, entry.size)?,
            _ => return None,
        };
        let damaged = crc32fast::hash(&data) != entry.crc;
        Some(Unpacked { data, damaged })
    }
}

/// What could be unpacked, even when the stream ends badly; `None` for nothing.
fn inflate(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size + 1);
    // An error leaves in `out` what came before it, and the checksum reports it.
    let _ = Decompress::new(false).decompress_vec(packed, &mut out, FlushDecompress::Finish);
    (!out.is_empty() || size == 0).then_some(out)
}

/// A file ready to be written: packing is the slow part, so callers do it in parallel.
pub struct Packed {
    name: String,
    method: u16,
    crc: u32,
    size: usize,
    data: Vec<u8>,
}

impl Packed {
    pub fn stored(name: impl Into<String>, data: Vec<u8>) -> Self {
        Packed { name: name.into(), method: 0, crc: crc32fast::hash(&data), size: data.len(), data }
    }

    /// Deflated, unless that does not make it smaller.
    pub fn deflated(name: impl Into<String>, data: Vec<u8>) -> Self {
        let mut out = Vec::with_capacity(data.len() + 64);
        let status =
            Compress::new(Compression::new(6), false).compress_vec(&data, &mut out, FlushCompress::Finish);
        if !matches!(status, Ok(Status::StreamEnd)) || out.len() >= data.len() {
            return Self::stored(name, data);
        }
        Packed { name: name.into(), method: 8, crc: crc32fast::hash(&data), size: data.len(), data: out }
    }
}

/// Writes an archive whose bytes depend only on its files.
pub fn write(files: &[Packed]) -> Result<Vec<u8>, Error> {
    let total: usize = files.iter().map(|f| f.data.len() + 2 * f.name.len() + 76).sum();
    if files.len() >= 0xffff || total >= u32::MAX as usize {
        return Err(Error::TooLarge("the book does not fit in a ZIP archive"));
    }
    let mut out = Vec::with_capacity(total + 22);
    let mut directory = Vec::new();
    for file in files {
        let offset = out.len() as u32;
        // Version 2.0, UTF-8 names, 1980-01-01.
        let mut header = Vec::with_capacity(26);
        for v in [20, 0x800, file.method, 0, 0x21] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        for v in [file.crc, file.data.len() as u32, file.size as u32] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        header.extend_from_slice(&(file.name.len() as u16).to_le_bytes());
        header.extend_from_slice(&[0; 2]);
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&header);
        out.extend_from_slice(file.name.as_bytes());
        out.extend_from_slice(&file.data);
        directory.extend_from_slice(b"PK\x01\x02\x14\0");
        directory.extend_from_slice(&header);
        directory.extend_from_slice(&[0; 10]);
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(file.name.as_bytes());
    }
    let (start, count) = (out.len() as u32, files.len() as u16);
    out.extend_from_slice(&directory);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(directory.len() as u32).to_le_bytes());
    out.extend_from_slice(&start.to_le_bytes());
    out.extend_from_slice(&[0; 2]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let files =
            [Packed::stored("mimetype", b"x".to_vec()), Packed::deflated("A/b.txt", b"hello ".repeat(100))];
        write(&files).unwrap()
    }

    #[test]
    fn round_trip() {
        let bytes = sample();
        let archive = Archive::open(&bytes).unwrap();
        let file = archive.read("a/B.TXT").unwrap();
        assert_eq!(file.data, b"hello ".repeat(100));
        assert!(!file.damaged);
        assert!(archive.read("missing").is_none());
    }

    #[test]
    fn reads_after_a_preamble_and_notices_damage() {
        let mut bytes = b"junk".to_vec();
        bytes.extend(sample());
        let at = memmem::find(&bytes, b"x").unwrap();
        bytes[at] = b'y';
        assert!(Archive::open(&bytes).unwrap().read("mimetype").unwrap().damaged);
    }

    #[test]
    fn keeps_what_is_left_of_a_cut_archive() {
        let bytes = sample();
        let cut = Archive::open(&bytes[..bytes.len() - 30]).unwrap();
        assert!(cut.find("mimetype").is_some());
        assert!(Archive::open(b"").is_err());
        assert!(Archive::open(b"PK\x03\x04").is_err());
    }
}
