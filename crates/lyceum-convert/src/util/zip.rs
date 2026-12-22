//! ZIP archives: what EPUB needs, hardened against hostile files.
use crate::error::Error;
use crate::util::input::{Blob, Input, Origin, Zipped};
use crate::util::path;
use flate2::{Compress, Compression, FlushCompress, Status};
use memchr::memmem;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::io::Write;
use std::sync::Arc;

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
    /// Of its header; of its bytes, when there is no header.
    offset: usize,
    bare: bool,
}

pub(crate) struct Archive {
    origin: Origin,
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

impl Archive {
    pub fn open(input: &Input) -> Result<Self, Error> {
        let origin = input.origin();
        let archive = Self::directory(&origin)
            .or_else(|| Self::scan(&origin))
            .ok_or(Error::Damaged("the ZIP archive is incomplete or corrupt"))?;
        if archive.entries.values().map(|e| e.size as u64).sum::<u64>() > MAX_UNPACKED {
            return Err(Error::TooLarge("the archive unpacks to more than 4 GiB"));
        }
        Ok(archive)
    }

    fn new(origin: &Origin) -> Self {
        Archive { origin: origin.clone(), entries: FxHashMap::default(), folded: FxHashMap::default() }
    }

    /// Files from elsewhere, as if they had come in a ZIP.
    pub fn held(files: Vec<(String, Vec<u8>)>) -> Self {
        let mut whole = Vec::with_capacity(files.iter().map(|f| f.1.len()).sum());
        let mut entries = Vec::with_capacity(files.len());
        for (name, data) in files {
            let entry = Entry {
                method: 0,
                crc: crc32fast::hash(&data),
                packed: data.len(),
                size: data.len(),
                offset: whole.len(),
                bare: true,
            };
            whole.extend_from_slice(&data);
            entries.push((path::normalize(&name), entry));
        }
        let mut archive = Archive::new(&Origin::Memory(Arc::new(whole)));
        for (name, entry) in entries {
            archive.folded.entry(name.to_lowercase()).or_insert_with(|| name.clone());
            archive.entries.entry(name).or_insert(entry);
        }
        archive
    }

    fn directory(origin: &Origin) -> Option<Self> {
        let tail_at = origin.len().saturating_sub(22 + 0xffff);
        let tail = origin.piece(tail_at..origin.len())?;
        let found = memmem::rfind(&tail, b"PK\x05\x06")?;
        let (count, size, start) =
            (u16_at(&tail, found + 10)?, u32_at(&tail, found + 12)?, u32_at(&tail, found + 16)?);
        let end = tail_at + found;
        // Bytes put before the archive (a mail header, a script) shift every offset.
        let shift = end.checked_sub(size)?.checked_sub(start)?;
        let directory = origin.piece(end - size..end)?;
        let data = &directory[..];
        let mut at = 0;
        let mut archive = Archive::new(origin);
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
                bare: false,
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
    fn scan(origin: &Origin) -> Option<Self> {
        let whole = origin.piece(0..origin.len())?;
        let data = &whole[..];
        let mut archive = Archive::new(origin);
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
                bare: false,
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

    fn zipped(&self, path: &str) -> Option<Zipped> {
        let entry = self.entries.get(self.find(path)?)?;
        let start = if entry.bare {
            entry.offset
        } else {
            let header = self.origin.piece(entry.offset..entry.offset.checked_add(30)?)?;
            entry.offset + 30 + u16_at(&header, 26)? + u16_at(&header, 28)?
        };
        match entry.method {
            0 => {}
            8 if entry.size <= entry.packed.saturating_mul(MAX_RATIO) => {}
            _ => return None,
        }
        Some(Zipped {
            origin: self.origin.clone(),
            start,
            packed: entry.packed,
            size: if entry.method == 0 { entry.packed } else { entry.size },
            crc: entry.crc,
            method: entry.method,
        })
    }

    /// What could be unpacked, even when the stream ends badly.
    pub fn read(&self, path: &str) -> Option<Unpacked> {
        let file = self.zipped(path)?;
        let data = file.unpack()?.into_owned();
        let damaged = crc32fast::hash(&data) != file.crc;
        Some(Unpacked { data, damaged })
    }

    /// A file left where it is if it is whole, with its first bytes.
    pub fn leave(&self, path: &str) -> Option<Left> {
        let file = self.zipped(path)?;
        if let Some(head) = file.check() {
            return Some(Left { data: Blob::zipped(file), head, damaged: false });
        }
        let Unpacked { data, damaged } = self.read(path)?;
        let head = data[..data.len().min(4096)].to_vec();
        Some(Left { data: data.into(), head, damaged })
    }
}

/// A file of an archive that was not taken out of it.
pub struct Left {
    pub data: Blob,
    pub head: Vec<u8>,
    /// The bytes do not match their checksum.
    pub damaged: bool,
}

/// A file ready to be written: packing is the slow part, so callers do it in parallel.
pub struct Packed {
    name: String,
    method: u16,
    crc: u32,
    size: usize,
    data: Raw,
}

enum Raw {
    Held(Blob),
    /// Packed already, in the archive the book came from.
    Source(Zipped),
}

impl Packed {
    pub fn stored(name: impl Into<String>, data: impl Into<Blob>) -> Self {
        let data = data.into();
        // Nothing to unpack only to write it again.
        if let Some(file) = data.as_zipped() {
            return Packed {
                name: name.into(),
                method: file.method,
                crc: file.crc,
                size: file.size,
                data: Raw::Source(file.clone()),
            };
        }
        let crc = crc32fast::hash(&data.bytes());
        Packed { name: name.into(), method: 0, crc, size: data.len(), data: Raw::Held(data) }
    }

    /// Deflated, unless that does not make it smaller.
    pub fn deflated(name: impl Into<String>, data: impl Into<Blob>) -> Self {
        let blob = data.into();
        if blob.as_zipped().is_some_and(|file| file.method == 8) {
            return Self::stored(name, blob);
        }
        let data = blob.bytes();
        let mut out = Vec::with_capacity(data.len() / 2 + 64);
        let mut packer = Compress::new(Compression::new(6), false);
        loop {
            let read = packer.total_in() as usize;
            match packer.compress_vec(&data[read..], &mut out, FlushCompress::Finish) {
                Ok(Status::StreamEnd) if out.len() < data.len() => break,
                Ok(Status::Ok | Status::BufError) if out.len() < data.len() => {
                    out.reserve(out.capacity() / 2 + 64);
                }
                _ => {
                    drop(data);
                    return Self::stored(name, blob);
                }
            }
        }
        out.shrink_to_fit();
        let (crc, size) = (crc32fast::hash(&data), data.len());
        Packed { name: name.into(), method: 8, crc, size, data: Raw::Held(out.into()) }
    }
}

/// Writes an archive as its files come. Its bytes depend only on them.
pub struct Writer<'a> {
    out: &'a mut dyn Write,
    at: usize,
    count: usize,
    directory: Vec<u8>,
}

/// Bytes of text packed at the same time, in parallel, before any is written.
const BATCH: usize = 8 << 20;

impl<'a> Writer<'a> {
    pub fn new(out: &'a mut dyn Write) -> Self {
        Writer { out, at: 0, count: 0, directory: Vec::new() }
    }

    fn put(&mut self, data: &[u8]) -> Result<(), Error> {
        self.at += data.len();
        self.out.write_all(data).map_err(Error::output)
    }

    pub fn add(&mut self, file: &Packed) -> Result<(), Error> {
        let data = match &file.data {
            Raw::Held(data) => data.bytes(),
            Raw::Source(zipped) => {
                zipped.raw().ok_or(Error::Damaged("the source could not be read to the end"))?
            }
        };
        if self.count >= 0xfffe || self.at + self.directory.len() + data.len() + 0x10000 >= u32::MAX as usize
        {
            return Err(Error::TooLarge("the book does not fit in a ZIP archive"));
        }
        let offset = self.at as u32;
        // Version 2.0, UTF-8 names, 1980-01-01.
        let mut header = Vec::with_capacity(26);
        for v in [20, 0x800, file.method, 0, 0x21] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        for v in [file.crc, data.len() as u32, file.size as u32] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        header.extend_from_slice(&(file.name.len() as u16).to_le_bytes());
        header.extend_from_slice(&[0; 2]);
        self.put(b"PK\x03\x04")?;
        self.put(&header)?;
        self.put(file.name.as_bytes())?;
        self.put(&data)?;
        self.directory.extend_from_slice(b"PK\x01\x02\x14\0");
        self.directory.extend_from_slice(&header);
        self.directory.extend_from_slice(&[0; 10]);
        self.directory.extend_from_slice(&offset.to_le_bytes());
        self.directory.extend_from_slice(file.name.as_bytes());
        self.count += 1;
        Ok(())
    }

    /// Packs many files in parallel and writes them in order, holding a few at
    /// a time. `weight` is about how many bytes one takes while it is packed.
    pub fn add_all<T: Sync>(
        &mut self,
        items: &[T],
        weight: impl Fn(&T) -> usize,
        pack: impl Fn(&T) -> Packed + Sync,
    ) -> Result<(), Error> {
        let mut rest = items;
        while !rest.is_empty() {
            let mut held = 0;
            let count = rest.iter().take_while(|item| {
                held += weight(item);
                held <= BATCH
            });
            let (now, later) = rest.split_at(count.count().max(1));
            let packed: Vec<Packed> = now.par_iter().map(&pack).collect();
            packed.iter().try_for_each(|file| self.add(file))?;
            rest = later;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), Error> {
        let (start, count) = (self.at as u32, (self.count as u16).to_le_bytes());
        let directory = std::mem::take(&mut self.directory);
        let mut end = b"PK\x05\x06\0\0\0\0".to_vec();
        end.extend_from_slice(&count);
        end.extend_from_slice(&count);
        end.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        end.extend_from_slice(&start.to_le_bytes());
        end.extend_from_slice(&[0; 2]);
        self.put(&directory)?;
        self.put(&end)
    }
}

/// Writes a whole archive.
pub fn write(files: &[Packed], out: &mut dyn Write) -> Result<(), Error> {
    let mut writer = Writer::new(out);
    files.iter().try_for_each(|file| writer.add(file))?;
    writer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let files =
            [Packed::stored("mimetype", b"x".to_vec()), Packed::deflated("A/b.txt", b"hello ".repeat(100))];
        let mut out = Vec::new();
        write(&files, &mut out).unwrap();
        out
    }

    #[test]
    fn round_trip() {
        let bytes = sample();
        let archive = Archive::open(&Input::memory(&bytes)).unwrap();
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
        assert!(Archive::open(&Input::memory(&bytes)).unwrap().read("mimetype").unwrap().damaged);
    }

    #[test]
    fn keeps_what_is_left_of_a_cut_archive() {
        let bytes = sample();
        let cut = Archive::open(&Input::memory(&bytes[..bytes.len() - 30])).unwrap();
        assert!(cut.find("mimetype").is_some());
        assert!(Archive::open(&Input::memory(b"")).is_err());
        assert!(Archive::open(&Input::memory(b"PK\x03\x04")).is_err());
    }
}
