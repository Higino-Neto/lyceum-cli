//! Text to lines: where words may part, and the best places to do it.
//!
//! Breaks are chosen for the whole paragraph at once, as printers do, so that
//! spaces come out as even as the words allow.
use super::fonts::{is_invisible, Choice};
use super::shape::{Shape, Shaper};
use super::style::{Align, Inherited, Kept, Style};
use super::tree::{Paragraph, OBJECT};
use std::rc::Rc;
use unicode_bidi::{BidiInfo, Level};
use unicode_linebreak::{linebreaks, BreakOpportunity};

/// A stretch of text that lines do not cut.
#[derive(Clone)]
pub(super) struct Piece {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
    pub span: usize,
    pub choice: Choice,
    /// Of the letters, smaller than the style's for imitated small capitals.
    pub size: f32,
    pub level: Level,
    pub shape: Rc<Shape>,
    pub width: f32,
    /// First byte of the word this is a part of, when hyphens cut it.
    word: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Word,
    Space,
    /// Number of the object.
    Object(usize),
}

/// A place where a line may end.
#[derive(Clone, Copy, Debug)]
struct Stop {
    /// The next line starts with this piece.
    next: usize,
    /// The line ends before this one: spaces at the end do not count.
    end: usize,
    hyphen: f32,
    cost: f32,
    /// The line ends here in any case.
    forced: bool,
}

pub(super) struct Line {
    pub start: usize,
    pub end: usize,
    /// Draws a hyphen after the last piece.
    pub hyphen: bool,
    /// Ends with the paragraph or with a forced break.
    pub last: bool,
}

pub(super) struct Measured {
    pub pieces: Vec<Piece>,
    stops: Vec<Stop>,
}

/// Width and baseline of an object, laid out beforehand.
#[derive(Clone, Copy, Default)]
pub(super) struct ObjectSize {
    pub width: f32,
}

pub(super) fn measure(
    shaper: &mut Shaper,
    text: &Paragraph,
    block: &Style,
    objects: &[ObjectSize],
) -> Measured {
    let content = text.text.as_str();
    let direction = block.inherited.rtl;
    let bidi = (direction || content.chars().any(may_be_rtl))
        .then(|| BidiInfo::new(content, Some(if direction { Level::rtl() } else { Level::ltr() })));
    let mut pieces: Vec<Piece> = Vec::with_capacity(content.len() / 3);
    let mut stops: Vec<Stop> = Vec::new();
    let empty = Rc::new(Shape::default());
    let mut span = 0;
    let mut object = 0;
    let mut from = 0;
    let mut opportunities = linebreaks(content).peekable();
    while from < content.len() {
        let (to, kind) = opportunities.next().unwrap_or((content.len(), BreakOpportunity::Mandatory));
        // Between two stops: what cannot be parted, then spaces.
        let mut at = from;
        while at < to {
            while text.spans[span].end <= at {
                span += 1;
            }
            let style = &text.spans[span].style;
            let end = to.min(text.spans[span].end);
            let level = bidi.as_ref().map_or(Level::ltr(), |b| b.levels[at]);
            let end = match &bidi {
                Some(b) => at + b.levels[at..end].iter().position(|l| *l != level).unwrap_or(end - at),
                None => end,
            };
            let slice = &content[at..end];
            let first = slice.chars().next().unwrap_or(' ');
            if first == OBJECT {
                let width = objects.get(object).map_or(0.0, |o| o.width);
                let choice = shaper.choices(&style.inherited)[0];
                pieces.push(Piece {
                    start: at,
                    end: at + first.len_utf8(),
                    kind: Kind::Object(object),
                    span,
                    choice,
                    size: style.inherited.size,
                    level,
                    shape: empty.clone(),
                    width,
                    word: None,
                });
                object += 1;
                at += first.len_utf8();
                continue;
            }
            let blank = is_space(first);
            let length = slice.find(|c| is_space(c) != blank || c == OBJECT).unwrap_or(slice.len());
            let slice = &slice[..length];
            if blank {
                // A line break shows nothing.
                if slice != "\n" {
                    space(
                        shaper,
                        &mut pieces,
                        slice.trim_end_matches('\n'),
                        at,
                        span,
                        &style.inherited,
                        level,
                    );
                }
            } else {
                word(shaper, &mut pieces, slice, at, span, &style.inherited, level);
            }
            at += length;
        }
        let end_of_text = to >= content.len();
        let forced = kind == BreakOpportunity::Mandatory
            && (end_of_text
                || content[..to].ends_with(['\n', '\u{2028}', '\u{2029}', '\r', '\u{b}', '\u{c}', '\u{85}']));
        let spaces = &text.spans[span].style.inherited.spaces;
        if forced || spaces.wraps {
            let soft = content[..to].ends_with('\u{ad}');
            let hyphen = if soft { pieces.last().map_or(0.0, |p| hyphen_width(shaper, p)) } else { 0.0 };
            let end = match (end_of_text || !forced, spaces.kept) {
                (_, Kept::All) if forced => pieces.len(),
                _ => pieces.iter().rposition(|p| p.kind != Kind::Space).map_or(0, |i| i + 1),
            };
            let end = end.max(stops.last().map_or(0, |s: &Stop| s.next));
            stops.push(Stop { next: pieces.len(), end, hyphen, cost: if soft { 60.0 } else { 0.0 }, forced });
        }
        from = to;
    }
    Measured { pieces, stops }
}

fn may_be_rtl(c: char) -> bool {
    matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1eeff
        | 0x202b | 0x202e | 0x2067)
}

/// Spaces that grow when a line is justified.
fn is_space(c: char) -> bool {
    matches!(
        c,
        ' ' | '\n' | '\u{a0}' | '\u{2028}' | '\u{2029}' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{3000}'
    )
}

fn space(
    shaper: &mut Shaper,
    pieces: &mut Vec<Piece>,
    text: &str,
    at: usize,
    span: usize,
    style: &Inherited,
    level: Level,
) {
    if text.is_empty() {
        return;
    }
    let choice = shaper.choices(style)[0];
    let shape = shaper.shape(text, choice.font, false, style.capitals, true);
    let count = text.chars().count() as f32;
    // Some fonts come without a space.
    let natural = if shape.width > 0.0 { shape.width } else { 0.25 * count };
    let width = natural * style.size + count * (style.letter_spacing + style.word_spacing);
    pieces.push(Piece {
        start: at,
        end: at + text.len(),
        kind: Kind::Space,
        span,
        choice,
        size: style.size,
        level,
        shape,
        width: width.max(0.0),
        word: None,
    });
}

fn word(
    shaper: &mut Shaper,
    pieces: &mut Vec<Piece>,
    text: &str,
    at: usize,
    span: usize,
    style: &Inherited,
    level: Level,
) {
    let choices = shaper.choices(style);
    let mut parts: Vec<(usize, usize, Choice)> = Vec::new();
    shaper.split(text, &choices, |from, to, choice| parts.push((from, to, choice)));
    for (from, to, choice) in parts {
        let part = &text[from..to];
        if part.chars().all(is_invisible) {
            continue;
        }
        if shaper.imitates_capitals(choice, style.capitals) {
            // Small letters as smaller large ones.
            let mut start = 0;
            let is_small = |c: char| c.is_lowercase() || style.capitals == super::style::Capitals::AllSmall;
            while start < part.len() {
                let small = part[start..].chars().next().is_some_and(is_small);
                let end = part[start..].find(|c| is_small(c) != small).map_or(part.len(), |n| start + n);
                let slice = &part[start..end];
                let size = if small { 0.78 * style.size } else { style.size };
                let upper = slice.to_uppercase();
                // Glyphs point at the text as it is; when lengths differ the text gives way.
                let drawn = if upper.len() == slice.len() { &upper } else { slice };
                push_word(
                    shaper,
                    pieces,
                    drawn,
                    (at + from + start, at + from + end),
                    span,
                    style,
                    size,
                    choice,
                    level,
                );
                start = end;
            }
            continue;
        }
        push_word(shaper, pieces, part, (at + from, at + to), span, style, style.size, choice, level);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_word(
    shaper: &mut Shaper,
    pieces: &mut Vec<Piece>,
    text: &str,
    (start, end): (usize, usize),
    span: usize,
    style: &Inherited,
    size: f32,
    choice: Choice,
    level: Level,
) {
    let spaced = style.letter_spacing != 0.0;
    let shape = shaper.shape(text, choice.font, level.is_rtl(), style.capitals, !spaced);
    let width = shape.width * size + style.letter_spacing * clusters(&shape) as f32;
    pieces.push(Piece { start, end, kind: Kind::Word, span, choice, size, level, shape, width, word: None });
}

/// Number of letters, marks joined to theirs.
pub(super) fn clusters(shape: &Shape) -> usize {
    shape.glyphs.iter().filter(|g| g.advance > 0.0).count()
}

fn hyphen_width(shaper: &mut Shaper, piece: &Piece) -> f32 {
    shaper.shape("-", piece.choice.font, false, super::style::Capitals::Normal, true).width * piece.size
}

/// How text fills its lines.
pub(super) struct Setting<'a> {
    pub justified: bool,
    /// Width of each line, from the first; the last one given repeats.
    pub widths: &'a dyn Fn(usize) -> f32,
    pub language: Option<hypher::Lang>,
}

impl Measured {
    /// Widths of the widest line with no optional breaks, and with all of them.
    pub fn extremes(&self) -> (f32, f32) {
        let (mut least, mut most) = (0.0f32, 0.0f32);
        let width = |a: usize, b: usize| self.pieces[a.min(b)..b].iter().map(|p| p.width).sum::<f32>();
        let (mut line, mut start) = (0, 0);
        for stop in &self.stops {
            least = least.max(width(start, stop.end));
            start = stop.next;
            if stop.forced {
                most = most.max(width(line, stop.end));
                line = stop.next;
            }
        }
        (least, most)
    }

    pub fn lines(&mut self, shaper: &mut Shaper, text: &Paragraph, setting: &Setting) -> Vec<Line> {
        let first = self.solve(setting, false);
        let hyphens = setting.justified && setting.language.is_some();
        if let Some((stops, good)) = first {
            if good || !hyphens {
                return self.build(&stops);
            }
        }
        if hyphens {
            self.hyphenate(shaper, text, setting.language);
            if let Some((stops, _)) = self.solve(setting, false) {
                return self.build(&stops);
            }
        }
        // A word wider than the line.
        self.shatter(shaper, setting);
        let stops = self.solve(setting, true).map_or_else(|| (0..self.stops.len()).collect(), |s| s.0);
        self.build(&stops)
    }

    fn build(&self, chosen: &[usize]) -> Vec<Line> {
        let mut start = 0;
        let lines = chosen.iter().map(|&i| {
            let stop = &self.stops[i];
            let line = Line { start, end: stop.end.max(start), hyphen: stop.hyphen > 0.0, last: stop.forced };
            start = stop.next;
            line
        });
        lines.collect()
    }

    /// The cheapest set of stops, and whether every line came out well.
    /// `None` when some line cannot fit, unless it may `overflow`.
    fn solve(&self, setting: &Setting, overflow: bool) -> Option<(Vec<usize>, bool)> {
        let count = self.stops.len();
        let mut sums: Vec<(f32, f32)> = Vec::with_capacity(self.pieces.len() + 1);
        let (mut width, mut spaces) = (0.0f32, 0.0f32);
        sums.push((0.0, 0.0));
        for piece in &self.pieces {
            width += piece.width;
            if piece.kind == Kind::Space {
                spaces += piece.width;
            }
            sums.push((width, spaces));
        }
        #[derive(Clone, Copy)]
        struct Best {
            cost: f32,
            from: usize,
            line: usize,
            good: bool,
        }
        // Entry 0 is the start; entry i is stop i - 1.
        let mut best = vec![Best { cost: f32::INFINITY, from: 0, line: 0, good: true }; count + 1];
        best[0].cost = 0.0;
        for to in 1..=count {
            let stop = &self.stops[to - 1];
            for from in (0..to).rev() {
                let start = if from == 0 { 0 } else { self.stops[from - 1].next };
                let end = stop.end.max(start);
                let natural = sums[end].0 - sums[start].0 + stop.hyphen;
                let space = sums[end].1 - sums[start].1;
                let line = best[from].line;
                let available = (setting.widths)(line);
                let slack = available - natural;
                let least = if setting.justified { 0.28 * space } else { 0.0 };
                let single = overflow && to - from == 1;
                if slack + least < -0.05 && !single {
                    if (setting.widths)(line + 1).max((setting.widths)(0)) <= available {
                        break;
                    }
                    if from > 0 && self.stops[from - 1].forced {
                        break;
                    }
                    continue;
                }
                if best[from].cost.is_finite() {
                    let (bad, good) = if slack + least < -0.05 {
                        (1e4, false)
                    } else if stop.forced {
                        // A last line of a syllable or two looks like an accident.
                        let tiny = from > 0 && !self.stops[from - 1].forced && natural < 0.08 * available;
                        (
                            if slack < 0.0 {
                                20.0
                            } else if tiny {
                                30.0
                            } else {
                                0.0
                            },
                            true,
                        )
                    } else if setting.justified {
                        // Spaces may grow by half of their width without harm.
                        let ratio = if slack >= 0.0 {
                            slack / (0.5 * space).max(0.01 * available)
                        } else {
                            -slack / (0.28 * space)
                        };
                        (100.0 * ratio.min(40.0).powi(3).min(1000.0), ratio <= 1.0)
                    } else {
                        (400.0 * (slack / available).powi(2), true)
                    };
                    let previous = from.checked_sub(1).map(|i| &self.stops[i]);
                    let twice = stop.hyphen > 0.0 && previous.is_some_and(|p| p.hyphen > 0.0);
                    let cost =
                        best[from].cost + (10.0 + bad + stop.cost + if twice { 40.0 } else { 0.0 }).powi(2);
                    if cost < best[to].cost {
                        best[to] = Best { cost, from, line: line + 1, good: good && best[from].good };
                    }
                }
                if from > 0 && self.stops[from - 1].forced {
                    break;
                }
            }
        }
        if !best[count].cost.is_finite() {
            return None;
        }
        let good = best[count].good;
        let mut chosen = Vec::new();
        let mut at = count;
        while at > 0 {
            chosen.push(at - 1);
            at = best[at].from;
        }
        chosen.reverse();
        Some((chosen, good))
    }

    /// Splits words at their syllables.
    fn hyphenate(&mut self, shaper: &mut Shaper, text: &Paragraph, language: Option<hypher::Lang>) {
        let Some(language) = language else { return };
        self.split_words(
            shaper,
            |piece, _| {
                let style = &text.spans[piece.span].style.inherited;
                let word = &text.text[piece.start..piece.end];
                if !style.hyphens {
                    return vec![];
                }
                // Only whole words: digits and signs stay together.
                let start = word.find(char::is_alphabetic).unwrap_or(word.len());
                let end = word
                    .rfind(char::is_alphabetic)
                    .map_or(0, |i| i + word[i..].chars().next().map_or(0, char::len_utf8));
                let Some(core) = word
                    .get(start..end)
                    .filter(|c| c.chars().count() >= 5 && c.chars().all(char::is_alphabetic))
                else {
                    return vec![];
                };
                let mut at = start;
                let mut cuts = Vec::new();
                for syllable in hypher::hyphenate(core, language) {
                    at += syllable.len();
                    if at < end {
                        cuts.push(piece.start + at);
                    }
                }
                cuts
            },
            true,
        );
    }

    /// Splits words wider than the line wherever it is needed.
    fn shatter(&mut self, shaper: &mut Shaper, setting: &Setting) {
        let narrowest = (0..4).map(|i| (setting.widths)(i)).fold(f32::INFINITY, f32::min);
        self.split_words(
            shaper,
            |piece, run| {
                if run <= narrowest {
                    return vec![];
                }
                let mut cuts: Vec<usize> =
                    piece.shape.glyphs.iter().map(|g| piece.origin() + g.start as usize).collect();
                cuts.retain(|c| (piece.start + 1..piece.end).contains(c));
                cuts.sort_unstable();
                cuts.dedup();
                cuts
            },
            false,
        );
    }

    /// Cuts words at the places `cuts` gives, each a new stop. It is told how
    /// wide the piece is together with those it cannot be parted from.
    fn split_words(&mut self, shaper: &mut Shaper, cuts: impl Fn(&Piece, f32) -> Vec<usize>, hyphens: bool) {
        let mut pieces = Vec::with_capacity(self.pieces.len() * 2);
        let mut stops = Vec::with_capacity(self.stops.len() * 2);
        let mut start = 0;
        for stop in &self.stops {
            let group = self.pieces[start..stop.end].iter().map(|p| p.width).sum();
            let mut end = pieces.len();
            for (i, piece) in self.pieces.iter().enumerate().take(stop.next).skip(start) {
                let at = if piece.kind == Kind::Word { cuts(piece, group) } else { vec![] };
                if at.is_empty() {
                    pieces.push(piece.clone());
                } else {
                    let hyphen = if hyphens { hyphen_width(shaper, piece) } else { 0.0 };
                    let cost = if hyphens { 45.0 } else { 80.0 };
                    for part in piece.cut(&at) {
                        let next = pieces.len();
                        if part.start > piece.start {
                            stops.push(Stop { next, end: next, hyphen, cost, forced: false });
                        }
                        pieces.push(part);
                    }
                }
                if i + 1 == stop.end {
                    end = pieces.len();
                }
            }
            stops.push(Stop { next: pieces.len(), end, ..*stop });
            start = stop.next;
        }
        self.pieces = pieces;
        self.stops = stops;
    }

    /// Shapes the pieces of a word that ended up apart, and joins those that did not.
    pub fn settle(&mut self, shaper: &mut Shaper, text: &Paragraph, lines: &mut [Line]) {
        if self.pieces.iter().all(|p| p.word.is_none()) {
            return;
        }
        let mut out: Vec<Piece> = Vec::with_capacity(self.pieces.len());
        for line in lines {
            let start = out.len();
            for piece in &self.pieces[line.start..line.end] {
                match out[start..].last_mut() {
                    Some(last)
                        if last.word.is_some() && last.word == piece.word && last.end == piece.start =>
                    {
                        last.end = piece.end;
                        last.width += piece.width;
                    }
                    _ => out.push(piece.clone()),
                }
            }
            for piece in &mut out[start..] {
                let Some(_) = piece.word else { continue };
                let style = &text.spans[piece.span].style.inherited;
                let spaced = style.letter_spacing != 0.0;
                let slice = &text.text[piece.start..piece.end];
                let upper = slice.to_uppercase();
                let drawn =
                    if piece.size != style.size && upper.len() == slice.len() { &upper } else { slice };
                piece.shape =
                    shaper.shape(drawn, piece.choice.font, piece.level.is_rtl(), style.capitals, !spaced);
                piece.width =
                    piece.shape.width * piece.size + style.letter_spacing * clusters(&piece.shape) as f32;
            }
            line.start = start;
            line.end = out.len();
        }
        self.pieces = out;
    }
}

impl Piece {
    /// Where its shape starts in the text: a part keeps the shape of the whole word.
    fn origin(&self) -> usize {
        self.word.unwrap_or(self.start)
    }

    /// Parts of a word, measured as they stand in the whole.
    fn cut(&self, at: &[usize]) -> Vec<Piece> {
        let letters = clusters(&self.shape).max(1) as f32;
        let whole = self.shape.width * self.size;
        let spacing = if self.word.is_none() { (self.width - whole) / letters } else { 0.0 };
        let mut from = self.start;
        let parts = at.iter().copied().chain([self.end]).map(|to| {
            let glyphs = self.shape.glyphs.iter();
            let inside = glyphs.filter(|g| (from..to).contains(&(self.origin() + g.start as usize)));
            let width = inside.filter(|g| g.advance > 0.0).map(|g| g.advance * self.size + spacing).sum();
            let part = Piece { start: from, end: to, width, word: Some(self.origin()), ..self.clone() };
            from = to;
            part
        });
        parts.collect()
    }
}

/// The order in which pieces are seen, from left to right.
pub(super) fn visual_order(pieces: &[Piece]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    let highest = pieces.iter().map(|p| p.level.number()).max().unwrap_or(0);
    for level in (1..=highest).rev() {
        let mut i = 0;
        while i < order.len() {
            if pieces[order[i]].level.number() < level {
                i += 1;
                continue;
            }
            let mut end = i;
            while end < order.len() && pieces[order[end]].level.number() >= level {
                end += 1;
            }
            order[i..end].reverse();
            i = end;
        }
    }
    order
}

/// The side text leans to, for a direction.
pub(super) fn side(align: Align, rtl: bool) -> Align {
    match align {
        Align::Start | Align::Justify if rtl => Align::Right,
        Align::Start | Align::Justify => Align::Left,
        Align::End if rtl => Align::Left,
        Align::End => Align::Right,
        other => other,
    }
}

/// The hyphenation patterns of a language tag.
pub(super) fn language(tag: Option<&str>) -> Option<hypher::Lang> {
    let code = tag?.split(['-', '_']).next()?.to_ascii_lowercase();
    let bytes: [u8; 2] = code.as_bytes().try_into().ok()?;
    hypher::Lang::from_iso(bytes)
}
