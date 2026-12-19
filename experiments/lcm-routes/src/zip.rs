//! Read-only ZIP archive over a byte slice, inflating with libdeflate.
use rustc_hash::FxHashMap;

struct Entry {
    method: u16,
    packed: usize,
    size: usize,
    offset: usize,
}

pub struct Zip<'a> {
    data: &'a [u8],
    entries: Vec<Entry>,
    names: FxHashMap<String, usize>,
    lower: FxHashMap<String, usize>,
}

fn u16_at(d: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?) as usize)
}
fn u32_at(d: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?) as usize)
}

impl<'a> Zip<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, String> {
        Self::parse(data).ok_or_else(|| "not a readable ZIP archive".into())
    }

    fn parse(data: &'a [u8]) -> Option<Self> {
        let tail = data.len().saturating_sub(22 + 0xffff);
        let end = tail + memchr::memmem::rfind(&data[tail..], b"PK\x05\x06")?;
        let (count, mut at) = (u16_at(data, end + 10)?, u32_at(data, end + 16)?);
        let mut zip = Zip { data, entries: Vec::with_capacity(count), names: FxHashMap::default(), lower: FxHashMap::default() };
        for index in 0..count {
            if data.get(at..at + 4)? != b"PK\x01\x02" {
                return None;
            }
            let (name_len, extra, comment) = (u16_at(data, at + 28)?, u16_at(data, at + 30)?, u16_at(data, at + 32)?);
            let name = String::from_utf8_lossy(data.get(at + 46..at + 46 + name_len)?).replace('\\', "/");
            let name = name.trim_start_matches('/').to_string();
            zip.entries.push(Entry {
                method: u16_at(data, at + 10)? as u16,
                packed: u32_at(data, at + 20)?,
                size: u32_at(data, at + 24)?,
                offset: u32_at(data, at + 42)?,
            });
            zip.lower.entry(name.to_lowercase()).or_insert(index);
            zip.names.insert(name, index);
            at += 46 + name_len + extra + comment;
        }
        Some(zip)
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let index = self.names.get(path).or_else(|| self.lower.get(&path.to_lowercase()))?;
        let e = &self.entries[*index];
        let start = e.offset + 30 + u16_at(self.data, e.offset + 26)? + u16_at(self.data, e.offset + 28)?;
        let packed = self.data.get(start..start + e.packed)?;
        if e.method == 0 {
            return Some(packed.to_vec());
        }
        if e.method != 8 || e.size > 1 << 30 {
            return None;
        }
        let mut out = vec![0; e.size];
        let n = libdeflater::Decompressor::new().deflate_decompress(packed, &mut out).ok()?;
        out.truncate(n);
        Some(out)
    }

    pub fn text(&self, path: &str) -> Option<String> {
        Some(crate::text::decode_bytes(&self.read(path)?)).filter(|s| !s.is_empty())
    }
}
