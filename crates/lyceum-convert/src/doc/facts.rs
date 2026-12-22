//! What the document says of itself, and its lists.
use super::cfb::{u16_at, u32_at, Compound};
use super::props::{attribute, Paragraph};
use super::Document;
use crate::book::build::escape;
use std::fmt::Write;

/// Title, author and the like, as the part of a DOCX.
pub(super) fn core(file: &Compound, language: Option<&str>) -> String {
    let data = file.stream("\u{5}SummaryInformation").unwrap_or_default();
    let mut out = String::from("<coreProperties>");
    let start = u32_at(&data, 44).unwrap_or(0) as usize;
    let set = data.get(start..).unwrap_or_default();
    let count = u32_at(set, 4).unwrap_or(0).min(64) as usize;
    let all: Vec<(u32, usize)> = (0..count)
        .filter_map(|n| Some((u32_at(set, 8 + 8 * n)?, u32_at(set, 12 + 8 * n)? as usize)))
        .collect();
    let page = all.iter().find(|p| p.0 == 1).and_then(|p| u16_at(set, p.1 + 4)).unwrap_or(1252);
    for (number, at) in all {
        let name = match number {
            2 => "title",
            3 => "subject",
            4 => "creator",
            5 => "keywords",
            6 => "description",
            _ => continue,
        };
        let text = || {
            let length = u32_at(set, at + 4)? as usize;
            match u32_at(set, at)? {
                30 => {
                    let bytes = set.get(at + 8..at.checked_add(8 + length)?)?;
                    let encoding =
                        crate::rtf::code_page_encoding(page.into()).unwrap_or(encoding_rs::WINDOWS_1252);
                    Some(encoding.decode(bytes).0.into_owned())
                }
                31 => Some(super::wide(set.get(at + 8..at.checked_add(8 + 2 * length)?)?)),
                _ => None,
            }
        };
        let text = text().unwrap_or_default();
        let _ = write!(out, "<{name}>{}</{name}>", escape(text.trim_end_matches('\0')));
    }
    if let Some(language) = language {
        let _ = write!(out, "<language>{language}</language>");
    }
    out + "</coreProperties>"
}

/// A level of a list, and how long it is.
fn level(data: &[u8], n: usize, far: &[u8], out: &mut String) -> Option<usize> {
    let start = u32_at(data, 0)?;
    let format = match *data.get(4)? {
        0 => "decimal",
        1 => "upperRoman",
        2 => "lowerRoman",
        3 => "upperLetter",
        4 => "lowerLetter",
        5 => "ordinal",
        22 => "decimalZero",
        23 => "bullet",
        255 => "none",
        _ => "decimal",
    };
    let (letters, paragraph) = (usize::from(*data.get(24)?), usize::from(*data.get(25)?));
    let mut props = Paragraph::default();
    props.apply(data.get(28..28 + paragraph)?, far);
    let at = 28 + paragraph + letters;
    let length = usize::from(u16_at(data, at)?);
    let mut text = String::new();
    // Small numbers stand for the number of a level.
    for c in super::wide(data.get(at + 2..at + 2 + 2 * length)?).chars() {
        match c as u32 {
            n @ 0..9 => {
                let _ = write!(text, "%{}", n + 1);
            }
            _ => text.push(c),
        }
    }
    let _ = write!(
        out,
        "<lvl ilvl=\"{n}\"><start val=\"{start}\"/><numFmt val=\"{format}\"/><lvlText val=\"{}\"/><pPr>",
        attribute(&text)
    );
    props.write(out);
    out.push_str("</pPr></lvl>");
    Some(at + 2 + 2 * length)
}

/// The lists, as the part of a DOCX.
pub(super) fn numbering(main: &[u8], table: &[u8], far: &[u8]) -> String {
    let mut out = String::from("<numbering>");
    let mut lists = Vec::new();
    // The levels come after the part that names the lists.
    let from = |n: usize| table.get(u32_at(main, 154 + 8 * n)? as usize..);
    let mut definitions = || {
        let list = Some(Document::part(main, table, 73)).filter(|l| !l.is_empty())?;
        let list = from(73).filter(|_| !list.is_empty())?;
        let count = usize::from(u16_at(list, 0)?);
        let mut at = 2 + 28 * count;
        for n in 0..count {
            let one = list.get(2 + 28 * n..2 + 28 * (n + 1))?;
            lists.push(u32_at(one, 0)?);
            let _ = write!(out, "<abstractNum abstractNumId=\"{n}\">");
            for l in 0..if one[26] & 1 != 0 { 1 } else { 9 } {
                at += level(list.get(at..)?, l, far, &mut out).or_else(|| {
                    out.push_str("</abstractNum>");
                    None
                })?;
            }
            out.push_str("</abstractNum>");
        }
        Some(())
    };
    definitions();
    let mut uses = || {
        let list = Document::part(main, table, 74);
        let count = u32_at(list, 0)?.min(0x7ff) as usize;
        let list = from(74)?;
        let mut at = 4 + 16 * count;
        for n in 0..count {
            let one = list.get(4 + 16 * n..4 + 16 * (n + 1))?;
            let id = u32_at(one, 0)?;
            let Some(whose) = lists.iter().position(|l| *l == id) else { continue };
            let _ = write!(out, "<num numId=\"{}\"><abstractNumId val=\"{whose}\"/>", n + 1);
            at += 4;
            for _ in 0..one[12] {
                let (Some(mut start), Some(flags)) = (u32_at(list, at), u32_at(list, at + 4)) else { break };
                at += 8;
                if flags & 32 != 0 {
                    let level = list
                        .get(at..)
                        .and_then(|l| Some((u32_at(l, 0)?, level(l, 0, far, &mut String::new())?)));
                    let Some((first, length)) = level else { break };
                    start = first;
                    at += length;
                }
                if flags & 16 != 0 {
                    let _ = write!(
                        out,
                        "<lvlOverride ilvl=\"{}\"><startOverride val=\"{start}\"/></lvlOverride>",
                        flags & 15
                    );
                }
            }
            out.push_str("</num>");
        }
        Some(())
    };
    uses();
    out + "</numbering>"
}
