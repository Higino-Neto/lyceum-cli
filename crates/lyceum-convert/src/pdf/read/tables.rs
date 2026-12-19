//! Tables: drawn with lines, between two long lines, or only aligned.
use super::blocks::marker;
use super::extract::{Area, Glyph, Page};
use super::lines::{lines_of, median, Line};

#[derive(Debug, Default)]
pub struct Cell {
    pub lines: Vec<Line>,
    pub columns: usize,
    pub rows: usize,
    pub numeric: bool,
}

#[derive(Debug, Default)]
pub struct Table {
    pub rows: Vec<Vec<Cell>>,
    /// Rows at the top that name the columns.
    pub header: usize,
}

pub struct Found {
    pub area: Area,
    pub table: Table,
}

/// Finds the tables of a page and takes their letters and lines out of it.
pub fn take(page: &mut Page, lines: &[Line]) -> Vec<Found> {
    let mut found = Vec::new();
    for area in grids(&page.rules) {
        found.extend(from_grid(page, area).map(|table| Found { area, table }));
    }
    for area in between_rules(page, lines, &found) {
        found.extend(from_strips(page, area).map(|table| Found { area, table }));
    }
    for area in aligned(lines, &found) {
        found
            .extend(from_strips(page, area).filter(|t| t.rows.len() >= 3).map(|table| Found { area, table }));
    }
    for table in &found {
        let area = table.area.grow(1.5);
        page.glyphs.retain(|g| !area.contains(0.5 * (g.x0 + g.x1), g.y - 0.25 * g.size));
        page.rules.retain(|r| r.share_in(&area) < 0.9);
        page.fills.retain(|r| r.share_in(&area) < 0.9);
    }
    found
}

fn is_horizontal(rule: &Area) -> bool {
    rule.width() > rule.height()
}

/// Areas where lines cross into cells.
fn grids(rules: &[Area]) -> Vec<Area> {
    if rules.len() < 5 || rules.len() > 4000 {
        return Vec::new();
    }
    let mut groups: Vec<(Area, usize, usize)> = Vec::new();
    for rule in rules {
        let mut area = rule.grow(1.5);
        let (mut across, mut down) = if is_horizontal(rule) { (1, 0) } else { (0, 1) };
        // Joining two groups may make them reach a third.
        while let Some(i) = groups.iter().position(|g| g.0.touches(&area)) {
            let group = groups.swap_remove(i);
            area = area.union(&group.0);
            across += group.1;
            down += group.2;
        }
        groups.push((area, across, down));
    }
    let cells =
        groups.into_iter().filter(|g| g.1 >= 3 && g.2 >= 3 && g.0.width() > 40.0 && g.0.height() > 18.0);
    cells.map(|g| g.0.grow(-1.5)).collect()
}

/// Positions that are the same but for the thickness of the lines.
fn positions(values: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut values: Vec<f32> = values.collect();
    values.sort_by(f32::total_cmp);
    let mut out: Vec<(f32, usize)> = Vec::new();
    for value in values {
        match out.last_mut() {
            Some((mean, count)) if value - *mean < 3.0 => {
                *mean = (*mean * *count as f32 + value) / (*count + 1) as f32;
                *count += 1;
            }
            _ => out.push((value, 1)),
        }
    }
    out.into_iter().map(|v| v.0).collect()
}

fn inside<'p>(page: &'p Page, area: &Area) -> Vec<&'p Glyph> {
    let area = area.grow(1.5);
    page.glyphs.iter().filter(|g| area.contains(0.5 * (g.x0 + g.x1), g.y - 0.25 * g.size)).collect()
}

fn from_grid(page: &Page, area: Area) -> Option<Table> {
    let rules: Vec<&Area> = page.rules.iter().filter(|r| r.share_in(&area.grow(2.0)) > 0.9).collect();
    let middle = |r: &Area| if is_horizontal(r) { 0.5 * (r.y0 + r.y1) } else { 0.5 * (r.x0 + r.x1) };
    let mut xs = positions(rules.iter().filter(|r| !is_horizontal(r) && r.height() > 4.0).map(|r| middle(r)));
    let mut ys = positions(rules.iter().filter(|r| is_horizontal(r) && r.width() > 4.0).map(|r| middle(r)));
    // Open sides are common.
    for (list, from, to) in [(&mut xs, area.x0, area.x1), (&mut ys, area.y0, area.y1)] {
        if list.first().is_none_or(|v| v - from > 8.0) {
            list.insert(0, from);
        }
        if list.last().is_none_or(|v| to - v > 8.0) {
            list.push(to);
        }
    }
    let (columns, rows) = (xs.len() - 1, ys.len() - 1);
    if columns < 2 || rows < 2 || columns > 40 || rows > 200 {
        return None;
    }
    let covers = |from: f32, to: f32, at: f32, across: bool| {
        let length: f32 = rules
            .iter()
            .filter(|r| is_horizontal(r) == across && (middle(r) - at).abs() < 2.5)
            .map(|r| {
                let (a, b) = if across { (r.x0, r.x1) } else { (r.y0, r.y1) };
                (b.min(to) - a.max(from)).max(0.0)
            })
            .sum();
        length > 0.6 * (to - from)
    };
    // Cells without a line between them are one cell, when they form a rectangle.
    let mut owner: Vec<usize> = (0..rows * columns).collect();
    let mut spans = vec![(1usize, 1usize); rows * columns];
    for r in 0..rows {
        for c in 0..columns {
            let at = r * columns + c;
            if owner[at] != at {
                continue;
            }
            let mut wide = 1;
            while c + wide < columns
                && owner[at + wide] == at + wide
                && !covers(ys[r], ys[r + 1], xs[c + wide], false)
            {
                wide += 1;
            }
            let mut tall = 1;
            while r + tall < rows
                && (0..wide).all(|i| !covers(xs[c + i], xs[c + i + 1], ys[r + tall], true))
                && (1..wide).all(|i| !covers(ys[r + tall], ys[r + tall + 1], xs[c + i], false))
            {
                tall += 1;
            }
            spans[at] = (wide, tall);
            for i in 0..tall {
                for j in 0..wide {
                    owner[at + i * columns + j] = at;
                }
            }
        }
    }
    let mut cells: Vec<Vec<Glyph>> = vec![Vec::new(); rows * columns];
    let letters = inside(page, &area);
    if letters.len() < 4 {
        return None;
    }
    for g in letters {
        let (x, y) = (0.5 * (g.x0 + g.x1), g.y - 0.25 * g.size);
        let c = xs[1..columns].iter().filter(|v| **v < x).count();
        let r = ys[1..rows].iter().filter(|v| **v < y).count();
        cells[owner[r * columns + c]].push(*g);
    }
    let filled =
        (0..rows * columns).filter(|&i| owner[i] == i && cells[i].iter().any(|g| g.c != ' ')).count();
    let real = (0..rows * columns).filter(|&i| owner[i] == i).count();
    // A chart has lines too, but not words in most of its cells.
    if filled * 5 < real * 2 || real < 4 {
        return None;
    }
    let mut table = Table::default();
    for r in 0..rows {
        let row = (0..columns).map(|c| r * columns + c).filter(|&i| owner[i] == i).map(|i| {
            let mut cell = cell(&cells[i], page);
            (cell.columns, cell.rows) = spans[i];
            cell
        });
        table.rows.push(row.collect());
    }
    table.rows.retain(|r| !r.is_empty());
    // Boxes one under the other are a drawing.
    let wide = table.rows.iter().filter(|r| r.iter().filter(|c| !c.lines.is_empty()).count() >= 2).count();
    if wide < 2 && wide < table.rows.len() {
        return None;
    }
    let bold = |row: &Vec<Cell>| {
        row.iter().any(|c| !c.lines.is_empty())
            && row.iter().flat_map(|c| &c.lines).all(|l| l.mostly(|s| s.look.bold))
    };
    table.header = (bold(&table.rows[0]) && !table.rows.iter().all(bold)) as usize;
    Some(table)
}

fn cell(glyphs: &[Glyph], page: &Page) -> Cell {
    let lines = lines_of(glyphs, &page.fonts, false);
    let text: String = lines.iter().map(Line::text).collect();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let numeric = digits > 0 && digits * 2 >= text.chars().filter(|c| !c.is_whitespace()).count();
    Cell { lines, columns: 1, rows: 1, numeric }
}

/// Areas between long horizontal lines of the same width, as printed books do.
fn between_rules(page: &Page, lines: &[Line], found: &[Found]) -> Vec<Area> {
    let free = |a: &Area| !found.iter().any(|f| f.area.grow(3.0).touches(a));
    let mut long: Vec<&Area> =
        page.rules.iter().filter(|r| is_horizontal(r) && r.width() > 60.0 && free(r)).collect();
    long.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    if long.len() > 400 {
        return Vec::new();
    }
    let mut out: Vec<Area> = Vec::new();
    let mut used = vec![false; long.len()];
    for i in 0..long.len() {
        if used[i] {
            continue;
        }
        let same = |r: &Area| (r.x0 - long[i].x0).abs() < 4.0 && (r.x1 - long[i].x1).abs() < 4.0;
        let mut area = *long[i];
        let mut count = 1;
        for j in i + 1..long.len() {
            if !same(long[j]) {
                continue;
            }
            // All of the text in between has to look like cells.
            let part = Area::new(area.x0, area.y1, area.x1, long[j].y0);
            let within: Vec<&Line> = lines
                .iter()
                .filter(|l| l.area.x0 > part.x0 - 6.0 && l.area.x1 < part.x1 + 6.0)
                .filter(|l| l.baseline > part.y0 && l.baseline < part.y1 + 1.0)
                .collect();
            let split = within.iter().filter(|l| l.spans.iter().any(|s| s.apart)).count();
            if within.is_empty() && part.height() > 6.0
                || split * 2 < within.len() && count + within.len() > 2
            {
                break;
            }
            area = area.union(long[j]);
            used[j] = true;
            count += 1;
        }
        if count >= 2 && area.height() > 14.0 {
            out.push(area);
        }
    }
    out
}

/// Runs of lines whose parts stand one under the other.
fn aligned(lines: &[Line], found: &[Found]) -> Vec<Area> {
    let mut out = Vec::new();
    let mut at = 0;
    let parts = |l: &Line| 1 + l.spans.iter().filter(|s| s.apart).count();
    let free = |l: &Line| !found.iter().any(|f| l.area.share_in(&f.area.grow(2.0)) > 0.5);
    while at < lines.len() {
        let mut end = at;
        while end < lines.len()
            && parts(&lines[end]) >= 2
            && free(&lines[end])
            && (end == at
                || lines[end].column_index == lines[at].column_index
                    && (lines[end].size - lines[at].size).abs() < 1.0
                    && lines[end].baseline - lines[end - 1].baseline < 3.2 * lines[at].size)
        {
            end += 1;
        }
        let run = &lines[at..end];
        at = end.max(at + 1);
        if run.len() < 3 {
            continue;
        }
        let columns = median(run.iter().map(|l| parts(l) as f32).collect());
        let listed = run.iter().filter(|l| marker(&l.text()).is_some()).count() * 2 > run.len();
        let dotted = run.iter().filter(|l| l.text().contains("...") || l.text().contains(". . .")).count()
            * 2
            > run.len();
        let formulas = run.iter().filter(|l| l.spans.iter().any(|s| s.look.math)).count() * 3 > run.len();
        // Titles with a page number are the contents of the book.
        let contents = run.iter().filter(|l| {
            let last = l
                .spans
                .iter()
                .rposition(|s| s.apart)
                .map(|i| l.spans[i..].iter().map(|s| s.text.trim()).collect::<String>());
            let number = last.is_some_and(|t| {
                !t.is_empty() && t.len() <= 5 && t.chars().all(|c| c.is_ascii_digit() || "ivxlc".contains(c))
            });
            number && parts(l) <= 3
        });
        let contents = contents.count() * 2 > run.len();
        if listed || dotted || formulas || (contents && columns < 3.0) || (columns < 3.0 && run.len() < 4) {
            continue;
        }
        out.push(run.iter().map(|l| l.area).reduce(|a, b| a.union(&b)).unwrap_or_default());
    }
    out
}

/// Columns are the strips that stay empty through almost every row.
fn from_strips(page: &Page, area: Area) -> Option<Table> {
    let glyphs: Vec<Glyph> = inside(page, &area).into_iter().copied().collect();
    let lines = lines_of(&glyphs, &page.fonts, false);
    if lines.len() < 2 || lines.len() > 200 || glyphs.len() < 8 {
        return None;
    }
    let em = median(lines.iter().map(|l| l.size).collect()).max(3.0);
    let width = area.width().ceil().clamp(1.0, 5000.0) as usize;
    let mut cover = vec![0usize; width + 1];
    for line in &lines {
        let mut row = vec![false; width + 1];
        for span in &line.spans {
            // Words, so that the spaces inside a title do not count as empty.
            let from = (span.area.x0 - area.x0).max(0.0) as usize;
            let to = (span.area.x1 - area.x0).max(0.0) as usize;
            row[from.min(width)..=to.min(width)].fill(true);
        }
        cover.iter_mut().zip(row).for_each(|(c, r)| *c += r as usize);
    }
    let limit = lines.len() / 6;
    let mut edges: Vec<f32> = Vec::new();
    let mut at = 0;
    while at < cover.len() {
        let end = at + cover[at..].iter().take_while(|c| **c <= limit).count();
        if end > at && at > 0 && end < cover.len() && (end - at) as f32 >= 0.55 * em {
            edges.push(area.x0 + 0.5 * (at + end) as f32);
        }
        at = end.max(at + 1);
    }
    if edges.is_empty() || edges.len() > 30 {
        return None;
    }
    let columns = edges.len() + 1;
    let rules: Vec<f32> = page
        .rules
        .iter()
        .filter(|r| is_horizontal(r) && r.share_in(&area.grow(2.0)) > 0.9 && r.width() > 0.8 * area.width())
        .map(|r| r.y0)
        .collect();
    let mut table = Table::default();
    let mut long = 0;
    for line in &lines {
        // Parts of the line, each with the first and last column it touches.
        let mut row: Vec<(usize, usize, Vec<Glyph>)> = Vec::new();
        let mut members: Vec<Glyph> = glyphs
            .iter()
            .filter(|g| g.y >= line.area.y0 - 0.01 && (g.y - line.baseline).abs() < 0.7 * line.size)
            .filter(|g| nearest(&lines, g) == line.baseline)
            .copied()
            .collect();
        members.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let column = |x: f32| edges.iter().filter(|e| **e < x).count();
        for g in members {
            let here = column(0.5 * (g.x0 + g.x1));
            match row.last_mut() {
                Some((_, last, glyphs)) => {
                    let gap = glyphs.iter().rev().find(|p| p.c != ' ').map_or(0.0, |p| g.x0 - p.x1);
                    if here == *last || (g.c != ' ' && gap < 0.45 * em) {
                        *last = here;
                        glyphs.push(g);
                    } else if g.c != ' ' {
                        row.push((here, here, vec![g]));
                    }
                }
                None if g.c != ' ' => row.push((here, here, vec![g])),
                None => {}
            }
        }
        let mut cells = Vec::new();
        let mut next = 0;
        for (from, to, glyphs) in row {
            if from < next {
                continue;
            }
            (next..from).for_each(|_| cells.push(Cell { columns: 1, rows: 1, ..Cell::default() }));
            let mut cell = cell(&glyphs, page);
            long += (glyphs.len() > 60) as usize;
            cell.columns = to - from + 1;
            cells.push(cell);
            next = to + 1;
        }
        (next..columns).for_each(|_| cells.push(Cell { columns: 1, rows: 1, ..Cell::default() }));
        table.rows.push(cells);
    }
    // Long cells are columns of running text.
    if long * 4 > table.rows.len() {
        return None;
    }
    let kept: usize = table.rows.iter().flatten().flat_map(|c| &c.lines).map(Line::letters).sum();
    if kept < glyphs.iter().filter(|g| g.c != ' ').count() * 99 / 100 {
        return None;
    }
    // The first inner line closes the names of the columns.
    let mut inner: Vec<f32> =
        rules.into_iter().filter(|y| *y > lines[0].baseline && *y < lines[lines.len() - 1].area.y0).collect();
    inner.sort_by(f32::total_cmp);
    let header = inner.first().map_or(0, |y| lines.iter().filter(|l| l.baseline < *y + 1.0).count());
    table.header = if header * 2 <= lines.len() { header } else { 0 };
    Some(table)
}

fn nearest(lines: &[Line], g: &Glyph) -> f32 {
    let distance = |l: &&Line| (l.baseline - g.y).abs();
    lines.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).map_or(g.y, |l| l.baseline)
}
