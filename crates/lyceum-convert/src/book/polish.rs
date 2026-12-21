//! A book made smaller without changing what a reader sees: files nothing
//! uses taken out, pictures packed tighter without losing a pixel.
use super::{Book, Resource, Style};
use crate::css::{self, Declaration};
use crate::images;
use crate::util::path;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::DynamicImage;
use memchr::memmem;
use rayon::prelude::*;
use rustc_hash::FxHashSet;

/// Collects the files a stylesheet refers to.
struct Uses<'a> {
    base: &'a str,
    found: &'a mut FxHashSet<String>,
}

impl css::Editor for Uses<'_> {
    fn statement(&mut self, name: &str, prelude: &str) -> Option<String> {
        if name == "import" {
            if let Some(href) = css::import_href(prelude) {
                self.found.insert(path::resolve(self.base, href).0);
            }
        }
        Some(format!("@{name} {prelude};"))
    }

    fn declarations(&mut self, _: &str, list: &mut Vec<Declaration>) {
        for declaration in list {
            css::replace_urls(declaration, |href| {
                self.found.insert(path::resolve(self.base, href).0);
                Some(href.to_owned())
            });
        }
    }
}

impl Book {
    /// Takes out the files that no page, stylesheet or drawing uses; returns
    /// how many.
    pub(crate) fn drop_unused(&mut self) -> usize {
        let mut used: FxHashSet<String> = FxHashSet::default();
        used.extend(self.cover.iter().cloned());
        for chapter in &self.chapters {
            let doc = &chapter.document;
            for (_, element) in doc.descendants(0) {
                for (name, value) in doc.attributes(element) {
                    if name == "style" && value.contains("url(") {
                        css::edit_inline(value, &mut Uses { base: &chapter.path, found: &mut used });
                    } else if let Some(local) = value.strip_prefix('/') {
                        used.insert(local.split('#').next().unwrap_or(local).to_owned());
                    }
                }
            }
            for style in &chapter.styles {
                match style {
                    Style::File(path) => {
                        used.insert(path.clone());
                    }
                    Style::Embedded(sheet) => {
                        css::edit(sheet, &mut Uses { base: &chapter.path, found: &mut used });
                    }
                }
            }
        }
        // Stylesheets and drawings lead to more files, which may lead further.
        let mut read: FxHashSet<String> = FxHashSet::default();
        loop {
            let next: Vec<&Resource> = self
                .resources
                .iter()
                .filter(|r| (r.is_stylesheet() || r.media_type == "image/svg+xml") && used.contains(&r.path))
                .filter(|r| !read.contains(&r.path))
                .collect();
            if next.is_empty() {
                break;
            }
            for resource in next {
                read.insert(resource.path.clone());
                let text = String::from_utf8_lossy(&resource.data);
                if resource.is_stylesheet() {
                    css::edit(&text, &mut Uses { base: &resource.path, found: &mut used });
                } else {
                    for href in svg_references(&text) {
                        used.insert(path::resolve(&resource.path, href).0);
                    }
                }
            }
        }
        let before = self.resources.len();
        self.resources.retain(|r| used.contains(&r.path));
        before - self.resources.len()
    }

    /// Packs PNG pictures as tight as they go, each pixel as it was; returns
    /// the bytes saved.
    pub(crate) fn pack_pictures(&mut self) -> usize {
        self.resources
            .par_iter_mut()
            .filter(|r| r.media_type == "image/png")
            .map(|resource| match repack(&resource.data) {
                Some(smaller) if smaller.len() < resource.data.len() => {
                    let saved = resource.data.len() - smaller.len();
                    resource.data = smaller;
                    saved
                }
                _ => 0,
            })
            .sum()
    }
}

/// Where a drawing points: `href="…"` and `xlink:href="…"`.
fn svg_references(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for needle in ["href=\"", "href='"] {
        let quote = &needle[5..];
        for at in memmem::find_iter(text.as_bytes(), needle.as_bytes()) {
            let rest = &text[at + needle.len()..];
            if let Some(end) = rest.find(quote) {
                let href = &rest[..end];
                if !href.starts_with('#') && !href.starts_with("data:") {
                    out.push(href);
                }
            }
        }
    }
    out
}

/// The same pixels in fewer channels when they allow it, packed harder.
fn repack(data: &[u8]) -> Option<Vec<u8>> {
    let picture = images::open(data).ok()?;
    let rgba = picture.to_rgba8();
    let opaque = rgba.pixels().all(|p| p.0[3] == 255);
    let grey = rgba.pixels().all(|p| p.0[0] == p.0[1] && p.0[1] == p.0[2]);
    // Deeper than 8 bits a channel: kept as it is.
    if picture.color().bits_per_pixel() > 32 {
        return None;
    }
    let picture = match (opaque, grey) {
        (true, true) => DynamicImage::ImageLuma8(picture.to_luma8()),
        (true, false) => DynamicImage::ImageRgb8(picture.to_rgb8()),
        (false, true) => DynamicImage::ImageLumaA8(picture.to_luma_alpha8()),
        (false, false) => DynamicImage::ImageRgba8(rgba),
    };
    let mut out = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive);
    picture.write_with_encoder(encoder).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_drawings_point_to() {
        let svg = "<svg><image xlink:href=\"a.png\"/><use href='#x'/><image href='b.jpg'/></svg>";
        assert_eq!(svg_references(svg), ["a.png", "b.jpg"]);
    }
}
