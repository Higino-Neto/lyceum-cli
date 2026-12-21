//! HUFF/CDIC, the dictionary compression of some Kindle books: a canonical
//! Huffman code whose symbols are phrases, which may themselves be packed.
use super::header::{u16_at, u32_at};
use crate::error::Error;

enum Phrase {
    Packed(Vec<u8>),
    Plain(Vec<u8>),
    /// Being unpacked: met again, the dictionary loops.
    Busy,
}

pub(super) struct Huffman {
    /// By the first byte of a code: its length, whether that is final, and
    /// the largest code of that length.
    first: [(u32, bool, u64); 256],
    /// By code length: the smallest and the largest code.
    bounds: [(u64, u64); 33],
    phrases: Vec<Phrase>,
}

const BROKEN: Error = Error::Damaged("the dictionary of the text is broken");

impl Huffman {
    pub fn new(records: &[&[u8]]) -> Result<Huffman, Error> {
        let (huff, dictionaries) = records.split_first().ok_or(BROKEN)?;
        if huff.get(..4) != Some(b"HUFF") {
            return Err(BROKEN);
        }
        let table = u32_at(huff, 8).ok_or(BROKEN)?;
        let ranges = u32_at(huff, 12).ok_or(BROKEN)?;
        let mut first = [(0, false, 0); 256];
        for (i, slot) in first.iter_mut().enumerate() {
            let value = u32_at(huff, table + 4 * i).ok_or(BROKEN)? as u64;
            let length = (value & 0x1f) as u32;
            let last = value & 0x80 != 0;
            if length == 0 || (length <= 8 && !last) {
                return Err(BROKEN);
            }
            *slot = (length, last, (((value >> 8) + 1) << (32 - length)) - 1);
        }
        let mut bounds = [(0, 0); 33];
        for (length, bound) in bounds.iter_mut().enumerate().skip(1) {
            let low = u32_at(huff, ranges + 8 * (length - 1)).ok_or(BROKEN)? as u64;
            let high = u32_at(huff, ranges + 8 * (length - 1) + 4).ok_or(BROKEN)? as u64;
            *bound = (low << (32 - length), ((high + 1) << (32 - length)) - 1);
        }
        let mut phrases = Vec::new();
        for record in dictionaries {
            if record.get(..4) != Some(b"CDIC") {
                return Err(BROKEN);
            }
            let total = u32_at(record, 8).ok_or(BROKEN)?;
            let bits = u32_at(record, 12).ok_or(BROKEN)?.min(31);
            let count = (1usize << bits).min(total.saturating_sub(phrases.len()));
            for i in 0..count {
                let at = 16 + u16_at(record, 16 + 2 * i).ok_or(BROKEN)?;
                let header = u16_at(record, at).ok_or(BROKEN)?;
                let bytes = record.get(at + 2..at + 2 + (header & 0x7fff)).ok_or(BROKEN)?.to_vec();
                phrases.push(if header & 0x8000 != 0 { Phrase::Plain(bytes) } else { Phrase::Packed(bytes) });
            }
        }
        Ok(Huffman { first, bounds, phrases })
    }

    pub fn unpack(&mut self, data: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
        self.unpack_at(data, out, 0)
    }

    fn unpack_at(&mut self, data: &[u8], out: &mut Vec<u8>, depth: usize) -> Result<(), Error> {
        if depth > 32 {
            return Err(BROKEN);
        }
        let mut bits_left = data.len() as i64 * 8;
        let byte = |at: usize| data.get(at).copied().unwrap_or(0) as u64;
        let window = |at: usize| (0..8).fold(0u64, |x, i| x << 8 | byte(at + i));
        let mut at = 0;
        let mut x = window(0);
        let mut n: i64 = 32;
        loop {
            if n <= 0 {
                at += 4;
                x = window(at);
                n += 32;
            }
            let code = (x >> n as u32) & 0xffff_ffff;
            let (mut length, last, mut largest) = self.first[(code >> 24) as usize];
            if !last {
                while length < 32 && code < self.bounds[length as usize].0 {
                    length += 1;
                }
                largest = self.bounds[length as usize].1;
            }
            n -= length as i64;
            bits_left -= length as i64;
            if bits_left < 0 {
                return Ok(());
            }
            let index = ((largest - code) >> (32 - length)) as usize;
            let phrase = self.phrases.get_mut(index).ok_or(BROKEN)?;
            match std::mem::replace(phrase, Phrase::Busy) {
                Phrase::Plain(bytes) => {
                    out.extend_from_slice(&bytes);
                    self.phrases[index] = Phrase::Plain(bytes);
                }
                Phrase::Packed(bytes) => {
                    let mut plain = Vec::new();
                    self.unpack_at(&bytes, &mut plain, depth + 1)?;
                    out.extend_from_slice(&plain);
                    self.phrases[index] = Phrase::Plain(plain);
                }
                Phrase::Busy => return Err(BROKEN),
            }
        }
    }
}
