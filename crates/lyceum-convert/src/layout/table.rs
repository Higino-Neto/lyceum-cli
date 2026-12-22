//! Tables: column widths, cells across rows and columns, heads on every page.
use super::flow::{Context, Flow};
use super::galley::{Draw, Galley, Gap, Head, Part};
use super::style::{Break, Length, Style, Vertical, BOTTOM, LEFT, RIGHT, TOP};
use super::tree::{Block, Role, Table};
use std::sync::Arc;

/// Smallest letters, as a share of their size, a wide table may be set in.
const SMALLEST: f32 = 0.6;

struct Slot<'t> {
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
    block: &'t Block,
}

fn slots(table: &Table) -> (Vec<Slot<'_>>, usize) {
    let mut out = Vec::new();
    // For each column, the first row it is free again.
    let mut busy: Vec<usize> = Vec::new();
    for (row, line) in table.rows.iter().enumerate() {
        let mut column = 0;
        for cell in &line.cells {
            while busy.get(column).is_some_and(|&until| until > row) {
                column += 1;
            }
            let rows = cell.rows.min(table.rows.len() - row);
            if busy.len() < column + cell.columns {
                busy.resize(column + cell.columns, 0);
            }
            busy[column..column + cell.columns].fill(row + rows);
            out.push(Slot { row, column, rows, columns: cell.columns, block: &cell.block });
            column += cell.columns;
        }
    }
    (out, busy.len())
}

struct Columns {
    least: Vec<f32>,
    most: Vec<f32>,
    /// Between columns, and at both sides.
    gap: f32,
}

impl Columns {
    fn around(&self) -> f32 {
        self.gap * (self.least.len() + 1) as f32
    }

    /// Widths that add up to `total`, or to the least possible.
    fn widths(&self, total: f32) -> Vec<f32> {
        let total = total - self.around();
        let (least, most): (f32, f32) = (self.least.iter().sum(), self.most.iter().sum());
        let pairs = self.least.iter().zip(&self.most);
        if total >= most {
            let factor = total / most.max(0.01);
            self.most.iter().map(|m| m * factor).collect()
        } else if total <= least {
            let factor = total / least.max(0.01);
            self.least.iter().map(|m| m * factor).collect()
        } else {
            // Narrow columns get all they want; the wide ones share the rest.
            let mut widths: Vec<Option<f32>> = vec![None; self.least.len()];
            loop {
                let open = |w: &&Option<f32>| w.is_none();
                let count = widths.iter().filter(open).count().max(1);
                let taken: f32 = widths.iter().flatten().sum();
                let rest = total - taken;
                let reserved = |skip: usize| -> f32 {
                    let others = widths.iter().enumerate().filter(|(i, w)| w.is_none() && *i != skip);
                    others.map(|(i, _)| self.least[i]).sum()
                };
                let fits = |i: &usize| {
                    widths[*i].is_none()
                        && self.most[*i] <= rest / count as f32
                        && rest - self.most[*i] >= reserved(*i)
                };
                let Some(next) = (0..widths.len()).find(fits) else { break };
                widths[next] = Some(self.most[next]);
            }
            let rest = total - widths.iter().flatten().sum::<f32>();
            let open = || widths.iter().zip(pairs.clone()).filter(|w| w.0.is_none()).map(|w| w.1);
            let (least, most) = open().fold((0.0f32, 0.0f32), |a, b| (a.0 + b.0, a.1 + b.1));
            let share = ((rest - least) / (most - least).max(0.01)).clamp(0.0, 1.0);
            let wide = |(width, (a, b)): (&Option<f32>, (&f32, &f32))| width.unwrap_or(a + (b - a) * share);
            widths.iter().zip(pairs.clone()).map(wide).collect()
        }
    }
}

impl<'a> Flow<'_, 'a> {
    fn columns(&mut self, slots: &[Slot], count: usize, style: &Style, room: f32) -> Columns {
        let gap = if style.inherited.collapse { 0.0 } else { style.inherited.spacing.0.clamp(0.0, 20.0) };
        let mut columns = Columns { least: vec![0.0; count], most: vec![0.0; count], gap };
        let mut spanning: Vec<&Slot> = Vec::new();
        let mut sizes: Vec<(f32, f32)> = Vec::with_capacity(slots.len());
        for slot in slots {
            let (mut least, mut most) = self.extremes(slot.block, room);
            if let Length::Share(share) = slot.block.style.width {
                most = (share * room).max(least);
            }
            if let Length::Points(_) = slot.block.style.width {
                // A wish: the words come first.
                let mut free = (*slot.block.style).clone();
                free.width = Length::Auto;
                let wanted = most.min(room);
                let words = self.word_width(slot.block, free, room);
                least = words.min(wanted);
                most = wanted.max(words);
            }
            sizes.push((least, most));
            if slot.columns == 1 {
                columns.least[slot.column] = columns.least[slot.column].max(least);
                columns.most[slot.column] = columns.most[slot.column].max(most);
            }
        }
        for (slot, size) in slots.iter().zip(sizes) {
            if slot.columns > 1 {
                spanning.push(slot);
                let range = slot.column..slot.column + slot.columns;
                let inner = gap * (slot.columns - 1) as f32;
                for (list, wanted) in [(&mut columns.least, size.0), (&mut columns.most, size.1)] {
                    let have: f32 = list[range.clone()].iter().sum();
                    let lack = wanted - inner - have;
                    if lack > 0.0 {
                        let each = lack / slot.columns as f32;
                        list[range.clone()]
                            .iter_mut()
                            .for_each(|w| *w += if have > 0.0 { *w / have * lack } else { each });
                    }
                }
            }
        }
        for (least, most) in columns.least.iter().zip(&mut columns.most) {
            *most = most.max(*least).max(0.5);
        }
        columns
    }

    fn word_width(&mut self, block: &Block, free: Style, room: f32) -> f32 {
        use super::tree::Content;
        match &block.content {
            Content::Text(text) if text.objects.is_empty() => {
                let measured = super::lines::measure(&mut self.context.shaper, text, &free, &[]);
                measured.extremes().0 + free.edge(LEFT, room) + free.edge(RIGHT, room) + 0.1
            }
            _ => 0.0,
        }
    }

    pub fn table_extremes(&mut self, table: &Table, style: &Style, room: f32) -> (f32, f32) {
        let (slots, count) = slots(table);
        let columns = self.columns(&slots, count, style, room);
        let around = columns.around();
        (columns.least.iter().sum::<f32>() + around, columns.most.iter().sum::<f32>() + around)
    }

    pub fn table(&mut self, table: &Table, block: &Block, x: f32, width: f32, left: f32, right: f32) {
        let style = &block.style;
        let (slots, count) = slots(table);
        let below = style.inherited.caption_below
            || table.captions.first().is_some_and(|c| c.style.inherited.caption_below);
        if count == 0 {
            table.captions.iter().for_each(|c| self.block(c, x, width));
            return;
        }
        let columns = self.columns(&slots, count, style, width);
        let least = columns.least.iter().sum::<f32>() + columns.around();
        // A table that does not fit takes the margins, and then smaller letters.
        let (mut x, mut width) = (x, width);
        if least > width && (left > 0.0 || right > 0.0) {
            x -= left.max(0.0);
            width += left.max(0.0) + right.max(0.0);
        }
        let scale = (width / least).clamp(SMALLEST, 1.0);
        let room = width / scale;
        let natural = columns.most.iter().sum::<f32>() + columns.around();
        let total = match style.width.of(room) {
            Some(wanted) if wanted > 0.0 => wanted.max(least).min(room),
            _ => natural.min(room),
        };
        let total = total.min(style.max_width.of(room).unwrap_or(room).max(least)).min(room);
        let spare = (room - total) * scale;
        let centered = style.margin[LEFT] == Length::Auto && style.margin[RIGHT] == Length::Auto;
        let at = if centered {
            x + spare / 2.0
        } else if style.margin[LEFT] == Length::Auto || style.inherited.rtl {
            x + spare
        } else {
            x
        };
        let widths = columns.widths(total);
        // Captions as wide as the table, unless it is too narrow for them.
        let caption = |flow: &mut Self| {
            let wanted =
                table.captions.iter().map(|c| flow.extremes(c, width).1).fold(total * scale, f32::max);
            let wide =
                wanted.min(if total * scale < 0.5 * width { 0.7 * width } else { total * scale }).min(width);
            let from = (at + (total * scale - wide) / 2.0).min(x + width - wide).max(x);
            table.captions.iter().for_each(|c| flow.block(c, from, wide));
        };
        if !below {
            caption(self);
            self.keep |= !table.captions.is_empty();
        }
        let top = self.settle();
        let part = self.part;
        let (galley, head) = grid(self.context, part, table, &slots, &widths, columns.gap, style);
        let height = galley.height * scale;
        let first = self.out.items.len();
        self.out.append(galley, at, top, scale, true);
        if let Some((items, bottom)) = head {
            let bottom = bottom * scale;
            if bottom < 0.3 * self.context.page.1 && bottom < height {
                let items = first + items.start..first + items.end;
                self.out.heads.push(Head { items, top, bottom: top + bottom, until: top + height });
            }
        }
        self.y = top + height;
        if below {
            self.keep |= !table.captions.is_empty();
            caption(self);
        }
    }
}

type Heading = (std::ops::Range<usize>, f32);

/// The table at its own size, and the items and height of its head.
fn grid(
    context: &mut Context,
    part: u32,
    table: &Table,
    slots: &[Slot],
    widths: &[f32],
    gap: f32,
    style: &Style,
) -> (Galley, Option<Heading>) {
    let collapse = style.inherited.collapse;
    let page = context.page.1;
    let row_gap = if collapse { 0.0 } else { style.inherited.spacing.1.clamp(0.0, 20.0) };
    let rtl = style.inherited.rtl;
    let mut edges = vec![gap];
    for width in widths {
        edges.push(edges.last().unwrap_or(&0.0) + width + gap);
    }
    let whole: f32 = edges.last().copied().unwrap_or(0.0);
    let mut row_parts = Vec::with_capacity(table.rows.len());
    for _ in &table.rows {
        context.parts.push(Part { role: Some(Role::Row), parent: part });
        row_parts.push(context.parts.len() as u32 - 1);
    }
    // What each cell holds, and how tall it makes its rows.
    let mut heights = vec![0.0f32; table.rows.len()];
    let mut cells: Vec<(Galley, f32, f32, u32)> = Vec::with_capacity(slots.len());
    for slot in slots {
        let from = edges[slot.column];
        let width = edges[slot.column + slot.columns] - gap - from;
        let at = if rtl { whole - from - width } else { from };
        context.parts.push(Part { role: slot.block.role.clone(), parent: row_parts[slot.row] });
        let cell_part = context.parts.len() as u32 - 1;
        let edge: [f32; 4] = std::array::from_fn(|side| slot.block.style.edge(side, width));
        let inner = (width - edge[LEFT] - edge[RIGHT]).max(1.0);
        let mut flow = Flow::new(context, cell_part);
        flow.contents(&slot.block.content, &slot.block.style, 0.0, inner);
        let galley = flow.finish(true);
        let mut height = galley.height + edge[TOP] + edge[BOTTOM];
        if let Length::Points(wanted) = slot.block.style.height {
            height = height.max(wanted.min(0.5 * page));
        }
        if slot.rows == 1 {
            heights[slot.row] = heights[slot.row].max(height);
        }
        cells.push((galley, at, width, cell_part));
    }
    for (row, line) in table.rows.iter().enumerate() {
        if let Length::Points(wanted) = line.style.height {
            heights[row] = heights[row].max(wanted.min(0.5 * page));
        }
    }
    for (slot, cell) in slots.iter().zip(&cells) {
        if slot.rows > 1 {
            let style = &slot.block.style;
            let needed = cell.0.height + style.edge(TOP, cell.2) + style.edge(BOTTOM, cell.2);
            let have: f32 = heights[slot.row..slot.row + slot.rows].iter().sum::<f32>()
                + row_gap * (slot.rows - 1) as f32;
            heights[slot.row + slot.rows - 1] += (needed - have).max(0.0);
        }
    }
    let mut tops = vec![row_gap];
    for height in &heights {
        tops.push(tops.last().unwrap_or(&0.0) + height + row_gap);
    }
    let mut out = Galley { height: tops.last().copied().unwrap_or(0.0), ..Galley::default() };
    let heads = table.rows.iter().take_while(|r| r.head).count();
    let mut head = None;
    let mut filled = slots.iter().zip(cells).peekable();
    for (row, line) in table.rows.iter().enumerate() {
        let (top, bottom) = (tops[row], tops[row + 1] - row_gap);
        if row > 0 {
            let same = |b: Break| b == Break::Avoid;
            let keep =
                row <= heads || same(line.style.break_before) || same(table.rows[row - 1].style.break_after);
            let cost = if keep {
                400.0
            } else if row == 1 || row + 1 == table.rows.len() {
                30.0
            } else {
                0.0
            };
            let forced = line.style.break_before == Break::Always;
            out.gaps.push(Gap { end: top - row_gap, start: top, cost, forced });
        }
        for id in &line.anchors {
            let draw = Draw::Anchor(id.clone());
            out.items.push(super::galley::Item { top, bottom: top, part: row_parts[row], draw });
        }
        if let Some(color) = line.style.background {
            let draw = Draw::Fill { x: gap, width: whole - 2.0 * gap, color, radius: 0.0 };
            out.items.push(super::galley::Item { top, bottom, part: row_parts[row], draw });
        }
        while let Some((slot, (galley, at, width, cell_part))) = filled.next_if(|f| f.0.row == row) {
            let style: &Arc<Style> = &slot.block.style;
            let bottom = tops[slot.row + slot.rows] - row_gap;
            let mut flow = Flow::new(context, cell_part);
            flow.push(0.0, 0.0, Draw::Nothing);
            // Shared borders are drawn once, half over each cell.
            let grow =
                if collapse { 0.5 * style.border.iter().map(|b| b.size()).fold(0.0, f32::max) } else { 0.0 };
            flow.decorate(0, style, at - grow, width + 2.0 * grow, top - grow, bottom + grow);
            for id in &slot.block.anchors {
                flow.push(top, top, Draw::Anchor(id.clone()));
            }
            out.items.append(&mut flow.out.items);
            let free = bottom - top - style.edge(TOP, width) - style.edge(BOTTOM, width) - galley.height;
            let down = match style.vertical {
                // Side by side, long texts start together.
                Vertical::Middle if bottom - top > 0.4 * page => 0.0,
                Vertical::Middle => free / 2.0,
                Vertical::Bottom => free,
                _ => 0.0,
            };
            let y = top + style.edge(TOP, width) + down.max(0.0);
            // A row may part only when it would leave most of a page empty.
            let cuts = bottom - top > 0.4 * page;
            if cuts {
                let lines = galley
                    .items
                    .iter()
                    .filter(|i| matches!(i.draw, Draw::Text { .. } | Draw::Picture { .. }));
                out.solids.extend(lines.map(|i| (i.top + y, i.bottom + y)));
            } else {
                out.solids.push((top, bottom));
            }
            out.append(galley, at + style.edge(LEFT, width), y, 1.0, cuts);
        }
        if row + 1 == heads {
            head = Some((0..out.items.len(), tops[row + 1]));
        }
    }
    (out, head.filter(|_| heads < table.rows.len()))
}
