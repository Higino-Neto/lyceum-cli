//! Letters to lines of text, in reading order.
//!
//! Letters on one baseline form segments; a page is cut into columns where a
//! vertical strip stays empty between segments; segments of a column form lines.
use super::extract::{is_rtl, is_vowel, Area, Glyph, Page};
use super::fonts::Font;
use std::ops::Range;
use unicode_normalization::char::canonical_combining_class;

/// Look of a piece of text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub math: bool,
    pub small_caps: bool,
    /// 1 above the baseline, -1 below.
    pub rise: i8,
}

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub look: Look,
    pub area: Area,
    pub size: f32,
    pub font: u16,
    /// Position in the links of the page, plus one.
    pub link: u16,
    /// Shown as a picture of this part of the page, with the text as its description.
    pub drawn: bool,
    /// An empty space much wider than one between words comes before.
    pub apart: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub spans: Vec<Span>,
    /// From the top of the capitals to the bottom of the descenders.
    pub area: Area,
    pub baseline: f32,
    /// Size of most of its letters.
    pub size: f32,
    /// The column it belongs to.
    pub column: Area,
    pub column_index: usize,
    pub page: usize,
}

impl Line {
    pub fn text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    pub fn letters(&self) -> usize {
        self.spans.iter().flat_map(|s| s.text.chars()).filter(|c| !c.is_whitespace()).count()
    }

    /// Whether `test` holds for most of the letters.
    pub fn mostly(&self, test: impl Fn(&Span) -> bool) -> bool {
        let count = |s: &Span| s.text.chars().filter(|c| c.is_alphanumeric()).count();
        let all: usize = self.spans.iter().map(count).sum();
        let some: usize = self.spans.iter().filter(|s| test(s)).map(count).sum();
        all > 0 && some * 10 >= all * 8
    }
}

struct Segment {
    glyphs: Vec<u32>,
    area: Area,
    y: f32,
    size: f32,
}

/// Baselines that are the same but for rounding.
fn level(a: f32, b: f32, size: f32) -> bool {
    (a - b).abs() <= 0.12 * size
}

fn segments(glyphs: &[Glyph]) -> Vec<Segment> {
    // Pieces as the page draws them: most words come whole.
    let mut pieces: Vec<Range<usize>> = Vec::new();
    for (i, g) in glyphs.iter().enumerate() {
        let follows = pieces.last().is_some_and(|piece| {
            let last = &glyphs[piece.end - 1];
            let size = last.size.max(g.size);
            let gap = g.x0 - last.x1;
            (last.size - g.size).abs() < 0.1 * size
                && level(last.y, g.y, size)
                && (-0.3 * size..0.5 * size).contains(&gap)
        });
        match pieces.last_mut() {
            Some(piece) if follows => piece.end = i + 1,
            _ => pieces.push(i..i + 1),
        }
    }
    pieces.retain(|p| glyphs[p.clone()].iter().any(|g| g.c != ' '));
    let head = |p: &Range<usize>| &glyphs[p.start];
    pieces.sort_by(|a, b| head(a).y.total_cmp(&head(b).y));
    let mut out: Vec<Segment> = Vec::new();
    let mut at = 0;
    while at < pieces.len() {
        let first = head(&pieces[at]);
        let same = |p: &Range<usize>| (head(p).y - first.y).abs() <= 0.12 * first.size.max(head(p).size);
        let end = at + pieces[at..].iter().take_while(|p| same(p)).count().max(1);
        let row = &mut pieces[at..end];
        row.sort_by(|a, b| head(a).x0.total_cmp(&head(b).x0));
        let mut open: Option<Segment> = None;
        for piece in row.iter() {
            let letters = &glyphs[piece.clone()];
            let letters = match letters.iter().position(|g| g.c != ' ') {
                Some(start) => &letters[start..=letters.iter().rposition(|g| g.c != ' ').unwrap_or(start)],
                None => continue,
            };
            let area = letters.iter().map(Glyph::area).reduce(|a, b| a.union(&b)).unwrap_or_default();
            let size = letters[0].size;
            let joins = open.as_ref().is_some_and(|s| {
                let em = s.size.max(size);
                area.x0 - s.area.x1 < 0.7 * em && (s.size - size).abs() < 0.45 * em
            });
            match &mut open {
                Some(segment) if joins => {
                    segment.area = segment.area.union(&area);
                    segment.glyphs.extend(piece.clone().map(|i| i as u32));
                }
                _ => {
                    out.extend(open.take());
                    let glyphs = piece.clone().map(|i| i as u32).collect();
                    open = Some(Segment { glyphs, area, y: letters[0].y, size });
                }
            }
        }
        out.extend(open);
        at = end;
    }
    // The size of a segment is that of most of its letters.
    for segment in &mut out {
        segment.size = most_common(segment.glyphs.iter().map(|&i| glyphs[i as usize].size));
    }
    out
}

/// The value most of the numbers have, to a tenth.
pub fn most_common(values: impl Iterator<Item = f32>) -> f32 {
    let mut counts: Vec<(i32, usize)> = Vec::new();
    for value in values {
        let key = (value * 10.0).round() as i32;
        match counts.iter_mut().find(|c| c.0 == key) {
            Some(count) => count.1 += 1,
            None => counts.push((key, 1)),
        }
    }
    counts.into_iter().max_by_key(|c| (c.1, c.0)).map_or(0.0, |c| c.0 as f32 / 10.0)
}

pub fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
}

/// The empty strip that best tells two columns apart.
struct Gutter {
    x: f32,
    rows: Range<usize>,
    score: usize,
}

fn find_gutter(segments: &[Segment], region: &[usize]) -> Option<Gutter> {
    const ROWS: usize = 4;
    if region.len() < 2 * ROWS {
        return None;
    }
    let area = region.iter().map(|&i| segments[i].area).reduce(|a, b| a.union(&b))?;
    let size = median(region.iter().map(|&i| segments[i].size).collect()).max(1.0);
    let mut best: Option<Gutter> = None;
    let mut x = area.x0 + 6.0 * size;
    while x < area.x1 - 6.0 * size {
        let mut start = 0;
        for end in 0..=region.len() {
            let crosses = region.get(end).is_none_or(|&i| segments[i].area.x0 < x && segments[i].area.x1 > x);
            if !crosses {
                continue;
            }
            let run = &region[start..end];
            if run.len() >= 2 * ROWS {
                if let Some(score) = gutter_score(segments, run, x, size) {
                    if best.as_ref().is_none_or(|b| score > b.score) {
                        best = Some(Gutter { x, rows: start..end, score });
                    }
                }
            }
            start = end + 1;
        }
        x += 2.0;
    }
    best
}

/// Columns hold lines of running text; cells of a table and numbers of a list
/// do not, and are no reason to cut a page.
fn gutter_score(segments: &[Segment], run: &[usize], x: f32, size: f32) -> Option<usize> {
    let side = |left: bool| -> Option<(usize, f32)> {
        let list: Vec<&Segment> = run
            .iter()
            .map(|&i| &segments[i])
            .filter(|s| (s.area.x1 <= x) == left && s.size > 0.7 * size)
            .collect();
        if list.len() < 4 {
            return None;
        }
        let area = list.iter().map(|s| s.area).reduce(|a, b| a.union(&b))?;
        let width = median(list.iter().map(|s| s.area.width()).collect());
        let letters = median(list.iter().map(|s| s.glyphs.len() as f32).collect());
        let starts = median(list.iter().map(|s| s.area.x0).collect());
        let aligned = list.iter().filter(|s| (s.area.x0 - starts).abs() < 2.5 * size).count();
        let good = width > 0.45 * area.width() && letters >= 14.0 && aligned * 10 >= list.len() * 6;
        let mut rows = list.len();
        rows -= list.windows(2).filter(|p| level(p[0].y, p[1].y, size)).count();
        (good && rows >= 4).then_some((rows, if left { area.x1 } else { area.x0 }))
    };
    let (left, right) = (side(true)?, side(false)?);
    let gap = right.1 - left.1;
    (gap >= (0.7 * size).max(5.0)).then_some(left.0.min(right.0) * 100 + gap.min(60.0) as usize)
}

const MAX_CUTS: usize = 8;

/// Small text beside the column of a page is a note in its margin. Returns the
/// rest, and the notes of each side.
fn margins(segments: &[Segment]) -> (Vec<usize>, Vec<Vec<usize>>) {
    let all = || (0..segments.len()).collect::<Vec<usize>>();
    let size = most_common(segments.iter().flat_map(|s| std::iter::repeat_n(s.size, s.glyphs.len())));
    let body: Vec<&Segment> =
        segments.iter().filter(|s| (s.size - size).abs() < 0.3 && s.glyphs.len() >= 20).collect();
    if body.len() < 6 {
        return (all(), Vec::new());
    }
    let left = body.iter().map(|s| s.area.x0).fold(f32::MAX, f32::min);
    let right = body.iter().map(|s| s.area.x1).fold(f32::MIN, f32::max);
    let top = body.iter().map(|s| s.y).fold(f32::MAX, f32::min) - 2.0 * size;
    let bottom = body.iter().map(|s| s.y).fold(f32::MIN, f32::max) + 2.0 * size;
    let side = |s: &Segment| {
        let small = s.size < 0.93 * size && s.y > top && s.y < bottom;
        if small && s.area.x0 > right + 0.4 * size {
            2
        } else if small && s.area.x1 < left - 0.4 * size {
            1
        } else {
            0
        }
    };
    let of =
        |which: usize| all().into_iter().filter(|&i| side(&segments[i]) == which).collect::<Vec<usize>>();
    let notes: Vec<Vec<usize>> = [1, 2]
        .map(of)
        .into_iter()
        .filter(|n| n.iter().map(|&i| segments[i].glyphs.len()).sum::<usize>() >= 12)
        .collect();
    let taken: Vec<usize> = notes.iter().flatten().copied().collect();
    (all().into_iter().filter(|i| !taken.contains(i)).collect(), notes)
}

/// Cuts a region into columns, in reading order.
fn cut(segments: &[Segment], region: Vec<usize>, depth: usize, out: &mut Vec<Vec<usize>>) {
    if region.is_empty() {
        return;
    }
    let gutter = if depth < MAX_CUTS { find_gutter(segments, &region) } else { None };
    let Some(Gutter { x, rows, .. }) = gutter else {
        out.push(region);
        return;
    };
    let (left, right) = region[rows.clone()].iter().partition(|&&i| segments[i].area.x1 <= x);
    cut(segments, region[..rows.start].to_vec(), depth + 1, out);
    cut(segments, left, depth + 1, out);
    cut(segments, right, depth + 1, out);
    cut(segments, region[rows.end..].to_vec(), depth + 1, out);
}

/// The lines of a page, in reading order.
pub fn lines(page: &Page) -> Vec<Line> {
    lines_of(&page.glyphs, &page.fonts, true)
}

/// Lines of some letters, with or without looking for columns.
pub fn lines_of(glyphs: &[Glyph], fonts: &[Font], columns: bool) -> Vec<Line> {
    let mut segments = segments(glyphs);
    segments.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.area.x0.total_cmp(&b.area.x0)));
    let mut regions = Vec::new();
    let (main, margins) =
        if columns { margins(&segments) } else { ((0..segments.len()).collect(), Vec::new()) };
    cut(&segments, main, if columns { 0 } else { MAX_CUTS }, &mut regions);
    regions.extend(margins);
    let mut out: Vec<Line> = Vec::new();
    for (index, region) in regions.iter().enumerate() {
        let column = region.iter().map(|&i| segments[i].area).reduce(|a, b| a.union(&b)).unwrap_or_default();
        let mut rows = rows(&segments, region);
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (baseline, members) in rows {
            let letters =
                members.iter().flat_map(|&i| &segments[i].glyphs).map(|&i| glyphs[i as usize]).collect();
            if let Some(mut line) = line(letters, baseline, fonts) {
                line.column = column;
                line.column_index = index;
                out.push(line);
            }
        }
    }
    out
}

/// Segments that form a line: those on one baseline, with the small ones that
/// hang above or below it.
fn rows(segments: &[Segment], region: &[usize]) -> Vec<(f32, Vec<usize>)> {
    let mut rows: Vec<(f32, f32, Area, Vec<usize>)> = Vec::new();
    // Large first, so that small ones find where they belong.
    let mut order: Vec<usize> = region.to_vec();
    let main = most_common(
        region.iter().flat_map(|&i| std::iter::repeat_n(segments[i].size, segments[i].glyphs.len())),
    );
    order.sort_by(|&a, &b| {
        let (a, b) = (segments[a].size, segments[b].size);
        let small = |s: f32| s < 0.86 * main;
        let by_size = if small(a) && small(b) { b.total_cmp(&a) } else { std::cmp::Ordering::Equal };
        small(a).cmp(&small(b)).then(by_size)
    });
    for &i in &order {
        let s = &segments[i];
        let home = rows.iter_mut().find(|(y, size, area, _)| {
            if level(*y, s.y, size.min(s.size)) {
                return true;
            }
            let em = *size;
            let offset = *y - s.y;
            let near = s.area.x0 < area.x1 + 0.35 * em && s.area.x1 > area.x0 - 0.35 * em;
            s.size < 0.86 * em && near && s.glyphs.len() <= 12 && (-0.36 * em..0.62 * em).contains(&offset)
        });
        match home {
            Some((_, _, area, members)) => {
                *area = area.union(&s.area);
                members.push(i);
            }
            None => rows.push((s.y, s.size, s.area, vec![i])),
        }
    }
    rows.into_iter().map(|r| (r.0, r.3)).collect()
}

/// Puts each vowel right before the letter it is drawn on, so that reading the
/// line backwards finds it after.
fn settle_vowels(glyphs: &mut Vec<Glyph>) {
    let (mut vowels, letters): (Vec<Glyph>, Vec<Glyph>) = glyphs.iter().partition(|g| is_vowel(g.c));
    if vowels.is_empty() || letters.is_empty() {
        return;
    }
    vowels.sort_by_key(|v| std::cmp::Reverse(canonical_combining_class(v.c)));
    let mut homes: Vec<Vec<Glyph>> = vec![Vec::new(); letters.len()];
    for vowel in vowels {
        let middle = 0.5 * (vowel.x0 + vowel.x1);
        let distance = |g: &Glyph| (g.x0 - middle).max(middle - g.x1).max(0.0);
        let near = letters.iter().enumerate().filter(|l| is_rtl(l.1.c));
        let home = near.min_by(|a, b| distance(a.1).total_cmp(&distance(b.1))).map_or(0, |l| l.0);
        let x = letters[home].x0;
        homes[home].push(Glyph { x0: x, x1: x, ..vowel });
    }
    *glyphs = homes
        .into_iter()
        .zip(letters)
        .flat_map(|(mut home, letter)| {
            home.push(letter);
            home
        })
        .collect();
}

fn line(mut glyphs: Vec<Glyph>, baseline: f32, fonts: &[Font]) -> Option<Line> {
    glyphs.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    super::extract::join_accents(&mut glyphs);
    let visible = || glyphs.iter().filter(|g| g.c != ' ');
    let size = most_common(visible().map(|g| g.size));
    let area = visible().filter(|g| g.size > 0.8 * size).map(Glyph::area).reduce(|a, b| a.union(&b))?;
    let area =
        visible().map(Glyph::area).fold(area, |a, g| Area { x0: a.x0.min(g.x0), x1: a.x1.max(g.x1), ..a });
    let rtl = visible().filter(|g| is_rtl(g.c)).count() * 2 > visible().count();
    if rtl {
        settle_vowels(&mut glyphs);
    }
    let spaced = spacing(&glyphs, size);
    let mut spans: Vec<Span> = Vec::new();
    let mut last: Option<Glyph> = None;
    let mut pending = false;
    for (g, space_before) in glyphs.iter().zip(spaced) {
        if g.c == ' ' {
            pending = true;
            continue;
        }
        let gap = last.map_or(0.0, |l| g.x0 - l.x1);
        // A space wider than any word space belongs to a table or a tab stop.
        let apart = last.is_some() && gap > 1.7 * size;
        let space = last.is_some() && (apart || space_before || (pending && gap > 0.04 * size));
        pending = false;
        let font = &fonts[g.font as usize];
        let offset = baseline - g.y;
        let small = g.size < 0.86 * size;
        let rise = match offset / size.max(0.1) {
            o if small && o > 0.15 => 1,
            o if small && o < -0.06 => -1,
            _ => 0,
        };
        let look = Look {
            bold: font.bold,
            italic: font.italic,
            mono: font.mono,
            math: font.math,
            small_caps: font.small_caps,
            rise,
        };
        let joins = |s: &Span| {
            s.look == look
                && !apart
                && (g.c == '\u{FFFD}') == s.text.starts_with('\u{FFFD}')
                && s.link == g.link
                && (s.font == g.font || (s.size - g.size).abs() < 0.3)
        };
        match spans.last_mut() {
            Some(span) if joins(span) => {
                if space {
                    span.text.push(' ');
                }
                span.text.push(g.c);
                span.area = span.area.union(&g.area());
            }
            before => {
                if let (Some(before), true) = (before, space) {
                    before.text.push(' ');
                }
                let (area, size) = (g.area(), g.size);
                spans.push(Span {
                    text: g.c.into(),
                    look,
                    area,
                    size,
                    font: g.font,
                    link: g.link,
                    drawn: false,
                    apart,
                });
            }
        }
        last = Some(*g);
    }
    if rtl {
        spans.reverse();
        spans.iter_mut().for_each(|s| s.text = logical(&s.text));
        // Spaces were at the end of each span as seen, now its start.
        for i in (0..spans.len()).filter(|&i| spans[i].text.starts_with(' ')).collect::<Vec<_>>() {
            spans[i].text.remove(0);
            if i > 0 && !spans[i - 1].text.ends_with(' ') {
                spans[i - 1].text.push(' ');
            }
        }
    }
    if rtl && opens_backwards(&spans) {
        // Some files give the brackets as they are read, some as they are seen.
        spans.iter_mut().for_each(|s| s.text = s.text.chars().map(mirrored).collect());
    }
    Some(Line { spans, area, baseline, size, ..Line::default() })
}

fn mirrored(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '«' => '»',
        '»' => '«',
        c => c,
    }
}

fn opens_backwards(spans: &[Span]) -> bool {
    let mut brackets = spans.iter().flat_map(|s| s.text.chars()).filter(|c| "()[]".contains(*c));
    brackets.next().is_some_and(|c| ")]".contains(c)) && brackets.any(|c| "([".contains(c))
}

/// Right-to-left text comes as it is seen; puts it in the order it is read.
fn logical(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().rev().collect();
    let keeps = |c: char| c.is_alphanumeric() && !is_rtl(c);
    let mut at = 0;
    while at < chars.len() {
        if keeps(chars[at]) {
            let mut end = at;
            for (i, &c) in chars.iter().enumerate().skip(at) {
                if keeps(c) {
                    end = i;
                } else if is_rtl(c) || c == ' ' {
                    break;
                }
            }
            chars[at..=end].reverse();
            at = end;
        } else {
            chars[at] = mirrored(chars[at]);
        }
        at += 1;
    }
    chars.into_iter().collect()
}

/// For each letter, whether the empty space before it is one between words.
fn spacing(glyphs: &[Glyph], size: f32) -> Vec<bool> {
    let gaps: Vec<f32> = std::iter::once(0.0)
        .chain(glyphs.windows(2).map(|p| {
            if p[0].c == ' ' || p[1].c == ' ' {
                0.0
            } else {
                (p[1].x0 - p[0].x1) / size
            }
        }))
        .collect();
    let typed = glyphs.iter().filter(|g| g.c == ' ').count();
    let mut inside: Vec<f32> = gaps.iter().copied().skip(1).filter(|g| *g > -0.5).collect();
    // Letters set apart for effect, as in T I T L E S.
    let usual = if inside.len() >= 4 {
        let quarter = inside.len() / 4;
        *inside.select_nth_unstable_by(quarter, f32::total_cmp).1
    } else {
        0.0
    };
    let stretched = usual > 0.08;
    // Where the file writes its spaces, an unwritten one must be evident.
    let base: f32 = if typed * 12 >= glyphs.len().max(1) { 0.19 } else { 0.16 };
    let threshold = if stretched { usual + base.max(0.5 * usual) } else { base };
    let wide = |c: char| {
        ('\u{2E80}'..='\u{9FFF}').contains(&c) || ('\u{AC00}'..='\u{D7AF}').contains(&c) || c >= '\u{20000}'
    };
    let mut out = Vec::with_capacity(gaps.len());
    for (i, gap) in gaps.iter().enumerate() {
        let ideographs = i > 0 && wide(glyphs[i].c) && wide(glyphs[i - 1].c);
        // Letters of two fonts are two words, or a variable beside one.
        let mixed = i > 0
            && glyphs[i].font != glyphs[i - 1].font
            && glyphs[i].c.is_alphabetic()
            && glyphs[i - 1].c.is_alphabetic();
        let same_height = i > 0
            && (glyphs[i].y - glyphs[i - 1].y).abs() < 0.05 * size
            && (glyphs[i].size - glyphs[i - 1].size).abs() < 0.1 * size;
        let limit = if ideographs {
            0.9
        } else if mixed && same_height && !stretched {
            0.11
        } else {
            threshold
        };
        out.push(i > 0 && *gap > limit);
    }
    out
}
