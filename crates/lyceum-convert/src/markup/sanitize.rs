//! What each element may keep.
//!
//! The result is valid HTML5 without scripts or forms. Presentation that HTML
//! dropped along the years (`align`, `<font>`...) becomes CSS, and no rule here
//! removes text a reader would see.
use crate::book::{Attribute, Document, Span};
use std::borrow::Cow;

pub(super) enum Verdict {
    Keep,
    Rename(Cow<'static, str>),
    /// Keep only the children.
    Unwrap,
    Remove,
}

/// The attributes of the element being parsed.
pub(super) struct Tag<'a> {
    pub source: &'a str,
    pub doc: &'a mut Document,
    pub first: usize,
}

impl Tag<'_> {
    fn read(&self, span: Span) -> &str {
        self.doc.get_in(self.source, span)
    }

    fn position(&self, name: &str) -> Option<usize> {
        (self.first..self.doc.attributes.len()).find(|&i| self.read(self.doc.attributes[i].name) == name)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        Some(self.read(self.doc.attributes[self.position(name)?].value))
    }

    fn take(&mut self, name: &str) -> Option<String> {
        let index = self.position(name)?;
        let value = self.doc.attributes.remove(index).value;
        let value = self.read(value).trim().to_owned();
        Some(value)
    }

    fn set(&mut self, name: &str, value: &str) {
        let value = self.doc.add(value);
        match self.position(name) {
            Some(index) => self.doc.attributes[index].value = value,
            None => {
                let name = self.doc.add(name);
                self.doc.attributes.push(Attribute { name, value });
            }
        }
    }

    fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        let mut i = self.first;
        while i < self.doc.attributes.len() {
            if keep(self.read(self.doc.attributes[i].name)) {
                i += 1;
            } else {
                self.doc.attributes.remove(i);
            }
        }
    }

    /// Declarations that came from markup lose to the element's own style.
    fn add_style(&mut self, declarations: &[String]) {
        if declarations.is_empty() {
            return;
        }
        let mut style = declarations.join("; ");
        if let Some(own) = self.get("style").map(str::trim).filter(|s| !s.is_empty()) {
            style.push_str("; ");
            style.push_str(own);
        }
        self.set("style", &style);
    }
}

/// Ids cannot hold spaces; the same change is made to the links.
pub(crate) fn clean_id(id: &str) -> Cow<'_, str> {
    let id = id.trim();
    if id.contains(char::is_whitespace) {
        Cow::Owned(id.replace(char::is_whitespace, "-"))
    } else {
        Cow::Borrowed(id)
    }
}

/// An element in the HTML namespace.
pub(super) fn element(name: &str, parent: &str, tag: &mut Tag) -> Verdict {
    let lower = if name.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    };
    let mut style: Vec<String> = Vec::new();
    let target = match &*lower {
        "script" | "template" | "iframe" | "embed" | "applet" | "input" | "select" | "textarea"
        | "datalist" | "keygen" | "frame" | "frameset" => return Verdict::Remove,
        "param" | "basefont" | "bgsound" | "base" | "meta" | "title" | "head" => return Verdict::Remove,
        "source" | "track" if !matches!(parent, "audio" | "video") => return Verdict::Unwrap,
        "object" => return object(tag),
        "acronym" => "abbr",
        "strike" => "s",
        "dir" | "menu" => "ul",
        "xmp" | "listing" => "pre",
        "center" => {
            style.push("text-align: center".into());
            "div"
        }
        "tt" => {
            style.push("font-family: monospace".into());
            "span"
        }
        "big" => {
            style.push("font-size: larger".into());
            "span"
        }
        "font" => {
            font(tag, &mut style);
            "span"
        }
        // A lone column is a group of one, and may stand where it cannot.
        "col" if parent == "table" => "colgroup",
        known if is_content(known) => known,
        _ => return Verdict::Unwrap,
    };
    // Between the rows of a table, only table parts may stand; what old
    // files leave there, like empty anchors, goes.
    let table_part = matches!(
        target,
        "tr" | "td" | "th" | "tbody" | "thead" | "tfoot" | "caption" | "col" | "colgroup" | "style"
    );
    if matches!(parent, "table" | "tbody" | "thead" | "tfoot" | "tr") && !table_part {
        return Verdict::Remove;
    }
    if tag.doc.attributes.len() > tag.first {
        identity(target, tag);
        presentation(target, tag, &mut style);
        tag.retain(|name| is_global(name) || is_own(target, name));
        // Words of vocabularies that only the package they came with declared.
        if tag.get("epub:type").is_some_and(|t| t.contains(':')) {
            let kept = tag.take("epub:type").unwrap_or_default();
            let kept: Vec<&str> = kept.split_whitespace().filter(|w| !w.contains(':')).collect();
            if !kept.is_empty() {
                let kept = kept.join(" ");
                tag.set("epub:type", &kept);
            }
        }
        if matches!((tag.get("lang"), tag.get("xml:lang")), (Some(a), Some(b)) if a != b) {
            tag.take("lang");
        }
    }
    if target == "li" && parent != "ol" {
        tag.take("value");
    }
    tag.add_style(&style);
    if target == "img" && tag.get("alt").is_none() {
        tag.set("alt", "");
    }
    if target == name {
        Verdict::Keep
    } else {
        Verdict::Rename(Cow::Owned(target.to_owned()))
    }
}

/// An element in SVG or MathML.
pub(super) fn foreign(name: &str, tag: &mut Tag) -> Verdict {
    if name == "script" {
        return Verdict::Remove;
    }
    tag.retain(|name| !is_handler(name));
    if let Some(id) = tag.get("id").map(|id| clean_id(id).into_owned()) {
        tag.set("id", &id);
    }
    Verdict::Keep
}

/// `<object>` shows a picture or, failing that, what it holds.
fn object(tag: &mut Tag) -> Verdict {
    let data = tag.get("data").unwrap_or("").to_owned();
    let kind = tag.get("type").unwrap_or("").to_ascii_lowercase();
    let extension = data.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let picture = kind.starts_with("image/")
        || (kind.is_empty() && matches!(extension.as_str(), "svg" | "png" | "jpg" | "jpeg" | "gif" | "webp"));
    if data.is_empty() || !picture {
        return Verdict::Unwrap;
    }
    tag.set("src", &data);
    if tag.get("alt").is_none() {
        tag.set("alt", "");
    }
    tag.retain(|name| is_global(name) || is_own("img", name));
    Verdict::Rename(Cow::Borrowed("img"))
}

fn font(tag: &mut Tag, style: &mut Vec<String>) {
    if let Some(color) = tag.take("color").filter(|c| !c.is_empty()) {
        style.push(format!("color: {color}"));
    }
    if let Some(face) = tag.take("face").filter(|f| !f.is_empty()) {
        style.push(format!("font-family: {}", face.replace('"', "'")));
    }
    let size = tag.take("size").unwrap_or_default();
    let step = size.parse::<i32>().ok().map(|n| if size.starts_with(['+', '-']) { 3 + n } else { n });
    if let Some(step) = step {
        let sizes = ["x-small", "small", "medium", "large", "x-large", "xx-large", "xxx-large"];
        style.push(format!("font-size: {}", sizes[(step.clamp(1, 7) - 1) as usize]));
    }
}

/// `<a name>` was the old way to write an id.
fn identity(name: &str, tag: &mut Tag) {
    if matches!(name, "a" | "img") {
        if let Some(old) = tag.take("name").filter(|_| tag.get("id").is_none_or(str::is_empty)) {
            tag.set("id", &old);
        }
    }
    let Some(id) = tag.get("id") else { return };
    let clean = clean_id(id).into_owned();
    if clean.is_empty() {
        tag.take("id");
    } else if clean != id {
        tag.set("id", &clean);
    }
}

/// A length as CSS writes it.
fn length(value: &str) -> Option<String> {
    let digits = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    digits.parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 0.0)?;
    match &value[digits.len()..] {
        "" => Some(format!("{digits}px")),
        "px" | "%" | "em" | "pt" | "cm" | "mm" | "in" => Some(value.to_owned()),
        _ => None,
    }
}

/// Turns presentational attributes into declarations.
fn presentation(name: &str, tag: &mut Tag, style: &mut Vec<String>) {
    const TEXT: [&str; 4] = ["left", "right", "center", "justify"];
    let cell = matches!(name, "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "col" | "colgroup");
    let replaced = matches!(name, "img" | "video");
    let sized = cell || replaced || matches!(name, "table" | "hr");
    if sized {
        for side in ["width", "height"] {
            let Some(value) = tag.get(side).map(str::to_owned) else { continue };
            if replaced && !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            tag.take(side);
            style.extend(length(value.trim()).map(|value| format!("{side}: {value}")));
        }
    }
    if let Some(align) = tag.take("align").map(|a| a.to_ascii_lowercase()) {
        let align = align.as_str();
        match name {
            "img" | "table" if matches!(align, "left" | "right") => style.push(format!("float: {align}")),
            "table" | "hr" if align == "center" => style.push("margin-left: auto; margin-right: auto".into()),
            "img" if matches!(align, "top" | "middle" | "bottom") => {
                style.push(format!("vertical-align: {align}"))
            }
            "caption" if matches!(align, "top" | "bottom") => style.push(format!("caption-side: {align}")),
            "img" | "table" | "hr" => {}
            _ if TEXT.contains(&align) => style.push(format!("text-align: {align}")),
            _ => {}
        }
    }
    if cell {
        let align = tag.take("valign").map(|v| v.to_ascii_lowercase());
        let align = align.filter(|v| matches!(v.as_str(), "top" | "middle" | "bottom" | "baseline"));
        style.extend(align.map(|v| format!("vertical-align: {v}")));
        if tag.take("nowrap").is_some() {
            style.push("white-space: nowrap".into());
        }
    }
    let color = tag.take("bgcolor").filter(|c| !c.is_empty());
    style.extend(color.map(|color| format!("background-color: {color}")));
    let pixels = |value: Option<String>| value.and_then(|v| length(&v));
    match name {
        "img" => {
            style.extend(
                pixels(tag.take("border")).map(|v| format!("border-width: {v}; border-style: solid")),
            );
            style.extend(pixels(tag.take("hspace")).map(|v| format!("margin-left: {v}; margin-right: {v}")));
            style.extend(pixels(tag.take("vspace")).map(|v| format!("margin-top: {v}; margin-bottom: {v}")));
        }
        "table" => {
            style.extend(pixels(tag.take("cellspacing")).map(|v| format!("border-spacing: {v}")));
            if tag.get("border").is_some_and(|b| !matches!(b, "" | "1")) {
                style.extend(pixels(tag.take("border")).map(|v| format!("border: {v} solid")));
            }
        }
        "body" => {
            style.extend(tag.take("text").filter(|c| !c.is_empty()).map(|color| format!("color: {color}")))
        }
        "hr" => style.extend(pixels(tag.take("size")).map(|v| format!("height: {v}"))),
        "br" => {
            let clear = tag.take("clear").map(|c| c.to_ascii_lowercase());
            let clear = clear.map(|c| if c == "all" { "both".into() } else { c });
            let clear = clear.filter(|c| matches!(c.as_str(), "both" | "left" | "right"));
            style.extend(clear.map(|c| format!("clear: {c}")));
        }
        "ul" | "li" => {
            let kind = tag.get("type").map(str::to_ascii_lowercase);
            let kind = kind.filter(|k| matches!(k.as_str(), "disc" | "circle" | "square"));
            style.extend(kind.map(|k| format!("list-style-type: {k}")));
        }
        _ => {}
    }
}

fn is_handler(name: &str) -> bool {
    name.len() > 2 && name.as_bytes()[..2].eq_ignore_ascii_case(b"on")
}

/// Elements of HTML5 that a book may hold.
fn is_content(name: &str) -> bool {
    matches!(
        name,
        "a" | "abbr"
            | "address"
            | "area"
            | "article"
            | "aside"
            | "audio"
            | "b"
            | "bdi"
            | "bdo"
            | "blockquote"
            | "body"
            | "br"
            | "caption"
            | "cite"
            | "code"
            | "col"
            | "colgroup"
            | "data"
            | "dd"
            | "del"
            | "details"
            | "dfn"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "figcaption"
            | "figure"
            | "footer"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "i"
            | "img"
            | "ins"
            | "kbd"
            | "li"
            | "main"
            | "map"
            | "mark"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "q"
            | "rb"
            | "rp"
            | "rt"
            | "rtc"
            | "ruby"
            | "s"
            | "samp"
            | "section"
            | "small"
            | "source"
            | "span"
            | "strong"
            | "sub"
            | "summary"
            | "sup"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "time"
            | "tr"
            | "track"
            | "u"
            | "ul"
            | "var"
            | "video"
            | "wbr"
    )
}

/// Elements that never have content.
pub(crate) fn is_void(name: &str) -> bool {
    matches!(name, "area" | "br" | "col" | "hr" | "img" | "source" | "track" | "wbr")
}

fn is_global(name: &str) -> bool {
    matches!(
        name,
        "id" | "class" | "style" | "title" | "lang" | "xml:lang" | "dir" | "role" | "hidden" | "translate"
    ) || ["epub:", "aria-", "data-"].iter().any(|prefix| name.starts_with(prefix))
}

/// Attributes an element has besides the global ones.
fn is_own(element: &str, name: &str) -> bool {
    let own: &[&str] = match element {
        "a" => &["href", "rel", "hreflang", "type"],
        "area" => &["href", "alt", "coords", "shape"],
        "audio" => &["src", "controls", "loop", "preload", "muted"],
        "video" => &["src", "controls", "loop", "preload", "muted", "poster", "width", "height"],
        "source" => &["src", "type", "media"],
        "track" => &["src", "kind", "label", "srclang", "default"],
        "img" => &["src", "alt", "width", "height", "usemap", "ismap"],
        "col" | "colgroup" => &["span"],
        "td" => &["colspan", "rowspan", "headers"],
        "th" => &["colspan", "rowspan", "headers", "scope", "abbr"],
        "table" => &["border"],
        "ol" => &["start", "reversed", "type"],
        "li" => &["value"],
        "del" | "ins" | "time" => &["datetime"],
        "data" => &["value"],
        "map" => &["name"],
        "details" => &["open"],
        _ => &[],
    };
    own.contains(&name)
}
