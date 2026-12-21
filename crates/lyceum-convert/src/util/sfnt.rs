//! Web fonts back to the fonts they wrap. WOFF compresses each table;
//! WOFF2 compresses them all at once and stores outlines and metrics in a
//! form of its own, rebuilt here as TrueType wants them.
use std::borrow::Cow;
use std::io::Read;

/// No font in a book needs more; larger is an attack.
const LARGEST: usize = 64 * 1024 * 1024;

/// The font inside, as TrueType or OpenType; `None` when the data is not a
/// font or is damaged.
pub(crate) fn unpack(data: &[u8]) -> Option<Cow<'_, [u8]>> {
    match data.get(..4)? {
        b"wOFF" => unpack_woff(data).map(Cow::Owned),
        b"wOF2" => unpack_woff2(data).map(Cow::Owned),
        b"OTTO" | b"\0\x01\0\0" | b"true" => Some(Cow::Borrowed(data)),
        _ => None,
    }
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn checksum(table: &[u8]) -> u32 {
    let mut sum = 0u32;
    let mut words = table.chunks(4);
    for word in &mut words {
        let mut padded = [0u8; 4];
        padded[..word.len()].copy_from_slice(word);
        sum = sum.wrapping_add(u32::from_be_bytes(padded));
    }
    sum
}

/// A font file from its tables, sorted as the format asks, with the sums
/// readers may check.
fn assemble(flavor: [u8; 4], mut tables: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let count = tables.len() as u16;
    let power = count.max(1).ilog2();
    let range = 16u16 << power;
    let mut out = flavor.to_vec();
    for value in [count, range, power as u16, (count * 16).wrapping_sub(range)] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    let head_at = tables.iter().position(|t| &t.0 == b"head");
    if let Some(head) = head_at {
        // Summed with this left out.
        if let Some(adjustment) = tables[head].1.get_mut(8..12) {
            adjustment.fill(0);
        }
    }
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum(data).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += data.len().next_multiple_of(4);
    }
    let mut head_offset = None;
    for (tag, data) in &tables {
        if tag == b"head" {
            head_offset = Some(out.len());
        }
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    if let Some(at) = head_offset {
        let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
        out[at + 8..at + 12].copy_from_slice(&adjustment.to_be_bytes());
    }
    out
}

fn unpack_woff(data: &[u8]) -> Option<Vec<u8>> {
    let count = short(data, 12)? as usize;
    let mut tables = Vec::with_capacity(count);
    let mut total = 0usize;
    for table in 0..count {
        let entry = 44 + 20 * table;
        let tag: [u8; 4] = data.get(entry..entry + 4)?.try_into().ok()?;
        let (start, packed, length) = (
            long(data, entry + 4)? as usize,
            long(data, entry + 8)? as usize,
            long(data, entry + 12)? as usize,
        );
        total = total.checked_add(length).filter(|t| *t <= LARGEST)?;
        let bytes = data.get(start..start.checked_add(packed)?)?;
        let mut table = Vec::with_capacity(length);
        if packed < length {
            flate2::read::ZlibDecoder::new(bytes).take(length as u64).read_to_end(&mut table).ok()?;
        } else {
            table.extend_from_slice(bytes);
        }
        if table.len() != length {
            return None;
        }
        tables.push((tag, table));
    }
    Some(assemble(data.get(4..8)?.try_into().ok()?, tables))
}

/// Tags WOFF2 names by number.
const KNOWN_TAGS: [&[u8; 4]; 63] = [
    b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"OS/2", b"post", b"cvt ", b"fpgm", b"glyf",
    b"loca", b"prep", b"CFF ", b"VORG", b"EBDT", b"EBLC", b"gasp", b"hdmx", b"kern", b"LTSH", b"PCLT",
    b"VDMX", b"vhea", b"vmtx", b"BASE", b"GDEF", b"GPOS", b"GSUB", b"EBSC", b"JSTF", b"MATH", b"CBDT",
    b"CBLC", b"COLR", b"CPAL", b"SVG ", b"sbix", b"acnt", b"avar", b"bdat", b"bloc", b"bsln", b"cvar",
    b"fdsc", b"feat", b"fmtx", b"fvar", b"gvar", b"hsty", b"just", b"lcar", b"mort", b"morx", b"opbd",
    b"prop", b"trak", b"Zapf", b"Silf", b"Glat", b"Gloc", b"Feat", b"Sill",
];

/// Reads WOFF2's numbers one after the other.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Cursor { data, at: 0 }
    }

    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(bytes)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.bytes(1)?[0])
    }

    fn short(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.bytes(2)?.try_into().ok()?))
    }

    fn signed(&mut self) -> Option<i16> {
        Some(self.short()? as i16)
    }

    fn long(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.bytes(4)?.try_into().ok()?))
    }

    /// Seven bits a byte, at most five bytes, no leading zeros.
    fn base128(&mut self) -> Option<u32> {
        let mut value = 0u32;
        for i in 0..5 {
            let byte = self.byte()?;
            if i == 0 && byte == 0x80 {
                return None;
            }
            if value & 0xFE00_0000 != 0 {
                return None;
            }
            value = (value << 7) | u32::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn u255(&mut self) -> Option<u16> {
        Some(match self.byte()? {
            253 => self.short()?,
            254 => u16::from(self.byte()?) + 506,
            255 => u16::from(self.byte()?) + 253,
            small => u16::from(small),
        })
    }
}

struct Entry {
    tag: [u8; 4],
    original: usize,
    /// Its length in the compressed stream.
    stored: usize,
    transformed: bool,
}

fn unpack_woff2(data: &[u8]) -> Option<Vec<u8>> {
    let flavor: [u8; 4] = data.get(4..8)?.try_into().ok()?;
    if &flavor == b"ttcf" {
        // Collections hold several fonts; books do not use them.
        return None;
    }
    let count = short(data, 12)? as usize;
    let packed_size = long(data, 20)? as usize;
    let mut cursor = Cursor { data, at: 48 };
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let flags = cursor.byte()?;
        let tag: [u8; 4] = match flags & 0x3F {
            63 => cursor.bytes(4)?.try_into().ok()?,
            known => *KNOWN_TAGS[known as usize],
        };
        let version = flags >> 6;
        let original = cursor.base128()? as usize;
        let glyph_data = &tag == b"glyf" || &tag == b"loca";
        let transformed = if glyph_data { version != 3 } else { version != 0 };
        let stored = if transformed { cursor.base128()? as usize } else { original };
        entries.push(Entry { tag, original, stored, transformed });
    }
    let total: usize = entries.iter().map(|e| e.stored).try_fold(0usize, |sum, s| sum.checked_add(s))?;
    if total > LARGEST {
        return None;
    }
    let packed = data.get(cursor.at..cursor.at.checked_add(packed_size)?)?;
    let mut stream = Vec::with_capacity(total);
    brotli_decompressor::Decompressor::new(packed, 4096).take(total as u64).read_to_end(&mut stream).ok()?;
    if stream.len() != total {
        return None;
    }

    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(count);
    let mut at = 0;
    let mut glyf_transformed = None;
    let mut hmtx_transformed = None;
    for entry in &entries {
        let bytes = &stream[at..at + entry.stored];
        at += entry.stored;
        match (&entry.tag, entry.transformed) {
            (b"glyf", true) => glyf_transformed = Some(bytes),
            (b"loca", true) => {}
            (b"hmtx", true) => hmtx_transformed = Some(bytes),
            _ => {
                if bytes.len() != entry.original {
                    return None;
                }
                tables.push((entry.tag, bytes.to_vec()));
            }
        }
    }
    let mut x_mins = Vec::new();
    if let Some(transformed) = glyf_transformed {
        let (glyf, loca, mins) = rebuild_glyf(transformed)?;
        x_mins = mins;
        // Offsets now come long: the font must say so.
        let head = tables.iter_mut().find(|t| &t.0 == b"head")?;
        head.1.get_mut(50..52)?.copy_from_slice(&1u16.to_be_bytes());
        tables.push((*b"glyf", glyf));
        tables.push((*b"loca", loca));
    }
    if let Some(transformed) = hmtx_transformed {
        let table = |tag: &[u8; 4]| tables.iter().find(|t| &t.0 == tag).map(|t| t.1.as_slice());
        let metrics = short(table(b"hhea")?, 34)? as usize;
        let glyphs = short(table(b"maxp")?, 4)? as usize;
        let hmtx = rebuild_hmtx(transformed, metrics, glyphs, &x_mins)?;
        tables.push((*b"hmtx", hmtx));
    }
    Some(assemble(flavor, tables))
}

const ON_CURVE: u8 = 0x01;
const X_SHORT: u8 = 0x02;
const Y_SHORT: u8 = 0x04;
const X_SAME_OR_POSITIVE: u8 = 0x10;
const Y_SAME_OR_POSITIVE: u8 = 0x20;
const OVERLAP_SIMPLE: u8 = 0x40;

/// The outlines and their offsets, with each glyph's smallest x for the
/// metrics.
// Glyph numbers index several streams and maps at once.
#[allow(clippy::needless_range_loop)]
fn rebuild_glyf(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<i16>)> {
    let mut header = Cursor::new(data);
    header.short()?;
    let options = header.short()?;
    let glyphs = header.short()? as usize;
    header.short()?; // the offsets' size; they are written long
    let mut sizes = [0usize; 7];
    for size in &mut sizes {
        *size = header.long()? as usize;
    }
    let mut streams = Vec::with_capacity(7);
    let mut at = header.at;
    for size in sizes {
        streams.push(data.get(at..at.checked_add(size)?)?);
        at += size;
    }
    let overlaps = if options & 1 != 0 { data.get(at..at + glyphs.div_ceil(8))? } else { &[] };
    let [contours, points, flags, glyph, composite, bbox, instructions] = streams.try_into().ok()?;
    let (mut contours, mut points, mut flags, mut glyph, mut composite, mut instructions) = (
        Cursor::new(contours),
        Cursor::new(points),
        Cursor::new(flags),
        Cursor::new(glyph),
        Cursor::new(composite),
        Cursor::new(instructions),
    );
    let bitmap_size = 4 * glyphs.div_ceil(32);
    let bitmap = bbox.get(..bitmap_size)?;
    let mut boxes = Cursor { data: bbox, at: bitmap_size };
    let has_box = |g: usize| bitmap[g >> 3] & (0x80 >> (g & 7)) != 0;

    let mut glyf = Vec::with_capacity(data.len() * 2);
    let mut loca = Vec::with_capacity(4 * (glyphs + 1));
    let mut x_mins = vec![0i16; glyphs];
    for g in 0..glyphs {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if glyf.len() > LARGEST {
            return None;
        }
        let count = contours.signed()?;
        if count == 0 {
            if has_box(g) {
                return None;
            }
            continue;
        }
        if count < 0 {
            // Components: copied as they are, with the box and instructions.
            if !has_box(g) {
                return None;
            }
            let start = composite.at;
            let mut instructed = false;
            loop {
                let flag = composite.short()?;
                instructed |= flag & 0x0100 != 0;
                let mut size = 2 + if flag & 0x0001 != 0 { 4 } else { 2 };
                if flag & 0x0008 != 0 {
                    size += 2;
                } else if flag & 0x0040 != 0 {
                    size += 4;
                } else if flag & 0x0080 != 0 {
                    size += 8;
                }
                composite.bytes(size)?;
                if flag & 0x0020 == 0 {
                    break;
                }
            }
            let bounds = boxes.bytes(8)?;
            x_mins[g] = i16::from_be_bytes([bounds[0], bounds[1]]);
            glyf.extend_from_slice(&(-1i16).to_be_bytes());
            glyf.extend_from_slice(bounds);
            glyf.extend_from_slice(&composite.data[start..composite.at]);
            if instructed {
                let length = glyph.u255()?;
                glyf.extend_from_slice(&length.to_be_bytes());
                glyf.extend_from_slice(instructions.bytes(length as usize)?);
            }
            glyf.resize(glyf.len().next_multiple_of(4), 0);
            continue;
        }
        let mut ends = Vec::with_capacity(count as usize);
        let mut total = 0usize;
        for _ in 0..count {
            total += points.u255()? as usize;
            ends.push(u16::try_from(total.checked_sub(1)?).ok()?);
        }
        let point_flags = flags.bytes(total)?;
        let mut coordinates = Vec::with_capacity(total);
        let (mut x, mut y) = (0i32, 0i32);
        for &flag in point_flags {
            let on = flag & 0x80 == 0;
            let flag = flag & 0x7F;
            let sign = |f: u8, value: i32| if f & 1 != 0 { value } else { -value };
            let (dx, dy) = if flag < 10 {
                let b = i32::from(glyph.byte()?);
                (0, sign(flag, (i32::from(flag & 14) << 7) + b))
            } else if flag < 20 {
                let b = i32::from(glyph.byte()?);
                (sign(flag, (i32::from((flag - 10) & 14) << 7) + b), 0)
            } else if flag < 84 {
                let b0 = i32::from(flag - 20);
                let b1 = i32::from(glyph.byte()?);
                (
                    sign(flag, 1 + (b0 & 0x30) + (b1 >> 4)),
                    sign(flag >> 1, 1 + ((b0 & 0x0C) << 2) + (b1 & 0x0F)),
                )
            } else if flag < 120 {
                let b0 = i32::from(flag - 84);
                let bytes = glyph.bytes(2)?;
                (
                    sign(flag, 1 + ((b0 / 12) << 8) + i32::from(bytes[0])),
                    sign(flag >> 1, 1 + (((b0 % 12) >> 2) << 8) + i32::from(bytes[1])),
                )
            } else if flag < 124 {
                let bytes = glyph.bytes(3)?;
                let (b0, b1, b2) = (i32::from(bytes[0]), i32::from(bytes[1]), i32::from(bytes[2]));
                (sign(flag, (b0 << 4) + (b1 >> 4)), sign(flag >> 1, ((b1 & 0x0F) << 8) + b2))
            } else {
                let bytes = glyph.bytes(4)?;
                let word = |a: u8, b: u8| (i32::from(a) << 8) + i32::from(b);
                (sign(flag, word(bytes[0], bytes[1])), sign(flag >> 1, word(bytes[2], bytes[3])))
            };
            x += dx;
            y += dy;
            coordinates.push((x, y, on));
        }
        let code = glyph.u255()?;
        let code_bytes = instructions.bytes(code as usize)?;
        let bounds = if has_box(g) {
            let b = boxes.bytes(8)?;
            [0, 2, 4, 6].map(|i| i16::from_be_bytes([b[i], b[i + 1]]))
        } else {
            let xs = coordinates.iter().map(|c| c.0);
            let ys = coordinates.iter().map(|c| c.1);
            let clamp = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
            [
                clamp(xs.clone().min().unwrap_or(0)),
                clamp(ys.clone().min().unwrap_or(0)),
                clamp(xs.max().unwrap_or(0)),
                clamp(ys.max().unwrap_or(0)),
            ]
        };
        x_mins[g] = bounds[0];
        glyf.extend_from_slice(&count.to_be_bytes());
        for bound in bounds {
            glyf.extend_from_slice(&bound.to_be_bytes());
        }
        for end in ends {
            glyf.extend_from_slice(&end.to_be_bytes());
        }
        glyf.extend_from_slice(&code.to_be_bytes());
        glyf.extend_from_slice(code_bytes);
        // Flags, then the moves along x and y, each as short as it can be.
        let overlap = overlaps.get(g >> 3).is_some_and(|b| b & (0x80 >> (g & 7)) != 0);
        let (mut px, mut py) = (0i32, 0i32);
        let mut moves = Vec::with_capacity(total);
        for (i, &(x, y, on)) in coordinates.iter().enumerate() {
            let (dx, dy) = (x - px, y - py);
            (px, py) = (x, y);
            let mut flag = if on { ON_CURVE } else { 0 };
            if i == 0 && overlap {
                flag |= OVERLAP_SIMPLE;
            }
            if dx == 0 {
                flag |= X_SAME_OR_POSITIVE;
            } else if dx.abs() < 256 {
                flag |= X_SHORT | if dx > 0 { X_SAME_OR_POSITIVE } else { 0 };
            }
            if dy == 0 {
                flag |= Y_SAME_OR_POSITIVE;
            } else if dy.abs() < 256 {
                flag |= Y_SHORT | if dy > 0 { Y_SAME_OR_POSITIVE } else { 0 };
            }
            glyf.push(flag);
            moves.push((dx, dy, flag));
        }
        for &(dx, _, flag) in &moves {
            if flag & X_SHORT != 0 {
                glyf.push(dx.unsigned_abs() as u8);
            } else if flag & X_SAME_OR_POSITIVE == 0 {
                glyf.extend_from_slice(&(i16::try_from(dx).ok()?).to_be_bytes());
            }
        }
        for &(_, dy, flag) in &moves {
            if flag & Y_SHORT != 0 {
                glyf.push(dy.unsigned_abs() as u8);
            } else if flag & Y_SAME_OR_POSITIVE == 0 {
                glyf.extend_from_slice(&(i16::try_from(dy).ok()?).to_be_bytes());
            }
        }
        glyf.resize(glyf.len().next_multiple_of(4), 0);
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    Some((glyf, loca, x_mins))
}

/// Advance widths and side bearings; bearings left out are the glyphs'
/// smallest x.
fn rebuild_hmtx(data: &[u8], metrics: usize, glyphs: usize, x_mins: &[i16]) -> Option<Vec<u8>> {
    let mut cursor = Cursor::new(data);
    let flags = cursor.byte()?;
    if metrics == 0 || metrics > glyphs || x_mins.len() < glyphs {
        return None;
    }
    let advances: Vec<u16> = (0..metrics).map(|_| cursor.short()).collect::<Option<_>>()?;
    let bearing =
        |cursor: &mut Cursor, g: usize, absent: bool| if absent { Some(x_mins[g]) } else { cursor.signed() };
    let mut out = Vec::with_capacity(4 * metrics + 2 * (glyphs - metrics));
    let proportional: Vec<i16> =
        (0..metrics).map(|g| bearing(&mut cursor, g, flags & 1 != 0)).collect::<Option<_>>()?;
    for (advance, lsb) in advances.iter().zip(&proportional) {
        out.extend_from_slice(&advance.to_be_bytes());
        out.extend_from_slice(&lsb.to_be_bytes());
    }
    for g in metrics..glyphs {
        out.extend_from_slice(&bearing(&mut cursor, g, flags & 2 != 0)?.to_be_bytes());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn unpacks_woff() {
        let table = b"glyph data".repeat(10);
        let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        packed.write_all(&table).unwrap();
        let packed = packed.finish().unwrap();
        let mut woff = b"wOFF\0\x01\0\0\0\0\0\0\0\x01\0\0".to_vec();
        woff.resize(44, 0);
        woff.extend_from_slice(b"glyf");
        for value in [64u32, packed.len() as u32, table.len() as u32, 0] {
            woff.extend_from_slice(&value.to_be_bytes());
        }
        woff.extend_from_slice(&packed);
        let font = unpack(&woff).unwrap();
        assert_eq!(&font[..4], b"\0\x01\0\0");
        assert_eq!(&font[28..28 + table.len()], &table[..]);
        for end in 0..woff.len() {
            assert!(unpack(&woff[..end]).is_none_or(|f| f.len() < font.len()));
        }
    }

    #[test]
    fn reads_numbers() {
        assert_eq!(Cursor::new(&[0x3F]).base128(), Some(63));
        assert_eq!(Cursor::new(&[0x81, 0x00]).base128(), Some(128));
        assert_eq!(Cursor::new(&[0x80, 0x01]).base128(), None);
        assert_eq!(Cursor::new(&[252]).u255(), Some(252));
        assert_eq!(Cursor::new(&[255, 3]).u255(), Some(256));
        assert_eq!(Cursor::new(&[254, 0]).u255(), Some(506));
        assert_eq!(Cursor::new(&[253, 1, 0]).u255(), Some(256));
    }

    #[test]
    fn refuses_what_is_not_a_font() {
        assert!(unpack(b"wOF2").is_none());
        assert!(unpack(b"hello world").is_none());
    }
}
