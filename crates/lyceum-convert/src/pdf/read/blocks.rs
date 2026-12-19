//! Lines to paragraphs.
//!
//! Print leaves three signs of where a paragraph ends: a larger gap, an indented
//! line, or a line with room for the next word. Each is weighed against what is
//! usual in the column and in the document.
use super::extract::{is_rtl, Area};
use super::lines::{median, most_common, Line};
use super::tables::Table;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Debug)]
pub enum Content {
    Text(Vec<Line>),
    /// One source line for each line, indentation kept.
    Code(Vec<String>),
    /// A part of the page shown as a picture: a drawing, a photo, a formula.
    Figure {
        area: Area,
        caption: Option<Vec<Line>>,
        formula: Option<String>,
        picture: Option<usize>,
    },
    Table {
        table: Table,
        caption: Option<Vec<Line>>,
    },
}

#[derive(Debug)]
pub struct Block {
    pub content: Content,
    pub page: usize,
    /// Top of its first line.
    pub y: f32,
    pub size: f32,
    pub align: Align,
    /// The first line starts further in than the others would.
    pub indented: bool,
    /// Following lines start further in than the first.
    pub hanging: bool,
    /// Where its first line starts, in ems from the margin.
    pub start: f32,
    /// Extra margins of the whole block, in ems.
    pub inset: f32,
    /// More space before it than between lines.
    pub spaced: bool,
    /// Lines end where the author ended them.
    pub broken_lines: bool,
    /// Empty space after its last line.
    pub room: f32,
    /// Fills the page.
    pub whole: bool,
    pub heading: Option<usize>,
    pub note: bool,
    pub item: bool,
    pub column: usize,
    /// Set once the blocks are final enough for the contents to refer to them.
    pub id: usize,
}

impl Block {
    pub fn lines(&self) -> &[Line] {
        match &self.content {
            Content::Text(lines) => lines,
            _ => &[],
        }
    }

    pub fn text(&self) -> String {
        self.lines().iter().map(|l| l.text()).collect::<Vec<_>>().join(" ")
    }

    pub fn object(content: Content, page: usize, area: Area) -> Block {
        Block {
            content,
            page,
            y: area.y0,
            size: 0.0,
            align: Align::Center,
            indented: false,
            hanging: false,
            start: 0.0,
            inset: 0.0,
            spaced: true,
            broken_lines: false,
            room: f32::MAX,
            whole: false,
            heading: None,
            note: false,
            item: false,
            column: 0,
            id: 0,
        }
    }
}

/// What is usual in the whole document.
#[derive(Debug, Default)]
pub struct Habits {
    /// Size of the running text.
    pub size: f32,
    /// Distance between baselines for each size, in tenths of a point.
    leading: FxHashMap<i32, f32>,
    /// Paragraphs are told apart by an indented first line.
    pub indents: bool,
    /// How far in it starts, in ems.
    pub indent: f32,
    /// Most of the text is bold, so bold means nothing.
    pub bold: bool,
    pub justified: bool,
    /// Paragraphs are told apart by space between them.
    pub gaps: bool,
    /// Most lines start with a capital: a poem or a play.
    pub verse: bool,
}

impl Habits {
    pub fn of(pages: &[Vec<Line>]) -> Habits {
        let lines = || pages.iter().flatten();
        let mut weights: FxHashMap<i32, usize> = FxHashMap::default();
        for line in lines().filter(|l| !l.mostly(|s| s.look.mono)) {
            *weights.entry((line.size * 10.0).round() as i32).or_default() += line.letters();
        }
        // Near sizes are one size that was scaled or rounded.
        let around = |s: i32| (s - 3..=s + 3).filter_map(|k| weights.get(&k)).sum::<usize>();
        let size =
            weights.keys().copied().max_by_key(|&s| (around(s), weights[&s], s)).unwrap_or(100) as f32 / 10.0;
        let mut gaps: FxHashMap<i32, Vec<f32>> = FxHashMap::default();
        for page in pages {
            for pair in page.windows(2) {
                let gap = pair[1].baseline - pair[0].baseline;
                let same =
                    (pair[0].size - pair[1].size).abs() < 0.3 && pair[0].column_index == pair[1].column_index;
                if same && gap > 0.8 * pair[0].size && gap < 2.6 * pair[0].size {
                    gaps.entry((pair[0].size * 10.0).round() as i32).or_default().push(gap);
                }
            }
        }
        let leading = gaps
            .into_iter()
            .filter(|g| g.1.len() >= 4)
            .map(|(s, g)| (s, most_common(g.into_iter())))
            .collect();
        let mut habits = Habits { size, leading, ..Habits::default() };
        let body = || lines().filter(|l| (l.size - size).abs() < 0.4);
        let bold = body().filter(|l| l.mostly(|s| s.look.bold)).count();
        let capital = body().filter(|l| starts_with_capital(&l.text())).count();
        habits.verse = capital * 4 > body().count().max(8) * 3;
        habits.bold = bold * 2 > body().count().max(1);
        habits.learn_indents(pages);
        habits
    }

    fn learn_indents(&mut self, pages: &[Vec<Line>]) {
        let (mut indented, mut spaced, mut full, mut all) = (Vec::new(), 0usize, 0usize, 0usize);
        for page in pages {
            for column in columns(page) {
                let edges = Edges::of(column, self);
                for (i, line) in column.iter().enumerate().skip(1) {
                    if (line.size - self.size).abs() > 0.4 {
                        continue;
                    }
                    let before = &column[i - 1];
                    all += 1;
                    full += (edges.right - line.area.x1 < 0.25 * line.size) as usize;
                    let gap = line.baseline - before.baseline;
                    let inset = (line.area.x0 - edges.left) / line.size;
                    if (0.7..5.0).contains(&inset) && before.area.x0 - edges.left < 0.4 * line.size {
                        indented.push(inset);
                    }
                    spaced += (gap > 1.3 * self.leading(line.size) && inset < 0.4) as usize;
                }
            }
        }
        self.justified = full * 2 > all;
        self.gaps = spaced * 12 > all;
        self.indents = indented.len() > spaced && indented.len() >= 3;
        self.indent = if self.indents { most_common(indented.into_iter()).clamp(0.8, 3.0) } else { 0.0 };
    }

    pub fn leading(&self, size: f32) -> f32 {
        let key = (size * 10.0).round() as i32;
        let near = (0..=3).flat_map(|d| [key - d, key + d]).find_map(|k| self.leading.get(&k));
        let found = near.copied().unwrap_or(1.25 * size);
        // Of other sizes there may be only titles and lists, with space between them.
        if (size - self.size).abs() > 0.4 {
            found.min(1.5 * size)
        } else {
            found
        }
    }
}

/// Lines of one column, one after the other.
pub fn columns(lines: &[Line]) -> impl Iterator<Item = &[Line]> {
    lines.chunk_by(|a, b| a.column_index == b.column_index)
}

/// Where the lines of a column usually start and end.
#[derive(Clone, Copy, Debug)]
pub struct Edges {
    pub left: f32,
    pub right: f32,
}

impl Edges {
    pub fn of(lines: &[Line], habits: &Habits) -> Edges {
        let main: Vec<&Line> =
            lines.iter().filter(|l| (l.size - habits.size).abs() < 0.12 * habits.size).collect();
        let main: Vec<&Line> = if main.len() >= 3 { main } else { lines.iter().collect() };
        let frequent = |values: Vec<f32>, outer: fn(f32, f32) -> bool| {
            let needed = (values.len() / 10).max(2);
            let common = values
                .iter()
                .copied()
                .filter(|v| values.iter().filter(|o| (*o - v).abs() < 2.0).count() >= needed);
            let edge = common.reduce(|a, b| if outer(a, b) { a } else { b });
            edge.or_else(|| values.iter().copied().reduce(|a, b| if outer(a, b) { a } else { b }))
                .unwrap_or(0.0)
        };
        Edges {
            left: frequent(main.iter().map(|l| l.area.x0).collect(), |a, b| a < b),
            right: if habits.justified {
                frequent(main.iter().map(|l| l.area.x1).collect(), |a, b| a > b)
            } else {
                main.iter().map(|l| l.area.x1).fold(f32::MIN, f32::max).min(lines[0].column.x1)
            },
        }
    }
}

/// Width of the first word, which might have fitted in the line before.
pub fn first_word(line: &Line) -> f32 {
    let Some(span) = line.spans.first() else { return 0.0 };
    let text = span.text.as_str();
    let all = text.chars().count().max(1) as f32;
    let word = text.split(' ').next().unwrap_or("").chars().count() as f32;
    span.area.width() * word / all
}

/// Marks that start an item of a list.
pub fn marker(text: &str) -> Option<&str> {
    let first = text.split_whitespace().next()?;
    let bullet = matches!(
        first,
        "•" | "‣"
            | "▪"
            | "■"
            | "●"
            | "○"
            | "◦"
            | "–"
            | "—"
            | "►"
            | "▸"
            | "✓"
            | "∙"
            | "·"
            | "*"
            | "-"
            | "➢"
            | "◆"
            | "□"
    );
    let body = first.trim_start_matches(['(', '[']).trim_end_matches(['.', ')', ']', ':']);
    let closed = body.len() < first.len() && first.ends_with(['.', ')', ']']);
    let number = closed
        && !body.is_empty()
        && (body.bytes().all(|b| b.is_ascii_digit()) && body.len() <= 3
            || body.len() == 1 && body.bytes().all(|b| b.is_ascii_alphabetic())
            || body.len() <= 4 && body.bytes().all(|b| b"ivx".contains(&b)));
    (bullet || number).then_some(first)
}

pub fn is_bullet(mark: &str) -> bool {
    !mark.chars().any(char::is_alphanumeric)
}

/// Ends like a sentence does.
pub fn is_closed(text: &str) -> bool {
    text.trim_end()
        .trim_end_matches(['"', '”', '»', ')', '’', '\'', ']'])
        .ends_with(['.', '!', '?', ':', '…', ';', '。', '！', '？'])
}

fn starts_with_capital(text: &str) -> bool {
    text.trim_start_matches(|c: char| !c.is_alphanumeric()).starts_with(char::is_uppercase)
}

/// Lines that start with a capital and end short, one after the other, are
/// verse; prose fills its lines and starts few of them with a capital.
fn verse(lines: &[Line], edges: Edges, habits: &Habits) -> Vec<bool> {
    let mut out = vec![false; lines.len()];
    let starts = |l: &Line| {
        let text = l.text();
        let capital = starts_with_capital(&text);
        let inset = (l.area.x0 - edges.left) / l.size.max(1.0);
        // Where paragraphs are indented, such lines are dialogue.
        let paragraph = habits.indents && (inset - habits.indent).abs() < 0.3;
        capital && !paragraph && l.spans.iter().all(|s| !s.apart) && marker(&text).is_none()
    };
    let mut at = 0;
    while at < lines.len() {
        let count =
            lines[at..].iter().take_while(|l| starts(l) && (l.size - lines[at].size).abs() < 0.4).count();
        let run = &lines[at..at + count];
        let rooms: Vec<f32> = run.iter().map(|l| (edges.right - l.area.x1) / l.size.max(1.0)).collect();
        let full = rooms.iter().filter(|r| **r < 0.5).count();
        if habits.verse || count >= 4 && full * 5 <= count && median(rooms) > 2.0 {
            out[at..at + count].fill(true);
        }
        at += count.max(1);
    }
    out
}

struct Builder<'h> {
    habits: &'h Habits,
    edges: Edges,
    page: usize,
    verse: Vec<bool>,
}

impl Builder<'_> {
    /// Whether the next word would have fitted in this line.
    fn is_short(&self, line: &Line, next: Option<&Line>) -> bool {
        let em = line.size;
        let room = self.edges.right - line.area.x1;
        let word = next.map_or(2.0 * em, first_word);
        let slack = if self.habits.justified { 0.3 } else { 0.8 };
        room > word + (0.25 + slack) * em
    }

    /// Whether a paragraph ends in this line, judging by its length. Where
    /// paragraphs have an indent or space between them, and this one has none,
    /// a line has to be very short to count.
    fn ends_early(&self, line: &Line, next: &Line) -> bool {
        if !self.is_short(line, Some(next)) {
            return false;
        }
        if !self.habits.indents && !self.habits.gaps {
            return true;
        }
        let room = self.edges.right - line.area.x1;
        let width = self.edges.right - self.edges.left;
        if room > 0.5 * width {
            return true;
        }
        let capital = next.text().chars().find(|c| c.is_alphanumeric()).is_none_or(|c| !c.is_lowercase());
        capital && (room > 0.3 * width || is_closed(&line.text()) && room > 4.0 * line.size)
    }

    fn is_centered(&self, line: &Line) -> bool {
        let (left, right) = (line.area.x0 - self.edges.left, self.edges.right - line.area.x1);
        let em = line.size;
        // The first line of a paragraph may end anywhere.
        if self.habits.indents && (left / em - self.habits.indent).abs() < 0.2 {
            return false;
        }
        left > 1.5 * em && right > 1.5 * em && (left - right).abs() < (0.12 * (left + right)).max(1.2 * em)
    }

    fn ends_before(&self, lines: &[Line], at: usize, start: usize) -> bool {
        let (before, line) = (&lines[at - 1], &lines[at]);
        let em = line.size.max(before.size);
        if (before.size - line.size).abs() > (0.07 * em).max(0.45) {
            return true;
        }
        if self.verse[at] && (self.verse[at - 1] || self.habits.verse) {
            return true;
        }
        let lead = self.habits.leading(em);
        let gap = line.baseline - before.baseline;
        if gap > 1.28 * lead.max(0.9 * em) && gap > lead + 0.2 * em {
            return true;
        }
        let bold = |l: &Line| !self.habits.bold && l.mostly(|s| s.look.bold);
        if bold(before) != bold(line) && (self.is_short(before, None) || bold(before)) && before.letters() > 1
        {
            return true;
        }
        let centered = (self.is_centered(before), self.is_centered(line));
        if centered == (true, true) {
            return false;
        }
        if centered.0 != centered.1 && (centered.0 || self.is_short(before, Some(line))) {
            return true;
        }
        let text = line.text();
        let first = &lines[start];
        let like_first =
            || marker(&first.text()).is_some() && (first.area.x0 - line.area.x0).abs() < 0.5 * em;
        // "R. Salakhutdinov" in a reference looks like an item too.
        let after_end = || self.is_short(before, Some(line)) && is_closed(&before.text());
        if marker(&text).is_some_and(|m| is_bullet(m) || like_first() || after_end()) {
            return true;
        }
        let (inset, inset_before) = (line.area.x0 - self.edges.left, before.area.x0 - self.edges.left);
        let further = inset - inset_before;
        let opens = |inset: f32| self.habits.indents && (inset / em - self.habits.indent).abs() < 0.25;
        if at - 1 == start && opens(inset) && opens(inset_before) {
            // Two lines with the indent of a paragraph: each is one, unless the block is set in.
            let next = lines.get(at + 1).filter(|n| n.column_index == line.column_index);
            if is_closed(&before.text()) || next.is_some_and(|n| n.area.x0 - self.edges.left < 0.4 * em) {
                return true;
            }
        }
        if further > 0.55 * em && at - 1 == start {
            // Either a new paragraph starts, or the one that started before hangs.
            let next = lines.get(at + 1).filter(|n| n.column_index == line.column_index);
            let same = next.is_some_and(|n| (n.area.x0 - line.area.x0).abs() < 0.25 * em);
            let item = marker(&before.text()).is_some();
            let hangs = (!self.is_short(before, Some(line)) || item && !is_closed(&before.text()))
                && (item || (same && !self.is_short(line, next)) || !self.habits.indents);
            return !hangs;
        }
        if further > 0.55 * em {
            return true;
        }
        if further < -0.55 * em && at - 1 > start {
            // Back to the margin after hanging lines.
            let origin = lines[start].area.x0;
            let hung = before.area.x0 - origin > 0.55 * em && line.area.x0 - origin < 0.4 * em;
            if hung {
                return true;
            }
        }
        self.ends_early(before, line)
    }

    fn block(&self, lines: &[Line], before: Option<&Line>) -> Block {
        let (first, last) = (&lines[0], &lines[lines.len() - 1]);
        let em = first.size.max(1.0);
        let rest = &lines[1..];
        let left = rest.iter().map(|l| l.area.x0).reduce(f32::min).unwrap_or(first.area.x0);
        let centered = lines.iter().all(|l| self.is_centered(l));
        let at_end = lines.iter().all(|l| {
            self.edges.right - l.area.x1 < 0.6 * em
                && l.area.x0 - self.edges.left > 0.3 * (self.edges.right - self.edges.left)
        });
        let align = if centered {
            Align::Center
        } else if at_end
            && (lines.len() > 1
                || first.area.x0 - self.edges.left > 0.4 * (self.edges.right - self.edges.left))
        {
            Align::End
        } else {
            Align::Start
        };
        let offset = (first.area.x0 - left) / em;
        let inset = ((left - self.edges.left) / em).max(0.0);
        let lead = self.habits.leading(em);
        let start = align == Align::Start;
        let alone_in = rest.is_empty() && start && inset > 0.5;
        Block {
            page: self.page,
            y: first.area.y0,
            size: most_common(lines.iter().map(|l| l.size)),
            align,
            indented: start && (offset > 0.5 || alone_in && inset < 5.0),
            hanging: start && offset < -0.5,
            start: (first.area.x0 - self.edges.left) / em,
            inset: if start && !alone_in { inset } else { 0.0 },
            spaced: before.is_none_or(|b| first.baseline - b.baseline > 1.28 * lead),
            broken_lines: align != Align::Start && lines.len() > 1,
            room: if start { self.edges.right - last.area.x1 } else { f32::MAX },
            whole: false,
            heading: None,
            note: false,
            item: false,
            column: first.column_index,
            id: 0,
            content: Content::Text(lines.to_vec()),
        }
    }
}

/// A large first letter goes back to the line it starts.
pub fn drop_caps(lines: &mut Vec<Line>, habits: &Habits) {
    let mut at = 0;
    while at < lines.len() {
        let large = lines[at].spans.first().filter(|s| {
            let letters = s.text.trim().chars().count();
            s.size > 1.8 * habits.size
                && letters <= 2
                && s.text.trim().chars().all(|c| c.is_uppercase() || "“\"«".contains(c))
        });
        let Some(large) = large.cloned() else {
            at += 1;
            continue;
        };
        let alone = lines[at].spans.len() == 1;
        let top = large.area.y0 - 0.3 * habits.size;
        let beside = |l: &Line, own: bool| {
            let start = if own { l.spans.get(1).map_or(f32::MAX, |s| s.area.x0) } else { l.area.x0 };
            l.baseline > top
                && l.baseline < large.area.y1
                && start > large.area.x1 - 0.2 * large.size
                && start < large.area.x1 + 1.5 * habits.size
        };
        let rows: Vec<usize> = (0..lines.len())
            .filter(|&i| if i == at { !alone && beside(&lines[i], true) } else { beside(&lines[i], false) })
            .collect();
        let first = rows.iter().copied().min_by(|&a, &b| lines[a].baseline.total_cmp(&lines[b].baseline));
        let Some(first) = first.filter(|_| rows.len() >= 2) else {
            at += 1;
            continue;
        };
        for &row in &rows {
            lines[row].area.x0 = large.area.x0;
        }
        if !alone {
            let line = &mut lines[at];
            line.spans.remove(0);
            line.size = line.spans[0].size;
            line.area.y0 = line.baseline - 0.72 * line.size;
        }
        if let Some(span) = lines[first].spans.first_mut() {
            span.text.insert_str(0, large.text.trim());
        }
        if alone {
            lines.remove(at);
        } else {
            at += 1;
        }
    }
}

/// Text in a font of fixed width keeps its lines and its spaces.
fn is_code(line: &Line) -> bool {
    line.mostly(|s| s.look.mono) || (line.letters() > 0 && line.spans.iter().all(|s| s.look.mono))
}

fn code(lines: &[Line], habits: &Habits) -> Vec<String> {
    let letter = median(
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .map(|s| s.area.width() / s.text.trim_end().chars().count().max(1) as f32)
            .collect(),
    );
    let letter = letter.max(1.0);
    let left = lines.iter().map(|l| l.area.x0).fold(f32::MAX, f32::min);
    let gaps: Vec<f32> =
        lines.windows(2).map(|p| p[1].baseline - p[0].baseline).filter(|g| *g > 0.0).collect();
    let lead = if gaps.len() > 3 { most_common(gaps.into_iter()) } else { habits.leading(lines[0].size) };
    let mut out: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            let missing = ((line.baseline - lines[i - 1].baseline) / lead.max(1.0)).round() as i32 - 1;
            (0..missing.clamp(0, 3)).for_each(|_| out.push(String::new()));
        }
        let mut text = String::new();
        for span in &line.spans {
            let column = ((span.area.x0 - left) / letter).round().clamp(0.0, 200.0) as usize;
            let written = text.chars().count();
            let pad = column.saturating_sub(written);
            if text.is_empty() || span.apart || (pad > 0 && text.ends_with(' ')) {
                text.extend(std::iter::repeat_n(' ', pad));
            }
            text.push_str(&span.text);
        }
        out.push(text.trim_end().to_owned());
    }
    out
}

/// Text that runs from right to left is measured as if seen in a mirror.
pub fn mirror(lines: &mut [Line]) {
    let count = |l: &Line| l.spans.iter().flat_map(|s| s.text.chars()).filter(|c| is_rtl(*c)).count();
    let rtl: usize = lines.iter().map(count).sum();
    if rtl * 2 < lines.iter().map(Line::letters).sum::<usize>() || rtl == 0 {
        return;
    }
    for line in lines {
        for area in [&mut line.area, &mut line.column] {
            (area.x0, area.x1) = (-area.x1, -area.x0);
        }
    }
}

pub fn blocks(lines: &mut [Line], habits: &Habits, page: usize) -> Vec<Block> {
    mirror(lines);
    let mut out = Vec::new();
    for column in columns(lines) {
        let edges = Edges::of(column, habits);
        let builder = Builder { habits, edges, page, verse: verse(column, edges, habits) };
        let mut start = 0;
        while start < column.len() {
            let before = start.checked_sub(1).map(|i| &column[i]);
            let mut end = start + 1;
            if is_code(&column[start]) {
                let number = |l: &Line| l.text().trim().bytes().all(|b| b.is_ascii_digit());
                let goes_on = |i: usize| {
                    is_code(&column[i]) || number(&column[i]) && column.get(i + 1).is_some_and(is_code)
                };
                while end < column.len()
                    && goes_on(end)
                    && column[end].baseline - column[end - 1].baseline < 4.0 * column[end].size
                {
                    end += 1;
                }
                // A lone line of it may be a title or an address.
                if end - start > 1 || builder.is_short(&column[start], None) {
                    let lines = &column[start..end];
                    let mut block = builder.block(lines, before);
                    block.content = Content::Code(code(lines, habits));
                    block.align = Align::Start;
                    block.room = f32::MAX;
                    out.push(block);
                    start = end;
                    continue;
                }
                end = start + 1;
            }
            while end < column.len() && !is_code(&column[end]) && !builder.ends_before(column, end, start) {
                end += 1;
            }
            out.push(builder.block(&column[start..end], before));
            start = end;
        }
    }
    out
}

/// Short lines one under the other, as in verse or an address, are one block
/// with its lines kept.
pub fn gather_verse(blocks: Vec<Block>, habits: &Habits) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for block in blocks {
        let single = |b: &Block| b.lines().len() == 1 || (b.broken_lines && b.align == Align::Start);
        let joins = out.last().is_some_and(|last| {
            let same_start = match (last.lines().last(), block.lines().first()) {
                (Some(a), Some(b)) => (a.area.x0 - b.area.x0).abs() < 4.0 * a.size,
                _ => false,
            };
            single(last)
                && single(&block)
                && if last.page == block.page && last.column == block.column {
                    !block.spaced
                } else {
                    habits.verse && !is_closed(&last.text())
                }
                && last.align == Align::Start
                && block.align == Align::Start
                && same_start
                && (last.size - block.size).abs() < 0.3
                && last.heading.is_none()
                && block.heading.is_none()
                && !last.item
                && marker(&block.text()).is_none()
                && !block.item
                // Where paragraphs are indented, a run of indented lines is dialogue.
                && !(habits.indents && block.indented && (block.start - habits.indent).abs() < 0.3)
        });
        match (out.last_mut(), block.content) {
            (Some(Block { content: Content::Text(lines), broken_lines, room, .. }), Content::Text(more))
                if joins =>
            {
                lines.extend(more);
                *broken_lines = true;
                *room = f32::MAX;
            }
            (_, content) => out.push(Block { content, ..block }),
        }
    }
    out
}
