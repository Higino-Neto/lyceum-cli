//! A content document as one flat list of nodes.
//!
//! Text and attributes point into the source instead of owning copies, so a
//! chapter costs little more than its own bytes and passes over it are linear.
use std::ops::Range;

/// A piece of `Document::source`, or of `Document::added` with the high bit set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    start: u32,
    end: u32,
}

const ADDED: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    Html,
    Svg,
    MathMl,
    /// Package files and other plain XML.
    Xml,
}

impl Namespace {
    pub fn uri(self) -> &'static str {
        match self {
            Namespace::Html => "http://www.w3.org/1999/xhtml",
            Namespace::Svg => "http://www.w3.org/2000/svg",
            Namespace::MathMl => "http://www.w3.org/1998/Math/MathML",
            Namespace::Xml => "",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Element {
    pub namespace: Namespace,
    pub(crate) name: Span,
    pub(crate) first_attribute: u32,
    pub(crate) attribute_count: u32,
    /// Index of the `Close` that ends this element.
    pub(crate) close: u32,
}

/// Prefixes are canonical: `epub:`, `xlink:`, `xml:`, or none.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Attribute {
    pub name: Span,
    pub value: Span,
}

#[derive(Clone, Copy, Debug)]
pub enum Node {
    Open(Element),
    Close,
    Text(Text),
    /// Left by an edit, so that indexes stay valid.
    Removed,
}

/// Text of a [`Node`]; read it with [`Document::text`].
#[derive(Clone, Copy, Debug)]
pub struct Text(pub(crate) Span);

#[derive(Default)]
pub struct Document {
    pub(crate) source: String,
    added: String,
    nodes: Vec<Node>,
    pub(crate) attributes: Vec<Attribute>,
}

impl Document {
    pub(crate) fn with_capacity(nodes: usize) -> Self {
        Document { nodes: Vec::with_capacity(nodes), ..Document::default() }
    }

    pub(crate) fn span(&self, range: Range<usize>) -> Span {
        Span { start: range.start as u32, end: range.end as u32 }
    }

    /// Keeps text that is not in the source.
    pub(crate) fn add(&mut self, text: &str) -> Span {
        let start = self.added.len() as u32;
        self.added.push_str(text);
        Span { start: start | ADDED, end: self.added.len() as u32 | ADDED }
    }

    pub(crate) fn get(&self, span: Span) -> &str {
        self.get_in(&self.source, span)
    }

    /// Like [`get`](Self::get), while a parser still holds the source.
    pub(crate) fn get_in<'a>(&'a self, source: &'a str, span: Span) -> &'a str {
        let range = (span.start & !ADDED) as usize..(span.end & !ADDED) as usize;
        if span.start & ADDED == 0 {
            &source[range]
        } else {
            &self.added[range]
        }
    }

    pub(crate) fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// Removes an element with all it holds.
    pub(crate) fn remove(&mut self, index: usize) {
        let Some(end) = self.element(index).map(|e| e.close as usize) else { return };
        let last = end.min(self.nodes.len() - 1);
        for node in &mut self.nodes[index..=last] {
            *node = Node::Removed;
        }
    }

    /// Turns elements that may hold only text but hold blocks, like a
    /// `<span>` around a heading, into `<div>`s, as checkers want.
    pub(crate) fn lift_blocks(&mut self) {
        let mut stack: Vec<usize> = Vec::new();
        let mut lift: Vec<usize> = Vec::new();
        for index in 0..self.nodes.len() {
            match self.nodes[index] {
                Node::Open(element) => {
                    if element.namespace == Namespace::Html && is_block(self.get(element.name)) {
                        for &open in stack.iter().rev() {
                            let Node::Open(outer) = self.nodes[open] else { break };
                            let name = self.get(outer.name);
                            if outer.namespace != Namespace::Html || !(is_text_only(name) || name == "a") {
                                break;
                            }
                            if name != "a" {
                                lift.push(open);
                            }
                        }
                    }
                    stack.push(index);
                }
                Node::Close => {
                    stack.pop();
                }
                _ => {}
            }
        }
        if lift.is_empty() {
            return;
        }
        let div = self.add("div");
        for open in lift {
            if let Node::Open(element) = &mut self.nodes[open] {
                element.name = div;
            }
        }
    }

    /// Ends the element opened at `open`.
    pub(crate) fn close(&mut self, open: usize) {
        let at = self.push(Node::Close) as u32;
        if let Node::Open(element) = &mut self.nodes[open] {
            element.close = at;
        }
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn element(&self, index: usize) -> Option<&Element> {
        match self.nodes.get(index) {
            Some(Node::Open(element)) => Some(element),
            _ => None,
        }
    }

    pub fn name(&self, element: &Element) -> &str {
        self.get(element.name)
    }

    pub fn text(&self, text: &Text) -> &str {
        self.get(text.0)
    }

    pub(crate) fn attribute_range(element: &Element) -> Range<usize> {
        let first = element.first_attribute as usize;
        first..first + element.attribute_count as usize
    }

    /// Names and values, in source order.
    pub fn attributes(&self, element: &Element) -> impl Iterator<Item = (&str, &str)> {
        self.attributes[Self::attribute_range(element)].iter().map(|a| (self.get(a.name), self.get(a.value)))
    }

    pub fn attribute(&self, element: &Element, name: &str) -> Option<&str> {
        self.attributes(element).find(|a| a.0 == name).map(|a| a.1)
    }

    /// Indexes of the elements inside `parent`, at any depth.
    pub fn descendants(&self, parent: usize) -> impl Iterator<Item = (usize, &Element)> {
        let end = self.element(parent).map_or(parent, |e| e.close as usize);
        (parent + 1..end).filter_map(|i| Some((i, self.element(i)?)))
    }

    /// Indexes of the elements right below `parent`.
    pub fn children(&self, parent: usize) -> impl Iterator<Item = (usize, &Element)> {
        let end = self.element(parent).map_or(parent, |e| e.close as usize);
        let mut at = parent + 1;
        std::iter::from_fn(move || {
            while at < end {
                let index = at;
                if let Some(element) = self.element(index) {
                    at = element.close as usize + 1;
                    return Some((index, element));
                }
                at += 1;
            }
            None
        })
    }

    pub fn child(&self, parent: usize, name: &str) -> Option<usize> {
        self.children(parent).find(|(_, e)| self.name(e) == name).map(|c| c.0)
    }

    /// All the text inside an element, as written.
    pub fn text_content(&self, index: usize) -> String {
        let end = self.element(index).map_or(index, |e| e.close as usize);
        let mut out = String::new();
        for node in &self.nodes[index..end] {
            if let Node::Text(text) = node {
                out.push_str(self.text(text));
            }
        }
        out
    }

    /// Index of `<body>` in a content document.
    pub fn body(&self) -> usize {
        self.child(0, "body").unwrap_or(0)
    }

    pub(crate) fn set_value(&mut self, attribute: usize, value: &str) {
        self.attributes[attribute].value = self.add(value);
    }

    /// Takes an element out and leaves what it holds in its place.
    pub(crate) fn unwrap(&mut self, index: usize) {
        if let Some(Node::Open(element)) = self.nodes.get(index).copied() {
            self.nodes[index] = Node::Removed;
            if let Some(close) = self.nodes.get_mut(element.close as usize) {
                *close = Node::Removed;
            }
        }
    }

    pub(crate) fn remove_attribute(&mut self, index: usize, name: &str) {
        let Some(&element) = self.element(index) else { return };
        let range = Self::attribute_range(&element);
        let Some(at) = range.clone().find(|&a| self.get(self.attributes[a].name) == name) else { return };
        self.attributes.copy_within(at + 1..range.end, at);
        if let Node::Open(element) = &mut self.nodes[index] {
            element.attribute_count -= 1;
        }
    }

    /// Puts other text in a text node.
    pub(crate) fn set_text(&mut self, index: usize, text: &str) {
        if matches!(self.nodes.get(index), Some(Node::Text(_))) {
            self.nodes[index] = Node::Text(Text(self.add(text)));
        }
    }

    /// Replaces an element and all it holds with text, or with nothing.
    pub(crate) fn replace(&mut self, index: usize, text: &str) {
        let Some(&element) = self.element(index) else { return };
        self.nodes[index..=element.close as usize].fill(Node::Removed);
        if !text.is_empty() {
            self.nodes[index] = Node::Text(Text(self.add(text)));
        }
    }
}

pub(crate) fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "details"
            | "dialog"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

/// Elements whose content must be text and inline elements only.
fn is_text_only(name: &str) -> bool {
    matches!(
        name,
        "p" | "span"
            | "b"
            | "i"
            | "em"
            | "strong"
            | "small"
            | "s"
            | "u"
            | "sub"
            | "sup"
            | "code"
            | "abbr"
            | "cite"
            | "q"
            | "dfn"
            | "kbd"
            | "samp"
            | "var"
            | "mark"
            | "bdi"
            | "bdo"
            | "time"
            | "data"
            | "label"
    )
}

#[cfg(test)]
mod tests {
    use crate::markup::parse_xml;

    #[test]
    fn walks_and_edits() {
        let mut doc = parse_xml("<a x='1' y='2'><b>one<c/></b><b>two</b></a>").unwrap();
        assert_eq!(doc.children(0).count(), 2);
        assert_eq!(doc.descendants(0).count(), 3);
        doc.remove_attribute(0, "x");
        assert_eq!(doc.attributes(doc.element(0).unwrap()).collect::<Vec<_>>(), [("y", "2")]);
        let first = doc.child(0, "b").unwrap();
        doc.replace(first, "1");
        assert_eq!(doc.text_content(0), "1two");
        assert_eq!(doc.children(0).count(), 1);
    }
}
