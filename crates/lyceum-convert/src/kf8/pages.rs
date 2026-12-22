//! Page numbers, in the APNX file that goes next to the book.
use super::chapter::Written;
use super::layout::Layout;
use crate::book::PageMark;

/// Counts are 16 bits.
const MOST: usize = u16::MAX as usize;

pub(super) struct Page {
    label: String,
    position: u32,
}

/// The pages of the printed edition when the book marks them; or else as many as
/// `wanted`, or as a printed edition would have, spread over the text.
pub(super) fn number(
    marks: &[PageMark],
    written: &[Written],
    layout: &Layout,
    wanted: Option<u32>,
    language: &str,
) -> Vec<Page> {
    let place = |mark: &PageMark| {
        Some(Page { label: plain_label(&mark.label).to_owned(), position: layout.find(&mark.href)?.stored })
    };
    let mut pages: Vec<Page> = marks.iter().filter_map(place).take(MOST).collect();
    let total: u64 = written.iter().map(|w| w.characters).sum();
    // A few marks in a long text are not its pages.
    if pages.is_empty() || total > 100_000 && total / pages.len() as u64 > 10_000 {
        let count = wanted.filter(|n| *n > 0).map_or_else(|| usual_count(total, language), u64::from);
        return spread(written, layout, total, count.min(MOST as u64));
    }
    separate(&mut pages);
    pages
}

/// Every page starts after the one before, even a blank one.
fn separate(pages: &mut [Page]) {
    for i in (0..pages.len().saturating_sub(1)).rev() {
        pages[i].position = pages[i].position.min(pages[i + 1].position.saturating_sub(1));
    }
    for i in 1..pages.len() {
        pages[i].position = pages[i].position.max(pages[i - 1].position + 1);
    }
}

/// "Page 12", "p. 12" and "{12}" are page 12.
fn plain_label(label: &str) -> &str {
    let last = label.split_whitespace().next_back().unwrap_or(label);
    let number = last.trim_matches(|c: char| !c.is_alphanumeric());
    let is_number = number.bytes().all(|b| b.is_ascii_digit()) || roman(number).is_some();
    if is_number && !number.is_empty() && label.split_whitespace().count() <= 2 {
        number
    } else {
        label
    }
}

/// Pages a printed edition would have. Long books are set tighter than short
/// ones: see "Pages of a printed edition" in `docs/measurements.md`.
pub(crate) fn usual_count(characters: u64, language: &str) -> u64 {
    let on_a_page = match language.split('-').next().unwrap_or("") {
        "ja" | "zh" => 600.0,
        "ko" => 900.0,
        _ => (1250.0 + 375.0 * (characters.max(1) as f64 / 300_000.0).log2()).clamp(1250.0, 2050.0),
    };
    (characters as f64 / on_a_page).ceil() as u64
}

fn spread(written: &[Written], layout: &Layout, total: u64, count: u64) -> Vec<Page> {
    if total == 0 {
        return Vec::new();
    }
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
    separate(&mut pages);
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
    fn reads_the_number_of_a_label() {
        let labels = ["Page 12", "{vii}", "p. 3", "A-1", "12", "The end"].map(plain_label);
        assert_eq!(labels, ["12", "vii", "3", "A-1", "12", "The end"]);
    }

    #[test]
    fn pages_never_share_a_place() {
        let mut pages: Vec<Page> =
            [0, 0, 9, 9, 9, 5].iter().map(|p| Page { label: String::new(), position: *p }).collect();
        separate(&mut pages);
        assert!(pages.windows(2).all(|p| p[0].position < p[1].position));
    }

    #[test]
    fn estimates_like_a_printer() {
        assert_eq!(usual_count(457_000, "en"), 310);
        assert_eq!(usual_count(60_000, "ja"), 100);
        assert_eq!(usual_count(0, "en"), 0);
    }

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
