//! Paragraphs, titles and breaks found in plain text.
//!
//! Text comes in three habits: blocks parted by blank lines (with or without
//! lines broken at a fixed width), one paragraph a line, or lines broken at a
//! fixed width with an indent where each paragraph starts, as printed. The
//! habit is learned from the whole file before any line is judged.
use super::aozora;
use crate::book::build::escape;
use crate::util::words::Words;

/// Facts that some text files state in their first lines, like `Title: …`.
pub(super) fn header_facts(text: &str) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    for line in text.lines().take(80) {
        if line.starts_with("*** START OF") {
            break;
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if value.is_empty() || value.len() > 200 {
            continue;
        }
        let field = match name.trim().to_ascii_lowercase().as_str() {
            "title" => "title",
            "author" => "author",
            "language" => match language_code(value) {
                Some(code) => {
                    facts.push(("language", code.to_owned()));
                    continue;
                }
                None => continue,
            },
            _ => continue,
        };
        if !facts.iter().any(|(f, _)| *f == field) {
            facts.push((field, value.to_owned()));
        }
    }
    facts
}

fn language_code(name: &str) -> Option<&'static str> {
    Some(match name.split([',', ';']).next()?.trim().to_ascii_lowercase().as_str() {
        "english" => "en",
        "french" => "fr",
        "german" => "de",
        "spanish" => "es",
        "portuguese" => "pt",
        "italian" => "it",
        "dutch" => "nl",
        "latin" => "la",
        "russian" => "ru",
        "finnish" => "fi",
        "swedish" => "sv",
        "danish" => "da",
        "norwegian" => "no",
        "polish" => "pl",
        "greek" => "el",
        "chinese" => "zh",
        "japanese" => "ja",
        "hungarian" => "hu",
        "czech" => "cs",
        "catalan" => "ca",
        "esperanto" => "eo",
        "tagalog" => "tl",
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Habit {
    /// Blank lines part the paragraphs.
    Blocks,
    /// Fixed-width lines, a new paragraph at each indent.
    Printed,
    /// One paragraph a line.
    Lines,
}

/// Lines that go together, and how many blank lines came before them.
struct Unit<'a> {
    lines: Vec<&'a str>,
    blank_before: usize,
    /// Short lines kept as they are, like a poem.
    verse: bool,
}

struct Shape {
    habit: Habit,
    /// The width at which lines were broken; 0 when they were not.
    width: usize,
}

fn chars(line: &str) -> usize {
    line.chars().count()
}

fn shape(lines: &[&str]) -> Shape {
    let mut lengths: Vec<usize> = lines.iter().map(|l| chars(l.trim())).filter(|n| *n > 0).collect();
    if lengths.is_empty() {
        return Shape { habit: Habit::Lines, width: 0 };
    }
    lengths.sort_unstable();
    let width = lengths[lengths.len() * 9 / 10];
    let full = lengths.iter().filter(|n| **n * 10 >= width * 7).count();
    let over = lengths.iter().filter(|n| **n * 10 > width * 12).count();
    let broken = (40..=110).contains(&width) && full * 100 > lengths.len() * 35 && over * 20 < lengths.len();
    let blocks = lines.windows(2).filter(|w| w[0].trim().is_empty() && !w[1].trim().is_empty()).count() + 1;
    let habit = if blocks > 1 && (blocks * 12 >= lengths.len() || !broken && blocks * 3 >= lengths.len()) {
        Habit::Blocks
    } else if broken {
        Habit::Printed
    } else {
        Habit::Lines
    };
    Shape { habit, width: if broken { width } else { 0 } }
}

fn units<'a>(lines: &[&'a str], shape: &Shape) -> Vec<Unit<'a>> {
    let mut out: Vec<Unit> = Vec::new();
    let mut blank = 0;
    let mut block: Vec<&str> = Vec::new();
    let flush = |block: &mut Vec<&'a str>, blank: usize, out: &mut Vec<Unit<'a>>| {
        if block.is_empty() {
            return;
        }
        let lines = std::mem::take(block);
        match shape.habit {
            Habit::Blocks => {
                // A word cut at a line end only happens in prose.
                let cut = lines.windows(2).any(|w| {
                    let end = w[0].trim_end();
                    end.strip_suffix('-').is_some_and(|s| s.ends_with(char::is_alphabetic))
                        && w[1].trim_start().starts_with(char::is_lowercase)
                });
                let prose = lines.len() == 1
                    || cut
                    || shape.width > 0
                        && lines[..lines.len() - 1].iter().all(|l| chars(l.trim()) * 100 >= shape.width * 55);
                if prose {
                    out.push(Unit { lines, blank_before: blank, verse: false });
                } else if shape.width == 0 && lines.iter().any(|l| chars(l.trim()) > 60) {
                    // Long lines without blank lines between them: one paragraph each.
                    for (k, line) in lines.into_iter().enumerate() {
                        out.push(Unit {
                            lines: vec![line],
                            blank_before: if k == 0 { blank } else { 0 },
                            verse: false,
                        });
                    }
                } else {
                    out.push(Unit { lines, blank_before: blank, verse: true });
                }
            }
            Habit::Lines => {
                for (k, line) in lines.into_iter().enumerate() {
                    out.push(Unit {
                        lines: vec![line],
                        blank_before: if k == 0 { blank } else { 0 },
                        verse: false,
                    });
                }
            }
            Habit::Printed => {
                let mut current: Vec<&str> = Vec::new();
                let mut first = true;
                for line in lines {
                    let indented = line.starts_with("  ") || line.starts_with('\t');
                    let ended = current.last().is_some_and(|previous: &&str| {
                        let previous = previous.trim_end();
                        chars(previous) * 10 < shape.width * 7
                            && previous.ends_with(['.', '!', '?', ':', '"', '\'', '”', '’', ')', '»'])
                    });
                    if !current.is_empty() && (indented || ended || heading(line.trim()).is_some()) {
                        out.push(Unit {
                            lines: std::mem::take(&mut current),
                            blank_before: if first { blank } else { 0 },
                            verse: false,
                        });
                        first = false;
                    }
                    current.push(line);
                }
                out.push(Unit { lines: current, blank_before: if first { blank } else { 0 }, verse: false });
            }
        }
    };
    for line in lines {
        if line.trim().is_empty() {
            if !block.is_empty() {
                flush(&mut block, blank, &mut out);
                blank = 0;
            }
            blank += 1;
        } else {
            block.push(line);
        }
    }
    flush(&mut block, blank, &mut out);
    out
}

/// The level of a line that opens a part (1) or a chapter (2).
fn heading(line: &str) -> Option<usize> {
    let line = line.trim();
    let length = chars(line);
    if length == 0 || length > 70 {
        return None;
    }
    if let Some(level) = aozora::heading(line).or_else(|| cjk_heading(line)) {
        return Some(level);
    }
    let lower = line.to_lowercase();
    let first = lower.split(|c: char| c.is_whitespace() || c == '.' || c == ':').next().unwrap_or("");
    const PARTS: [&str; 13] = [
        "part", "parte", "partie", "teil", "book", "livro", "libro", "livre", "buch", "volume", "tomo",
        "tome", "deel",
    ];
    const CHAPTERS: [&str; 12] = [
        "chapter",
        "chap",
        "capítulo",
        "capitulo",
        "cap",
        "chapitre",
        "kapitel",
        "capitolo",
        "hoofdstuk",
        "rozdział",
        "глава",
        "kapitola",
    ];
    const ALONE: [&str; 22] = [
        "prologue",
        "prólogo",
        "prologo",
        "prolog",
        "epilogue",
        "epílogo",
        "epilogo",
        "epilog",
        "preface",
        "prefácio",
        "prefacio",
        "préface",
        "vorwort",
        "introduction",
        "introdução",
        "introducción",
        "foreword",
        "afterword",
        "posfácio",
        "appendix",
        "apêndice",
        "conclusion",
    ];
    let rest = lower[first.len()..].trim_start_matches(['.', ':', ' ']);
    let numbered = |rest: &str| {
        let word = rest
            .split(|c: char| c.is_whitespace() || matches!(c, '.' | ':' | '—' | '-'))
            .next()
            .unwrap_or("");
        !word.is_empty() && (is_number(word) || is_roman(word) || NUMBER_WORDS.contains(&word))
    };
    // A sentence that happens to start with the word is not a title.
    let sentence = length > 40 && line.ends_with('.') && line.split_whitespace().count() > 7;
    if sentence {
        return None;
    }
    if PARTS.contains(&first) && numbered(rest) {
        return Some(1);
    }
    if CHAPTERS.contains(&first) && (numbered(rest) || rest.is_empty()) {
        return Some(2);
    }
    if ALONE.contains(&first) && line.split_whitespace().count() <= 6 {
        return Some(2);
    }
    let bare = line.trim_end_matches('.');
    if (is_roman(lower.trim_end_matches('.')) && bare.chars().all(|c| c.is_ascii_uppercase()))
        || (is_number(bare) && bare.len() <= 3)
    {
        return Some(2);
    }
    None
}

/// `第三章` and the like: a number between 第 and a counter of parts or chapters.
fn cjk_heading(line: &str) -> Option<usize> {
    let rest = line.strip_prefix('第')?;
    let digits = rest
        .chars()
        .take_while(|c| "一二三四五六七八九十百千〇零两0123456789０１２３４５６７８９".contains(*c))
        .count();
    let counter = rest.chars().nth(digits)?;
    if digits == 0 || chars(line) > 40 {
        return None;
    }
    match counter {
        '部' | '編' | '编' | '巻' | '卷' => Some(1),
        '章' | '話' | '话' | '回' | '節' | '节' | '幕' => Some(2),
        _ => None,
    }
}

const NUMBER_WORDS: [&str; 30] = [
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "um",
    "dois",
    "três",
    "primeiro",
    "segundo",
    "terceiro",
    "uno",
    "dos",
    "tres",
    "premier",
    "première",
    "erster",
    "the",
];

fn is_number(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_digit())
}

fn is_roman(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    !word.is_empty()
        && word.len() <= 8
        && word.chars().all(|c| matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | 'd' | 'm'))
}

fn is_scene_break(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && chars(text) <= 24
        && text
            .chars()
            .all(|c| matches!(c, '*' | '-' | '_' | '#' | '~' | '=' | '•' | '·' | '⁂' | '+' | ' ' | '.'))
        && text.chars().any(|c| !matches!(c, ' ' | '.'))
}

/// A short line that names a chapter after its number.
fn is_subtitle(text: &str) -> bool {
    let text = text.trim();
    let words = text.split_whitespace().count();
    let upper = text.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase);
    chars(text) <= 60
        && (1..=10).contains(&words)
        && text.chars().next().is_some_and(|c| c.is_uppercase() || c == '"' || c == '“')
        && (!text.ends_with(['.', ',', ';', ':', '?', '!']) || upper && text.ends_with('.'))
        && heading(text).is_none()
}

/// Lines of one paragraph joined. A word cut at a line end is mended: its
/// hyphen goes unless the book writes the word with one.
fn join(lines: &[&str], words: &Words) -> String {
    let mut out = String::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let stem = out.strip_suffix('-').filter(|s| s.ends_with(char::is_alphabetic));
            match stem {
                Some(stem) if line.starts_with(char::is_lowercase) => {
                    if words.closes(stem, line) {
                        out.pop();
                    }
                }
                _ => out.push(' '),
            }
        }
        out.push_str(line);
    }
    out
}

/// Escapes text, and makes `_words_` italic as many plain texts mark them.
fn inline(text: &str) -> String {
    let escaped = escape(text);
    let parts: Vec<&str> = escaped.split('_').collect();
    if parts.len() < 3 {
        return escaped;
    }
    let mut out = String::with_capacity(escaped.len() + 16);
    let mut open = false;
    for (k, part) in parts.iter().enumerate() {
        if k > 0 {
            let before = parts[k - 1].chars().next_back();
            let after = part.chars().next();
            let can_open = !open
                && before.is_none_or(|c| !c.is_alphanumeric())
                && after.is_some_and(|c| !c.is_whitespace())
                && parts[k..].iter().skip(1).len() > 0;
            let can_close = open
                && before.is_some_and(|c| !c.is_whitespace())
                && after.is_none_or(|c| !c.is_alphanumeric());
            if can_open {
                out.push_str("<em>");
                open = true;
            } else if can_close {
                out.push_str("</em>");
                open = false;
            } else {
                out.push('_');
            }
        }
        out.push_str(part);
    }
    if open {
        // No closing mark: take the last opening back.
        if let Some(at) = out.rfind("<em>") {
            out.replace_range(at..at + 4, "_");
        }
    }
    out
}

pub(super) fn to_html(text: &str) -> String {
    let notation = aozora::uses_notation(text);
    let inline = |text: &str| if notation { aozora::inline(&inline(text)) } else { inline(text) };
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let shape = shape(&lines);
    let units = units(&lines, &shape);
    let mut words = Words::default();
    lines.iter().for_each(|line| words.add(line));
    let mut out = String::with_capacity(text.len() + text.len() / 8);
    let mut k = 0;
    while k < units.len() {
        let unit = &units[k];
        let whole = join(&unit.lines, &words);
        let level = (unit.lines.len() <= 2).then(|| heading(unit.lines[0].trim())).flatten();
        if let Some(level) = level {
            let tag = ["h1", "h2", "h3"][level.clamp(1, 3) - 1];
            let mut subtitle = (unit.lines.len() == 2).then(|| unit.lines[1].trim().to_owned());
            if subtitle.is_none() {
                if let Some(next) = units.get(k + 1) {
                    let text = join(&next.lines, &words);
                    if next.lines.len() <= 2 && is_subtitle(&text) {
                        subtitle = Some(text);
                        k += 1;
                    }
                }
            }
            out.push_str(&format!("<{tag}>{}", inline(unit.lines[0].trim())));
            if let Some(subtitle) = subtitle {
                out.push_str(&format!(" <span class=\"subtitle\">{}</span>", inline(&subtitle)));
            }
            out.push_str(&format!("</{tag}>\n"));
        } else if is_scene_break(&whole) {
            out.push_str("<p class=\"scene\">* * *</p>\n");
        } else if unit.verse {
            let lines: Vec<String> = unit.lines.iter().map(|l| inline(l.trim())).collect();
            out.push_str(&format!("<p class=\"verse\">{}</p>\n", lines.join("<br/>")));
        } else {
            let class = if unit.blank_before >= 3 && k > 0 { " class=\"first\"" } else { "" };
            out.push_str(&format!("<p{class}>{}</p>\n", inline(&whole)));
        }
        k += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapped(paragraphs: &[&str], width: usize) -> String {
        let mut out = String::new();
        for p in paragraphs {
            let mut line = String::new();
            for word in p.split(' ') {
                if line.len() + word.len() + 1 > width && !line.is_empty() {
                    out.push_str(&line);
                    out.push('\n');
                    line.clear();
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            out.push_str(&line);
            out.push_str("\n\n");
        }
        out
    }

    const LONG: &str = "It was the best of times, it was the worst of times, it was the age of wisdom, it was the age of foolishness, it was the epoch of belief, it was the epoch of incredulity, it was the season of Light.";

    #[test]
    fn mends_fixed_width_blocks_and_finds_chapters() {
        let text = format!(
            "CHAPTER I.\nDown the Rabbit-Hole\n\n{}",
            wrapped(&[LONG, LONG, "So she _was_ considering."], 70)
        );
        let html = to_html(&text);
        assert!(
            html.starts_with("<h2>CHAPTER I. <span class=\"subtitle\">Down the Rabbit-Hole</span></h2>"),
            "{html}"
        );
        assert_eq!(html.matches("<p>").count(), 3);
        assert!(html.contains(&format!("<p>{LONG}</p>")));
        assert!(html.contains("<em>was</em>"));
    }

    #[test]
    fn keeps_short_lines_as_verse() {
        let text = format!(
            "{}The rose is red,\nThe violet's blue,\nSugar is sweet,\nAnd so are you.\n\n{}",
            wrapped(&[LONG], 70),
            wrapped(&[LONG], 70)
        );
        let html = to_html(&text);
        assert!(html.contains("<p class=\"verse\">The rose is red,<br/>The violet's blue,"), "{html}");
    }

    #[test]
    fn one_paragraph_a_line() {
        let text = format!("Chapter 1\n{LONG}\n{LONG}\nChapter 2\n{LONG}\n");
        let html = to_html(&text);
        assert_eq!(html.matches("<h2>").count(), 2, "{html}");
        assert_eq!(html.matches("<p>").count(), 3);
    }

    #[test]
    fn printed_text_starts_paragraphs_at_indents() {
        let mut text = String::new();
        for _ in 0..3 {
            let block = wrapped(&[&format!("{LONG} {LONG}")], 66).replace("\n\n", "\n");
            let mut lines = block.lines();
            text.push_str(&format!("    {}\n", lines.next().unwrap()));
            for line in lines {
                text.push_str(line);
                text.push('\n');
            }
        }
        let html = to_html(&text);
        assert_eq!(html.matches("<p>").count(), 3, "{html}");
    }

    #[test]
    fn scene_breaks_and_sentences_are_not_titles() {
        assert!(is_scene_break("* * *"));
        assert!(!is_scene_break("..."));
        assert_eq!(
            heading("Chapter the first, in which our hero sets out on a long and dangerous road."),
            None
        );
        assert_eq!(heading("BOOK ONE: 1805"), Some(1));
        assert_eq!(heading("XIV."), Some(2));
        assert_eq!(heading("Mix"), None);
        assert_eq!(heading("第十二章　別れ"), Some(2));
        assert_eq!(heading("第一部"), Some(1));
    }

    #[test]
    fn reads_header_facts() {
        let facts = header_facts("Title: Pride and Prejudice\n\nAuthor: Jane Austen\nLanguage: English\n");
        assert_eq!(
            facts,
            [
                ("title", "Pride and Prejudice".into()),
                ("author", "Jane Austen".into()),
                ("language", "en".into())
            ]
        );
    }

    #[test]
    fn mends_words_cut_at_line_ends() {
        let text = "It was a beautiful day in a well-known place, and the beautiful light fell on\n\
                    the well-known roofs of the town as it had on every morning of that summer.\n\n\
                    There was such a beauti-\nful garden behind the houses of that well-\nknown \
                    street that people came from far away to see it in the long evenings.\n";
        let html = to_html(text);
        assert!(html.contains("beautiful garden"), "{html}");
        assert!(html.contains("well-known street"), "{html}");
    }
}
