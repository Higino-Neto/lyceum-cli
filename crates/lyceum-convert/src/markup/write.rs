//! Document nodes to XHTML.
use super::sanitize::is_void;
use crate::book::{Document, Element, Namespace, Node};
use crate::util::text::{push_attribute, push_text};
use std::ops::Range;

/// Markup being written.
#[derive(Default)]
pub(crate) struct Output {
    pub bytes: Vec<u8>,
}

impl Output {
    pub fn raw(&mut self, markup: &str) {
        self.bytes.extend_from_slice(markup.as_bytes());
    }

    pub fn text(&mut self, text: &str) {
        push_text(&mut self.bytes, text);
    }

    pub fn attribute(&mut self, name: &str, value: &str) {
        push_attribute(&mut self.bytes, name, value);
    }
}

/// Whether [`write_nodes`] should write an element.
pub(crate) enum Step {
    Write,
    /// Skip it and all it holds: it is not wanted, or the rewriter wrote it.
    Skip,
}

/// What an output format changes on the way. `'d` is the document's lifetime.
pub(crate) trait Rewrite<'d> {
    fn element(&mut self, _index: usize, _out: &mut Output) -> Step {
        Step::Write
    }

    /// Called for each attribute, in place of writing it.
    fn attribute(&mut self, _element: &'d str, name: &'d str, value: &'d str, out: &mut Output) {
        out.attribute(name, value);
    }

    /// Called before the opening tag ends; `start` is where it began.
    fn tag_end(&mut self, _element: &'d Element, _start: usize, _out: &mut Output) {}

    fn text(&mut self, text: &str, out: &mut Output) {
        out.text(text);
    }

    /// Called before each node is written, with its index.
    fn position(&mut self, _index: usize) {}
}

/// Writes the document as it is.
#[cfg(test)]
pub(crate) struct Plain;

#[cfg(test)]
impl Rewrite<'_> for Plain {}

/// Writes nodes as well-formed XHTML, for a parent in the HTML namespace.
pub(crate) fn write_nodes<'d>(
    doc: &'d Document,
    range: Range<usize>,
    out: &mut Output,
    rewrite: &mut impl Rewrite<'d>,
) {
    // Open elements, `None` for those already closed.
    let mut stack: Vec<(Namespace, Option<&Element>)> = Vec::new();
    let mut at = range.start;
    while at < range.end {
        rewrite.position(at);
        match &doc.nodes()[at] {
            Node::Removed => {}
            Node::Text(text) => rewrite.text(doc.text(text), out),
            Node::Close => {
                if let Some((_, Some(element))) = stack.pop() {
                    out.raw("</");
                    out.raw(doc.name(element));
                    out.raw(">");
                }
            }
            Node::Open(element) => {
                let close = element.close as usize;
                if let Step::Skip = rewrite.element(at, out) {
                    at = close + 1;
                    continue;
                }
                let name = doc.name(element);
                let start = out.bytes.len();
                out.raw("<");
                out.raw(name);
                let parent = stack.last().map_or(Namespace::Html, |p| p.0);
                if element.namespace != parent {
                    out.attribute("xmlns", element.namespace.uri());
                    if element.namespace == Namespace::Svg {
                        out.attribute("xmlns:xlink", "http://www.w3.org/1999/xlink");
                    }
                }
                for (key, value) in doc.attributes(element) {
                    rewrite.attribute(name, key, value, out);
                }
                rewrite.tag_end(element, start, out);
                let html = element.namespace == Namespace::Html;
                let childless = doc.nodes()[at + 1..close].iter().all(|n| matches!(n, Node::Removed));
                let void = html && is_void(name);
                if void || (!html && childless) {
                    out.raw("/>");
                    stack.push((element.namespace, None));
                } else {
                    out.raw(">");
                    stack.push((element.namespace, Some(element)));
                }
            }
        }
        at += 1;
    }
}
