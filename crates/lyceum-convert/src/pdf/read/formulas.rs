//! Formulas. Plain ones stay text; those built in two dimensions (fractions,
//! sums, roots, indexes of indexes) are kept as they were drawn, as pictures
//! with the text as their description.
use super::blocks::{columns, Edges, Habits};
use super::extract::Area;
use super::lines::{Line, Look, Span};

pub struct Formula {
    pub area: Area,
    pub text: String,
    /// The number it goes by, like `(2.1)`.
    pub number: Option<String>,
    pub size: f32,
    /// Position among the remaining lines of the page.
    pub at: usize,
}

/// Has words of language, not only names of variables.
fn is_prose(line: &Line) -> bool {
    let plain = line.spans.iter().filter(|s| !s.look.math && s.look.rise == 0 && !s.drawn);
    let lengths = plain
        .flat_map(|s| s.text.split_whitespace())
        .map(|w| w.chars().filter(|c| c.is_alphabetic()).count());
    let words: Vec<usize> = lengths.filter(|n| *n >= 3).collect();
    words.len() >= 3 || words.len() == 2 && words.iter().sum::<usize>() * 2 > line.letters()
}

fn is_sign(c: char) -> bool {
    // A letter the file does not explain is most often a sign.
    matches!(c, '\u{FFFD}' | '=' | '+' | '<' | '>' | '|' | '×' | '÷' | '±' | '∓' | '·')
        || ('\u{2190}'..='\u{22FF}').contains(&c)
        || ('\u{27C0}'..='\u{2AFF}').contains(&c)
        || ('\u{370}'..='\u{3FF}').contains(&c)
        || ('\u{1D400}'..='\u{1D7FF}').contains(&c)
}

fn mathematical(line: &Line) -> bool {
    let count = |s: &Span| s.text.chars().filter(|c| !c.is_whitespace()).count();
    let all: usize = line.spans.iter().map(count).sum();
    let math: usize = line
        .spans
        .iter()
        .map(|s| {
            if s.look.math || s.look.rise != 0 {
                count(s)
            } else {
                s.text.chars().filter(|c| is_sign(*c)).count()
            }
        })
        .sum();
    math * 4 >= all && math > 0
}

/// Could be part of a formula: signs, numbers, single letters.
fn is_symbolic(span: &Span) -> bool {
    span.look.math
        || span.look.rise != 0
        || span.text.split_whitespace().all(|w| {
            w.chars().filter(|c| c.is_alphabetic()).count() <= 1
                || matches!(
                    w,
                    "log" | "ln" | "sin" | "cos" | "tan" | "lim" | "max" | "min" | "exp" | "dx" | "dy" | "dt"
                )
        })
}

/// Text with one level of indexes can be written as text; this says it cannot.
fn is_deep(spans: &[Span], size: f32) -> bool {
    let small: Vec<f32> = spans.iter().filter(|s| s.look.rise != 0).map(|s| s.size).collect();
    let largest = small.iter().copied().fold(0.0, f32::max);
    let nested = small.iter().any(|s| *s < 0.82 * largest) && largest < 0.86 * size;
    let strange =
        |s: &Span| s.text.contains('\u{FFFD}') || s.look.math && s.text.contains(['√', '˜', 'ˆ', '¯']);
    nested || spans.iter().any(strange)
}

fn extent(lines: &[Line]) -> Area {
    let spans = lines.iter().flat_map(|l| &l.spans).map(|s| s.area);
    spans.reduce(|a, b| a.union(&b)).unwrap_or_default()
}

fn joined(lines: &[Line]) -> String {
    let mut spans: Vec<&Span> = lines.iter().flat_map(|l| &l.spans).collect();
    spans.sort_by(|a, b| a.area.x0.total_cmp(&b.area.x0));
    spans.iter().map(|s| s.text.trim()).collect::<Vec<_>>().join(" ")
}

/// Parts of one formula overlap in height; lines of text do not.
fn overlaps(a: &Line, b: &Line) -> bool {
    let (a, b) = (extent(std::slice::from_ref(a)), extent(std::slice::from_ref(b)));
    let common = a.y1.min(b.y1) - a.y0.max(b.y0);
    common > 0.3 * a.height().min(b.height())
}

/// The limits of a sum, or the two parts of a fraction, stand a little apart.
fn hangs_on(next: &Line, group: &[Line]) -> bool {
    let next = std::slice::from_ref(next);
    let size = |lines: &[Line]| lines.iter().map(|l| l.size).fold(0.0, f32::max);
    let letters = |lines: &[Line]| lines.iter().map(Line::letters).sum::<usize>();
    let tall = |lines: &[Line]| {
        lines
            .iter()
            .flat_map(|l| &l.spans)
            .any(|s| (s.look.math || s.text.starts_with('\u{FFFD}')) && s.area.height() > 1.15 * s.size)
    };
    let (a, b) = (extent(group), extent(next));
    let em = size(group).max(size(next));
    if b.y0 - a.y1 > 0.45 * em || b.y1 < a.y0 || group.iter().chain(next).any(is_prose) {
        return false;
    }
    let part = |small: &[Line], (x0, x1): (f32, f32), main: &[Line], area: Area| {
        letters(small) <= 14 && x0 > area.x0 - em && x1 < area.x1 + em && tall(main)
    };
    let small = size(next) < 0.86 * em && part(next, (b.x0, b.x1), group, a);
    small || part(group, (a.x0, a.x1), next, b) && group.iter().all(mathematical_or_small(em))
}

/// Letters that may stand over a sign: small ones, or variables.
fn mathematical_or_small(em: f32) -> impl Fn(&Line) -> bool {
    move |l| l.size < 0.86 * em || l.spans.iter().all(|s| is_symbolic(s) || s.look.italic)
}

/// The two parts of a fraction and what stands beside it, by the line between them.
fn shares_bar(next: &Line, group: &[Line], bars: &[Area]) -> bool {
    let belongs = |line: &Line, bar: &Area| {
        let (area, em) = (extent(std::slice::from_ref(line)), line.size);
        let y = 0.5 * (bar.y0 + bar.y1);
        let part = area.x0 > bar.x0 - 0.4 * em
            && area.x1 < bar.x1 + 0.4 * em
            && area.y0 - y < 0.6 * em
            && y - area.y1 < 0.6 * em;
        let beside = area.y0 < y && y < area.y1 && area.grow(0.8 * em).touches(bar);
        part || beside
    };
    bars.iter().any(|bar| belongs(next, bar) && group.iter().any(|l| belongs(l, bar)))
}

fn take_number(line: &mut Line) -> Option<String> {
    let at = line.spans.iter().rposition(|s| s.apart).or_else(|| line.spans.len().checked_sub(1))?;
    if at == 0 {
        return None;
    }
    let text: String = line.spans[at..].iter().map(|s| s.text.as_str()).collect();
    let text = text.trim().to_owned();
    let inner = text.strip_prefix('(')?.strip_suffix(')')?;
    let number = !inner.is_empty()
        && inner.len() <= 8
        && inner.starts_with(|c: char| c.is_ascii_digit() || c.is_ascii_uppercase());
    if !number || !inner.chars().all(|c| c.is_ascii_alphanumeric() || ".-′'*".contains(c)) {
        return None;
    }
    line.spans.truncate(at);
    Some(text)
}

/// Takes the formulas that stand alone out of the lines of a page, and turns
/// the ones inside the text into drawn spans.
pub fn take(lines: Vec<Line>, bars: &[Area], habits: &Habits) -> (Vec<Line>, Vec<Formula>) {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    let mut formulas: Vec<Formula> = Vec::new();
    let edges: Vec<Edges> = columns(&lines).flat_map(|c| vec![Edges::of(c, habits); c.len()]).collect();
    let mut rest = lines.into_iter().zip(edges).peekable();
    while let Some((first, edges)) = rest.next() {
        let mut group = vec![first];
        while let Some((next, _)) = rest.peek() {
            let together = next.column_index == group[0].column_index
                && (group.iter().any(|l| overlaps(l, next))
                    || hangs_on(next, &group)
                    || shares_bar(next, &group, bars));
            if !together {
                break;
            }
            group.extend(rest.next().map(|n| n.0));
        }
        let prose: Vec<usize> = (0..group.len()).filter(|&i| is_prose(&group[i])).collect();
        let math = group.iter().any(|l| l.spans.iter().any(|s| s.look.math || s.text.chars().any(is_sign)));
        match (prose.as_slice(), group.len()) {
            ([], 1) => {
                let mut line = group.remove(0);
                let apart = line.area.x0 - edges.left > 1.2 * line.size;
                let display = mathematical(&line) && apart && (line.letters() > 2);
                let number = if display { take_number(&mut line) } else { None };
                if display {
                    push(&mut formulas, &[line], number, out.len());
                } else {
                    out.push(draw_deep(line));
                }
            }
            (_, 1) => out.push(draw_deep(group.remove(0))),
            ([], _) if math => {
                let number =
                    group.iter_mut().max_by(|a, b| a.area.x1.total_cmp(&b.area.x1)).and_then(take_number);
                push(&mut formulas, &group, number, out.len());
            }
            ([main], _) if math => {
                let mut line = group.remove(*main);
                line = draw_with(line, &group);
                out.push(draw_deep(line));
            }
            (_, _) if math => {
                // Lines of text held together by a sign that stands between them.
                let (mut main, pieces): (Vec<Line>, Vec<Line>) = group.into_iter().partition(is_prose);
                let mut homes: Vec<Vec<Line>> = vec![Vec::new(); main.len()];
                for piece in pieces {
                    let area = extent(std::slice::from_ref(&piece));
                    let fit = |l: &Line| {
                        let taken =
                            l.spans.iter().filter(|s| s.area.x0 < area.x1 - 0.5 && s.area.x1 > area.x0 + 0.5);
                        let taken = taken.filter(|s| !s.text.trim().is_empty()).count();
                        (taken, ((l.area.y0 + l.area.y1 - area.y0 - area.y1).abs() * 10.0) as i32)
                    };
                    let home = (0..main.len()).min_by_key(|&i| fit(&main[i])).unwrap_or(0);
                    homes[home].push(piece);
                }
                for (line, pieces) in main.drain(..).zip(homes) {
                    out.push(draw_deep(if pieces.is_empty() { line } else { draw_with(line, &pieces) }));
                }
            }
            _ => out.extend(group),
        }
    }
    (out, formulas)
}

fn push(formulas: &mut Vec<Formula>, lines: &[Line], number: Option<String>, at: usize) {
    let area = extent(lines);
    let text = joined(lines);
    let size = lines.iter().map(|l| l.size).fold(0.0, f32::max);
    // The lines of one derivation stay together, aligned as they were.
    if let Some(last) = formulas.last_mut() {
        if last.at == at
            && area.y0 - last.area.y1 < 0.9 * size
            && number.is_none()
            && last.number.is_none()
            && area.y0 >= last.area.y0
        {
            last.area = last.area.union(&area);
            last.text = format!("{} {text}", last.text);
            return;
        }
    }
    formulas.push(Formula { area, text, number, size, at });
}

/// Draws the part of a line that the pieces above and below it belong to.
fn draw_with(mut line: Line, pieces: &[Line]) -> Line {
    let mut pieces: Vec<Span> = pieces.iter().flat_map(|l| l.spans.iter().cloned()).collect();
    pieces.sort_by(|a, b| a.area.x0.total_cmp(&b.area.x0));
    let em = line.size;
    while !pieces.is_empty() {
        let mut area = pieces[0].area;
        let mut text = std::mem::take(&mut pieces[0].text);
        pieces.remove(0);
        // Grow over whatever touches it, above, below and beside.
        loop {
            let near = Area::new(area.x0 - 0.3 * em, f32::MIN, area.x1 + 0.3 * em, f32::MAX);
            let before = area;
            if let Some(i) = pieces.iter().position(|p| p.area.touches(&near)) {
                let piece = pieces.remove(i);
                area = area.union(&piece.area);
                text = format!("{text} {}", piece.text);
            }
            for span in &line.spans {
                let touches = span.area.x1 > area.x0 - 0.15 * em && span.area.x0 < area.x1 + 0.15 * em;
                if touches && is_symbolic(span) && !span.drawn {
                    area = area.union(&span.area);
                }
            }
            if area == before {
                break;
            }
        }
        let mut spans: Vec<Span> = Vec::new();
        let mut inside: Vec<String> = Vec::new();
        let mut font = line.spans[0].font;
        let mut place = None;
        for span in std::mem::take(&mut line.spans) {
            for part in split(span, area.x0, area.x1) {
                let middle = 0.5 * (part.area.x0 + part.area.x1);
                if middle > area.x0 && middle < area.x1 {
                    place.get_or_insert(spans.len());
                    font = part.font;
                    area = area.union(&part.area);
                    inside.push(part.text);
                } else {
                    if middle >= area.x1 {
                        place.get_or_insert(spans.len());
                    }
                    spans.push(part);
                }
            }
        }
        let place = place.unwrap_or(spans.len());
        let description = format!("{} {}", inside.concat().trim(), text.trim()).trim().to_owned();
        let space = inside.last().is_some_and(|t| t.ends_with(' ')) || inside.is_empty();
        if place > 0 && inside.is_empty() && !spans[place - 1].text.ends_with(' ') {
            spans[place - 1].text.push(' ');
        }
        spans.insert(place, drawn(description, area, em, font, space));
        line.spans = spans;
        line.area.x0 = line.area.x0.min(area.x0);
        line.area.x1 = line.area.x1.max(area.x1);
    }
    line
}

/// The space after the picture is kept in its description.
fn drawn(mut text: String, area: Area, size: f32, font: u16, space: bool) -> Span {
    if space {
        text.push(' ');
    }
    Span { text, look: Look::default(), area, size, font, link: 0, drawn: true, apart: false }
}

/// Cuts a span of running text where a formula starts and ends.
fn split(span: Span, from: f32, to: f32) -> Vec<Span> {
    let inside = span.area.x0 >= from - 0.5 && span.area.x1 <= to + 0.5;
    if inside || span.area.x1 <= from || span.area.x0 >= to || is_symbolic(&span) || span.drawn {
        return vec![span];
    }
    let letters: Vec<char> = span.text.chars().collect();
    let width = span.area.width() / letters.len().max(1) as f32;
    // Cut at the space nearest to each side.
    let cut = |x: f32| {
        let target = ((x - span.area.x0) / width).round();
        let spaces = letters.iter().enumerate().filter(|c| *c.1 == ' ').map(|c| c.0 + 1);
        let ends = spaces.chain([0, letters.len()]);
        ends.min_by(|a, b| (*a as f32 - target).abs().total_cmp(&(*b as f32 - target).abs())).unwrap_or(0)
    };
    let (a, b) = (cut(from), cut(to));
    let part = |start: usize, end: usize| {
        let mut part = span.clone();
        part.text = letters[start..end].iter().collect();
        part.area.x0 = span.area.x0 + width * start as f32;
        part.area.x1 = span.area.x0 + width * end as f32;
        part
    };
    let cuts = [0, a.min(b), a.max(b), letters.len()];
    cuts.windows(2).filter(|w| w[1] > w[0]).map(|w| part(w[0], w[1])).collect()
}

/// Draws the runs of signs whose indexes have indexes.
fn draw_deep(mut line: Line) -> Line {
    let mut at = 0;
    while at < line.spans.len() {
        let run = line.spans[at..].iter().take_while(|s| is_symbolic(s) && !s.drawn).count();
        let unknown = line.spans[at].text.contains('\u{FFFD}');
        if (run > 1 || run == 1 && unknown) && is_deep(&line.spans[at..at + run], line.size) {
            let spans: Vec<Span> = line.spans.drain(at..at + run).collect();
            let area = spans.iter().map(|s| s.area).reduce(|a, b| a.union(&b)).unwrap_or_default();
            let text: String = spans.iter().map(|s| s.text.as_str()).collect();
            line.spans.insert(
                at,
                drawn(text.trim_end().into(), area, line.size, spans[0].font, text.ends_with(' ')),
            );
            at += 1;
            continue;
        }
        at += run.max(1);
    }
    line
}
