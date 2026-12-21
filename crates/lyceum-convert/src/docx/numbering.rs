//! List numbering. Counters belong to the abstract definition, so lists
//! that share one continue each other unless an override restarts them;
//! markers are written as text, built the way Word builds them ("1.2.",
//! "a)").
use super::styles::ParaProps;
use super::xml::Xml;
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Clone, Default)]
pub(super) struct Level {
    pub start: u32,
    pub format: String,
    pub text: String,
    pub para: ParaProps,
}

#[derive(Default)]
pub(super) struct Numbering {
    abstracts: FxHashMap<String, FxHashMap<u8, Level>>,
    /// Instance → abstract, and the levels it starts again.
    instances: FxHashMap<String, (String, FxHashMap<u8, u32>)>,
    counters: FxHashMap<String, [Option<u32>; 9]>,
    restarted: FxHashSet<(String, u8)>,
}

impl Numbering {
    pub fn read(x: &Xml) -> Numbering {
        let mut numbering = Numbering::default();
        for (index, name) in x.children(0) {
            match name {
                "abstractNum" => {
                    let Some(id) = x.attribute(index, "abstractNumId") else { continue };
                    let levels = x
                        .children(index)
                        .filter(|c| c.1 == "lvl")
                        .filter_map(|(lvl, _)| Some((x.attribute(lvl, "ilvl")?.parse().ok()?, level(x, lvl))))
                        .collect();
                    numbering.abstracts.insert(id.to_owned(), levels);
                }
                "num" => {
                    let Some(id) = x.attribute(index, "numId") else { continue };
                    let Some(abstract_id) = x.child_val(index, "abstractNumId") else { continue };
                    let overrides = x
                        .children(index)
                        .filter(|c| c.1 == "lvlOverride")
                        .filter_map(|(o, _)| {
                            let level = x.attribute(o, "ilvl")?.parse().ok()?;
                            let start = x.child_val(o, "startOverride")?.parse().ok()?;
                            Some((level, start))
                        })
                        .collect();
                    numbering.instances.insert(id.to_owned(), (abstract_id.to_owned(), overrides));
                }
                _ => {}
            }
        }
        numbering
    }

    pub fn level(&self, id: &str, level: u8) -> Option<&Level> {
        let (abstract_id, _) = self.instances.get(id)?;
        self.abstracts.get(abstract_id)?.get(&level)
    }

    /// The marker of the next item of a list at a level, counting it.
    pub fn next(&mut self, id: &str, level: u8) -> Option<String> {
        let level = level.min(8);
        let (abstract_id, overrides) = self.instances.get(id)?.clone();
        let levels = self.abstracts.get(&abstract_id)?.clone();
        let definition = levels.get(&level)?;
        let counters = self.counters.entry(abstract_id.clone()).or_default();
        let start =
            |l: u8| overrides.get(&l).copied().or_else(|| levels.get(&l).map(|d| d.start)).unwrap_or(1);
        if let Some(&restart) = overrides.get(&level) {
            if self.restarted.insert((id.to_owned(), level)) {
                counters[level as usize] = Some(restart.saturating_sub(1));
            }
        }
        let value = counters[level as usize].map_or(start(level), |v| v + 1);
        counters[level as usize] = Some(value);
        // Deeper levels start again under a new item.
        for deeper in counters.iter_mut().skip(level as usize + 1) {
            *deeper = None;
        }
        if definition.format == "none" {
            return Some(String::new());
        }
        if definition.format == "bullet" {
            return Some(bullet(&definition.text));
        }
        let mut marker = String::new();
        let mut chars = definition.text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '%' && chars.peek().is_some_and(|d| d.is_ascii_digit()) {
                let n = chars.next().and_then(|d| d.to_digit(10)).unwrap_or(1).max(1) as u8 - 1;
                let shown =
                    if n == level { Some(value) } else { counters.get(n as usize).copied().flatten() };
                let shown = shown.unwrap_or_else(|| start(n));
                let format = levels.get(&n).map_or("decimal", |l| l.format.as_str());
                marker.push_str(&format_number(
                    shown,
                    if n < level && definition.format == "decimal" { "decimal" } else { format },
                ));
            } else {
                marker.push(c);
            }
        }
        Some(marker)
    }
}

fn level(x: &Xml, lvl: usize) -> Level {
    Level {
        start: x.child_val(lvl, "start").and_then(|v| v.parse().ok()).unwrap_or(1),
        format: x.child_val(lvl, "numFmt").unwrap_or("decimal").to_owned(),
        text: x.child_val(lvl, "lvlText").unwrap_or("").to_owned(),
        para: x.child(lvl, "pPr").map(|p| ParaProps::read(x, p)).unwrap_or_default(),
    }
}

/// Bullets in symbol fonts use private code points; show what they mean.
fn bullet(text: &str) -> String {
    let c = text.chars().next().unwrap_or('•');
    match c as u32 {
        0xF0B7 | 0xF06C | 0xF09F => "•".into(),
        0xF0A7 | 0xF06E => "▪".into(),
        0xF0D8 | 0xF0E0 => "➢".into(),
        0xF0FC => "✓".into(),
        0xF076 => "❖".into(),
        0xF0A8 => "□".into(),
        0xF000..=0xF0FF => "•".into(),
        _ if text.trim() == "o" => "◦".into(),
        _ if text.trim().is_empty() => "•".into(),
        _ => text.to_owned(),
    }
}

fn format_number(value: u32, format: &str) -> String {
    match format {
        "lowerLetter" => letters(value, b'a'),
        "upperLetter" => letters(value, b'A'),
        "lowerRoman" => roman(value).to_lowercase(),
        "upperRoman" => roman(value),
        "decimalZero" => format!("{value:02}"),
        "ordinal" => format!("{value}."),
        _ => value.to_string(),
    }
}

/// a, b, ... z, aa, bb, as Word counts.
fn letters(value: u32, first: u8) -> String {
    if value == 0 {
        return String::new();
    }
    let letter = (first + ((value - 1) % 26) as u8) as char;
    std::iter::repeat_n(letter, ((value - 1) / 26 + 1) as usize).collect()
}

fn roman(mut value: u32) -> String {
    const NUMERALS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (amount, numeral) in NUMERALS {
        while value >= amount {
            out.push_str(numeral);
            value -= amount;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_numbers_as_word_does() {
        assert_eq!(letters(28, b'a'), "bb");
        assert_eq!(roman(1994), "MCMXCIV");
        assert_eq!(format_number(3, "lowerRoman"), "iii");
        assert_eq!(bullet("\u{F0B7}"), "•");
    }
}
