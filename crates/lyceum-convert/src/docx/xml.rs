//! Reading WordprocessingML through the generic document: names without
//! their prefixes, and the few attribute habits of the format.
use crate::book::Document;

pub(super) fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

pub(super) struct Xml<'d> {
    pub doc: &'d Document,
}

impl<'d> Xml<'d> {
    /// Elements right below `parent`, with their names.
    pub fn children(&self, parent: usize) -> impl Iterator<Item = (usize, &'d str)> + 'd {
        let doc = self.doc;
        doc.children(parent).map(move |(i, e)| (i, local(doc.name(e))))
    }

    pub fn child(&self, parent: usize, name: &str) -> Option<usize> {
        self.children(parent).find(|c| c.1 == name).map(|c| c.0)
    }

    /// Elements at any depth below `parent` with this name.
    pub fn find_all(&self, parent: usize, name: &'d str) -> impl Iterator<Item = usize> + 'd {
        let doc = self.doc;
        doc.descendants(parent).filter(move |(_, e)| local(doc.name(e)) == name).map(|(i, _)| i)
    }

    pub fn attribute(&self, index: usize, name: &str) -> Option<&'d str> {
        self.doc.element(index).and_then(|e| self.doc.attribute(e, name))
    }

    pub fn val(&self, index: usize) -> Option<&'d str> {
        self.attribute(index, "val")
    }

    /// The `val` of a child, like `<w:jc w:val="center"/>`.
    pub fn child_val(&self, parent: usize, name: &str) -> Option<&'d str> {
        self.child(parent, name).and_then(|c| self.val(c))
    }

    /// An on/off property: present means on, unless its value says off.
    pub fn flag(&self, parent: usize, name: &str) -> Option<bool> {
        let child = self.child(parent, name)?;
        Some(!matches!(self.val(child), Some("0" | "false" | "off" | "none")))
    }

    pub fn number(&self, index: usize, name: &str) -> Option<i64> {
        self.attribute(index, name)?.trim().parse::<f64>().ok().map(|v| v as i64)
    }

    pub fn text(&self, index: usize) -> String {
        self.doc.text_content(index)
    }
}
