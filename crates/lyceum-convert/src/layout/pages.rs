//! Cuts the column of a chapter into pages.
use super::galley::{Draw, Galley, Gap};

/// What empty space at the foot of a page costs: the square of its share, times this.
const EMPTY: f32 = 300.0;

pub(crate) struct Page {
    pub top: f32,
    pub bottom: f32,
    /// Table head to draw again at the top, and the room it takes.
    pub head: Option<(usize, f32)>,
}

/// Every page but the last ends at one of the gaps, unless something is taller than a page.
pub(crate) fn cut(galley: &Galley, height: f32) -> Vec<Page> {
    let gaps = valid_gaps(galley);
    let mut pages = Vec::new();
    let mut top = 0.0;
    let mut next = 0;
    loop {
        let head = galley.heads.iter().position(|h| h.bottom <= top + 0.1 && top < h.until - 1.0);
        let head = head.map(|i| (i, galley.heads[i].bottom - galley.heads[i].top));
        let room = height - head.map_or(0.0, |h| h.1);
        let limit = top + room + 0.05;
        while next < gaps.len() && gaps[next].start <= top + 0.01 {
            next += 1;
        }
        let ahead = || gaps[next..].iter().filter(|g| g.start > top + 0.01);
        let forced = ahead().find(|g| g.forced);
        if galley.height <= limit && forced.is_none() {
            pages.push(Page { top, bottom: galley.height, head });
            return pages;
        }
        let chosen = match forced.filter(|g| g.end <= limit) {
            Some(gap) => Some(*gap),
            None => {
                let fits = ahead().take_while(|g| g.start <= limit + height).filter(|g| g.end <= limit);
                let cost = |g: &Gap| g.cost + EMPTY * ((limit - g.end) / room).powi(2);
                fits.min_by(|a, b| cost(a).total_cmp(&cost(b))).copied()
            }
        };
        let (bottom, start) = match chosen.filter(|g| g.start > top + 0.01) {
            Some(gap) => (gap.end, gap.start),
            None => {
                let y = between_lines(galley, top, limit).unwrap_or(limit - 0.05);
                (y, y)
            }
        };
        pages.push(Page { top, bottom, head });
        top = start;
        if top >= galley.height - 0.01 {
            return pages;
        }
    }
}

/// Gaps in order, without those that something crosses.
fn valid_gaps(galley: &Galley) -> Vec<Gap> {
    let mut gaps = galley.gaps.clone();
    gaps.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.end.total_cmp(&b.end)));
    if galley.solids.is_empty() {
        return gaps;
    }
    let mut solids = galley.solids.clone();
    solids.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut open: Vec<(f32, f32)> = Vec::new();
    let mut next = 0;
    gaps.retain_mut(|gap| {
        while next < solids.len() && solids[next].0 < gap.start - 0.05 {
            open.push(solids[next]);
            next += 1;
        }
        open.retain(|s| s.1 > gap.end);
        if open.iter().any(|s| s.1 > gap.start + 0.05) {
            return gap.forced;
        }
        gap.end = open.iter().map(|s| s.1).fold(gap.end, f32::max).min(gap.start);
        true
    });
    gaps
}

/// The last height before `limit` that cuts no line of text.
fn between_lines(galley: &Galley, top: f32, limit: f32) -> Option<f32> {
    let mut y = limit;
    for _ in 0..50 {
        let crossed = galley.items.iter().filter(|i| {
            matches!(i.draw, Draw::Text { .. } | Draw::Picture { .. })
                && i.top < y - 0.05
                && i.bottom > y + 0.05
        });
        let above = crossed.map(|i| i.top).fold(f32::INFINITY, f32::min);
        if above.is_infinite() {
            return Some(y);
        }
        if above <= top + 0.2 * (limit - top) {
            return None;
        }
        y = above;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn galley(gaps: &[(f32, f32, f32, bool)], height: f32) -> Galley {
        let gaps = gaps.iter().map(|&(end, start, cost, forced)| Gap { end, start, cost, forced }).collect();
        Galley { gaps, height, ..Galley::default() }
    }

    fn cuts(galley: &Galley) -> Vec<(f32, f32)> {
        cut(galley, 100.0).iter().map(|p| (p.top, p.bottom)).collect()
    }

    #[test]
    fn chooses_the_best_gap() {
        assert_eq!(cuts(&galley(&[(50.0, 60.0, 0.0, false)], 90.0)), [(0.0, 90.0)]);
        let plain = galley(&[(50.0, 50.0, 0.0, false), (90.0, 95.0, 0.0, false)], 120.0);
        assert_eq!(cuts(&plain), [(0.0, 90.0), (95.0, 120.0)]);
        // A heading at the foot goes to the next page with its text.
        let heading = galley(&[(80.0, 85.0, 0.0, false), (95.0, 96.0, 1000.0, false)], 150.0);
        assert_eq!(cuts(&heading), [(0.0, 80.0), (85.0, 150.0)]);
        let forced = galley(&[(20.0, 30.0, 0.0, true), (90.0, 90.0, 0.0, false)], 100.0);
        assert_eq!(cuts(&forced), [(0.0, 20.0), (30.0, 100.0)]);
    }

    #[test]
    fn never_stops_on_tall_content() {
        assert_eq!(cuts(&galley(&[], 250.0)).len(), 3);
        let mut crossed = galley(&[(50.0, 50.0, 0.0, false), (90.0, 90.0, 0.0, false)], 120.0);
        crossed.solids.push((60.0, 110.0));
        assert_eq!(cuts(&crossed)[0], (0.0, 50.0));
    }
}
