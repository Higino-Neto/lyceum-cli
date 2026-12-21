//! What CSS says about each element, worked out for paper.
mod cascade;
mod parse;
mod selector;

pub(crate) use cascade::{Face, Sheets, Styled};

/// A list of selectors, as a reader writes them, to find elements in a
/// chapter.
#[derive(Debug)]
pub(crate) struct Matcher {
    selectors: Vec<selector::Selector>,
    pub text: String,
}

impl PartialEq for Matcher {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Clone for Matcher {
    fn clone(&self) -> Self {
        Matcher::parse(&self.text).expect("parsed once")
    }
}

/// Where each element stands, for [`Matcher::matches`].
pub(crate) struct Places(Vec<selector::Place>);

impl Matcher {
    pub fn parse(text: &str) -> Option<Matcher> {
        let selectors: Vec<selector::Selector> = text
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(selector::Selector::parse)
            .collect::<Option<_>>()?;
        (!selectors.is_empty()).then(|| Matcher { selectors, text: text.to_owned() })
    }

    pub fn places(doc: &crate::book::Document) -> Places {
        Places(selector::places(doc))
    }

    pub fn matches(&self, doc: &crate::book::Document, places: &Places, index: usize) -> bool {
        self.selectors.iter().any(|s| s.matches(doc, &places.0, index))
    }
}
use std::sync::Arc;

/// Sizes in points. Percentages wait for the box around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Length {
    Auto,
    Points(f32),
    /// 1.0 for the whole.
    Share(f32),
}

impl Length {
    pub const ZERO: Length = Length::Points(0.0);

    pub fn of(self, whole: f32) -> Option<f32> {
        match self {
            Length::Auto => None,
            Length::Points(p) => Some(p),
            Length::Share(s) => Some(s * whole),
        }
    }

    pub fn or_zero(self, whole: f32) -> f32 {
        self.of(whole).unwrap_or(0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Color(pub u8, pub u8, pub u8, pub u8);

impl Color {
    pub const BLACK: Color = Color(0, 0, 0, 255);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Display {
    None,
    Inline,
    InlineBlock,
    Block,
    ListItem,
    Table,
    Caption,
    HeaderGroup,
    RowGroup,
    FooterGroup,
    Row,
    Cell,
    Ruby,
    RubyText,
    /// Children side by side, as a row of cells.
    Flex,
    /// Children in rows of [`Style::columns`] cells.
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align {
    /// The side where reading starts.
    Start,
    Left,
    Right,
    Center,
    Justify,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    None,
    Left,
    Right,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LineHeight {
    Normal,
    Factor(f32),
    Points(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Capitals {
    Normal,
    Small,
    AllSmall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transform {
    None,
    Upper,
    Lower,
    Capitalize,
}

/// `white-space`, as its two independent halves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spaces {
    pub kept: Kept,
    pub wraps: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Nothing,
    Lines,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Vertical {
    Baseline,
    Sub,
    Super,
    Top,
    Middle,
    Bottom,
    Raised(Length),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Break {
    Auto,
    Avoid,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Marker {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    LeadingZero,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    LowerGreek,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    None,
    Solid,
    Dashed,
    Dotted,
    Double,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Border {
    pub width: f32,
    pub line: Line,
    /// The text's, when not given.
    pub color: Option<Color>,
}

impl Border {
    const NONE: Border = Border { width: 2.25, line: Line::None, color: None };

    pub fn size(&self) -> f32 {
        if self.line == Line::None {
            0.0
        } else {
            self.width
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Family {
    /// Lower case.
    Named(String),
    Serif,
    Sans,
    Mono,
}

/// Top, right, bottom, left.
pub(crate) type Edges<T> = [T; 4];
pub(crate) const TOP: usize = 0;
pub(crate) const RIGHT: usize = 1;
pub(crate) const BOTTOM: usize = 2;
pub(crate) const LEFT: usize = 3;

#[derive(Clone, Debug)]
pub(crate) struct Style {
    pub inherited: Inherited,
    pub display: Display,
    pub float: Side,
    pub clear: Side,
    pub out_of_flow: bool,
    /// Columns of a grid; 0 when it does not say.
    pub columns: u16,
    /// A flex box that stacks its children instead of lining them up.
    pub flex_column: bool,
    /// Cut to nothing or pushed off the page.
    pub clipped: bool,
    pub margin: Edges<Length>,
    pub padding: Edges<Length>,
    pub border: Edges<Border>,
    pub radius: f32,
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub max_width: Length,
    pub min_height: Length,
    pub max_height: Length,
    /// `width` counts padding and border.
    pub border_box: bool,
    pub background: Option<Color>,
    pub vertical: Vertical,
    pub break_before: Break,
    pub break_after: Break,
    pub break_inside: Break,
    pub transparent: bool,
    pub content: Option<Arc<str>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Inherited {
    pub families: Arc<[Family]>,
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
    pub capitals: Capitals,
    pub color: Color,
    pub align: Align,
    pub align_last: Option<Align>,
    pub indent: Length,
    pub line_height: LineHeight,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub transform: Transform,
    pub spaces: Spaces,
    pub hyphens: bool,
    pub rtl: bool,
    pub marker: Marker,
    pub marker_inside: bool,
    pub widows: u8,
    pub orphans: u8,
    pub visible: bool,
    pub collapse: bool,
    pub spacing: (f32, f32),
    pub caption_below: bool,
    pub language: Option<Arc<str>>,
    // Not inherited in CSS, but drawn over everything inside.
    pub underline: bool,
    pub strike: bool,
    pub overline: bool,
}

/// What CSS calls `medium`.
pub(crate) const MEDIUM: f32 = 12.0;

impl Default for Style {
    fn default() -> Self {
        Style {
            inherited: Inherited {
                families: Arc::new([Family::Serif]),
                size: MEDIUM,
                weight: 400,
                italic: false,
                capitals: Capitals::Normal,
                color: Color::BLACK,
                align: Align::Start,
                align_last: None,
                indent: Length::ZERO,
                line_height: LineHeight::Normal,
                letter_spacing: 0.0,
                word_spacing: 0.0,
                transform: Transform::None,
                spaces: Spaces { kept: Kept::Nothing, wraps: true },
                hyphens: true,
                rtl: false,
                marker: Marker::Disc,
                marker_inside: false,
                widows: 2,
                orphans: 2,
                visible: true,
                collapse: false,
                spacing: (0.0, 0.0),
                caption_below: false,
                language: None,
                underline: false,
                strike: false,
                overline: false,
            },
            display: Display::Inline,
            float: Side::None,
            clear: Side::None,
            out_of_flow: false,
            columns: 0,
            flex_column: false,
            clipped: false,
            margin: [Length::ZERO; 4],
            padding: [Length::ZERO; 4],
            border: [Border::NONE; 4],
            radius: 0.0,
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            max_width: Length::Auto,
            min_height: Length::Auto,
            max_height: Length::Auto,
            border_box: false,
            background: None,
            vertical: Vertical::Baseline,
            break_before: Break::Auto,
            break_after: Break::Auto,
            break_inside: Break::Auto,
            transparent: false,
            content: None,
        }
    }
}

impl Style {
    /// The style an element starts from.
    pub fn inside(parent: &Style) -> Style {
        Style { inherited: parent.inherited.clone(), ..Style::default() }
    }

    /// Text for programs, like the words behind a scanned page.
    pub fn is_hidden(&self) -> bool {
        let tiny = |l: Length| matches!(l, Length::Points(p) if p < 2.0);
        self.display == Display::None
            || self.transparent
            || self.inherited.size < 0.1
            || self.out_of_flow && (self.clipped || tiny(self.width) && tiny(self.height))
    }

    pub fn is_inline(&self) -> bool {
        matches!(self.display, Display::Inline | Display::InlineBlock | Display::Ruby | Display::RubyText)
            && self.float == Side::None
    }

    /// Padding and border of one side.
    pub fn edge(&self, side: usize, width: f32) -> f32 {
        self.padding[side].or_zero(width).max(0.0) + self.border[side].size()
    }
}
