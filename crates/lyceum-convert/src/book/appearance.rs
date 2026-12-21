//! The reader's say over how a book looks: size and spacing of the text,
//! paragraphs, rules of the book's own style taken out, rules added.
use super::dom::Node;
use super::{Book, Style};
use crate::css::{self, Declaration};
use rayon::prelude::*;

/// How paragraphs are told apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paragraphs {
    /// The first line indented, no space between.
    Indented,
    /// A blank line between, no indent.
    Spaced,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Appearance {
    /// Size of the text, in percent of the book's own.
    pub text_scale: Option<f32>,
    pub line_height: Option<f32>,
    pub paragraphs: Option<Paragraphs>,
    /// Justified, or set ragged on the right.
    pub justify: Option<bool>,
    /// Tables shown as one cell after another, for narrow screens.
    pub linear_tables: bool,
    /// Properties taken out of the book's style, like `color` or `font-family`;
    /// a name also takes the properties it is short for (`margin` takes
    /// `margin-top`).
    pub dropped: Vec<String>,
    /// Rules added after the book's own.
    pub extra: String,
}

impl Appearance {
    pub fn is_empty(&self) -> bool {
        *self == Appearance::default()
    }

    fn rules(&self) -> String {
        let mut out = String::new();
        if let Some(scale) = self.text_scale {
            out.push_str(&format!("html{{font-size:{scale}% !important}}"));
        }
        if let Some(height) = self.line_height {
            out.push_str(&format!("body,p,li,dd,blockquote{{line-height:{height} !important}}"));
        }
        match self.paragraphs {
            Some(Paragraphs::Indented) => {
                out.push_str(
                    "p{text-indent:1.5em !important;margin-top:0 !important;margin-bottom:0 !important}",
                );
            }
            Some(Paragraphs::Spaced) => {
                out.push_str(
                    "p{text-indent:0 !important;margin-top:0 !important;margin-bottom:.8em !important}",
                );
            }
            None => {}
        }
        match self.justify {
            Some(true) => out.push_str("p{text-align:justify !important}"),
            Some(false) => out.push_str("p{text-align:left !important}"),
            None => {}
        }
        if self.linear_tables {
            out.push_str(
                "table,thead,tbody,tfoot,tr,td,th,caption{display:block !important;width:auto !important}\
                 td,th{padding:.2em 0 !important}",
            );
        }
        out.push_str(&self.extra);
        out
    }
}

/// Takes the dropped properties out of each rule.
struct Dropper<'a>(&'a [String]);

impl Dropper<'_> {
    fn drops(&self, name: &str) -> bool {
        self.0
            .iter()
            .any(|d| name == d || name.strip_prefix(d.as_str()).is_some_and(|rest| rest.starts_with('-')))
    }
}

impl css::Editor for Dropper<'_> {
    fn declarations(&mut self, _: &str, list: &mut Vec<Declaration>) {
        list.retain(|d| !self.drops(&d.name));
    }
}

impl Book {
    pub fn restyle(&mut self, appearance: &Appearance) {
        if appearance.is_empty() {
            return;
        }
        let dropped = &appearance.dropped;
        if !dropped.is_empty() {
            self.resources.par_iter_mut().filter(|r| r.is_stylesheet()).for_each(|sheet| {
                let text = String::from_utf8_lossy(&sheet.data).into_owned();
                sheet.data = css::edit(&text, &mut Dropper(dropped)).into_bytes();
            });
        }
        let rules = appearance.rules();
        let sheet = (!rules.is_empty()).then(|| {
            let path = self.free_path("styles/appearance", "css");
            self.resources.push(super::Resource {
                path: path.clone(),
                media_type: "text/css".into(),
                data: rules.into_bytes(),
            });
            path
        });
        self.chapters.par_iter_mut().for_each(|chapter| {
            if !dropped.is_empty() {
                for style in &mut chapter.styles {
                    if let Style::Embedded(sheet) = style {
                        *sheet = css::edit(sheet, &mut Dropper(dropped));
                    }
                }
                let doc = &mut chapter.document;
                let mut values = Vec::new();
                for node in doc.nodes() {
                    let Node::Open(element) = node else { continue };
                    let range = super::dom::Document::attribute_range(element);
                    for (at, (name, value)) in range.zip(doc.attributes(element)) {
                        if name == "style" {
                            values.push((at, css::edit_inline(value, &mut Dropper(dropped))));
                        }
                    }
                }
                for (at, value) in values {
                    doc.set_value(at, &value);
                }
            }
            // Pages laid out to a size keep their look.
            if let Some(sheet) = sheet.as_ref().filter(|_| chapter.viewport.is_none()) {
                chapter.styles.push(Style::File(sheet.clone()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_properties_and_their_parts() {
        let dropped = vec!["color".to_owned(), "margin".to_owned()];
        let css = "p { color: red; margin-top: 1em; background-color: blue; font-size: 2em }";
        let edited = css::edit(css, &mut Dropper(&dropped));
        assert!(!edited.contains("color: red") && !edited.contains("margin-top"));
        assert!(edited.contains("background-color") && edited.contains("font-size"));
    }
}
