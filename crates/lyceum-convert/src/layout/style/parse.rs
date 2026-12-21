//! Turns a declaration into the change it makes to a [`Style`].
use super::{
    Align, Border, Break, Capitals, Color, Display, Family, Kept, Length, Line, LineHeight, Marker, Side,
    Spaces, Style, Transform, Vertical, BOTTOM, LEFT, RIGHT, TOP,
};
use crate::css::{split_commas, Declaration};
use std::str::FromStr;
use std::sync::Arc;

/// What relative values are relative to.
pub(super) struct Context<'a> {
    pub parent: &'a Style,
    pub root_size: f32,
    /// Width and height of the page.
    pub page: (f32, f32),
}

type Apply = Box<dyn Fn(&mut Style, &Context) + Send + Sync>;

pub(super) struct Change {
    apply: Apply,
    pub important: bool,
    /// Sizes in `em` depend on this one.
    pub sets_size: bool,
}

impl Change {
    pub fn apply(&self, style: &mut Style, context: &Context) {
        (self.apply)(style, context)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Raw {
    Auto,
    Points(f32),
    Em(f32),
    Rem(f32),
    Share(f32),
    PageWidth(f32),
    PageHeight(f32),
}

impl Raw {
    fn parse(text: &str) -> Option<Raw> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("auto") {
            return Some(Raw::Auto);
        }
        let split = text
            .char_indices()
            .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && matches!(c, '-' | '+'))))
            .map_or(text.len(), |c| c.0);
        let n: f32 = text[..split].parse().ok().filter(|n: &f32| n.is_finite() && n.abs() < 1e5)?;
        Some(match text[split..].to_ascii_lowercase().as_str() {
            "" if n == 0.0 => Raw::Points(0.0),
            "px" => Raw::Points(n * 0.75),
            "pt" => Raw::Points(n),
            "pc" => Raw::Points(n * 12.0),
            "in" => Raw::Points(n * 72.0),
            "cm" => Raw::Points(n * 72.0 / 2.54),
            "mm" => Raw::Points(n * 72.0 / 25.4),
            "q" => Raw::Points(n * 72.0 / 101.6),
            "em" => Raw::Em(n),
            "ex" | "ch" => Raw::Em(n * 0.5),
            "rem" => Raw::Rem(n),
            "%" => Raw::Share(n / 100.0),
            "vw" | "vi" => Raw::PageWidth(n / 100.0),
            "vh" | "vb" => Raw::PageHeight(n / 100.0),
            "vmin" => Raw::PageWidth(n / 100.0),
            "vmax" => Raw::PageHeight(n / 100.0),
            _ => return None,
        })
    }

    fn resolve(self, size: f32, context: &Context) -> Length {
        match self {
            Raw::Auto => Length::Auto,
            Raw::Points(n) => Length::Points(n),
            Raw::Em(n) => Length::Points(n * size),
            Raw::Rem(n) => Length::Points(n * context.root_size),
            Raw::Share(n) => Length::Share(n),
            Raw::PageWidth(n) => Length::Points(n * context.page.0),
            Raw::PageHeight(n) => Length::Points(n * context.page.1),
        }
    }
}

type Copy = fn(&mut Style, &Style);

/// How to take one property from another style, and whether children inherit it.
fn copier(name: &str) -> Option<(Copy, bool)> {
    macro_rules! own {
        ($($field:tt)+) => { Some((|to, from| to.$($field)+ = from.$($field)+.clone(), false)) };
    }
    macro_rules! passed {
        ($field:ident) => {
            Some((|to, from| to.inherited.$field = from.inherited.$field.clone(), true))
        };
    }
    match name {
        "font-size" => passed!(size),
        "font-family" => passed!(families),
        "font-weight" => passed!(weight),
        "font-style" => passed!(italic),
        "font-variant" => passed!(capitals),
        "color" => passed!(color),
        "text-align" => passed!(align),
        "text-indent" => passed!(indent),
        "line-height" => passed!(line_height),
        "letter-spacing" => passed!(letter_spacing),
        "word-spacing" => passed!(word_spacing),
        "text-transform" => passed!(transform),
        "white-space" => passed!(spaces),
        "hyphens" => passed!(hyphens),
        "direction" => passed!(rtl),
        "list-style-type" | "list-style" => passed!(marker),
        "visibility" => passed!(visible),
        "border-collapse" => passed!(collapse),
        "margin" => own!(margin),
        "margin-top" => own!(margin[TOP]),
        "margin-right" => own!(margin[RIGHT]),
        "margin-bottom" => own!(margin[BOTTOM]),
        "margin-left" => own!(margin[LEFT]),
        "padding" => own!(padding),
        "padding-top" => own!(padding[TOP]),
        "padding-right" => own!(padding[RIGHT]),
        "padding-bottom" => own!(padding[BOTTOM]),
        "padding-left" => own!(padding[LEFT]),
        "border" => own!(border),
        "display" => own!(display),
        "flex-direction" => own!(flex_column),
        "grid-template-columns" => own!(columns),
        "float" => own!(float),
        "width" => own!(width),
        "height" => own!(height),
        "max-width" => own!(max_width),
        "max-height" => own!(max_height),
        "background" | "background-color" => own!(background),
        "vertical-align" => own!(vertical),
        _ => None,
    }
}

/// Splits at spaces outside parentheses and strings.
fn words(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut depth, mut quote) = (None, 0usize, None);
    for (i, c) in value.char_indices() {
        if quote.is_none() && depth == 0 && c.is_whitespace() {
            out.extend(start.take().map(|s| &value[s..i]));
            continue;
        }
        start.get_or_insert(i);
        match (quote, c) {
            (Some(q), _) => quote = Some(q).filter(|&q| q != c),
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    out.extend(start.map(|s| &value[s..]));
    out
}

fn color(text: &str) -> Option<Color> {
    if text.eq_ignore_ascii_case("transparent") {
        return Some(Color(0, 0, 0, 0));
    }
    svgtypes::Color::from_str(text.trim()).ok().map(|c| Color(c.red, c.green, c.blue, c.alpha))
}

fn line(text: &str) -> Option<Line> {
    Some(match text {
        "none" | "hidden" => Line::None,
        "solid" | "groove" | "ridge" | "inset" | "outset" => Line::Solid,
        "dashed" => Line::Dashed,
        "dotted" => Line::Dotted,
        "double" => Line::Double,
        _ => return None,
    })
}

fn border_width(text: &str) -> Option<Raw> {
    match text {
        "thin" => Some(Raw::Points(0.75)),
        "medium" => Some(Raw::Points(2.25)),
        "thick" => Some(Raw::Points(3.75)),
        _ => Raw::parse(text).filter(|r| *r != Raw::Auto),
    }
}

/// One to four values, clockwise from the top.
fn four<T: std::marker::Copy>(value: &str, parse: impl Fn(&str) -> Option<T>) -> Option<[T; 4]> {
    let list: Vec<T> = words(value).into_iter().map(parse).collect::<Option<_>>()?;
    Some(match list[..] {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    })
}

const SANS: [&str; 22] = [
    "sans",
    "arial",
    "helvetica",
    "verdana",
    "gotham",
    "futura",
    "calibri",
    "tahoma",
    "roboto",
    "lato",
    "avenir",
    "univers",
    "franklin",
    "gill",
    "trebuchet",
    "segoe",
    "montserrat",
    "frutiger",
    "myriad",
    "optima",
    "opensans",
    "din",
];

fn families(value: &str) -> Option<Arc<[Family]>> {
    let list: Vec<Family> = split_commas(value)
        .into_iter()
        .filter_map(|name| {
            let name = name.trim().trim_matches(['"', '\'']).trim().to_lowercase();
            Some(match name.as_str() {
                "" => return None,
                "serif" | "ui-serif" | "cursive" | "fantasy" => Family::Serif,
                "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" => Family::Sans,
                "monospace" | "ui-monospace" => Family::Mono,
                _ => Family::Named(name),
            })
        })
        .flat_map(|family| {
            // A font the book does not bring: its kind says what can stand in for it.
            let kind = match &family {
                Family::Named(n)
                    if ["mono", "courier", "consolas", "menlo", "code"].iter().any(|k| n.contains(k)) =>
                {
                    Some(Family::Mono)
                }
                Family::Named(n) if SANS.iter().any(|k| n.replace(' ', "").contains(k)) => Some(Family::Sans),
                _ => None,
            };
            [Some(family), kind]
        })
        .flatten()
        .collect();
    (!list.is_empty()).then(|| list.into())
}

/// The text of `content`, counters aside.
fn content(value: &str) -> Option<String> {
    let mut out = String::new();
    for word in words(value) {
        let Some(quote) = word.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            match word {
                "open-quote" => out.push('\u{201c}'),
                "close-quote" => out.push('\u{201d}'),
                "/" => break,
                _ => return None,
            }
            continue;
        };
        let inside = word[1..].strip_suffix(quote)?;
        let mut chars = inside.chars().peekable();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            let mut code = String::new();
            while code.len() < 6 && chars.peek().is_some_and(char::is_ascii_hexdigit) {
                code.extend(chars.next());
            }
            if code.is_empty() {
                out.extend(chars.next().filter(|c| *c != '\n'));
            } else {
                out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                chars.next_if(|c| c.is_whitespace());
            }
        }
    }
    Some(out)
}

fn marker(text: &str) -> Option<Marker> {
    Some(match text {
        "none" => Marker::None,
        "disc" => Marker::Disc,
        "circle" => Marker::Circle,
        "square" => Marker::Square,
        "decimal" => Marker::Decimal,
        "decimal-leading-zero" => Marker::LeadingZero,
        "lower-alpha" | "lower-latin" => Marker::LowerAlpha,
        "upper-alpha" | "upper-latin" => Marker::UpperAlpha,
        "lower-roman" => Marker::LowerRoman,
        "upper-roman" => Marker::UpperRoman,
        "lower-greek" => Marker::LowerGreek,
        _ => return None,
    })
}

fn break_value(text: &str) -> Option<Break> {
    Some(match text {
        "auto" => Break::Auto,
        "avoid" | "avoid-page" | "avoid-column" => Break::Avoid,
        "always" | "page" | "left" | "right" | "recto" | "verso" | "all" => Break::Always,
        _ => return None,
    })
}

/// Reads a list of declarations. What cannot be understood is left out.
pub(super) fn parse(list: &[Declaration]) -> Vec<Change> {
    let mut out = Vec::with_capacity(list.len());
    for declaration in list {
        let mut value = declaration.value.trim();
        let mut important = false;
        if let Some(at) =
            value.rfind('!').filter(|&at| value[at + 1..].trim().eq_ignore_ascii_case("important"))
        {
            important = true;
            value = value[..at].trim_end();
        }
        let mut sink = Sink { out: &mut out, important };
        if one(&mut sink, &declaration.name, value).is_none() && declaration.name == "font" {
            font(&mut sink, value);
        }
    }
    out
}

struct Sink<'a> {
    out: &'a mut Vec<Change>,
    important: bool,
}

impl Sink<'_> {
    fn set(&mut self, apply: impl Fn(&mut Style, &Context) + Send + Sync + 'static) -> Option<()> {
        self.out.push(Change { apply: Box::new(apply), important: self.important, sets_size: false });
        Some(())
    }

    fn length(&mut self, value: &str, field: fn(&mut Style) -> &mut Length) -> Option<()> {
        let raw = match value {
            "none" => Raw::Auto,
            _ => Raw::parse(value)?,
        };
        self.set(move |s, c| *field(s) = raw.resolve(s.inherited.size, c))
    }
}

fn one(sink: &mut Sink, name: &str, value: &str) -> Option<()> {
    let lower = value.to_ascii_lowercase();
    let value_lower = lower.as_str();
    if let Some(source) = ["inherit", "initial", "unset", "revert"].into_iter().find(|k| *k == value_lower) {
        let (copy, passes) = copier(name)?;
        let inherits = source == "inherit" || source != "initial" && passes;
        let size = name == "font-size";
        sink.set(move |s, c| if inherits { copy(s, c.parent) } else { copy(s, &Style::default()) });
        sink.out.last_mut()?.sets_size = size;
        return Some(());
    }
    let name = name.trim_start_matches("-webkit-").trim_start_matches("-epub-").trim_start_matches("-moz-");
    match name {
        "font-size" => {
            let parent = |factor: f32| Raw::Em(factor);
            let raw = match value_lower {
                "smaller" => parent(0.83),
                "larger" => parent(1.2),
                "xx-small" => Raw::Rem(0.6),
                "x-small" => Raw::Rem(0.7),
                "small" => Raw::Rem(0.85),
                "medium" => Raw::Rem(1.0),
                "large" => Raw::Rem(1.17),
                "x-large" => Raw::Rem(1.5),
                "xx-large" => Raw::Rem(2.0),
                _ => Raw::parse(value_lower).filter(|r| *r != Raw::Auto)?,
            };
            sink.set(move |s, c| {
                let size = c.parent.inherited.size;
                let new = raw.resolve(size, c).or_zero(size);
                // Nothing legible is smaller; `0` is a way of hiding.
                s.inherited.size = if new <= 0.0 { 0.01 } else { new.clamp(3.0, 400.0) };
            });
            sink.out.last_mut()?.sets_size = true;
            Some(())
        }
        "font-family" => {
            let list = families(value)?;
            sink.set(move |s, _| s.inherited.families = list.clone())
        }
        "font-weight" => {
            let weight: i32 = match value_lower {
                "normal" => 400,
                "bold" => 700,
                "bolder" => -1,
                "lighter" => -2,
                _ => value_lower.parse().ok().filter(|w| (1..=1000).contains(w))?,
            };
            sink.set(move |s, c| {
                let parent = c.parent.inherited.weight;
                s.inherited.weight = match weight {
                    -1 => {
                        if parent < 600 {
                            700
                        } else {
                            900
                        }
                    }
                    -2 => {
                        if parent > 600 {
                            400
                        } else {
                            300
                        }
                    }
                    w => w as u16,
                }
            })
        }
        "font-style" => {
            let italic = value_lower.starts_with("italic") || value_lower.starts_with("oblique");
            sink.set(move |s, _| s.inherited.italic = italic)
        }
        "font-variant" | "font-variant-caps" => {
            let capitals = match value_lower {
                v if v.contains("all-small-caps") => Capitals::AllSmall,
                v if v.contains("small-caps") => Capitals::Small,
                _ => Capitals::Normal,
            };
            sink.set(move |s, _| s.inherited.capitals = capitals)
        }
        "color" => {
            let color = color(value)?;
            sink.set(move |s, _| s.inherited.color = color)
        }
        "background-color" | "background" => {
            let found = words(value).into_iter().find_map(color);
            if found.is_none() && name == "background-color" {
                return None;
            }
            let found = found.filter(|c| c.3 > 0);
            sink.set(move |s, _| s.background = found)
        }
        "text-align" | "text-align-last" => {
            let align = match value_lower {
                "left" => Align::Left,
                "right" => Align::Right,
                "center" | "-webkit-center" | "-moz-center" => Align::Center,
                "justify" => Align::Justify,
                "start" => Align::Start,
                "end" => Align::End,
                _ => return None,
            };
            if name == "text-align" {
                sink.set(move |s, _| s.inherited.align = align)
            } else {
                sink.set(move |s, _| s.inherited.align_last = Some(align))
            }
        }
        "text-indent" => {
            let raw = Raw::parse(words(value_lower).first()?)?;
            sink.set(move |s, c| s.inherited.indent = raw.resolve(s.inherited.size, c))
        }
        "line-height" => {
            if value_lower == "normal" {
                return sink.set(|s, _| s.inherited.line_height = LineHeight::Normal);
            }
            if let Ok(factor) = value_lower.parse::<f32>() {
                return sink
                    .set(move |s, _| s.inherited.line_height = LineHeight::Factor(factor.clamp(0.0, 10.0)));
            }
            let raw = Raw::parse(value_lower).filter(|r| *r != Raw::Auto)?;
            sink.set(move |s, c| {
                let size = s.inherited.size;
                s.inherited.line_height = LineHeight::Points(raw.resolve(size, c).or_zero(size).max(0.0))
            })
        }
        "letter-spacing" | "word-spacing" => {
            let raw = if value_lower == "normal" { Raw::Points(0.0) } else { Raw::parse(value_lower)? };
            let letters = name == "letter-spacing";
            sink.set(move |s, c| {
                let size = s.inherited.size;
                let n = raw.resolve(size, c).or_zero(size).clamp(-size, 3.0 * size);
                *if letters { &mut s.inherited.letter_spacing } else { &mut s.inherited.word_spacing } = n;
            })
        }
        "text-transform" => {
            let transform = match value_lower {
                "none" => Transform::None,
                "uppercase" => Transform::Upper,
                "lowercase" => Transform::Lower,
                "capitalize" => Transform::Capitalize,
                _ => return None,
            };
            sink.set(move |s, _| s.inherited.transform = transform)
        }
        "text-decoration" | "text-decoration-line" => {
            let has = |k: &str| words(value_lower).contains(&k);
            let (under, strike, over, none) =
                (has("underline"), has("line-through"), has("overline"), has("none"));
            sink.set(move |s, _| {
                let i = &mut s.inherited;
                if none {
                    (i.underline, i.strike, i.overline) = (false, false, false);
                }
                i.underline |= under;
                i.strike |= strike;
                i.overline |= over;
            })
        }
        "white-space" => {
            let (kept, wraps) = match value_lower {
                "normal" => (Kept::Nothing, true),
                "nowrap" => (Kept::Nothing, false),
                "pre" => (Kept::All, false),
                "pre-wrap" | "break-spaces" => (Kept::All, true),
                "pre-line" => (Kept::Lines, true),
                _ => return None,
            };
            sink.set(move |s, _| s.inherited.spaces = Spaces { kept, wraps })
        }
        "hyphens" | "hyphenate" | "adobe-hyphenate" => {
            let on = value_lower != "none" && value_lower != "manual" && value_lower != "false";
            sink.set(move |s, _| s.inherited.hyphens = on)
        }
        "direction" => {
            let rtl = value_lower == "rtl";
            sink.set(move |s, _| s.inherited.rtl = rtl)
        }
        "visibility" => {
            let visible = value_lower == "visible";
            sink.set(move |s, _| s.inherited.visible = visible)
        }
        "opacity" => {
            let hidden = value_lower.parse::<f32>().ok()? < 0.02;
            sink.set(move |s, _| s.transparent = hidden)
        }
        "widows" | "orphans" => {
            let n: u8 = value_lower.parse().ok().filter(|n| *n > 0)?;
            let widows = name == "widows";
            sink.set(move |s, _| {
                *if widows { &mut s.inherited.widows } else { &mut s.inherited.orphans } = n.min(9)
            })
        }
        "list-style-type" | "list-style" | "list-style-position" => {
            for word in words(value_lower) {
                if let Some(marker) = marker(word) {
                    sink.set(move |s, _| s.inherited.marker = marker);
                } else if matches!(word, "inside" | "outside") {
                    let inside = word == "inside";
                    sink.set(move |s, _| s.inherited.marker_inside = inside);
                }
            }
            Some(())
        }
        "border-collapse" => {
            let collapse = value_lower == "collapse";
            sink.set(move |s, _| s.inherited.collapse = collapse)
        }
        "border-spacing" => {
            let list: Vec<Raw> = words(value_lower).into_iter().map(Raw::parse).collect::<Option<_>>()?;
            let (a, b) = (*list.first()?, *list.last()?);
            sink.set(move |s, c| {
                let size = s.inherited.size;
                s.inherited.spacing = (a.resolve(size, c).or_zero(0.0), b.resolve(size, c).or_zero(0.0))
            })
        }
        "caption-side" => {
            let below = value_lower == "bottom";
            sink.set(move |s, _| s.inherited.caption_below = below)
        }
        "display" => {
            let display = match value_lower {
                "none" => Display::None,
                "inline" | "contents" => Display::Inline,
                "inline-block" | "inline-table" | "inline-flex" | "inline-grid" => Display::InlineBlock,
                "flex" => Display::Flex,
                "grid" => Display::Grid,
                "block" | "flow-root" | "oeb-page-head" | "oeb-page-foot" => Display::Block,
                "list-item" => Display::ListItem,
                "table" => Display::Table,
                "table-caption" => Display::Caption,
                "table-header-group" => Display::HeaderGroup,
                "table-row-group" => Display::RowGroup,
                "table-footer-group" => Display::FooterGroup,
                "table-row" => Display::Row,
                "table-cell" => Display::Cell,
                "table-column" | "table-column-group" => Display::None,
                "ruby" => Display::Ruby,
                "ruby-text" => Display::RubyText,
                _ => return None,
            };
            sink.set(move |s, _| s.display = display)
        }
        "float" | "clear" => {
            let side = match value_lower {
                "none" => Side::None,
                "left" | "inline-start" => Side::Left,
                "right" | "inline-end" => Side::Right,
                "both" => Side::Both,
                _ => return None,
            };
            let float = name == "float";
            sink.set(move |s, _| *if float { &mut s.float } else { &mut s.clear } = side)
        }
        "flex-direction" => {
            let column = value_lower.starts_with("column");
            sink.set(move |s, _| s.flex_column = column)
        }
        "grid-template-columns" => {
            let columns = grid_columns(value_lower)?;
            sink.set(move |s, _| s.columns = columns)
        }
        "position" => {
            let out = matches!(value_lower, "absolute" | "fixed");
            sink.set(move |s, _| s.out_of_flow = out)
        }
        "clip" | "clip-path" => {
            let clipped = value_lower.contains("rect(0")
                || value_lower.contains("inset(50%")
                || value_lower.contains("inset(100%");
            sink.set(move |s, _| s.clipped |= clipped)
        }
        "left" | "top" | "right" => {
            let raw = Raw::parse(value_lower)?;
            sink.set(move |s, c| s.clipped |= raw.resolve(s.inherited.size, c).or_zero(1.0) < -400.0)
        }
        "margin" => {
            let all = four(value_lower, Raw::parse)?;
            sink.set(move |s, c| s.margin = all.map(|r| r.resolve(s.inherited.size, c)))
        }
        "margin-top" | "margin-block-start" => sink.length(value_lower, |s| &mut s.margin[TOP]),
        "margin-right" | "margin-inline-end" => sink.length(value_lower, |s| &mut s.margin[RIGHT]),
        "margin-bottom" | "margin-block-end" => sink.length(value_lower, |s| &mut s.margin[BOTTOM]),
        "margin-left" | "margin-inline-start" => sink.length(value_lower, |s| &mut s.margin[LEFT]),
        "padding" => {
            let all = four(value_lower, Raw::parse)?;
            sink.set(move |s, c| s.padding = all.map(|r| r.resolve(s.inherited.size, c)))
        }
        "padding-top" | "padding-block-start" => sink.length(value_lower, |s| &mut s.padding[TOP]),
        "padding-right" | "padding-inline-end" => sink.length(value_lower, |s| &mut s.padding[RIGHT]),
        "padding-bottom" | "padding-block-end" => sink.length(value_lower, |s| &mut s.padding[BOTTOM]),
        "padding-left" | "padding-inline-start" => sink.length(value_lower, |s| &mut s.padding[LEFT]),
        "width" => sink.length(value_lower, |s| &mut s.width),
        "height" => sink.length(value_lower, |s| &mut s.height),
        "min-width" => sink.length(value_lower, |s| &mut s.min_width),
        "max-width" => sink.length(value_lower, |s| &mut s.max_width),
        "min-height" => sink.length(value_lower, |s| &mut s.min_height),
        "max-height" => sink.length(value_lower, |s| &mut s.max_height),
        "box-sizing" => {
            let border = value_lower == "border-box";
            sink.set(move |s, _| s.border_box = border)
        }
        "vertical-align" => {
            let vertical = match value_lower {
                "baseline" => Vertical::Baseline,
                "sub" => Vertical::Sub,
                "super" => Vertical::Super,
                "top" | "text-top" => Vertical::Top,
                "middle" => Vertical::Middle,
                "bottom" | "text-bottom" => Vertical::Bottom,
                _ => {
                    let raw = Raw::parse(value_lower).filter(|r| *r != Raw::Auto)?;
                    return sink
                        .set(move |s, c| s.vertical = Vertical::Raised(raw.resolve(s.inherited.size, c)));
                }
            };
            sink.set(move |s, _| s.vertical = vertical)
        }
        "page-break-before" | "break-before" => {
            let value = break_value(value_lower)?;
            sink.set(move |s, _| s.break_before = value)
        }
        "page-break-after" | "break-after" => {
            let value = break_value(value_lower)?;
            sink.set(move |s, _| s.break_after = value)
        }
        "page-break-inside" | "break-inside" => {
            let value = break_value(value_lower)?;
            sink.set(move |s, _| s.break_inside = value)
        }
        "content" => {
            let text: Arc<str> = content(value)?.into();
            sink.set(move |s, _| s.content = Some(text.clone()))
        }
        "border-radius" => {
            let raw = Raw::parse(words(value_lower).first()?)?;
            sink.set(move |s, c| s.radius = raw.resolve(s.inherited.size, c).or_zero(0.0).clamp(0.0, 40.0))
        }
        _ => border(sink, name.strip_prefix("border")?, value_lower),
    }
}

/// `border`, `border-left`, `border-color`, `border-top-width` and their kin.
fn border(sink: &mut Sink, name: &str, value: &str) -> Option<()> {
    let side = [("-top", TOP), ("-right", RIGHT), ("-bottom", BOTTOM), ("-left", LEFT)];
    let found = side.iter().find_map(|(text, side)| Some((*side, name.strip_prefix(text)?)));
    let (sides, what) = match found {
        Some((side, rest)) => (vec![side], rest),
        None => (vec![TOP, RIGHT, BOTTOM, LEFT], name),
    };
    let paint = |text: &str| {
        let own = text.eq_ignore_ascii_case("currentcolor");
        if own {
            Some(None)
        } else {
            color(text).map(Some)
        }
    };
    match what {
        "" => {
            let (mut width, mut kind, mut tint) = (Raw::Points(2.25), Line::None, None);
            for word in words(value) {
                if let Some(found) = line(word) {
                    kind = found;
                } else if let Some(found) = border_width(word) {
                    width = found;
                } else {
                    tint = paint(word)?;
                }
            }
            sink.set(move |s, c| {
                let width = width.resolve(s.inherited.size, c).or_zero(0.0).clamp(0.0, 60.0);
                for &side in &sides {
                    s.border[side] = Border { width, line: kind, color: tint };
                }
            })
        }
        "-width" => {
            let all = four(value, border_width)?;
            sink.set(move |s, c| {
                for &side in &sides {
                    s.border[side].width =
                        all[side].resolve(s.inherited.size, c).or_zero(0.0).clamp(0.0, 60.0);
                }
            })
        }
        "-style" => {
            let all = four(value, line)?;
            sink.set(move |s, _| sides.iter().for_each(|&side| s.border[side].line = all[side]))
        }
        "-color" => {
            let all = four(value, paint)?;
            sink.set(move |s, _| sides.iter().for_each(|&side| s.border[side].color = all[side]))
        }
        _ => None,
    }
}

/// The `font` shorthand: styles, then size, then families.
fn font(sink: &mut Sink, value: &str) -> Option<()> {
    let parts = words(value);
    let is_size = |w: &&str| {
        let size = w.split('/').next().unwrap_or("");
        Raw::parse(size).is_some_and(|r| r != Raw::Auto && !size.chars().all(|c| c.is_ascii_digit()))
            || ["medium", "small", "large"].iter().any(|k| size.ends_with(k))
    };
    let at = parts.iter().position(is_size)?;
    for word in &parts[..at] {
        for name in ["font-style", "font-variant", "font-weight"] {
            let fits = match name {
                "font-style" => matches!(*word, "italic" | "oblique"),
                "font-variant" => *word == "small-caps",
                _ => word.starts_with("bold") || word.parse::<u16>().is_ok(),
            };
            if fits {
                one(sink, name, word);
            }
        }
    }
    let (size, height) = parts[at].split_once('/').unwrap_or((parts[at], "normal"));
    one(sink, "font-size", size);
    one(sink, "line-height", height);
    one(sink, "font-family", &parts[at + 1..].join(" "))
}

/// How many tracks `grid-template-columns` names: `1fr 2fr`, `repeat(3, 1fr)`.
fn grid_columns(value: &str) -> Option<u16> {
    let mut count = 0u16;
    let mut rest = value.trim();
    while !rest.is_empty() {
        if let Some(inside) = rest.strip_prefix("repeat(") {
            let end = inside.find(')')?;
            let times: u16 = inside[..end].split(',').next()?.trim().parse().ok()?;
            count = count.saturating_add(times);
            rest = inside[end + 1..].trim_start();
        } else if let Some(inside) = rest.strip_prefix("minmax(") {
            let end = inside.find(')')?;
            count = count.saturating_add(1);
            rest = inside[end + 1..].trim_start();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if !rest[..end].starts_with('[') {
                count = count.saturating_add(1);
            }
            rest = rest[end..].trim_start();
        }
    }
    (count > 0).then_some(count.min(12))
}

#[cfg(test)]
mod tests {

    #[test]
    fn counts_grid_columns() {
        assert_eq!(grid_columns("1fr 2fr"), Some(2));
        assert_eq!(grid_columns("repeat(3, 1fr)"), Some(3));
        assert_eq!(grid_columns("[a] 100px minmax(10px, 1fr) [b] auto"), Some(3));
        assert_eq!(grid_columns(""), None);
    }

    use super::*;

    fn style(css: &str) -> Style {
        let list: Vec<Declaration> = css
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .map(|(n, v)| Declaration { name: n.trim().into(), value: v.trim().into() })
            .collect();
        let mut parent = Style::default();
        parent.inherited.size = 10.0;
        let context = Context { parent: &parent, root_size: 12.0, page: (300.0, 400.0) };
        let mut style = Style::inside(&parent);
        parse(&list).iter().for_each(|c| c.apply(&mut style, &context));
        style
    }

    #[test]
    fn reads_values() {
        let s = style(
            "font-size: 2em; margin: 1em 10% auto; width: 50vw; line-height: 150%; color: #f00 !important",
        );
        assert_eq!(s.inherited.size, 20.0);
        assert_eq!(s.margin, [Length::Points(20.0), Length::Share(0.1), Length::Auto, Length::Share(0.1)]);
        assert_eq!((s.width, s.inherited.line_height), (Length::Points(150.0), LineHeight::Points(30.0)));
        assert_eq!(s.inherited.color, Color(255, 0, 0, 255));
        let s =
            style("border: 1px solid; border-left: none; border-bottom-color: blue; border-width: 2pt 4px");
        assert_eq!(s.border.map(|b| b.size()), [2.0, 3.0, 2.0, 0.0]);
        assert_eq!(s.border[BOTTOM].color, Some(Color(0, 0, 255, 255)));
        let s = style("font: italic 700 14pt/1.5 'Gotham Book', serif; content: 'a\\2014 b' \"c\"");
        assert_eq!((s.inherited.italic, s.inherited.weight, s.inherited.size), (true, 700, 14.0));
        assert_eq!(*s.inherited.families, [Family::Named("gotham book".into()), Family::Sans, Family::Serif]);
        assert_eq!(s.content.as_deref(), Some("a—bc"));
        assert_eq!(style("font-size: inherit").inherited.size, 10.0);
    }

    #[test]
    fn ignores_nonsense() {
        let s = style("margin: 1em x; width: ten; border: 1px solid nope; font-size: -; display: banana; color: 12; x: y");
        assert_eq!((s.margin[0], s.width, s.border[0].size()), (Length::ZERO, Length::Auto, 0.0));
        assert_eq!((s.inherited.size, s.display), (10.0, Display::Inline));
    }
}
