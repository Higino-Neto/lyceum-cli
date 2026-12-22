//! Word 6 and Word 95: the same file with letters of one byte, places of
//! two, and lists of changes with numbers of their own. The lists are put
//! in the words of Word 97.
use super::cfb::u16_at;
use encoding_rs::Encoding;

/// How long the value of a change is, and how many bytes say so.
fn length(what: u8, rest: &[u8]) -> Option<(usize, usize)> {
    Some(match what {
        83 => (0, 0),
        3 | 12 | 15 | 23 | 68 | 74 | 81 | 82 | 103 | 105 | 106 | 108 | 120 | 191 => {
            (1, usize::from(*rest.first()?))
        }
        188 | 190 => (2, usize::from(u16_at(rest, 0)?).checked_sub(1)?),
        2 | 16..=19 | 21 | 22 | 26..=28 | 30..=36 | 38..=43 | 45..=49 | 69 | 72 | 80 | 93 | 96 | 97 | 99 => {
            (0, 2)
        }
        101 | 107 | 109 | 110 | 121..=124 | 182..=184 | 189 | 195 | 197 | 198 => (0, 2),
        73 | 95 => (0, 3),
        20 | 70 | 192 | 194 | 196 | 200 => (0, 4),
        193 | 199 => (0, 5),
        187 => (0, 12),
        _ => (0, 1),
    })
}

pub(super) fn changes(mut list: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some((what, rest)) = list.split_first() {
        let Some((skip, length)) = length(*what, rest) else { break };
        let Some(value) = rest.get(skip..skip + length) else { break };
        list = &rest[skip + length..];
        let now: u16 = match what {
            2 => 0x4600,
            5 => 0x2403,
            9 => 0x2407,
            16 => 0x840e,
            17 => 0x840f,
            19 => 0x8411,
            20 => 0x6412,
            21 => 0xa413,
            22 => 0xa414,
            24 => 0x2416,
            25 => 0x2417,
            65 => 0x0800,
            71 => 0x0806,
            74 => 0x6a09,
            80 => 0x4a30,
            85..=87 => 0x0835 + u16::from(what - 85),
            90..=92 => 0x083a + u16::from(what - 90),
            93 => 0x4a4f,
            94 => 0x2a3e,
            97 => 0x486d,
            98 => 0x2a42,
            99 => 0x4a43,
            104 => 0x2a48,
            117 => 0x0855,
            190 => 0xd608,
            _ => continue,
        };
        out.extend(now.to_le_bytes());
        match now {
            0x6a09 => out.extend([value, &[0; 4]].concat().iter().take(4)),
            0xd608 => {
                // What each cell is has grown from 10 bytes to 20.
                let edges = value.len().min(3 + 2 * usize::from(value.first().copied().unwrap_or(0)));
                let (edges, cells) = value.split_at(edges);
                let size = edges.len() + 20 * cells.as_chunks::<10>().0.len() + 1;
                out.extend((size as u16).to_le_bytes());
                out.extend_from_slice(edges);
                for cell in cells.as_chunks::<10>().0.iter() {
                    // The second bit says that it goes on with the last.
                    out.extend([cell[0] & 3, 0]);
                    out.extend([0; 18]);
                }
            }
            _ => out.extend_from_slice(value),
        }
    }
    out
}

/// The code page of the letters of a language.
pub(super) fn code_page(language: u16) -> &'static Encoding {
    match language & 0x3ff {
        0x02 | 0x19 | 0x22 | 0x23 | 0x2f => encoding_rs::WINDOWS_1251,
        0x05 | 0x0e | 0x15 | 0x18 | 0x1a | 0x1b | 0x1c | 0x24 => encoding_rs::WINDOWS_1250,
        0x08 => encoding_rs::WINDOWS_1253,
        0x1f => encoding_rs::WINDOWS_1254,
        0x0d => encoding_rs::WINDOWS_1255,
        0x01 | 0x29 | 0x20 => encoding_rs::WINDOWS_1256,
        0x25..=0x27 => encoding_rs::WINDOWS_1257,
        0x11 => encoding_rs::SHIFT_JIS,
        0x12 => encoding_rs::EUC_KR,
        0x04 if language == 0x0404 => encoding_rs::BIG5,
        0x04 => encoding_rs::GBK,
        _ => encoding_rs::WINDOWS_1252,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn old_changes_get_new_numbers() {
        // Bold, font 3, an outline nobody asks for, 36 half points, and a cut.
        let old = [85, 1, 93, 3, 0, 88, 1, 99, 36, 0, 16, 1];
        assert_eq!(super::changes(&old), [0x35, 8, 1, 0x4f, 0x4a, 3, 0, 0x43, 0x4a, 36, 0]);
    }
}
