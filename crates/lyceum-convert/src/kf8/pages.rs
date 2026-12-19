//! Page numbers, in the APNX file that goes next to the book.
use super::chapter::Written;
use super::layout::Layout;
use crate::book::PageMark;

/// Characters in an estimated page, about those of a paperback.
const CHARACTERS: u64 = 1800;

/// Counts are 16 bits.
const MOST: usize = u16::MAX as usize;

pub(super) struct Page {
    label: String,
    position: u32,
}

/// Pages of the printed edition, or else estimated ones.
pub(super) fn number(marks: &[PageMark], written: &[Written], layout: &Layout) -> Vec<Page> {
    let place =
        |mark: &PageMark| Some(Page { label: mark.label.clone(), position: layout.find(&mark.href)?.stored });
    let mut pages: Vec<Page> = marks.iter().filter_map(place).take(MOST).collect();
    if pages.is_empty() {
        return estimate(written, layout);
    }
    let mut last = 0;
    for page in &mut pages {
        last = last.max(page.position);
        page.position = last;
    }
    pages
}

fn estimate(written: &[Written], layout: &Layout) -> Vec<Page> {
    let total: u64 = written.iter().map(|w| w.characters).sum();
    if total == 0 {
        return Vec::new();
    }
    let count = total.div_ceil(CHARACTERS).min(MOST as u64);
    let mut pages = Vec::with_capacity(count as usize);
    let mut before = 0;
    for (chapter, w) in written.iter().enumerate() {
        while (pages.len() as u64) < count {
            let target = pages.len() as u64 * total / count;
            if target >= before + w.characters {
                break;
            }
            let position = layout.at(chapter, w.offset_of(target - before)).stored;
            pages.push(Page { label: (pages.len() + 1).to_string(), position });
        }
        before += w.characters;
    }
    pages
}

/// Pages numbered one after the other.
struct Run<'a> {
    first_page: usize,
    style: char,
    first: u32,
    labels: Vec<&'a str>,
}

impl Run<'_> {
    fn describe(&self) -> String {
        let value = match self.style {
            'c' => {
                self.labels.iter().map(|l| l.replace(['|', ',', '(', ')'], "")).collect::<Vec<_>>().join("|")
            }
            _ => self.first.to_string(),
        };
        format!("({},{},{value})", self.first_page, self.style)
    }
}

fn runs(pages: &[Page]) -> Vec<Run<'_>> {
    let mut runs: Vec<Run> = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let label = page.label.as_str();
        let (style, value) = match label.parse::<u32>() {
            Ok(number) if label.bytes().all(|b| b.is_ascii_digit()) => ('a', number),
            _ => roman(label).map_or(('c', 0), |number| ('r', number)),
        };
        match runs.last_mut() {
            Some(run)
                if run.style == style
                    && (style == 'c' || run.first.checked_add(run.labels.len() as u32) == Some(value)) =>
            {
                run.labels.push(label);
            }
            _ => runs.push(Run { first_page: i + 1, style, first: value, labels: vec![label] }),
        }
    }
    runs
}

fn roman(label: &str) -> Option<u32> {
    let digit = |c: char| {
        Some(match c.to_ascii_lowercase() {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            'd' => 500,
            'm' => 1000,
            _ => return None,
        })
    };
    if label.is_empty() || label.len() > 20 {
        return None;
    }
    let digits = label.chars().map(digit).collect::<Option<Vec<i32>>>()?;
    let signed =
        |(i, &d): (usize, &i32)| if digits.get(i + 1).is_some_and(|&next| next > d) { -d } else { d };
    u32::try_from(digits.iter().enumerate().map(signed).sum::<i32>()).ok().filter(|&n| n > 0)
}

pub(super) fn apnx(pages: &[Page], asin: &str, name: &str, id: u32) -> Vec<u8> {
    let map = runs(pages).iter().map(Run::describe).collect::<Vec<_>>().join(",");
    let content = format!(
        "{{\"contentGuid\":\"{id:08x}\",\"asin\":{},\"cdeType\":\"EBOK\",\"format\":\"MOBI_8\",\"fileRevisionId\":\"1\",\"acr\":{}}}",
        json(asin),
        json(name)
    );
    let mut header = format!("{{\"asin\":{},\"pageMap\":{}}}", json(asin), json(&map));
    if header.len() > u16::MAX as usize {
        // Too many odd labels: plain numbers are better than nothing.
        header = format!("{{\"asin\":{},\"pageMap\":\"(1,a,1)\"}}", json(asin));
    }
    let mut out = Vec::new();
    for value in [0x10001, 12 + content.len() as u32, content.len() as u32] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out.extend_from_slice(content.as_bytes());
    for value in [1, header.len() as u16, pages.len() as u16, 32] {
        out.extend_from_slice(&value.to_be_bytes());
    }
    out.extend_from_slice(header.as_bytes());
    pages.iter().for_each(|page| out.extend_from_slice(&page.position.to_be_bytes()));
    out
}

/// A JSON string in ASCII.
fn json(text: &str) -> String {
    let mut out = String::from("\"");
    for unit in text.encode_utf16() {
        match unit {
            0x22 => out.push_str("\\\""),
            0x5c => out.push_str("\\\\"),
            0x20..=0x7e => out.push(unit as u8 as char),
            _ => out.push_str(&format!("\\u{unit:04x}")),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_labels() {
        let pages: Vec<Page> = ["i", "ii", "1", "2", "3", "A-1", "b|", "7"]
            .iter()
            .map(|l| Page { label: l.to_string(), position: 0 })
            .collect();
        let map: Vec<String> = runs(&pages).iter().map(Run::describe).collect();
        assert_eq!(map, ["(1,r,1)", "(3,a,1)", "(6,c,A-1|b)", "(8,a,7)"]);
        assert_eq!((roman("xiv"), roman("MCMXC"), roman("é"), roman("")), (Some(14), Some(1990), None, None));
    }
}
