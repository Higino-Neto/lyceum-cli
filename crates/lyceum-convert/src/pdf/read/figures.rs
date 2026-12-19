//! Photos, drawings and charts: what is drawn together is one figure, with the
//! labels that belong to it.
use super::blocks::Habits;
use super::extract::{Area, Page};
use super::lines::Line;
use rustc_hash::{FxHashMap, FxHashSet};

pub struct Figure {
    pub area: Area,
    /// Order of the picture among those of the page, when the figure is nothing else.
    pub picture: Option<usize>,
}

/// Pictures that repeat on many pages are part of the design, not of the text.
pub fn decoration(pages: &[Page]) -> FxHashSet<u128> {
    let mut seen: FxHashMap<u128, usize> = FxHashMap::default();
    for page in pages {
        let keys: FxHashSet<u128> = page.pictures.iter().map(|p| p.key).collect();
        keys.into_iter().for_each(|k| *seen.entry(k).or_default() += 1);
    }
    let many = (pages.len() / 20).max(4);
    seen.into_iter().filter(|s| s.1 > many).map(|s| s.0).collect()
}

/// A page that is the picture of a page. Its letters, if any, were recognised
/// by a program and lie under the picture.
pub fn is_scan(page: &Page) -> bool {
    let whole = page.width * page.height;
    let covered: f32 = page.pictures.iter().map(|p| p.area.size()).sum();
    covered > 0.7 * whole && (page.glyphs.len() < 40 || page.hidden * 10 > page.glyphs.len() * 8)
}

/// Recognised text with so many strange words that only the picture is of use,
/// as happens to pages full of formulas.
pub fn is_garbled(page: &Page) -> bool {
    let text: String = {
        let mut out = String::new();
        let mut last: Option<&super::extract::Glyph> = None;
        for g in &page.glyphs {
            if last.is_some_and(|l| (l.y - g.y).abs() > 0.5 * g.size || (g.x0 - l.x1) > 0.2 * g.size) {
                out.push(' ');
            }
            out.push(g.c);
            last = Some(g);
        }
        out
    };
    let (mut all, mut good) = (0, 0);
    for word in text.split_whitespace() {
        let bare = word.trim_matches(|c: char| c.is_ascii_punctuation() || "“”‘’«»—–…•".contains(c));
        let letters = bare.chars().count();
        let plain = bare.chars().all(|c| c.is_alphabetic() || matches!(c, '-' | '’' | '\''));
        let number = !bare.is_empty()
            && bare.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ':' | '/' | '-'));
        let short = letters == 1 && "aeoiyàéóAEOIYÀÉÓ".contains(bare);
        all += 1;
        good += (number || plain && (letters >= 2 || short)) as usize;
    }
    all > 20 && good * 100 < all * 78
}

struct Cluster {
    area: Area,
    pictures: Vec<usize>,
    shapes: usize,
    strokes: usize,
}

pub fn is_caption(text: &str) -> bool {
    const WORDS: [&str; 16] = [
        "figure",
        "fig",
        "figura",
        "table",
        "tabela",
        "tab",
        "tableau",
        "tabla",
        "abbildung",
        "abb",
        "tabelle",
        "chart",
        "gráfico",
        "quadro",
        "algorithm",
        "illustration",
    ];
    let mut words = text.split_whitespace();
    let Some(first) = words.next() else { return false };
    let name = first.trim_end_matches(['.', ':']).to_lowercase();
    WORDS.contains(&name.as_str())
        && words.next().is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit() || "IVX".contains(c)))
}

/// Takes the figures out of a page, with the letters drawn in them.
pub fn take(page: &mut Page, lines: &[Line], habits: &Habits, ignored: &FxHashSet<u128>) -> Vec<Figure> {
    let whole = page.width * page.height;
    let mut parts: Vec<(Area, Option<usize>, bool)> = Vec::new();
    for (i, picture) in page.pictures.iter().enumerate() {
        let visible = picture.area.width() >= 6.0 && picture.area.height() >= 6.0;
        if visible && !ignored.contains(&picture.key) {
            parts.push((picture.area, Some(i), false));
        }
    }
    let solid = |a: &&Area| a.size() < 0.7 * whole;
    parts.extend(page.shapes.iter().filter(solid).map(|a| (*a, None, false)));
    parts.extend(page.rules.iter().chain(&page.fills).filter(solid).map(|a| (*a, None, true)));
    if parts.is_empty() {
        return Vec::new();
    }
    let letters: usize = lines.iter().map(Line::letters).sum();
    let is_lone = |l: &Line| {
        l.letters() <= 3 && !lines.iter().any(|o| o.letters() > 3 && (o.baseline - l.baseline).abs() < o.size)
    };
    let mut figures: Vec<Figure> = Vec::new();
    for cluster in clusters(parts, page.width.max(page.height)) {
        let Cluster { mut area, pictures, shapes, strokes } = cluster;
        let (w, h) = (area.width(), area.height());
        if pictures.is_empty() && shapes == 0 && (strokes < 14 || w < 60.0 || h < 50.0) {
            continue;
        }
        let small = w.min(h) < 12.0 || w.max(h) < 16.0;
        if small || (pictures.is_empty() && (w < 24.0 || h < 20.0)) {
            continue;
        }
        // Text on a coloured ground is text.
        if pictures.is_empty() && shapes + strokes <= 3 {
            let text: f32 = lines.iter().filter(|l| l.area.share_in(&area) > 0.8).map(|l| 1.2 * l.size).sum();
            if text > 0.4 * area.height() {
                continue;
            }
        }
        let covers = area.size() > 0.75 * whole;
        let running = |l: &&Line| l.letters() >= 25 && l.size > 0.85 * habits.size;
        let within: Vec<&Line> = lines.iter().filter(|l| l.area.share_in(&area) > 0.6).collect();
        let prose: usize = within.iter().copied().filter(running).count();
        if covers && letters > 150 {
            continue;
        }
        if prose >= 3 {
            // Text in a decorated box. Photos in the box still count.
            for &i in &pictures {
                let picture = &page.pictures[i];
                let free = !lines.iter().any(|l| l.letters() > 12 && l.area.share_in(&picture.area) > 0.6);
                if free && picture.area.width() > 24.0 && picture.area.height() > 24.0 {
                    figures
                        .push(Figure { area: picture.area, picture: picture.plain.then_some(picture.order) });
                }
            }
            continue;
        }
        let mut labels = within.len();
        // Labels around it: short, small, close.
        loop {
            let near = area.grow(0.9 * habits.size);
            let label = lines.iter().find(|l| {
                l.letters() <= 30
                    && l.area.touches(&near)
                    && l.area.share_in(&area) < 0.98
                    && (l.size < 0.93 * habits.size || l.area.share_in(&area) > 0.35 || is_lone(l))
                    && !is_caption(&l.text())
                    && l.area.width() < 1.1 * area.width()
                    && shapes + strokes > 0
            });
            let Some(label) = label else { break };
            area = area.union(&label.area);
            labels += 1;
            if labels > lines.len() + 4 {
                break;
            }
        }
        let alone = pictures.len() == 1 && shapes == 0 && labels == 0 && page.pictures[pictures[0]].plain;
        let area =
            area.grow(if alone { 0.0 } else { 1.0 }).intersect(&Area::new(0.0, 0.0, page.width, page.height));
        figures.push(Figure { area, picture: alone.then(|| page.pictures[pictures[0]].order) });
    }
    let figures = gather(figures, lines, habits);
    for figure in &figures {
        let area = figure.area;
        page.glyphs.retain(|g| !area.contains(0.5 * (g.x0 + g.x1), g.y - 0.25 * g.size));
        page.rules.retain(|r| r.share_in(&area) < 0.9);
    }
    figures
}

/// Parts of one figure stand close, with nothing but labels between them.
fn gather(mut figures: Vec<Figure>, lines: &[Line], habits: &Habits) -> Vec<Figure> {
    let close = |a: &Figure, b: &Figure| {
        let reach = if a.picture.is_some() && b.picture.is_some() { 0.5 } else { 2.2 };
        a.area.grow(reach * habits.size).touches(&b.area) && {
            let both = a.area.union(&b.area);
            !lines.iter().any(|l| {
                let text = l.letters() >= 25 && l.size > 0.85 * habits.size || is_caption(&l.text());
                let outside = l.area.share_in(&a.area) < 0.5 && l.area.share_in(&b.area) < 0.5;
                text && outside && l.area.touches(&both.grow(-1.0))
            })
        }
    };
    let mut at = 0;
    while at < figures.len() {
        match (at + 1..figures.len()).find(|&i| close(&figures[at], &figures[i])) {
            Some(i) => {
                let other = figures.remove(i);
                figures[at] = Figure { area: figures[at].area.union(&other.area), picture: None };
                at = 0;
            }
            None => at += 1,
        }
    }
    figures
}

fn clusters(parts: Vec<(Area, Option<usize>, bool)>, reach: f32) -> Vec<Cluster> {
    let near = (0.008 * reach).clamp(3.0, 9.0);
    let mut out: Vec<Cluster> = Vec::new();
    for (area, picture, stroke) in parts {
        let mut new = Cluster {
            area,
            pictures: picture.into_iter().collect(),
            shapes: (picture.is_none() && !stroke) as usize,
            strokes: stroke as usize,
        };
        while let Some(i) = out.iter().position(|c| c.area.grow(near).touches(&new.area)) {
            let other = out.swap_remove(i);
            new.area = new.area.union(&other.area);
            new.pictures.extend(other.pictures);
            new.shapes += other.shapes;
            new.strokes += other.strokes;
        }
        out.push(new);
    }
    out.sort_by(|a, b| a.area.y0.total_cmp(&b.area.y0));
    out
}
