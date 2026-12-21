//! The indexes of a Kindle book (INDX records, their TAGX table and the
//! CNCX records of their strings).
use super::header::{u16_at, u32_at, Database};
use rustc_hash::FxHashMap;

pub(super) struct Entry {
    pub label: String,
    pub tags: FxHashMap<u8, Vec<usize>>,
}

impl Entry {
    pub fn tag(&self, tag: u8, at: usize) -> Option<usize> {
        self.tags.get(&tag)?.get(at).copied()
    }
}

pub(super) struct Index<'a> {
    pub entries: Vec<Entry>,
    strings: Vec<&'a [u8]>,
}

/// A variable-width number, high bits first, the last byte flagged.
fn number(data: &[u8], at: &mut usize) -> Option<usize> {
    let mut value = 0usize;
    for _ in 0..5 {
        let byte = *data.get(*at)?;
        *at += 1;
        value = value << 7 | (byte & 0x7f) as usize;
        if byte & 0x80 != 0 {
            return Some(value);
        }
    }
    None
}

impl<'a> Index<'a> {
    /// The index whose first record is `at`; empty when it is unreadable.
    pub fn read(db: &Database<'a>, at: usize) -> Index<'a> {
        Self::try_read(db, at).unwrap_or(Index { entries: Vec::new(), strings: Vec::new() })
    }

    fn try_read(db: &Database<'a>, at: usize) -> Option<Index<'a>> {
        let first = db.record(at);
        if first.get(..4) != Some(b"INDX") {
            return None;
        }
        let (count, string_records) = (u32_at(first, 24)?, u32_at(first, 52).unwrap_or(0));
        let tagx = u32_at(first, 180)?;
        if first.get(tagx..tagx + 4) != Some(b"TAGX") {
            return None;
        }
        let control_bytes = u32_at(first, tagx + 8)?;
        let tags: &[[u8; 4]] = first.get(tagx + 12..tagx + u32_at(first, tagx + 4)?)?.as_chunks::<4>().0;
        let mut entries = Vec::new();
        for record in (at + 1..=at + count.min(4096)).map(|i| db.record(i)) {
            if record.get(..4) != Some(b"INDX") {
                continue;
            }
            let table = u32_at(record, 20)?;
            for i in 0..u32_at(record, 24)? {
                let start = u16_at(record, table + 4 + 2 * i)?;
                let length = *record.get(start)? as usize;
                let label = String::from_utf8_lossy(record.get(start + 1..start + 1 + length)?).into_owned();
                let mut controls = start + 1 + length;
                let mut p = controls + control_bytes;
                let mut values: FxHashMap<u8, Vec<usize>> = FxHashMap::default();
                // How many values each tag has, read before the values.
                let mut plan = Vec::new();
                for tag in tags {
                    if tag[3] == 1 {
                        controls += 1;
                        continue;
                    }
                    let (id, per, mask) = (tag[0], tag[1] as usize, tag[2]);
                    let control = *record.get(controls)?;
                    let mut value = (control & mask) as usize;
                    if value == 0 {
                        continue;
                    }
                    if value == mask as usize && mask.count_ones() > 1 {
                        // All bits set: the byte count follows.
                        plan.push((id, None, number(record, &mut p)?, per));
                        continue;
                    }
                    value >>= mask.trailing_zeros();
                    plan.push((id, Some(value * per), 0, per));
                }
                for (id, count, bytes, _per) in plan {
                    let list = values.entry(id).or_default();
                    match count {
                        Some(count) => {
                            for _ in 0..count {
                                list.push(number(record, &mut p)?);
                            }
                        }
                        None => {
                            let end = p + bytes;
                            while p < end {
                                list.push(number(record, &mut p)?);
                            }
                        }
                    }
                }
                entries.push(Entry { label, tags: values });
            }
        }
        let strings = (at + count + 1..at + count + 1 + string_records).map(|i| db.record(i)).collect();
        Some(Index { entries, strings })
    }

    /// A string of the CNCX records, by its offset.
    pub fn string(&self, offset: usize) -> Option<String> {
        let record = self.strings.get(offset >> 16)?;
        let mut at = offset & 0xffff;
        let length = number(record, &mut at)?;
        Some(String::from_utf8_lossy(record.get(at..at + length)?).into_owned())
    }
}
