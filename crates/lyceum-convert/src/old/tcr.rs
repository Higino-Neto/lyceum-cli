//! TCR, of the Psion: a text whose every byte stands for up to 255 others.
use crate::error::Error;

pub(super) const MAGIC: &[u8] = b"!!8-Bit!!";

pub(super) fn unpack(data: &[u8]) -> Result<Vec<u8>, Error> {
    let short = Error::Damaged("the table of this TCR file is cut short");
    let mut rest = &data[MAGIC.len()..];
    let mut table: Vec<&[u8]> = Vec::with_capacity(256);
    for _ in 0..256 {
        let (&length, after) = rest.split_first().ok_or(short.clone())?;
        let (entry, after) = after.split_at_checked(length.into()).ok_or(short.clone())?;
        table.push(entry);
        rest = after;
    }
    let mut out = Vec::with_capacity(rest.len() * 3);
    rest.iter().for_each(|b| out.extend_from_slice(table[usize::from(*b)]));
    Ok(out)
}

/// Packs a text: again and again, the two codes that stand together most
/// become one, until no code is free.
pub(super) fn pack(text: &[u8]) -> Vec<u8> {
    const NONE: u16 = u16::MAX;
    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    let mut codes: Vec<u8> = text.to_vec();
    loop {
        // A code is free when nothing in the text uses it.
        let mut used = [0usize; 256];
        codes.iter().for_each(|c| used[usize::from(*c)] += 1);
        let free: Vec<u8> = (0..=255u8).filter(|c| used[usize::from(*c)] == 0).collect();
        if free.is_empty() {
            break;
        }
        let mut pairs = vec![0u32; 1 << 16];
        let mut before = NONE;
        for &code in &codes {
            // Three alike hold only one pair of them.
            if before == NONE {
                before = code.into();
                continue;
            }
            let pair = usize::from(before) << 8 | usize::from(code);
            pairs[pair] += 1;
            before = if before == u16::from(code) { NONE } else { code.into() };
        }
        let mut best: Vec<usize> = (0..pairs.len()).filter(|p| pairs[*p] > 3).collect();
        best.sort_unstable_by_key(|p| (std::cmp::Reverse(pairs[*p]), *p));
        // Several pairs at once, as long as they share no code.
        let mut taken = [false; 256];
        let mut joined = vec![None; 1 << 16];
        let mut count = 0;
        for pair in best {
            let (a, b) = (pair >> 8, pair & 255);
            if count == free.len().min(8) {
                break;
            }
            let length = table[a].len() + table[b].len();
            if taken[a] || taken[b] || length > 255 {
                continue;
            }
            (taken[a], taken[b]) = (true, true);
            let entry = [&table[a][..], &table[b][..]].concat();
            let code = free[count];
            joined[pair] = Some(code);
            table[usize::from(code)] = entry;
            count += 1;
        }
        if count == 0 {
            break;
        }
        let mut out = Vec::with_capacity(codes.len());
        let mut at = 0;
        while at < codes.len() {
            let pair = codes.get(at + 1).map(|b| usize::from(codes[at]) << 8 | usize::from(*b));
            match pair.and_then(|p| joined[p]) {
                Some(code) => {
                    out.push(code);
                    at += 2;
                }
                None => {
                    out.push(codes[at]);
                    at += 1;
                }
            }
        }
        codes = out;
    }
    let mut out = MAGIC.to_vec();
    for entry in &table {
        out.push(entry.len() as u8);
        out.extend_from_slice(entry);
    }
    out.extend(codes);
    out
}
