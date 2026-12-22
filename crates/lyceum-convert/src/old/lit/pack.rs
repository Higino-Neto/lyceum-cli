//! LZX in: finds what repeats and gives the shortest codes to what is most
//! common, in blocks as long as the packer goes without starting afresh.

/// Bytes after which the packed stream starts at a word again.
pub(super) const FRAME: usize = 0x8000;
/// Frames between two fresh starts.
pub(super) const FRESH: usize = 4;
/// Slots of distances for a window of 128 KB.
const SLOTS: usize = 34;
const LONGEST: usize = 257;
const LEAST: usize = 3;
const HASH: usize = 1 << 15;
/// How many places with the same start are looked at.
const TRIES: usize = 48;

/// Bits into words of 16, the lowest byte of each first.
#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        self.held = self.held << count | u64::from(value);
        self.count += count;
        while self.count >= 16 {
            self.count -= 16;
            let word = (self.held >> self.count) as u16;
            self.out.extend_from_slice(&word.to_le_bytes());
        }
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.put(0, 16 - self.count);
        }
    }
}

/// Lengths of the codes for how often each symbol comes, none over `most`.
fn lengths(counts: &[u32], most: u8) -> Vec<u8> {
    let mut lengths = vec![0; counts.len()];
    let mut weights: Vec<u64> = counts.iter().map(|c| (*c).into()).collect();
    // A code needs two symbols at least.
    let mut spare = 0;
    while weights.iter().filter(|w| **w > 0).count() < 2 {
        if weights[spare] == 0 {
            weights[spare] = 1;
        }
        spare += 1;
    }
    loop {
        // Joins the two lightest again and again; each node knows its parent.
        let mut leaves: Vec<(u64, usize)> =
            weights.iter().enumerate().filter(|w| *w.1 > 0).map(|(n, w)| (*w, n)).collect();
        leaves.sort_unstable();
        let count = leaves.len();
        let mut nodes: Vec<u64> = leaves.iter().map(|l| l.0).collect();
        let mut parents = vec![0usize; 2 * count - 1];
        let (mut leaf, mut joined) = (0, count);
        for next in count..2 * count - 1 {
            let mut sum = 0;
            for _ in 0..2 {
                let take = if joined >= next || leaf < count && nodes[leaf] <= nodes[joined] {
                    leaf += 1;
                    leaf - 1
                } else {
                    joined += 1;
                    joined - 1
                };
                sum += nodes[take];
                parents[take] = next;
            }
            nodes.push(sum);
        }
        let mut depths = vec![0u32; 2 * count - 1];
        for node in (0..2 * count - 2).rev() {
            depths[node] = depths[parents[node]] + 1;
        }
        if depths[..count].iter().all(|d| *d <= most.into()) {
            leaves.iter().zip(&depths).for_each(|(leaf, depth)| lengths[leaf.1] = *depth as u8);
            return lengths;
        }
        // Too long: weights nearer to each other give shorter codes.
        weights.iter_mut().filter(|w| **w > 0).for_each(|w| *w = *w / 2 + 1);
    }
}

/// The code of each symbol, from the lengths.
fn codes(lengths: &[u8]) -> Vec<u32> {
    let mut next = 0;
    let mut codes = vec![0; lengths.len()];
    for length in 1..=16 {
        for (symbol, _) in lengths.iter().enumerate().filter(|l| *l.1 == length) {
            codes[symbol] = next;
            next += 1;
        }
        next <<= 1;
    }
    codes
}

/// Writes lengths, as changes from none.
fn describe(bits: &mut Bits, lengths_now: &[u8]) {
    let mut marks: Vec<(usize, u32, u32)> = Vec::new();
    let mut at = 0;
    while at < lengths_now.len() {
        let run = lengths_now[at..].iter().take_while(|l| **l == lengths_now[at]).count();
        if lengths_now[at] == 0 && run >= 4 {
            let (mark, base, extra) = if run >= 20 { (18, 20, 5) } else { (17, 4, 4) };
            let take = run.min(base + (1 << extra) - 1);
            marks.push((mark, (take - base) as u32, extra));
            at += take;
        } else {
            marks.push(((17 - usize::from(lengths_now[at])) % 17, 0, 0));
            at += 1;
        }
    }
    let mut counts = [0; 20];
    marks.iter().for_each(|m| counts[m.0] += 1);
    let own = lengths(&counts, 15);
    let codes = codes(&own);
    own.iter().for_each(|l| bits.put((*l).into(), 4));
    for (mark, value, extra) in marks {
        bits.put(codes[mark], own[mark].into());
        bits.put(value, extra);
    }
}

/// A byte, or a stretch that came before.
struct Step {
    symbol: u16,
    /// Number of the longer lengths, if it is one.
    long: Option<u8>,
    more: u32,
    extra: u8,
    length: u16,
}

/// What repeats in the text, never over the end of a frame.
fn steps(text: &[u8]) -> Vec<Step> {
    let mut bases = [(0u32, 0u32); SLOTS + 1];
    let mut base = 0;
    for (slot, entry) in bases.iter_mut().enumerate() {
        *entry = (base, (slot as u32 / 2).saturating_sub(1));
        base += 1 << entry.1;
    }
    let key = |at: usize| {
        let word = u32::from(text[at]) << 16 | u32::from(text[at + 1]) << 8 | u32::from(text[at + 2]);
        (word.wrapping_mul(0x9e37_79b1) >> 17) as usize
    };
    let mut heads = vec![u32::MAX; HASH];
    let mut before = vec![u32::MAX; text.len()];
    let alike = |a: usize, b: usize, most: usize| {
        text[a..a + most].iter().zip(&text[b..b + most]).take_while(|(x, y)| x == y).count()
    };
    let mut recent = [1usize; 3];
    let mut out = Vec::with_capacity(text.len() / 3);
    let mut at = 0;
    let best = |at: usize, heads: &[u32], before: &[u32], recent: &[usize; 3]| -> (usize, usize) {
        let most = LONGEST.min(text.len() - at).min(FRAME - at % FRAME);
        let mut best = (0, 0);
        if most < LEAST {
            return best;
        }
        // The last distances cost next to nothing.
        for &distance in recent.iter().filter(|d| **d <= at) {
            let length = alike(at - distance, at, most);
            if length >= LEAST && length > best.0 {
                best = (length, distance);
            }
        }
        let mut place = heads[key(at)];
        for _ in 0..TRIES {
            let from = place as usize;
            if place == u32::MAX || best.0 == most {
                break;
            }
            let length = alike(from, at, most);
            // Three letters from far away take more than they save.
            let near = length > 3 || at - from < 4096;
            if near && length > best.0 + usize::from(recent.contains(&best.1)) {
                best = (length, at - from);
            }
            place = before[from];
        }
        if best.0 < LEAST {
            (0, 0)
        } else {
            best
        }
    };
    while at < text.len() {
        let add = |at: usize, heads: &mut [u32], before: &mut [u32]| {
            if at + LEAST <= text.len() {
                let key = key(at);
                before[at] = heads[key];
                heads[key] = at as u32;
            }
        };
        let mut found = best(at, &heads, &before, &recent);
        add(at, &mut heads, &mut before);
        // A better one may start at the next byte.
        if found.0 > 0 && found.0 < 32 && at + 1 < text.len() {
            let next = best(at + 1, &heads, &before, &recent);
            if next.0 > found.0 + 1 {
                found = (0, 0);
            }
        }
        let (length, distance) = found;
        if length == 0 {
            out.push(Step { symbol: text[at].into(), long: None, more: 0, extra: 0, length: 1 });
            at += 1;
            continue;
        }
        let (slot, more, extra) = match recent.iter().position(|r| *r == distance) {
            Some(known) => {
                recent.swap(0, known);
                (known, 0, 0)
            }
            None => {
                recent = [distance, recent[0], recent[1]];
                let value = distance as u32 + 2;
                let slot = bases.partition_point(|b| b.0 <= value) - 1;
                (slot, value - bases[slot].0, bases[slot].1)
            }
        };
        let short = (length - 2).min(7);
        out.push(Step {
            symbol: (256 + 8 * slot + short) as u16,
            long: (short == 7).then(|| (length - 9) as u8),
            more,
            extra: extra as u8,
            length: length as u16,
        });
        for passed in at + 1..at + length {
            add(passed, &mut heads, &mut before);
        }
        at += length;
    }
    out
}

/// One stretch between fresh starts, and where each of its frames begins.
fn stretch(text: &[u8]) -> (Vec<u8>, Vec<usize>) {
    let steps = steps(text);
    let mut main = vec![0u32; 256 + 8 * SLOTS];
    let mut long = vec![0u32; 249];
    for step in &steps {
        main[usize::from(step.symbol)] += 1;
        step.long.iter().for_each(|l| long[usize::from(*l)] += 1);
    }
    let main = lengths(&main, 16);
    // With no long stretch at all there are no codes for them.
    let long = if long.iter().any(|c| *c > 0) { lengths(&long, 16) } else { vec![0; 249] };
    let (main_codes, long_codes) = (codes(&main), codes(&long));
    let mut bits = Bits::default();
    // No targets of calls were changed; then a block as it is, and its size.
    bits.put(0, 1);
    bits.put(1, 3);
    bits.put(text.len() as u32 >> 8, 16);
    bits.put(text.len() as u32 & 255, 8);
    describe(&mut bits, &main[..256]);
    describe(&mut bits, &main[256..]);
    describe(&mut bits, &long);
    let (mut done, mut starts) = (0, vec![0]);
    for step in &steps {
        let symbol = usize::from(step.symbol);
        bits.put(main_codes[symbol], main[symbol].into());
        if let Some(l) = step.long {
            bits.put(long_codes[usize::from(l)], long[usize::from(l)].into());
        }
        bits.put(step.more, step.extra.into());
        done += usize::from(step.length);
        if done % FRAME == 0 && done < text.len() {
            bits.align();
            starts.push(bits.out.len());
        }
    }
    bits.align();
    (bits.out, starts)
}

/// The text packed, and where each frame begins in it.
pub(super) fn pack(text: &[u8]) -> (Vec<u8>, Vec<usize>) {
    use rayon::prelude::*;
    let done: Vec<_> = text.par_chunks(FRESH * FRAME).map(stretch).collect();
    let (mut out, mut starts) = (Vec::new(), Vec::new());
    for (data, own) in done {
        starts.extend(own.iter().map(|s| s + out.len()));
        out.extend(data);
    }
    (out, starts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::lzx;

    #[test]
    fn unpacks_to_the_same() {
        let mut state = 7u32;
        let mut noise = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        let words = b"the quick brown fox jumps over the lazy dog, and then ";
        let mixed: Vec<u8> = (0..300_000)
            .map(|n| if n % 700 < 500 { words[(n / 3 + n % 7) % words.len()] } else { noise() })
            .collect();
        for text in [&b"a"[..], b"ab", b"aaaaaaaaaaaaaaaaaaaaaaaaa", &[0; 70_000], &mixed, &mixed[..FRAME]] {
            let (packed, starts) = pack(text);
            assert_eq!(starts.len(), text.len().div_ceil(FRAME));
            let mut out = Vec::new();
            for (n, piece) in text.chunks(FRESH * FRAME).enumerate() {
                let end = starts.get((n + 1) * FRESH).copied().unwrap_or(packed.len());
                lzx::unpack(&packed[starts[n * FRESH]..end], piece.len(), 17, &mut out).unwrap();
            }
            assert!(out == text);
        }
    }
}
