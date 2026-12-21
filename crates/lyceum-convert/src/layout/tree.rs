//! From a styled document to nested boxes: blocks of blocks, and blocks of text.
use super::style::{Display, Kept, Length, Marker, Side, Style, Styled, Transform, Vertical};
use crate::book::{Chapter, Document, Element, Namespace, Node};
use crate::markup::{write_nodes, Output, Rewrite};
use rustc_hash::FxHashSet;
use std::sync::Arc;

pub(crate) struct Block {
    pub style: Arc<Style>,
    pub content: Content,
    /// Ids that links lead to.
    pub anchors: Vec<Arc<str>>,
    /// Number or bullet of a list item.
    pub marker: Option<String>,
    pub role: Option<Role>,
}

pub(crate) enum Content {
    Blocks(Vec<Block>),
    Text(Paragraph),
    Table(Table),
}

/// What a block is, for programs that read the page aloud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Heading(u8),
    Paragraph,
    List,
    Item,
    Quote,
    Code,
    Table,
    Row,
    HeaderCell,
    Cell,
    Caption,
    /// With its description.
    Figure(Option<String>),
    Note,
}

#[derive(Default)]
pub(crate) struct Table {
    pub captions: Vec<Block>,
    pub rows: Vec<Row>,
}

pub(crate) struct Row {
    pub style: Arc<Style>,
    /// Belongs to the head, repeated on each page.
    pub head: bool,
    pub anchors: Vec<Arc<str>>,
    pub cells: Vec<Cell>,
}

pub(crate) struct Cell {
    pub block: Block,
    pub columns: usize,
    pub rows: usize,
}

/// Text ready to be broken into lines: spaces are already what they should be.
#[derive(Default)]
pub(crate) struct Paragraph {
    pub text: String,
    /// In order, each up to where the next begins.
    pub spans: Vec<Span>,
    /// What stands at each [`OBJECT`] of the text.
    pub objects: Vec<Object>,
    pub anchors: Vec<(usize, Arc<str>)>,
    /// Boxes at the side, from its first line on.
    pub floats: Vec<Block>,
}

pub(crate) const OBJECT: char = '\u{fffc}';

#[derive(Clone)]
pub(crate) struct Span {
    pub end: usize,
    pub style: Arc<Style>,
    pub link: Option<Arc<str>>,
    /// How far above the line, in points.
    pub raise: f32,
    pub background: Option<super::style::Color>,
}

pub(crate) enum Object {
    Picture(Picture, Arc<Style>),
    Block(Block),
    /// A base and the small text over it.
    Ruby(Paragraph, Paragraph, Arc<Style>),
    /// Index of a `<math>` element.
    Math(usize, Arc<Style>),
}

#[derive(Clone, Debug)]
pub(crate) struct Picture {
    pub source: Source,
    pub alt: String,
    /// Size the markup asks for, in points.
    pub width: Length,
    pub height: Length,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    File(Arc<str>),
    Drawing(Arc<str>),
}

/// What is built while going down the document.
struct Builder<'a> {
    doc: &'a Document,
    styled: &'a Styled,
    /// Ids that some link leads to; the others do not matter.
    targets: &'a FxHashSet<String>,
    depth: usize,
}

/// Elements deeper than this lose their boxes, not their text. Real books stay
/// far below; a broken file may not.
const MAX_DEPTH: usize = 90;

/// State handed down through inline elements.
#[derive(Clone)]
struct Inline {
    style: Arc<Style>,
    link: Option<Arc<str>>,
    raise: f32,
    background: Option<super::style::Color>,
}

/// A list of blocks under construction, the last of which may be open text.
#[derive(Default)]
struct Pile {
    blocks: Vec<Block>,
    open: Paragraph,
    /// Anchors waiting for something to stand on.
    anchors: Vec<Arc<str>>,
    first_letter: Option<Arc<Style>>,
}

pub(crate) fn build(chapter: &Chapter, styled: &Styled, targets: &FxHashSet<String>) -> Block {
    let doc = &chapter.document;
    let body = doc.body();
    let mut builder = Builder { doc, styled, targets, depth: 0 };
    let mut style = (**styled.get(body)).clone();
    // The page has its own margins.
    style.margin = Style::default().margin;
    style.padding = Style::default().padding;
    style.width = Length::Auto;
    style.max_width = Length::Auto;
    style.height = Length::Auto;
    style.min_height = Length::Auto;
    style.display = Display::Block;
    style.float = Side::None;
    style.border = Style::default().border;
    style.background = None;
    let mut block = builder.block(body, Arc::new(style));
    if let Some(id) = doc.element(0).and_then(|e| doc.attribute(e, "id")).filter(|id| targets.contains(*id)) {
        block.anchors.push(id.into());
    }
    block
}

impl Paragraph {
    fn push(&mut self, text: &str, inline: &Inline) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        self.cover(inline);
    }

    /// Makes the last span reach the end of the text.
    fn cover(&mut self, inline: &Inline) {
        let end = self.text.len();
        match self.spans.last_mut() {
            Some(last)
                if Arc::ptr_eq(&last.style, &inline.style)
                    && last.link == inline.link
                    && last.raise == inline.raise
                    && last.background == inline.background =>
            {
                last.end = end
            }
            _ => self.spans.push(Span {
                end,
                style: inline.style.clone(),
                link: inline.link.clone(),
                raise: inline.raise,
                background: inline.background,
            }),
        }
    }

    fn push_object(&mut self, object: Object, inline: &Inline) {
        self.text.push(OBJECT);
        self.cover(inline);
        self.objects.push(object);
    }

    fn is_blank(&self) -> bool {
        self.objects.is_empty()
            && self.text.trim_matches([' ', '\n', '\t', '\u{200b}', '\u{feff}']).is_empty()
    }

    /// Cuts the spaces nobody sees at the end.
    fn trim_end(&mut self) {
        let last_kept = self.spans.last().is_some_and(|s| s.style.inherited.spaces.kept == Kept::All);
        let end = match last_kept {
            // The line break that closes `<pre>`.
            true => self.text.strip_suffix('\n').unwrap_or(&self.text).len(),
            false => self.text.trim_end_matches([' ', '\n']).len(),
        };
        self.text.truncate(end);
        for span in &mut self.spans {
            span.end = span.end.min(end);
        }
        self.spans.dedup_by(|b, a| b.end == a.end);
        for anchor in &mut self.anchors {
            anchor.0 = anchor.0.min(end);
        }
    }
}

impl Pile {
    /// Ends the open text, as a block without a name.
    fn flush(&mut self, style: &Style) {
        let mut text = std::mem::take(&mut self.open);
        if text.is_blank() && text.floats.is_empty() {
            self.anchors.extend(text.anchors.into_iter().map(|a| a.1));
            return;
        }
        text.trim_end();
        let mut own = Style::inside(style);
        own.display = Display::Block;
        own.inherited.indent = style.inherited.indent;
        let anchors = std::mem::take(&mut self.anchors);
        let content = Content::Text(text);
        self.blocks.push(Block { style: Arc::new(own), content, anchors, marker: None, role: None });
    }

    fn push(&mut self, mut block: Block, style: &Style) {
        self.flush(style);
        if !self.anchors.is_empty() {
            let mut anchors = std::mem::take(&mut self.anchors);
            anchors.append(&mut block.anchors);
            block.anchors = anchors;
        }
        self.blocks.push(block);
    }

    fn finish(mut self, style: &Style) -> (Content, Vec<Arc<str>>) {
        if self.blocks.is_empty() && !(self.open.is_blank() && self.open.floats.is_empty()) {
            self.open.trim_end();
            return (Content::Text(self.open), self.anchors);
        }
        self.flush(style);
        // What is left points past the end; the last block is close enough.
        let mut left = std::mem::take(&mut self.anchors);
        if let Some(last) = self.blocks.last_mut() {
            last.anchors.append(&mut left);
        }
        (Content::Blocks(self.blocks), left)
    }
}

fn role(name: &str, doc: &Document, element: &Element) -> Option<Role> {
    Some(match name {
        "p" => Role::Paragraph,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => Role::Heading(name.as_bytes()[1] - b'0'),
        "ul" | "ol" | "dl" => Role::List,
        "li" | "dt" | "dd" => Role::Item,
        "blockquote" => Role::Quote,
        "pre" => Role::Code,
        "figure" => Role::Figure(None),
        "figcaption" | "caption" => Role::Caption,
        "aside" if doc.attribute(element, "epub:type").is_some_and(|t| t.contains("note")) => Role::Note,
        _ => return None,
    })
}

impl Builder<'_> {
    fn anchor(&self, element: &Element) -> Option<Arc<str>> {
        let id = self.doc.attribute(element, "id")?;
        self.targets.contains(id).then(|| id.into())
    }

    fn block(&mut self, index: usize, style: Arc<Style>) -> Block {
        let element = self.doc.element(index).expect("blocks come from elements");
        let mut pile = Pile { first_letter: self.styled.first_letter(index).cloned(), ..Pile::default() };
        let inline = Inline { style: style.clone(), link: None, raise: 0.0, background: None };
        self.inside(index, &inline, &mut pile, &style);
        let (content, mut left) = pile.finish(&style);
        let mut anchors: Vec<Arc<str>> = self.anchor(element).into_iter().collect();
        anchors.append(&mut left);
        let role = role(self.doc.name(element), self.doc, element);
        Block { style, content, anchors, marker: None, role }
    }

    /// Adds what is inside an element, with what CSS puts before and after it.
    fn inside(&mut self, index: usize, inline: &Inline, pile: &mut Pile, block: &Arc<Style>) {
        if let Some(style) = self.styled.before(index).cloned() {
            self.generated(&style, inline, pile, block);
        }
        self.children(index, inline, pile, block);
        if let Some(style) = self.styled.after(index).cloned() {
            self.generated(&style, inline, pile, block);
        }
    }

    fn generated(&mut self, style: &Arc<Style>, inline: &Inline, pile: &mut Pile, block: &Arc<Style>) {
        let Some(content) = style.content.clone() else { return };
        let inner = self.inner(style, inline);
        if style.is_inline() {
            self.text(&content, &inner, pile);
        } else {
            let mut text = Paragraph::default();
            text.push(&content, &inner);
            let made = Block {
                style: style.clone(),
                content: Content::Text(text),
                anchors: vec![],
                marker: None,
                role: None,
            };
            pile.push(made, block);
        }
    }

    fn inner(&self, style: &Arc<Style>, outer: &Inline) -> Inline {
        let size = outer.style.inherited.size;
        let shift = match style.vertical {
            Vertical::Super => 0.35 * size,
            Vertical::Sub => -0.16 * size,
            Vertical::Raised(length) => length.or_zero(style.inherited.size),
            Vertical::Top if style.inherited.size < 0.85 * size => 0.35 * size,
            _ => 0.0,
        };
        Inline {
            style: style.clone(),
            link: outer.link.clone(),
            raise: outer.raise + shift,
            background: if style.display == Display::Inline {
                style.background.or(outer.background)
            } else {
                None
            },
        }
    }

    fn children(&mut self, parent: usize, inline: &Inline, pile: &mut Pile, block: &Arc<Style>) {
        let doc = self.doc;
        let Some(element) = doc.element(parent) else { return };
        let end = element.close as usize;
        let mut counter = Counter::new(doc, parent);
        let mut at = parent + 1;
        while at < end {
            match &doc.nodes()[at] {
                Node::Text(text) => self.text(doc.text(text), inline, pile),
                Node::Open(child) => {
                    if self.depth < MAX_DEPTH {
                        self.depth += 1;
                        self.element(at, child, inline, pile, block, &mut counter);
                        self.depth -= 1;
                        at = child.close as usize;
                    } else if self.styled.get(at).is_hidden() {
                        at = child.close as usize;
                    } else {
                        // From here on, one after the other.
                        pile.open.anchors.extend(self.anchor(child).map(|a| (pile.open.text.len(), a)));
                        if !self.styled.get(at).is_inline() {
                            pile.flush(block);
                        }
                    }
                }
                _ => {}
            }
            at += 1;
        }
    }

    fn element(
        &mut self,
        index: usize,
        element: &Element,
        inline: &Inline,
        pile: &mut Pile,
        block: &Arc<Style>,
        counter: &mut Counter,
    ) {
        let doc = self.doc;
        let style = self.styled.get(index).clone();
        if style.is_hidden() {
            pile.open.anchors.extend(self.anchor(element).map(|a| (pile.open.text.len(), a)));
            return;
        }
        let name = doc.name(element);
        let single = match (element.namespace, name) {
            (Namespace::Html, "br") => {
                // A space before a break shows nothing.
                let kept = pile.open.text.trim_end_matches(' ').len();
                if style.inherited.spaces.kept == Kept::Nothing && kept > 0 {
                    pile.open.text.truncate(kept);
                    pile.open.spans.iter_mut().for_each(|s| s.end = s.end.min(kept));
                }
                pile.open.push("\n", inline);
                return;
            }
            (Namespace::Html, "img") => self.picture(element).map(|p| Object::Picture(p, style.clone())),
            (Namespace::Svg, "svg") => Some(Object::Picture(self.drawing(index, element), style.clone())),
            (Namespace::MathMl, "math") => Some(Object::Math(index, style.clone())),
            (Namespace::Html, "video" | "audio" | "canvas" | "object") => None,
            _ => {
                if style.is_inline() && style.display != Display::InlineBlock {
                    self.inline_element(index, element, style, inline, pile, block);
                } else {
                    self.block_element(index, element, style, inline, pile, block, counter);
                }
                return;
            }
        };
        let Some(object) = single else {
            if name != "img" {
                self.children(index, inline, pile, block);
            }
            return;
        };
        let mut around = self.inner(&style, inline);
        around.raise = inline.raise;
        around.background = inline.background;
        let anchor = self.anchor(element);
        let is_display_math = name == "math" && doc.attribute(element, "display") == Some("block");
        if style.is_inline() && !is_display_math {
            pile.open.anchors.extend(anchor.map(|a| (pile.open.text.len(), a)));
            pile.open.push_object(object, &around);
            return;
        }
        // A picture that is a block of its own: a line that holds only it.
        let mut own = (*style).clone();
        let mut line = Style::inside(block);
        line.display = Display::Block;
        line.float = own.float;
        line.clear = own.clear;
        line.margin = own.margin;
        line.break_before = own.break_before;
        line.break_after = own.break_after;
        line.inherited.indent = Length::ZERO;
        if is_display_math || (own.margin[1] == Length::Auto && own.margin[3] == Length::Auto) {
            line.inherited.align = super::style::Align::Center;
        }
        for side in [1, 3] {
            if line.margin[side] == Length::Auto {
                line.margin[side] = Length::ZERO;
            }
        }
        own.margin = Style::default().margin;
        own.float = Side::None;
        if own.float == Side::None && line.float != Side::None {
            // The float is as wide as its picture.
            if let (Object::Picture(picture, _), Length::Share(_)) = (&object, own.width) {
                let _ = picture;
                line.width = own.width;
                own.width = Length::Share(1.0);
            }
        }
        let line = Arc::new(line);
        let own = Arc::new(own);
        let object = match object {
            Object::Picture(p, _) => Object::Picture(p, own),
            Object::Math(i, _) => Object::Math(i, own),
            other => other,
        };
        let mut text = Paragraph::default();
        text.push_object(object, &Inline { style: line.clone(), ..around });
        let made = Block {
            style: line,
            content: Content::Text(text),
            anchors: anchor.into_iter().collect(),
            marker: None,
            role: None,
        };
        self.place(made, pile, block);
    }

    /// Floats join the text that is open, if any; other blocks end it.
    fn place(&mut self, made: Block, pile: &mut Pile, block: &Arc<Style>) {
        if made.style.float != Side::None && !pile.open.is_blank() {
            pile.open.floats.push(made);
        } else {
            pile.push(made, block);
        }
    }

    fn inline_element(
        &mut self,
        index: usize,
        element: &Element,
        style: Arc<Style>,
        inline: &Inline,
        pile: &mut Pile,
        block: &Arc<Style>,
    ) {
        let mut inner = self.inner(&style, inline);
        pile.open.anchors.extend(self.anchor(element).map(|a| (pile.open.text.len(), a)));
        if self.doc.name(element) == "a" {
            if let Some(href) =
                self.doc.attribute(element, "href").or_else(|| self.doc.attribute(element, "xlink:href"))
            {
                inner.link = Some(href.into());
            }
        }
        match style.display {
            Display::Ruby => self.ruby(index, &inner, pile),
            _ => self.inside(index, &inner, pile, block),
        }
    }

    /// Pairs each base with the reading that follows it.
    fn ruby(&mut self, index: usize, inline: &Inline, pile: &mut Pile) {
        let doc = self.doc;
        let Some(ruby) = doc.element(index) else { return };
        let mut base = Pile::default();
        let mut at = index + 1;
        while at < ruby.close as usize {
            match &doc.nodes()[at] {
                Node::Text(text) => self.text(doc.text(text), inline, &mut base),
                Node::Open(child) => {
                    let style = self.styled.get(at).clone();
                    if style.display == Display::RubyText && !base.open.is_blank() {
                        let mut over = Pile::default();
                        let inner = Inline { style: style.clone(), raise: 0.0, background: None, link: None };
                        self.children(at, &inner, &mut over, &style);
                        let (mut under, mut over) = (std::mem::take(&mut base.open), over.open);
                        under.trim_end();
                        over.trim_end();
                        pile.open.push_object(Object::Ruby(under, over, inline.style.clone()), inline);
                    } else if style.display != Display::None {
                        self.children(at, inline, &mut base, &style);
                    }
                    at = child.close as usize;
                }
                _ => {}
            }
            at += 1;
        }
        let rest = std::mem::take(&mut base.open);
        pile.open.push(&rest.text, inline);
    }

    #[allow(clippy::too_many_arguments)]
    fn block_element(
        &mut self,
        index: usize,
        element: &Element,
        style: Arc<Style>,
        inline: &Inline,
        pile: &mut Pile,
        block: &Arc<Style>,
        counter: &mut Counter,
    ) {
        let laid_out = match style.display {
            Display::Table => Some(self.table(index)),
            Display::Flex | Display::Grid => self.grid(index, &style),
            _ => None,
        };
        if let Some(table) = laid_out {
            let anchors = self.anchor(element).into_iter().collect();
            // A grid is a layout, not a table of data, and takes the whole width.
            let role = (style.display == Display::Table).then_some(Role::Table);
            let style = if role.is_none() && style.width == Length::Auto {
                let mut wide = Style::clone(&style);
                wide.width = Length::Share(1.0);
                Arc::new(wide)
            } else {
                style
            };
            let made = Block { style, content: Content::Table(table), anchors, marker: None, role };
            self.place(made, pile, block);
            return;
        }
        let mut made = self.block(index, style.clone());
        if let Some(link) = &inline.link {
            made.link(link);
        }
        if style.display == Display::ListItem {
            let number = counter.next(self.doc, element);
            made.marker = Some(marker(style.inherited.marker, number)).filter(|m| !m.is_empty());
            if style.inherited.marker_inside {
                if let (Some(text), Content::Text(p)) = (made.marker.as_ref(), &mut made.content) {
                    p.insert_before(&format!("{text} "));
                    made.marker = None;
                }
            }
        }
        if style.display == Display::InlineBlock {
            let around = Inline { raise: inline.raise, ..self.inner(&style, inline) };
            pile.open.push_object(Object::Block(made), &around);
        } else {
            self.place(made, pile, block);
        }
    }

    fn text(&mut self, text: &str, inline: &Inline, pile: &mut Pile) {
        let i = &inline.style.inherited;
        if !i.visible {
            return;
        }
        let mut clean = String::with_capacity(text.len());
        let before = pile.open.text.chars().next_back();
        match i.spaces.kept {
            Kept::All => {
                let mut column = pile.open.text.rsplit('\n').next().map_or(0, |l| l.chars().count());
                for c in text.chars() {
                    match c {
                        '\r' => continue,
                        '\n' => column = 0,
                        '\t' => {
                            let wide = 4 - column % 4;
                            clean.extend(std::iter::repeat_n(' ', wide));
                            column += wide;
                            continue;
                        }
                        _ => column += 1,
                    }
                    clean.push(c);
                }
                if pile.open.text.is_empty() && clean.starts_with('\n') {
                    clean.remove(0);
                }
            }
            kept => {
                let mut last = before.unwrap_or(' ');
                for c in text.chars() {
                    let c = match c {
                        '\n' if kept == Kept::Lines => {
                            while clean.ends_with(' ') {
                                clean.pop();
                            }
                            clean.push('\n');
                            last = '\n';
                            continue;
                        }
                        ' ' | '\n' | '\t' | '\r' | '\u{c}' => ' ',
                        c => c,
                    };
                    if c == ' ' && matches!(last, ' ' | '\n') {
                        continue;
                    }
                    clean.push(c);
                    last = c;
                }
            }
        }
        let clean = match i.transform {
            Transform::None => clean,
            Transform::Upper => clean.to_uppercase(),
            Transform::Lower => clean.to_lowercase(),
            Transform::Capitalize => {
                let mut inside = before.is_some_and(char::is_alphanumeric);
                let mut out = String::with_capacity(clean.len());
                for c in clean.chars() {
                    if c.is_alphanumeric() && !inside {
                        out.extend(c.to_uppercase());
                    } else {
                        out.push(c);
                    }
                    inside = c.is_alphanumeric() || c == '\'' || c == '\u{2019}';
                }
                out
            }
        };
        let mut rest = clean.as_str();
        if pile.first_letter.is_some() && !rest.trim().is_empty() {
            if let Some(style) = pile.first_letter.take() {
                let start = rest.len() - rest.trim_start().len();
                let mut end = start;
                for c in rest[start..].chars() {
                    end += c.len_utf8();
                    if c.is_alphanumeric() {
                        break;
                    }
                }
                let inner = self.inner(&style, inline);
                if style.float == Side::None {
                    pile.open.push(&rest[start..end], &inner);
                } else {
                    let mut letter = Paragraph::default();
                    letter.push(&rest[start..end], &inner);
                    let content = Content::Text(letter);
                    pile.push(
                        Block { style, content, anchors: vec![], marker: None, role: None },
                        &inline.style,
                    );
                }
                rest = &rest[end..];
            }
        }
        pile.open.push(rest, inline);
    }

    fn picture(&self, element: &Element) -> Option<Picture> {
        let get = |name: &str| self.doc.attribute(element, name);
        let source = get("src")?.strip_prefix('/')?;
        let source = source.split('#').next().unwrap_or(source);
        let size = |name: &str| {
            let value = get(name).unwrap_or("").trim();
            match value.strip_suffix('%') {
                Some(share) => share.parse().map_or(Length::Auto, |n: f32| Length::Share(n / 100.0)),
                None => value
                    .trim_end_matches("px")
                    .parse()
                    .ok()
                    .filter(|n: &f32| *n > 0.0)
                    .map_or(Length::Auto, |n| Length::Points(n * 0.75)),
            }
        };
        Some(Picture {
            source: Source::File(source.into()),
            alt: get("alt").unwrap_or("").to_owned(),
            width: size("width"),
            height: size("height"),
        })
    }

    /// An SVG inside the text. The common one only wraps a picture.
    fn drawing(&self, index: usize, element: &Element) -> Picture {
        let doc = self.doc;
        let shapes = [
            "path",
            "rect",
            "text",
            "circle",
            "line",
            "polygon",
            "polyline",
            "ellipse",
            "use",
            "foreignObject",
        ];
        let mut images = doc.descendants(index).filter(|(_, e)| doc.name(e) == "image");
        let only = images.next().filter(|_| images.next().is_none());
        let plain = doc.descendants(index).all(|(_, e)| !shapes.contains(&doc.name(e)));
        let alt = |e: &Element| {
            doc.attribute(e, "aria-label").or_else(|| doc.attribute(e, "alt")).unwrap_or("").to_owned()
        };
        if let Some((_, image)) = only.filter(|_| plain) {
            let href =
                doc.attribute(image, "xlink:href").or_else(|| doc.attribute(image, "href")).unwrap_or("");
            if let Some(path) = href.strip_prefix('/') {
                return Picture {
                    source: Source::File(path.into()),
                    alt: alt(element),
                    width: Length::Auto,
                    height: Length::Auto,
                };
            }
        }
        struct Whole;
        impl Rewrite<'_> for Whole {}
        let mut out = Output::default();
        write_nodes(doc, index..element.close as usize + 1, &mut out, &mut Whole);
        let svg = String::from_utf8(out.bytes).unwrap_or_default();
        Picture {
            source: Source::Drawing(svg.into()),
            alt: alt(element),
            width: Length::Auto,
            height: Length::Auto,
        }
    }

    /// A flex box in a row, or a grid of several columns, as rows of cells.
    /// `None` when it is better set as blocks: one column, text loose
    /// beside the children, or more children in a row than a page holds.
    fn grid(&mut self, index: usize, style: &Arc<Style>) -> Option<Table> {
        let doc = self.doc;
        let columns = match style.display {
            Display::Flex if style.flex_column => return None,
            Display::Grid => usize::from(style.columns),
            _ => usize::MAX,
        };
        if columns < 2 {
            return None;
        }
        let end = doc.element(index)?.close as usize;
        let mut at = index + 1;
        while at < end {
            match &doc.nodes()[at] {
                Node::Text(t) if !doc.text(t).trim().is_empty() => return None,
                Node::Open(e) => at = e.close as usize,
                _ => {}
            }
            at += 1;
        }
        let children: Vec<(usize, &Element)> = doc
            .children(index)
            .filter(|(i, _)| {
                let child = self.styled.get(*i);
                child.display != Display::None && !child.out_of_flow
            })
            .collect();
        let per_row = columns.min(children.len());
        if !(2..=8).contains(&per_row) {
            return None;
        }
        let mut table = Table::default();
        for row in children.chunks(per_row) {
            let cells = row
                .iter()
                .map(|&(i, element)| {
                    let mut own = Style::clone(self.styled.get(i));
                    own.display = Display::Cell;
                    // Tracks of `1fr` and items that grow share the row evenly.
                    if own.width == Length::Auto {
                        own.width = Length::Share(1.0 / per_row as f32);
                    }
                    self.cell(i, element, Arc::new(own))
                })
                .collect();
            let mut line = Style::inside(style);
            line.display = Display::Row;
            table.rows.push(Row { style: Arc::new(line), head: false, anchors: vec![], cells });
        }
        Some(table)
    }

    fn table(&mut self, index: usize) -> Table {
        let mut table = Table::default();
        self.rows(index, Display::RowGroup, &mut table);
        table
    }

    fn rows(&mut self, parent: usize, group: Display, table: &mut Table) {
        let doc = self.doc;
        let children: Vec<(usize, &Element)> = doc.children(parent).collect();
        // Cells, or anything else, without a row around them.
        let mut loose: Vec<Cell> = Vec::new();
        let around = self.styled.get(parent).clone();
        for (index, element) in children {
            let style = self.styled.get(index).clone();
            if !matches!(style.display, Display::None | Display::Cell)
                && !loose.is_empty()
                && style.display != Display::Inline
            {
                table.push_loose(&mut loose, &around, group);
            }
            match style.display {
                Display::None => {}
                Display::Caption => {
                    let block = self.block(index, style);
                    table.captions.push(block);
                }
                Display::HeaderGroup | Display::RowGroup | Display::FooterGroup => {
                    let first = table.rows.len();
                    self.rows(index, style.display, table);
                    let anchor = self.anchor(element);
                    if let (Some(row), Some(anchor)) = (table.rows.get_mut(first), anchor) {
                        row.anchors.push(anchor);
                    }
                }
                Display::Row => {
                    let mut cells = Vec::new();
                    for (index, element) in doc.children(index) {
                        let style = self.styled.get(index).clone();
                        if style.display != Display::None {
                            cells.push(self.cell(index, element, style));
                        }
                    }
                    let anchors = self.anchor(element).into_iter().collect();
                    table.rows.push(Row { style, head: group == Display::HeaderGroup, anchors, cells });
                }
                _ => loose.push(self.cell(index, element, style)),
            }
        }
        table.push_loose(&mut loose, &around, group);
    }

    fn cell(&mut self, index: usize, element: &Element, style: Arc<Style>) -> Cell {
        let span = |name: &str, most: usize| {
            self.doc
                .attribute(element, name)
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(1usize)
                .clamp(1, most)
        };
        let (columns, rows) = (span("colspan", 200), span("rowspan", 2000));
        let head = self.doc.name(element) == "th";
        // An element that is no cell keeps its own meaning inside one.
        let mut block = if style.display == Display::Cell {
            self.block(index, style)
        } else {
            let mut cell = Style::inside(&style);
            cell.display = Display::Cell;
            let cell = Arc::new(cell);
            let mut pile = Pile::default();
            let inline = Inline { style: cell.clone(), link: None, raise: 0.0, background: None };
            self.element(index, element, &inline, &mut pile, &cell, &mut Counter::default());
            let (content, anchors) = pile.finish(&cell);
            Block { style: cell, content, anchors, marker: None, role: None }
        };
        block.role = Some(if head { Role::HeaderCell } else { Role::Cell });
        Cell { block, columns, rows }
    }
}

impl Table {
    fn push_loose(&mut self, loose: &mut Vec<Cell>, around: &Arc<Style>, group: Display) {
        if loose.is_empty() {
            return;
        }
        let mut style = Style::inside(around);
        style.display = Display::Row;
        let cells = std::mem::take(loose);
        let head = group == Display::HeaderGroup;
        self.rows.push(Row { style: Arc::new(style), head, anchors: vec![], cells });
    }
}

impl Block {
    /// Makes all the text inside lead somewhere.
    fn link(&mut self, to: &Arc<str>) {
        match &mut self.content {
            Content::Text(text) => {
                text.spans.iter_mut().for_each(|s| s.link = s.link.take().or(Some(to.clone())))
            }
            Content::Blocks(blocks) => blocks.iter_mut().for_each(|b| b.link(to)),
            Content::Table(table) => {
                let cells = table.rows.iter_mut().flat_map(|r| &mut r.cells);
                cells.for_each(|c| c.block.link(to))
            }
        }
    }
}

impl Paragraph {
    fn insert_before(&mut self, text: &str) {
        self.text.insert_str(0, text);
        self.spans.iter_mut().for_each(|s| s.end += text.len());
        self.anchors.iter_mut().for_each(|a| a.0 += text.len());
    }
}

/// Numbers the items of one list.
#[derive(Default)]
struct Counter {
    next: i32,
    step: i32,
}

impl Counter {
    fn new(doc: &Document, list: usize) -> Counter {
        let Some(element) = doc.element(list) else { return Counter::default() };
        let start = doc.attribute(element, "start").and_then(|s| s.trim().parse().ok());
        if doc.attribute(element, "reversed").is_some() {
            let count = doc.children(list).filter(|(_, e)| doc.name(e) == "li").count() as i32;
            return Counter { next: start.unwrap_or(count), step: -1 };
        }
        Counter { next: start.unwrap_or(1), step: 1 }
    }

    fn next(&mut self, doc: &Document, item: &Element) -> i32 {
        if let Some(value) = doc.attribute(item, "value").and_then(|v| v.trim().parse().ok()) {
            self.next = value;
        }
        let number = self.next;
        self.next = number.saturating_add(self.step);
        number
    }
}

fn marker(kind: Marker, n: i32) -> String {
    let letters = |first: u8, count: i32| {
        let mut n = n;
        let mut out = Vec::new();
        while n > 0 {
            out.push(first + ((n - 1) % count) as u8);
            n = (n - 1) / count;
        }
        out.reverse();
        String::from_utf8(out).unwrap_or_default()
    };
    let counted = match kind {
        Marker::None => return String::new(),
        Marker::Disc => return "•".into(),
        Marker::Circle => return "◦".into(),
        Marker::Square => return "▪".into(),
        Marker::LeadingZero => format!("{n:02}"),
        Marker::LowerAlpha => letters(b'a', 26),
        Marker::UpperAlpha => letters(b'A', 26),
        Marker::LowerRoman => roman(n).to_lowercase(),
        Marker::UpperRoman => roman(n),
        Marker::LowerGreek if (1..=24).contains(&n) => {
            "αβγδεζηθικλμνξοπρστυφχψω".chars().nth(n as usize - 1).into_iter().collect()
        }
        _ => String::new(),
    };
    if counted.is_empty() {
        format!("{n}.")
    } else {
        format!("{counted}.")
    }
}

fn roman(mut n: i32) -> String {
    if !(1..4000).contains(&n) {
        return String::new();
    }
    let parts = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (value, text) in parts {
        while n >= value {
            out.push_str(text);
            n -= value;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_items() {
        let all = [
            Marker::Decimal,
            Marker::LowerAlpha,
            Marker::UpperRoman,
            Marker::LeadingZero,
            Marker::LowerGreek,
        ];
        assert_eq!(all.map(|m| marker(m, 28)), ["28.", "ab.", "XXVIII.", "28.", "28."]);
        assert_eq!(all.map(|m| marker(m, 4)), ["4.", "d.", "IV.", "04.", "δ."]);
        assert_eq!(marker(Marker::LowerAlpha, 0), "0.");
        assert_eq!(marker(Marker::Disc, 3), "•");
    }
}
