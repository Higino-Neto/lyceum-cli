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
