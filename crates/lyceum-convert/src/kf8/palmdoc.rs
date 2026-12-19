//! PalmDoc compression: LZ77 inside records of 4 KB.

pub(super) const RECORD: usize = 4096;

/// Longest distance and length of a match.
const WINDOW: usize = 2047;
const LONGEST: usize = 10;

const HASH_BITS: usize = 13;
const NONE: i16 = -1;

/// Tables of the last positions with the same three bytes.
pub(super) struct Compressor {
    heads: Vec<i16>,
    previous: Vec<i16>,
}

impl Compressor {
    pub fn new() -> Self {
        Compressor { heads: vec![NONE; 1 << HASH_BITS], previous: vec![NONE; RECORD] }
    }

    /// Compresses a record, at most [`RECORD`] long, at the end of `out`.
    pub fn compress(&mut self, input: &[u8], out: &mut Vec<u8>) {
        self.heads.fill(NONE);
        let mut i = 0;
        while i < input.len() {
            let (length, distance) = self.longest_match(input, i);
            let taken = if length >= 3 {
                let pair = 0x8000 | distance << 3 | (length - 3);
                out.extend_from_slice(&(pair as u16).to_be_bytes());
                length
            } else {
                literal(&input[i..], out)
            };
            for at in i..i + taken {
                if let Some(slot) = hash(input, at) {
                    self.previous[at] = std::mem::replace(&mut self.heads[slot], at as i16);
                }
            }
            i += taken;
        }
    }

    fn longest_match(&self, input: &[u8], i: usize) -> (usize, usize) {
        let mut best = (0, 0);
        let Some(slot) = hash(input, i) else { return best };
        let limit = LONGEST.min(input.len() - i);
        let mut at = self.heads[slot];
        for _ in 0..32 {
            if at < 0 || i - at as usize > WINDOW {
                break;
            }
            let start = at as usize;
            let length = (0..limit).take_while(|&n| input[start + n] == input[i + n]).count();
            if length > best.0 {
                best = (length, i - start);
                if length == limit {
                    break;
                }
            }
            at = self.previous[start];
        }
        best
    }
}

fn hash(input: &[u8], at: usize) -> Option<usize> {
    let &[a, b, c] = input.get(at..at + 3)? else { return None };
    Some(((a as usize) << 10 ^ (b as usize) << 5 ^ c as usize) & ((1 << HASH_BITS) - 1))
}

/// Bytes that stand for themselves.
fn is_plain(b: u8) -> bool {
    b == 0 || (9..0x80).contains(&b)
}

/// Writes what comes first as it is; returns how many bytes that was.
fn literal(input: &[u8], out: &mut Vec<u8>) -> usize {
    match *input {
        // A space and a letter fit in one byte.
        [b' ', next @ 0x40..=0x7f, ..] => {
            out.push(next ^ 0x80);
            2
        }
        [first, ..] if is_plain(first) => {
            out.push(first);
            1
        }
        _ => {
            let run = input.iter().take(8).take_while(|&&b| !is_plain(b)).count();
            out.push(run as u8);
            out.extend_from_slice(&input[..run]);
            run
        }
    }
}

/// Whether a record decompresses to `expected`.
pub(super) fn verify(record: &[u8], expected: &[u8]) -> bool {
    decompress(record).is_some_and(|text| text == expected)
}

pub(super) fn decompress(record: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(RECORD);
    let mut i = 0;
    while let Some(&byte) = record.get(i) {
        i += 1;
        match byte {
            1..=8 => {
                let run = record.get(i..i + byte as usize)?;
                out.extend_from_slice(run);
                i += run.len();
            }
            0x80..=0xbf => {
                let pair = u16::from_be_bytes([byte, *record.get(i)?]) as usize;
                i += 1;
                let start = out.len().checked_sub(pair >> 3 & WINDOW).filter(|&s| s < out.len())?;
                (start..start + (pair & 7) + 3).for_each(|at| out.push(out[at]));
            }
            0xc0.. => out.extend_from_slice(&[b' ', byte ^ 0x80]),
            _ => out.push(byte),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut noise = 1u32;
        let mut random = || {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (noise >> 24) as u8
        };
        let inputs = [
            vec![],
            b"a".to_vec(),
            vec![0; RECORD],
            "Ação é reação: tempo, tempo, tempo.".repeat(80).into_bytes(),
            (0..RECORD).map(|_| random()).collect(),
            (0..RECORD).map(|_| b" Aaa\x80"[random() as usize % 5]).collect(),
        ];
        let mut compressor = Compressor::new();
        for input in inputs {
            let mut out = Vec::new();
            compressor.compress(&input, &mut out);
            assert!(verify(&out, &input));
        }
    }
}
