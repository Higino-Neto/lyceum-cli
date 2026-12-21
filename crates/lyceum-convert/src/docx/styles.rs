//! Paragraph and character properties, the styles that hold them, and the
//! CSS they become. Sizes: twips (1/20 pt) for space, half points for type.
use super::xml::Xml;
use rustc_hash::FxHashMap;
use std::fmt::Write;

#[derive(Clone, Default, PartialEq, Eq, Hash, Debug)]
pub(super) struct RunProps {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub caps: Option<bool>,
    pub small_caps: Option<bool>,
    pub hidden: Option<bool>,
    /// Half points.
    pub size: Option<u32>,
    pub color: Option<String>,
    pub highlight: Option<String>,
    /// `superscript` or `subscript`.
    pub vertical: Option<String>,
    pub lang: Option<String>,
    pub rtl: Option<bool>,
}

#[derive(Clone, Default, Debug)]
pub(super) struct ParaProps {
    pub align: Option<String>,
    pub left: Option<i64>,
    pub right: Option<i64>,
    /// Negative for a hanging indent.
    pub first: Option<i64>,
    pub before: Option<i64>,
    pub after: Option<i64>,
    /// 240 is single spacing, when the rule is `auto`.
    pub line: Option<i64>,
    pub outline: Option<u8>,
    pub numbering: Option<(String, u8)>,
    pub page_break: Option<bool>,
    pub rtl: Option<bool>,
}

macro_rules! overlay {
    ($self:ident, $other:ident, $($field:ident),*) => {
        $( if $other.$field.is_some() { $self.$field = $other.$field.clone(); } )*
    };
}

impl RunProps {
    pub fn overlay(&mut self, other: &RunProps) {
        overlay!(
            self, other, bold, italic, underline, strike, caps, small_caps, hidden, size, color, highlight,
            vertical, lang, rtl
        );
    }

    pub fn read(x: &Xml, props: usize) -> RunProps {
        let mut out = RunProps {
            bold: x.flag(props, "b"),
            italic: x.flag(props, "i"),
            strike: x.flag(props, "strike").or_else(|| x.flag(props, "dstrike")),
            caps: x.flag(props, "caps"),
            small_caps: x.flag(props, "smallCaps"),
            hidden: x.flag(props, "vanish"),
            rtl: x.flag(props, "rtl"),
            ..RunProps::default()
        };
        out.underline = x.child_val(props, "u").map(|v| v != "none");
        out.size = x.child_val(props, "sz").and_then(|v| v.parse().ok());
        out.color = x.child_val(props, "color").map(str::to_owned);
        out.highlight = x.child_val(props, "highlight").map(str::to_owned).or_else(|| {
            let shading = x.child(props, "shd")?;
            x.attribute(shading, "fill").filter(|f| *f != "auto" && *f != "FFFFFF").map(|f| f.to_owned())
        });
        out.vertical = x.child_val(props, "vertAlign").map(str::to_owned);
        out.lang = x.child_val(props, "lang").map(str::to_owned);
        out
    }

    /// CSS declarations of the differences from `base`.
    pub fn css(&self, base: &RunProps, out: &mut String) {
        let on = |v: Option<bool>| v.unwrap_or(false);
        if on(self.bold) != on(base.bold) {
            out.push_str(if on(self.bold) { "font-weight: bold; " } else { "font-weight: normal; " });
        }
        if on(self.italic) != on(base.italic) {
            out.push_str(if on(self.italic) { "font-style: italic; " } else { "font-style: normal; " });
        }
        let lines = |p: &RunProps| (on(p.underline), on(p.strike));
        if lines(self) != lines(base) {
            out.push_str(match lines(self) {
                (true, true) => "text-decoration: underline line-through; ",
                (true, false) => "text-decoration: underline; ",
                (false, true) => "text-decoration: line-through; ",
                (false, false) => "text-decoration: none; ",
            });
        }
        if on(self.caps) && !on(base.caps) {
            out.push_str("text-transform: uppercase; ");
        }
        if on(self.small_caps) && !on(base.small_caps) {
            out.push_str("font-variant: small-caps; ");
        }
        if let (Some(size), Some(base_size)) = (self.size, base.size) {
            if size != base_size && size > 0 {
                let _ = write!(out, "font-size: {}em; ", round(size as f64 / base_size as f64));
            }
        }
        if let Some(color) =
            self.color.as_deref().filter(|c| *c != "auto" && Some(*c) != base.color.as_deref())
        {
            if is_hex(color) && color != "000000" {
                let _ = write!(out, "color: #{color}; ");
            }
        }
        if let Some(highlight) = self.highlight.as_deref().filter(|h| Some(*h) != base.highlight.as_deref()) {
            if let Some(css) = highlight_color(highlight) {
                let _ = write!(out, "background-color: {css}; ");
            }
        }
    }
}

impl ParaProps {
    pub fn overlay(&mut self, other: &ParaProps) {
        overlay!(
            self, other, align, left, right, first, before, after, line, outline, numbering, page_break, rtl
        );
    }

    pub fn read(x: &Xml, props: usize) -> ParaProps {
        let mut out = ParaProps {
            align: x.child_val(props, "jc").map(str::to_owned),
            outline: x.child_val(props, "outlineLvl").and_then(|v| v.parse().ok()),
            page_break: x.flag(props, "pageBreakBefore"),
            rtl: x.flag(props, "bidi"),
            ..ParaProps::default()
        };
        if let Some(indent) = x.child(props, "ind") {
            out.left = x.number(indent, "left").or_else(|| x.number(indent, "start"));
            out.right = x.number(indent, "right").or_else(|| x.number(indent, "end"));
            out.first = x.number(indent, "hanging").map(|h| -h).or_else(|| x.number(indent, "firstLine"));
        }
        if let Some(spacing) = x.child(props, "spacing") {
            out.before = x.number(spacing, "before");
            out.after = x.number(spacing, "after");
            if x.attribute(spacing, "lineRule").is_none_or(|r| r == "auto") {
                out.line = x.number(spacing, "line");
            }
        }
        if let Some(numbering) = x.child(props, "numPr") {
            let id = x.child_val(numbering, "numId").unwrap_or("0").to_owned();
            let level = x.child_val(numbering, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            out.numbering = Some((id, level));
        }
        out
    }

    /// CSS declarations; `list` leaves the indents to the list marker.
    pub fn css(&self, out: &mut String) {
        match self.align.as_deref() {
            Some("center") => out.push_str("text-align: center; "),
            Some("right" | "end") => out.push_str("text-align: right; "),
            Some("both" | "distribute" | "lowKashida" | "mediumKashida" | "highKashida") => {
                out.push_str("text-align: justify; ")
            }
            Some("left" | "start") => out.push_str("text-align: left; "),
            _ => {}
        }
        let em = |twips: i64| round(twips as f64 / 240.0);
        for (name, value) in
            [("margin-left", self.left), ("margin-right", self.right), ("text-indent", self.first)]
        {
            if let Some(value) = value.filter(|v| *v != 0) {
                let _ = write!(out, "{name}: {}em; ", em(value));
            }
        }
        for (name, value) in [("margin-top", self.before), ("margin-bottom", self.after)] {
            if let Some(value) = value {
                let _ = write!(out, "{name}: {}em; ", em(value));
            }
        }
        if let Some(line) = self.line.filter(|l| *l > 0 && *l != 240) {
            let _ = write!(out, "line-height: {}; ", round(1.2 * line as f64 / 240.0));
        }
        if self.page_break == Some(true) {
            out.push_str("page-break-before: always; ");
        }
    }
}

fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn is_hex(color: &str) -> bool {
    color.len() == 6 && color.bytes().all(|b| b.is_ascii_hexdigit())
}

fn highlight_color(name: &str) -> Option<String> {
    let css = match name {
        "yellow" => "#ffff00",
        "green" => "#00ff00",
        "cyan" => "#00ffff",
        "magenta" => "#ff00ff",
        "blue" => "#0000ff",
        "red" => "#ff0000",
        "darkBlue" => "#000080",
        "darkCyan" => "#008080",
        "darkGreen" => "#008000",
        "darkMagenta" => "#800080",
        "darkRed" => "#800000",
        "darkYellow" => "#808000",
        "darkGray" => "#808080",
        "lightGray" => "#c0c0c0",
        "black" => "#000000",
        other if is_hex(other) => return Some(format!("#{other}")),
        _ => return None,
    };
    Some(css.to_owned())
}

pub(super) struct Style {
    pub name: String,
    pub based_on: Option<String>,
    pub para: ParaProps,
    pub run: RunProps,
}

#[derive(Default)]
pub(super) struct Styles {
    pub styles: FxHashMap<String, Style>,
    pub default_paragraph: Option<String>,
    pub default_run: RunProps,
    pub default_para: ParaProps,
}

impl Styles {
    pub fn read(x: &Xml) -> Styles {
        let mut styles = Styles::default();
        if let Some(defaults) = x.child(0, "docDefaults") {
            if let Some(props) = x.child(defaults, "rPrDefault").and_then(|d| x.child(d, "rPr")) {
                styles.default_run = RunProps::read(x, props);
            }
            if let Some(props) = x.child(defaults, "pPrDefault").and_then(|d| x.child(d, "pPr")) {
                styles.default_para = ParaProps::read(x, props);
            }
        }
        for (index, _) in x.children(0).filter(|c| c.1 == "style") {
            let Some(id) = x.attribute(index, "styleId") else { continue };
            let kind = x.attribute(index, "type").unwrap_or("paragraph");
            if kind == "paragraph" && x.attribute(index, "default").is_some_and(|d| d == "1" || d == "true") {
                styles.default_paragraph = Some(id.to_owned());
            }
            let style = Style {
                name: x.child_val(index, "name").unwrap_or(id).to_owned(),
                based_on: x.child_val(index, "basedOn").map(str::to_owned),
                para: x.child(index, "pPr").map(|p| ParaProps::read(x, p)).unwrap_or_default(),
                run: x.child(index, "rPr").map(|p| RunProps::read(x, p)).unwrap_or_default(),
            };
            styles.styles.insert(id.to_owned(), style);
        }
        styles.default_run.size = styles.default_run.size.or(Some(20));
        styles
    }

    /// The chain of a style, its farthest ancestor first.
    fn chain(&self, id: &str) -> Vec<&Style> {
        let mut chain = Vec::new();
        let mut next = Some(id);
        while let Some(id) = next {
            let Some(style) = self.styles.get(id) else { break };
            if chain.len() > 32 || chain.iter().any(|s: &&Style| std::ptr::eq(*s, style)) {
                break;
            }
            chain.push(style);
            next = style.based_on.as_deref();
        }
        chain.reverse();
        chain
    }

    /// Properties of a paragraph style, inherited ones included.
    pub fn paragraph(&self, id: Option<&str>) -> (ParaProps, RunProps) {
        let mut para = self.default_para.clone();
        let mut run = self.default_run.clone();
        let id = id.or(self.default_paragraph.as_deref());
        for style in id.map(|id| self.chain(id)).unwrap_or_default() {
            para.overlay(&style.para);
            run.overlay(&style.run);
        }
        (para, run)
    }

    pub fn character(&self, id: &str) -> RunProps {
        let mut run = RunProps::default();
        for style in self.chain(id) {
            run.overlay(&style.run);
        }
        run
    }

    /// Heading level of a paragraph style: from its outline level, or a
    /// built-in name like `heading 2` or `Title`.
    pub fn heading_level(&self, id: Option<&str>, para: &ParaProps) -> Option<u8> {
        if let Some(level) = para.outline.filter(|l| *l < 9) {
            return Some((level + 1).min(6));
        }
        let style = self.styles.get(id?)?;
        let name = style.name.to_ascii_lowercase();
        if name == "title" {
            return Some(1);
        }
        let level: u8 = name.strip_prefix("heading ")?.trim().parse().ok()?;
        (1..=9).contains(&level).then_some(level.min(6))
    }
}
