//! The container of old Office files: a small disk in a file, with chains
//! of sectors, and of smaller sectors for what is short.
pub(crate) const MAGIC: &[u8] = &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
/// Sectors past this are marks, not places.
const LAST: u32 = 0xffff_fffa;

pub(super) fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

pub(super) fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn numbers(data: &[u8]) -> impl Iterator<Item = u32> + '_ {
    data.as_chunks().0.iter().map(|n| u32::from_le_bytes(*n))
}

pub(crate) struct Compound<'d> {
    data: &'d [u8],
    /// Sector size as a power of two.
    shift: u32,
    small_shift: u32,
    /// Streams shorter than this are in small sectors.
    cutoff: usize,
    next: Vec<u32>,
    next_small: Vec<u32>,
    small: Vec<u8>,
    /// Name, first sector and length of what lies at the top.
    files: Vec<(String, u32, usize)>,
}

/// The pieces of a chain, one after the other.
fn chain<'a>(next: &[u32], first: u32, sector: impl Fn(u32) -> Option<&'a [u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = first;
    // A chain that turns back on itself ends too.
    for _ in 0..next.len() {
        let Some(piece) = Some(at).filter(|a| *a < LAST).and_then(&sector) else { break };
        out.extend_from_slice(piece);
        at = next.get(at as usize).copied().unwrap_or(u32::MAX);
    }
    out
}

/// A sector of a file; the last may be cut short.
fn sector(data: &[u8], n: u32, shift: u32, skip: usize) -> Option<&[u8]> {
    let start = (n as usize + skip) << shift;
    data.get(start..data.len().min(start + (1 << shift))).filter(|s| !s.is_empty())
}

impl<'d> Compound<'d> {
    pub fn open(data: &'d [u8]) -> Option<Self> {
        let shift = u32::from(u16_at(data, 30)?);
        let small_shift = u32::from(u16_at(data, 32)?);
        if !data.starts_with(MAGIC) || !(7..=16).contains(&shift) || !(4..=shift).contains(&small_shift) {
            return None;
        }
        let at = |n: u32| sector(data, n, shift, 1);
        // Where the table of chains is: a list that goes on in sectors.
        let mut tables: Vec<u32> = numbers(data.get(76..512)?).collect();
        let mut more = u32_at(data, 68)?;
        for _ in 0..data.len() >> shift {
            let Some(piece) = Some(more).filter(|m| *m < LAST).and_then(at) else { break };
            let (last, list) = piece.split_last_chunk::<4>().map(|(l, n)| (n, l))?;
            tables.extend(numbers(list));
            more = u32::from_le_bytes(*last);
        }
        let tables = tables.into_iter().filter(|t| *t < LAST).take(1 + (data.len() >> shift));
        let next: Vec<u32> = tables.filter_map(at).flat_map(numbers).collect();
        let mut file = Compound {
            data,
            shift,
            small_shift,
            cutoff: u32_at(data, 56)? as usize,
            next_small: numbers(&chain(&next, u32_at(data, 60)?, at)).collect(),
            small: Vec::new(),
            files: Vec::new(),
            next,
        };
        let folder = file.chain(u32_at(data, 48)?);
        let entries = folder.as_chunks::<128>().0;
        let root = entries.first()?;
        file.small = file.chain(u32_at(root, 116)?);
        // A tree of names; only the top matters.
        let mut open = vec![u32_at(root, 76)?];
        while let Some(entry) = open.pop().and_then(|n| entries.get(n as usize)) {
            if file.files.len() > entries.len() {
                break;
            }
            let length = usize::from(u16_at(entry, 64)?).clamp(2, 64) - 2;
            let name: Vec<u16> =
                entry[..length].as_chunks().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let size = u32_at(entry, 120)? as usize;
            file.files.push((String::from_utf16_lossy(&name), u32_at(entry, 116)?, size));
            for side in [68, 72] {
                open.extend(u32_at(entry, side).filter(|n| (*n as usize) < entries.len()));
            }
        }
        Some(file)
    }

    fn chain(&self, first: u32) -> Vec<u8> {
        chain(&self.next, first, |n| sector(self.data, n, self.shift, 1))
    }

    pub fn holds(&self, name: &str) -> bool {
        self.files.iter().any(|f| f.0.eq_ignore_ascii_case(name))
    }

    pub fn stream(&self, name: &str) -> Option<Vec<u8>> {
        let (_, first, size) = self.files.iter().find(|f| f.0.eq_ignore_ascii_case(name))?;
        let mut data = if *size < self.cutoff {
            chain(&self.next_small, *first, |n| sector(&self.small, n, self.small_shift, 0))
        } else {
            self.chain(*first)
        };
        data.truncate(*size);
        Some(data)
    }
}
