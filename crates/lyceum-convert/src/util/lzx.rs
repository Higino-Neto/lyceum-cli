//! LZX, the compression of Microsoft's help files and of its Reader: what
//! fills the space between two resets of its state.
use crate::error::Error;
use rayon::prelude::*;
use std::ops::Range;

/// Bytes after which the packed stream starts at a word again.
const FRAME: usize = 0x8000;
const BAD: Error = Error::Damaged("the compressed text is damaged");

/// The stream: little-endian words, read from the highest bit.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    #[inline]
    fn fill(&mut self) {
        while self.count <= 48 {
            let word = match self.data.get(self.at..self.at + 2) {
                Some(w) => u16::from_le_bytes([w[0], w[1]]),
                None => self.data.get(self.at).map_or(0, |&b| b.into()),
            };
            self.at += 2;
            self.held |= u64::from(word) << (48 - self.count);
            self.count += 16;
        }
    }

    #[inline]
    fn take(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        self.fill();
        let value = (self.held >> (64 - count)) as u32;
        self.skip(count);
        value
    }

    #[inline]
    fn skip(&mut self, count: u32) {
        self.held <<= count;
        self.count -= count;
    }

    fn align(&mut self) {
        self.skip(self.count % 16);
    }

    /// Where the next unread word starts; what was read ahead is let go.
    fn position(&mut self) -> usize {
        let at = self.at - (self.count / 8) as usize;
        (self.held, self.count, self.at) = (0, 0, at);
        at
    }

    fn ended(&self) -> bool {
        self.at.saturating_sub((self.count / 8) as usize) > self.data.len() + 2
    }
}

const QUICK: u32 = 10;

/// A canonical Huffman code of up to 16 bits.
#[derive(Default)]
struct Code {
    /// By the next bits: the symbol and its length, zero if longer.
    quick: Vec<u16>,
    /// By length: the first code after those of that length, set to the left of 16 bits, and
    /// what to add to a code of that length for its place in `symbols`.
    ends: [u32; 17],
    places: [i32; 17],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Code, Error> {
        let mut counts = [0u32; 17];
        lengths.iter().for_each(|&l| counts[usize::from(l)] += 1);
        counts[0] = 0;
        let mut code = Code { quick: vec![0; 1 << QUICK], ..Code::default() };
        let (mut next, mut place) = (0u32, 0u32);
        let mut starts = [0u32; 17];
        for length in 1..=16 {
            code.places[length] = place as i32 - next as i32;
            starts[length] = place;
            next += counts[length];
            place += counts[length];
            code.ends[length] = next << (16 - length);
            if next > 1 << length {
                return Err(BAD);
            }
            next <<= 1;
        }
        code.symbols = vec![0; place as usize];
        for (symbol, &length) in lengths.iter().enumerate().filter(|l| *l.1 > 0) {
            let length = usize::from(length);
            let place = starts[length];
            starts[length] += 1;
            code.symbols[place as usize] = symbol as u16;
            if length as u32 <= QUICK {
                let bits = (place as i32 - code.places[length]) as usize;
                let spare = QUICK as usize - length;
                code.quick[bits << spare..(bits + 1) << spare].fill((symbol as u16) << 4 | length as u16);
            }
        }
        Ok(code)
    }

    #[inline]
    fn next(&self, bits: &mut Bits) -> Result<usize, Error> {
        bits.fill();
        let Some(&quick) = self.quick.get((bits.held >> (64 - QUICK)) as usize) else { return Err(BAD) };
        if quick != 0 {
            bits.skip(u32::from(quick & 15));
            return Ok(usize::from(quick >> 4));
        }
        let ahead = (bits.held >> 48) as u32;
        for length in 1..=16 {
            if ahead < self.ends[length] {
                let place = (ahead >> (16 - length)) as i32 + self.places[length];
                bits.skip(length as u32);
                return self.symbols.get(place as usize).map(|&s| s.into()).ok_or(BAD);
            }
        }
        Err(BAD)
    }
}

/// Lengths are written as what changed since the last block.
fn lengths(bits: &mut Bits, lengths: &mut [u8]) -> Result<(), Error> {
    let mut first = [0u8; 20];
    first.iter_mut().for_each(|l| *l = bits.take(4) as u8);
    let code = Code::new(&first)?;
    let changed = |old: u8, by: usize| ((usize::from(old) + 17 - by) % 17) as u8;
    let mut at = 0;
    while at < lengths.len() {
        let (run, value) = match code.next(bits)? {
            17 => (bits.take(4) as usize + 4, 0),
            18 => (bits.take(5) as usize + 20, 0),
            19 => {
                let run = bits.take(1) as usize + 4;
                let by = code.next(bits)?;
                if by > 16 {
                    return Err(BAD);
                }
                (run, changed(lengths[at], by))
            }
            by => (1, changed(lengths[at], by)),
        };
        let end = (at + run).min(lengths.len());
        lengths[at..end].fill(value);
        at = end;
    }
    Ok(())
}

/// Unpacks up to `size` bytes into `out`; on an error, `out` keeps what came before it.
pub fn unpack(data: &[u8], size: usize, window_bits: u32, out: &mut Vec<u8>) -> Result<(), Error> {
    let slots = match window_bits {
        15..=19 => window_bits as usize * 2,
        20 => 42,
        21 => 50,
        _ => return Err(Error::Damaged("the compressed text has an impossible window")),
    };
    let mut footers = [(0u32, 0u32); 50];
    let mut base = 0;
    for (slot, footer) in footers.iter_mut().enumerate() {
        *footer = (base, (slot as u32 / 2).saturating_sub(1).min(17));
        base += 1 << footer.1;
    }
    let start = out.len();
    let end = start + size;
    let mut bits = Bits { data, at: 0, held: 0, count: 0 };
    let calls = if bits.take(1) == 1 { bits.take(16) << 16 | bits.take(16) } else { 0 };
    let mut main_lengths = vec![0u8; 256 + 8 * slots];
    let mut long_lengths = [0u8; 249];
    let mut recent = [1usize; 3];
    let mut frame = (start + FRAME).min(end);
    let result = (|| {
        while out.len() < end {
            let kind = bits.take(3);
            let mut left = (bits.take(16) << 8 | bits.take(8)) as usize;
            if left == 0 || bits.ended() {
                return Err(BAD);
            }
            let odd = left % 2 == 1;
            let mut aligned = None;
            match kind {
                1 | 2 => {
                    if kind == 2 {
                        let mut all = [0u8; 8];
                        all.iter_mut().for_each(|l| *l = bits.take(3) as u8);
                        aligned = Some(Code::new(&all)?);
                    }
                    lengths(&mut bits, &mut main_lengths[..256])?;
                    lengths(&mut bits, &mut main_lengths[256..])?;
                    lengths(&mut bits, &mut long_lengths)?;
                }
                3 => {
                    // One to sixteen bits lead to the next word.
                    let spare = bits.count % 16;
                    bits.take(if spare == 0 { 16 } else { spare });
                    let mut at = bits.position();
                    for r in &mut recent {
                        let value = data.get(at..at + 4).ok_or(BAD)?;
                        *r = u32::from_le_bytes(value.try_into().unwrap_or_default()) as usize;
                        at += 4;
                    }
                    let length = left.min(end - out.len());
                    out.extend_from_slice(data.get(at..at + length).ok_or(BAD)?);
                    bits.at = at + length + usize::from(odd);
                    while frame < end && frame <= out.len() {
                        frame = (frame + FRAME).min(end);
                    }
                    continue;
                }
                _ => return Err(BAD),
            }
            let main = Code::new(&main_lengths)?;
            let long = Code::new(&long_lengths)?;
            while left > 0 && out.len() < end {
                let until = frame.min(out.len() + left);
                let before = out.len();
                while out.len() < until {
                    let symbol = main.next(&mut bits)?;
                    if symbol < 256 {
                        out.push(symbol as u8);
                        continue;
                    }
                    let mut length = (symbol & 7) + 2;
                    if length == 9 {
                        length += long.next(&mut bits)?;
                    }
                    let slot = (symbol - 256) >> 3;
                    if slot < 3 {
                        recent.swap(0, slot);
                    } else {
                        let (base, extra) = footers[slot];
                        let more = match &aligned {
                            Some(code) if extra >= 3 => {
                                (bits.take(extra - 3) << 3) + code.next(&mut bits)? as u32
                            }
                            _ => bits.take(extra),
                        };
                        recent = [(base + more - 2) as usize, recent[0], recent[1]];
                    }
                    let distance = recent[0];
                    let room = until - out.len();
                    // The packer filled the last frame up; what is past the end is not wanted.
                    if distance == 0 || distance > out.len() - start || length > room && until < end {
                        return Err(BAD);
                    }
                    length = length.min(room);
                    let from = out.len() - distance;
                    if distance >= length {
                        out.extend_from_within(from..from + length);
                    } else {
                        for i in from..from + length {
                            out.push(out[i]);
                        }
                    }
                }
                left -= out.len() - before;
                if bits.ended() {
                    return Err(BAD);
                }
                if out.len() == frame {
                    bits.align();
                    frame = (frame + FRAME).min(end);
                }
            }
        }
        Ok(())
    })();
    if calls != 0 {
        restore_calls(&mut out[start..], calls as i32);
    }
    result
}

/// Programs pack better with the targets of their calls made absolute; the
/// packer does it to any data when told to.
fn restore_calls(out: &mut [u8], size: i32) {
    for (number, frame) in out.chunks_mut(FRAME).enumerate().take(32768) {
        let mut at = 0;
        while at + 10 < frame.len() {
            if frame[at] != 0xe8 {
                at += 1;
                continue;
            }
            let here = (number * FRAME + at) as i32;
            let field = &mut frame[at + 1..at + 5];
            let target = i32::from_le_bytes([field[0], field[1], field[2], field[3]]);
            if target >= -here && target < size {
                let back = if target >= 0 { target - here } else { target + size };
                field.copy_from_slice(&back.to_le_bytes());
            }
            at += 5;
        }
    }
}

/// The packed files of help or of a book of Microsoft Reader. The packer
/// starts afresh every so often, and a table says where: each stretch is
/// unpacked by itself. Also tells what was too damaged.
pub fn stretches(packed: &[u8], control: &[u8], table: &[u8]) -> Option<(Vec<u8>, Vec<Range<usize>>)> {
    const LARGEST: usize = 2 << 30;
    let number = |data: &[u8], at: usize| {
        Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
    };
    if control.get(4..8) != Some(b"LZXC") {
        return None;
    }
    // Later versions count in frames.
    let unit = if number(control, 8)? >= 2 { FRAME } else { 1 };
    let window = number(control, 16)?.saturating_mul(unit);
    let frames = (number(control, 12)?.saturating_mul(unit) / FRAME).max(1);
    let size = number(table, 16).filter(|&s| s <= LARGEST && number(table, 20) == Some(0))?;
    let (count, start) = (number(table, 4)?, number(table, 12)?);
    let offsets: Vec<usize> = (0..count.min(table.len() / 8))
        .map_while(|i| number(table, start.checked_add(i * 8)?))
        .map(|o| o.min(packed.len()))
        .collect();
    if !window.is_power_of_two() || offsets.len() < size.div_ceil(FRAME) {
        return None;
    }
    let bits = window.trailing_zeros();
    let done: Vec<(Vec<u8>, usize)> = (0..size.div_ceil(frames * FRAME))
        .into_par_iter()
        .map(|i| {
            let from = offsets[i * frames];
            let to = offsets.get((i + 1) * frames).map_or(packed.len(), |&o| o.max(from));
            let length = (frames * FRAME).min(size - i * frames * FRAME);
            let mut out = Vec::with_capacity(length);
            let _ = unpack(&packed[from..to], length, bits, &mut out);
            let good = out.len();
            out.resize(length, b' ');
            (out, good)
        })
        .collect();
    let (mut unpacked, mut lost) = (Vec::with_capacity(size), Vec::new());
    for (stretch, good) in done {
        let start = unpacked.len();
        unpacked.extend_from_slice(&stretch);
        if good < stretch.len() {
            lost.push(start + good..unpacked.len());
        }
    }
    Some((unpacked, lost))
}

#[cfg(test)]
mod tests {
    use super::unpack;

    #[test]
    fn unpacks_a_plain_block() {
        let data =
            [0, 0x30, 0x30, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, b'a', b'b', b'c', 0, 0, 0x30, 0x10, 0];
        let mut out = Vec::new();
        assert!(unpack(&data[..20], 3, 16, &mut out).is_ok());
        assert_eq!(out, b"abc");
        assert!(unpack(&data[..18], 3, 16, &mut out).is_err());
        for end in 0..data.len() {
            let _ = unpack(&data[..end], 40000, 16, &mut Vec::new());
        }
    }
}
