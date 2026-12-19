//! Broken markup, read the way browsers do and written back as clean XHTML.
use super::parse::MAX_DEPTH;
use crate::util::text::{push_attribute, push_text};
use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{parse_document, Attribute, LocalName, Namespace, ParseOpts, QualName};
use std::borrow::Cow;
use std::cell::{Ref, RefCell};

pub(super) fn to_xhtml(source: &str) -> String {
    let source = expand_empty_tags(source);
    let tree = parse_document(Tree::default(), ParseOpts::default()).one(source.as_ref());
    tree.write()
}

/// `<a id="x"/>` is complete in XHTML, but HTML would leave it open and put the
/// rest of the file inside it.
fn expand_empty_tags(source: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let (mut copied, mut at) = (0, 0);
    while let Some(open) = source[at..].find('<').map(|n| at + n) {
        let name: &str = source[open + 1..]
            .split(|c: char| !(c.is_ascii_alphanumeric() || ":-_".contains(c)))
            .next()
            .unwrap_or("");
        let Some(close) = source[open + 1..].find(['<', '>']).map(|n| open + 1 + n) else { break };
        at = close;
        if name.is_empty()
            || !source[..=close].ends_with("/>")
            || super::sanitize::is_void(&name.to_ascii_lowercase())
        {
            continue;
        }
        out.push_str(&source[copied..close - 1]);
        out.push_str("></");
        out.push_str(name);
        out.push('>');
        copied = close + 1;
    }
    if copied == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    Cow::Owned(out)
}

enum Data {
    Document,
    Element { name: QualName, attributes: Vec<Attribute> },
    Text(String),
    Ignored,
}

struct Item {
    data: Data,
    parent: Option<usize>,
    children: Vec<usize>,
}

/// The tree html5ever builds, as indexes into one list.
struct Tree {
    items: RefCell<Vec<Item>>,
}

impl Default for Tree {
    fn default() -> Self {
        let document = Item { data: Data::Document, parent: None, children: Vec::new() };
        Tree { items: RefCell::new(vec![document]) }
    }
}

impl Tree {
    fn create(&self, data: Data) -> usize {
        let mut items = self.items.borrow_mut();
        items.push(Item { data, parent: None, children: Vec::new() });
        items.len() - 1
    }

    fn detach(&self, item: usize) {
        let mut items = self.items.borrow_mut();
        if let Some(parent) = items[item].parent.take() {
            items[parent].children.retain(|&c| c != item);
        }
    }

    /// Puts a node before position `at` of a parent's children.
    fn insert(&self, parent: usize, at: usize, child: NodeOrText<usize>) {
        let child = match child {
            NodeOrText::AppendNode(node) => {
                self.detach(node);
                node
            }
            NodeOrText::AppendText(text) => {
                let mut items = self.items.borrow_mut();
                let before = at.checked_sub(1).map(|i| items[parent].children[i]);
                if let Some(Data::Text(existing)) = before.map(|b| &mut items[b].data) {
                    existing.push_str(&text);
                    return;
                }
                drop(items);
                self.create(Data::Text(text.to_string()))
            }
        };
        let mut items = self.items.borrow_mut();
        let at = at.min(items[parent].children.len());
        items[parent].children.insert(at, child);
        items[child].parent = Some(parent);
    }

    fn write(self) -> String {
        enum Work {
            Visit(usize, usize),
            Close(usize),
        }
        let items = self.items.into_inner();
        let mut out = Vec::new();
        let mut work = vec![Work::Visit(0, 0)];
        while let Some(step) = work.pop() {
            let (item, depth) = match step {
                Work::Visit(item, depth) => (item, depth),
                Work::Close(item) => {
                    if let Data::Element { name, .. } = &items[item].data {
                        out.extend([b"</", name.local.as_bytes(), b">"].concat());
                    }
                    continue;
                }
            };
            let mut inner = depth;
            match &items[item].data {
                Data::Document => {}
                Data::Ignored => continue,
                Data::Text(text) => push_text(&mut out, text),
                // Past the depth limit, or with a name XML cannot hold, only the content stays.
                Data::Element { name, .. } if depth + 2 >= MAX_DEPTH || !is_xml_name(&name.local) => {}
                Data::Element { name, attributes } => {
                    inner += 1;
                    out.push(b'<');
                    out.extend_from_slice(name.local.as_bytes());
                    push_attribute(&mut out, "xmlns", &name.ns);
                    for attribute in attributes {
                        let prefix =
                            attribute.name.prefix.as_ref().map_or(String::new(), |p| format!("{p}:"));
                        let key = format!("{prefix}{}", attribute.name.local);
                        if is_xml_name(&key) && !key.starts_with("xmlns") {
                            push_attribute(&mut out, &key, &attribute.value);
                        }
                    }
                    out.push(b'>');
                    work.push(Work::Close(item));
                }
            }
            work.extend(items[item].children.iter().rev().map(|&child| Work::Visit(child, inner)));
        }
        String::from_utf8(out).unwrap_or_default()
    }
}

fn is_xml_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_:-.".contains(&b))
        && !name.ends_with(':')
        && name.matches(':').count() < 2
}

/// Name of an element, borrowed from the tree.
#[derive(Debug)]
struct Name<'a>(Ref<'a, QualName>);

impl html5ever::interface::ElemName for Name<'_> {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

impl TreeSink for Tree {
    type Handle = usize;
    type Output = Tree;
    type ElemName<'a> = Name<'a>;

    fn finish(self) -> Tree {
        self
    }

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn get_document(&self) -> usize {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a usize) -> Name<'a> {
        Name(Ref::map(self.items.borrow(), |items| match &items[*target].data {
            Data::Element { name, .. } => name,
            _ => unreachable!("html5ever only names elements"),
        }))
    }

    fn create_element(&self, name: QualName, attributes: Vec<Attribute>, _: ElementFlags) -> usize {
        self.create(Data::Element { name, attributes })
    }

    fn create_comment(&self, _: StrTendril) -> usize {
        self.create(Data::Ignored)
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> usize {
        self.create(Data::Ignored)
    }

    fn append(&self, parent: &usize, child: NodeOrText<usize>) {
        if let NodeOrText::AppendNode(node) = &child {
            self.detach(*node);
        }
        let end = self.items.borrow()[*parent].children.len();
        self.insert(*parent, end, child);
    }

    fn append_based_on_parent_node(&self, element: &usize, previous: &usize, child: NodeOrText<usize>) {
        let has_parent = self.items.borrow()[*element].parent.is_some();
        if has_parent {
            self.append_before_sibling(element, child)
        } else {
            self.append(previous, child)
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &usize) -> usize {
        *target
    }

    fn same_node(&self, a: &usize, b: &usize) -> bool {
        a == b
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &usize, child: NodeOrText<usize>) {
        if let NodeOrText::AppendNode(node) = &child {
            self.detach(*node);
        }
        let Some((parent, at)) = ({
            let items = self.items.borrow();
            items[*sibling]
                .parent
                .and_then(|p| Some((p, items[p].children.iter().position(|c| c == sibling)?)))
        }) else {
            return;
        };
        self.insert(parent, at, child);
    }

    fn add_attrs_if_missing(&self, target: &usize, new: Vec<Attribute>) {
        if let Data::Element { attributes, .. } = &mut self.items.borrow_mut()[*target].data {
            for attribute in new {
                if !attributes.iter().any(|a| a.name == attribute.name) {
                    attributes.push(attribute);
                }
            }
        }
    }

    fn remove_from_parent(&self, target: &usize) {
        self.detach(*target);
    }

    fn reparent_children(&self, node: &usize, new_parent: &usize) {
        let mut items = self.items.borrow_mut();
        let moved = std::mem::take(&mut items[*node].children);
        moved.iter().for_each(|&child| items[child].parent = Some(*new_parent));
        items[*new_parent].children.extend(moved);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tags_do_not_swallow_the_rest() {
        assert_eq!(expand_empty_tags("<a id='x'/>b<br/><p/>"), "<a id='x'></a>b<br/><p></p>");
        assert!(to_xhtml("<title/><p>text").contains(">text</p>"));
    }

    #[test]
    fn misplaced_content_is_kept() {
        let out = to_xhtml("<table>loose<tr><td>cell</table><b><p>x</b>y</p>");
        for word in ["loose", "cell", "x", "y"] {
            assert!(out.contains(word), "{out}");
        }
    }
}
