//! Finds what repeats around the text (running titles, page numbers) and takes
//! it out, keeping the printed page numbers it shows.
use super::document::roman;
use super::lines::Line;
use rustc_hash::FxHashSet;

/// Lines looked at from the top and from the bottom of each page.
const DEPTH: usize = 5;
/// Pages around one where its running title should show up again.
const REACH: usize = 12;

#[derive(Debug)]
struct Candidate {
    page: usize,
    line: usize,
    /// Distance from the top, or from the bottom for the last lines.
    y: f32,
    top: bool,
    /// Position from the edge of the page, 0 for the outermost.
    rank: usize,
    /// Without numbers.
    key: String,
    /// All of it, to find it again on other pages.
    label: String,
    number: Option<(Number, usize)>,
    size: f32,
    /// Empty space between it and the text, in lines.
    gap: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Number {
    Arabic,
    Roman,
}

/// Removes the repeated lines and returns the number printed on each page.
pub fn remove(pages: &mut [Vec<Line>], heights: &[f32]) -> Vec<Option<String>> {
    let mut candidates = Vec::new();
    for (page, lines) in pages.iter().enumerate() {
        // Reading order is not top to bottom when there are columns.
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by(|&a, &b| lines[a].baseline.total_cmp(&lines[b].baseline));
        let height = heights[page];
        let lead = |line: usize| 1.2 * lines[line].size.max(6.0);
        for (rank, &line) in order.iter().enumerate().take(DEPTH) {
            let y = lines[line].baseline;
            if y < 0.2 * height {
                let below = order[rank + 1..].iter().map(|&i| lines[i].baseline - y).find(|d| *d > 2.0);
                let gap = below.map_or(9.0, |d| d / lead(line));
                candidates.push(candidate(page, line, y, true, rank, gap, &lines[line]));
            }
        }
        for (rank, &line) in order.iter().rev().enumerate().take(DEPTH) {
            let y = lines[line].baseline;
            if y > 0.8 * height {
                let above =
                    order.iter().rev().skip(rank + 1).map(|&i| y - lines[i].baseline).find(|d| *d > 2.0);
                let gap = above.map_or(9.0, |d| d / lead(line));
                candidates.push(candidate(page, line, height - y, false, rank, gap, &lines[line]));
            }
        }
    }
    let offset = [Number::Arabic, Number::Roman].map(|kind| usual_offset(&candidates, kind, pages.len()));
    let counts = |c: &Candidate| {
        c.number.filter(|&(kind, n)| {
            let expected = offset[(kind == Number::Roman) as usize];
            expected.is_some_and(|o| (n as i64 - c.page as i64 - o).abs() <= 1)
        })
    };
    let mut by_page: Vec<Vec<usize>> = vec![Vec::new(); pages.len()];
    candidates.iter().enumerate().for_each(|(i, c)| by_page[c.page].push(i));
    let mut remove: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut labels = vec![None; pages.len()];
    let mut matched: Vec<&Candidate> = Vec::new();
    for c in &candidates {
        if let Some((kind, number)) = counts(c) {
            // A number that follows the count of the pages, alone or beside a running title.
            if c.key.chars().count() <= 90 && (c.key.is_empty() || c.rank == 0 || c.gap > 1.2) {
                remove.insert((c.page, c.line));
                labels[c.page] = Some(if kind == Number::Roman { roman(number) } else { number.to_string() });
                continue;
            }
        }
        let near = c.page.saturating_sub(REACH)..(c.page + REACH + 1).min(pages.len());
        let twins = near
            .filter(|&p| p != c.page)
            .flat_map(|p| &by_page[p])
            .map(|&i| &candidates[i])
            .filter(|o| o.top == c.top && (o.y - c.y).abs() < 4.0 && (o.size - c.size).abs() < 0.5)
            .filter(|o| o.label == c.label || o.key == c.key && keeps_count(o, c));
        let twins: FxHashSet<usize> = twins.map(|o| o.page).collect();
        // What the text itself repeats, like a refrain, is not furniture.
        let refrain = || {
            let near = c.page.saturating_sub(1)..(c.page + 2).min(pages.len());
            let times = near.map(|page| {
                let inner = |i: usize| !by_page[page].iter().any(|&e| candidates[e].line == i);
                pages[page].iter().enumerate().filter(|(i, l)| inner(*i) && label(l) == c.label).count()
            });
            times.sum::<usize>() >= 3
        };
        // Two lone pages may share a first line by chance; not three.
        if twins.len() >= 2 && !refrain() {
            matched.push(c);
        }
    }
    // From the edge of the page inwards, up to the space before the text.
    for side in matched.chunk_by(|a, b| (a.page, a.top) == (b.page, b.top)) {
        let gone = |rank: usize| {
            let same = |o: &&Candidate| o.page == side[0].page && o.top == side[0].top && o.rank == rank;
            by_page[side[0].page]
                .iter()
                .map(|&i| &candidates[i])
                .find(same)
                .is_some_and(|o| remove.contains(&(o.page, o.line)))
        };
        let mut outer: Vec<&Candidate> = Vec::new();
        for &c in side {
            // A line further out may differ only by a number this page does not count by.
            let varies = |r: usize| {
                let mut page = by_page[c.page].iter().map(|&i| &candidates[i]);
                page.any(|o| o.top == c.top && o.rank == r && o.label.contains(|c: char| c.is_ascii_digit()))
            };
            if (0..c.rank).any(|r| !gone(r) && !outer.iter().any(|o| o.rank == r) && !varies(r)) {
                break;
            }
            outer.push(c);
        }
        while outer.last().is_some_and(|c| c.gap <= 1.3 && c.rank > 0) {
            outer.pop();
        }
        remove.extend(outer.iter().map(|c| (c.page, c.line)));
    }
    // Lines further out than a removed one are furniture too only when they matched by themselves.
    for (page, lines) in pages.iter_mut().enumerate() {
        let mut at = 0;
        lines.retain(|_| {
            at += 1;
            !remove.contains(&(page, at - 1))
        });
    }
    labels
}

/// Whether the numbers of two lines are as far apart as their pages, or more in
/// a file that skips some.
fn keeps_count(a: &Candidate, b: &Candidate) -> bool {
    let (Some((kind, n)), Some((other, m))) = (a.number, b.number) else { return false };
    let (numbers, pages) = (n as i64 - m as i64, a.page as i64 - b.page as i64);
    kind == other && numbers.signum() == pages.signum() && numbers.abs() >= pages.abs()
}

fn candidate(page: usize, line: usize, y: f32, top: bool, rank: usize, gap: f32, l: &Line) -> Candidate {
    let text = l.text();
    let words: Vec<&str> = text.split_whitespace().collect();
    let clean = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
    let number = |w: Option<&&str>| parse_number(&clean(w?));
    let number = number(words.first()).or_else(|| number(words.last()));
    // "I" and "mix" are words; as numbers they stand alone.
    let number = number.filter(|n| n.0 == Number::Arabic || words.len() == 1);
    let key = words.iter().map(|w| clean(w)).filter(|w| parse_number(w).is_none() && !w.is_empty());
    let key = key.collect::<Vec<_>>().join(" ").to_lowercase();
    // With its numbers: "Chapter 2" and "Chapter 3" are titles, not one running title.
    let label = label(l);
    Candidate { page, line, y, top, rank, key, label, number, size: l.size, gap }
}

fn label(line: &Line) -> String {
    line.text().split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn parse_number(word: &str) -> Option<(Number, usize)> {
    if word.is_empty() || word.len() > 7 {
        return None;
    }
    if word.bytes().all(|b| b.is_ascii_digit()) {
        return word.parse().ok().filter(|n| *n < 20_000).map(|n| (Number::Arabic, n));
    }
    let lower = word.to_ascii_lowercase();
    let value = |c| {
        Some(match c {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => return None,
        })
    };
    let digits: Vec<usize> = lower.chars().map(value).collect::<Option<_>>()?;
    let total = digits.iter().enumerate().fold(0i64, |sum, (i, &d)| {
        let less = digits.get(i + 1).is_some_and(|&next| next > d);
        sum + if less { -(d as i64) } else { d as i64 }
    });
    let total = usize::try_from(total).ok()?;
    (roman(total) == lower).then_some((Number::Roman, total))
}

/// The difference between printed number and position most pages agree on.
fn usual_offset(candidates: &[Candidate], kind: Number, pages: usize) -> Option<i64> {
    let mut offsets: Vec<i64> = candidates
        .iter()
        .filter_map(|c| c.number.filter(|n| n.0 == kind).map(|n| n.1 as i64 - c.page as i64))
        .collect();
    offsets.sort_unstable();
    let mut best = (0usize, 0i64);
    for run in offsets.chunk_by(|a, b| a == b) {
        best = best.max((run.len(), run[0]));
    }
    let needed = match kind {
        Number::Arabic => 3.max(pages / 20).min(12),
        Number::Roman => 3,
    };
    (best.0 >= needed.min(pages.max(2))).then_some(best.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbers() {
        assert_eq!(parse_number("xiv"), Some((Number::Roman, 14)));
        assert_eq!(parse_number("218"), Some((Number::Arabic, 218)));
        assert_eq!(parse_number("iiii"), None);
        assert_eq!(parse_number("civil"), None);
    }
}
