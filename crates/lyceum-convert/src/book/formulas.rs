//! Formulas as pictures, for readers that cannot set MathML. They are set
//! once, all together, by the same layout that makes PDFs, and cut out of
//! the pages.
use super::{Book, Namespace, Resource};
use crate::markup::{parse_content, write_nodes, Output, Rewrite, Step};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Pixels to a point: sharp on the densest e-ink screens.
const SCALE: f32 = 4.0;
/// Size of the text the formulas are set beside, in points.
const TEXT_SIZE: f32 = 12.0;

/// Writes a document as it is.
struct Same;
impl Rewrite<'_> for Same {}

/// Writes a chapter with pictures in place of its formulas.
struct Swap<'a> {
    pictures: &'a FxHashMap<usize, Drawn>,
}

struct Drawn {
    path: String,
    /// Size in ems of the text around.
    width: f32,
    height: f32,
    block: bool,
    alt: String,
}

impl Rewrite<'_> for Swap<'_> {
    fn element(&mut self, index: usize, out: &mut Output) -> Step {
        let Some(drawn) = self.pictures.get(&index) else { return Step::Write };
        let style = if drawn.block {
            format!("display:block;margin:.5em auto;height:{:.3}em;width:{:.3}em", drawn.height, drawn.width)
        } else {
            format!("vertical-align:middle;height:{:.3}em;width:{:.3}em", drawn.height, drawn.width)
        };
        out.raw("<img");
        out.attribute("src", &format!("/{}", drawn.path));
        out.attribute("alt", &drawn.alt);
        out.attribute("class", "formula");
        out.attribute("style", &style);
        out.raw("/>");
        Step::Skip
    }
}

impl Book {
    /// Puts a picture in place of each MathML formula.
    pub(crate) fn draw_formulas(&mut self) {
        // Each formula, where it is, and its markup.
        let mut found: Vec<(usize, usize, bool, String)> = Vec::new();
        let mut page =
            String::from("<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>f</title></head><body>");
        for (c, chapter) in self.chapters.iter().enumerate() {
            let doc = &chapter.document;
            let mut after = 0;
            for (i, element) in doc.descendants(0) {
                if i < after || element.namespace != Namespace::MathMl || doc.name(element) != "math" {
                    continue;
                }
                after = element.close as usize + 1;
                let block = doc.attribute(element, "display") == Some("block");
                let alt = doc
                    .attribute(element, "alttext")
                    .map(str::to_owned)
                    .unwrap_or_else(|| crate::util::text::collapse(&doc.text_content(i)));
                let mut out = Output::default();
                write_nodes(doc, i..after, &mut out, &mut Same);
                page.push_str("<div style=\"page-break-after:always;break-after:page\">");
                page.push_str(&String::from_utf8_lossy(&out.bytes));
                page.push_str("</div>");
                found.push((c, i, block, alt));
            }
        }
        if found.is_empty() {
            return;
        }
        page.push_str("</body></html>");
        let Ok((set, _)) = crate::read_as(page.as_bytes(), Some(crate::Format::Html)) else { return };
        // Drawn pages are at most 2600 pixels a side: this one fits at SCALE.
        let options = crate::Options {
            paper: crate::Paper { width: 640.0, height: 640.0, margins: [6.0; 4], font_size: TEXT_SIZE },
            footer: Some(String::new()),
            ..Default::default()
        };
        let Ok(pdf) = crate::pdf::write(&set, &options) else { return };
        let pages = crate::pdf::drawn_pages(pdf.data, SCALE);
        // A formula cut over two pages, or one that drew nothing, would put
        // every picture after it in the wrong place.
        if pages.len() != found.len() {
            return;
        }
        let pictures: Vec<Option<(Vec<u8>, u32, u32)>> = pages
            .into_par_iter()
            .map(|page| {
                let page = page?;
                let (w, h) = page.dimensions();
                let png = crate::images::png(&image::DynamicImage::ImageRgba8(page)).ok()?;
                Some((png, w, h))
            })
            .collect();
        let mut by_chapter: Vec<FxHashMap<usize, Drawn>> =
            (0..self.chapters.len()).map(|_| FxHashMap::default()).collect();
        for ((chapter, index, block, alt), picture) in found.into_iter().zip(pictures) {
            let Some((png, w, h)) = picture else { continue };
            let path = self.free_path("images/formula", "png");
            self.resources.push(Resource {
                path: path.clone(),
                media_type: "image/png".into(),
                data: png.into(),
            });
            let em = SCALE * TEXT_SIZE;
            by_chapter[chapter]
                .insert(index, Drawn { path, width: w as f32 / em, height: h as f32 / em, block, alt });
        }
        self.chapters.par_iter_mut().zip(by_chapter).for_each(|(chapter, pictures)| {
            if pictures.is_empty() {
                return;
            }
            let doc = &chapter.document;
            let mut out = Output::default();
            write_nodes(doc, 0..doc.nodes().len(), &mut out, &mut Swap { pictures: &pictures });
            if let Some(content) = parse_content(String::from_utf8_lossy(&out.bytes).into_owned()) {
                chapter.document = content.document;
            }
        });
    }
}
