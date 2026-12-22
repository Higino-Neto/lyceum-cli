//! Changes made to a whole book on the way to a writer: another cover, and
//! pictures made for a device.
use super::dom::Document;
use super::{Book, Chapter, Style};
use crate::css;
use crate::images;
use crate::markup::parse_content;
use crate::options::Profile;
use crate::report::Warning;
use crate::util::{media, path};
use image::ImageFormat;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

impl Book {
    /// Makes this picture the cover. The book's own cover picture takes its
    /// bytes, so every page that shows it shows the new one; a book without a
    /// cover gets a page for it at the start.
    pub fn set_cover(&mut self, data: &[u8], warnings: &mut Vec<Warning>) {
        let unreadable = || Warning::UnreadableImage { path: "the cover given".into() };
        let Some(kind) = media::sniff(data).filter(|k| k.starts_with("image/") && *k != "image/svg+xml")
        else {
            return warnings.push(unreadable());
        };
        let current =
            self.cover.as_ref().and_then(|path| self.resources.iter().position(|r| &r.path == path));
        if let Some(at) = current {
            let resource = &mut self.resources[at];
            let same = resource.media_type == kind;
            match if same { Some(data.to_vec()) } else { reencode(data, &resource.media_type) } {
                Some(bytes) => {
                    resource.data = bytes.into();
                    return;
                }
                // A drawing or a kind that cannot be written: a new file instead.
                None => self.cover = None,
            }
        }
        let path = self.free_path("images/cover", media::extension(kind));
        self.resources.push(super::Resource {
            path: path.clone(),
            media_type: kind.into(),
            data: data.into(),
        });
        if current.is_none() || !self.shows(&path) {
            self.add_cover_page(&path);
        }
        self.cover = Some(path);
    }

    /// Fits the pictures to the screen of a device, and makes them grey if
    /// asked. The cover keeps its colours: shops and libraries show it.
    pub fn fit_pictures(&mut self, profile: Profile, grey: bool) {
        let screen = profile.screen().unwrap_or((u32::MAX, u32::MAX));
        if profile.screen().is_none() && !grey {
            return;
        }
        let cover = self.cover.clone();
        // E-readers read JPEG, PNG and GIF; WebP only on some.
        if let Some((width, height)) = profile.screen() {
            let limits = images::Limits {
                formats: &["image/jpeg", "image/png", "image/gif"],
                edge: width.max(height),
                bytes: usize::MAX,
            };
            self.resources.par_iter_mut().filter(|r| r.media_type == "image/webp").for_each(|resource| {
                if let Ok(Some((data, kind))) =
                    images::prepare(&resource.data.bytes(), &resource.media_type, &limits, &|_| None)
                {
                    resource.data = data.into();
                    resource.media_type = kind.into();
                }
            });
            self.name_by_kind();
        }
        self.resources.par_iter_mut().filter(|r| r.is_image()).for_each(|resource| {
            let grey = grey && cover.as_deref() != Some(&resource.path);
            if let Ok(Some(data)) = images::fit(&resource.data.bytes(), screen, grey) {
                resource.data = data.into();
            }
        });
    }

    /// Pictures whose kind changed get the extension of the new one, and every
    /// reference follows.
    fn name_by_kind(&mut self) {
        let mut renames: FxHashMap<String, String> = FxHashMap::default();
        for at in 0..self.resources.len() {
            let resource = &self.resources[at];
            let extension = media::extension(&resource.media_type);
            let stem = resource.path.rsplit_once('.').map_or(resource.path.as_str(), |(stem, _)| stem);
            if !resource.is_image() || resource.path.ends_with(&format!(".{extension}")) {
                continue;
            }
            let new = self.free_path(stem, extension);
            renames.insert(self.resources[at].path.clone(), new.clone());
            self.resources[at].path = new;
        }
        if renames.is_empty() {
            return;
        }
        if let Some(cover) = self.cover.as_mut().filter(|c| renames.contains_key(c.as_str())) {
            *cover = renames[cover.as_str()].clone();
        }
        let renames = &renames;
        self.chapters.par_iter_mut().for_each(|chapter| {
            let doc = &mut chapter.document;
            let mut values: Vec<(usize, String)> = Vec::new();
            for (_, element) in doc.descendants(0) {
                for (at, (name, value)) in Document::attribute_range(element).zip(doc.attributes(element)) {
                    if name == "style" && value.contains("url(") {
                        let mut editor = Renamer { base: &chapter.path, renames };
                        values.push((at, css::edit_inline(value, &mut editor)));
                        continue;
                    }
                    let Some(local) = value.strip_prefix('/') else { continue };
                    let (target, fragment) =
                        local.split_once('#').map_or((local, None), |(t, f)| (t, Some(f)));
                    if let Some(new) = renames.get(target) {
                        values.push((at, fragment.map_or(format!("/{new}"), |f| format!("/{new}#{f}"))));
                    }
                }
            }
            for (at, value) in values {
                doc.set_value(at, &value);
            }
            for style in &mut chapter.styles {
                if let Style::Embedded(sheet) = style {
                    *sheet = css::edit(sheet, &mut Renamer { base: &chapter.path, renames });
                }
            }
        });
        self.resources.par_iter_mut().filter(|r| r.is_stylesheet()).for_each(|sheet| {
            let text = sheet.data.text();
            let edited = css::edit(&text, &mut Renamer { base: &sheet.path, renames });
            sheet.data = edited.into();
        });
    }

    /// Gives the cover a page at the start when no page shows it.
    pub(crate) fn show_cover(&mut self) {
        if let Some(path) = self.cover.clone() {
            if !self.shows(&path) {
                self.add_cover_page(&path);
            }
        }
    }

    /// Whether some chapter shows this file.
    fn shows(&self, path: &str) -> bool {
        let reference = format!("/{path}");
        self.chapters.iter().any(|c| {
            let doc = &c.document;
            doc.descendants(0).any(|(_, e)| {
                doc.attributes(e)
                    .any(|(name, value)| matches!(name, "src" | "xlink:href" | "href") && value == reference)
            })
        })
    }

    /// A path that no file of the book has, whatever the case.
    pub(crate) fn free_path(&self, stem: &str, extension: &str) -> String {
        let taken = |path: &str| {
            self.resources.iter().any(|r| r.path.eq_ignore_ascii_case(path))
                || self.chapters.iter().any(|c| c.path.eq_ignore_ascii_case(path))
        };
        (0..)
            .map(|n| if n == 0 { format!("{stem}.{extension}") } else { format!("{stem}-{n}.{extension}") })
            .find(|p| !taken(p))
            .unwrap_or_default()
    }

    fn add_cover_page(&mut self, picture: &str) {
        let source = format!(
            "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\
             <head><title>Cover</title></head><body epub:type=\"cover\" style=\"margin:0;padding:0;text-align:center\">\
             <div style=\"height:100%\"><img src=\"/{}\" alt=\"Cover\" style=\"height:100%;max-width:100%\"/></div>\
             </body></html>",
            picture.replace('&', "&amp;").replace('"', "&quot;")
        );
        let Some(content) = parse_content(source) else { return };
        let path = self.free_path("text/cover", "xhtml");
        let chapter = Chapter {
            path,
            title: "Cover".into(),
            auxiliary: false,
            viewport: None,
            layout: Vec::new(),
            styles: Vec::<Style>::new(),
            document: content.document,
        };
        self.chapters.insert(0, chapter);
    }
}

/// Points `url()`s at the new names of renamed files.
struct Renamer<'a> {
    base: &'a str,
    renames: &'a FxHashMap<String, String>,
}

impl css::Editor for Renamer<'_> {
    fn declarations(&mut self, _: &str, list: &mut Vec<css::Declaration>) {
        for declaration in list {
            css::replace_urls(declaration, |href| {
                let (target, fragment) = path::resolve(self.base, href);
                Some(match self.renames.get(&target) {
                    Some(new) if fragment.is_empty() => path::relative(self.base, new),
                    Some(new) => format!("{}#{fragment}", path::relative(self.base, new)),
                    None => href.to_owned(),
                })
            });
        }
    }
}

/// The picture again, as a file of another kind; `None` when that kind cannot
/// be written.
fn reencode(data: &[u8], kind: &str) -> Option<Vec<u8>> {
    let picture = images::open(data).ok()?;
    match ImageFormat::from_mime_type(kind)? {
        ImageFormat::Jpeg => images::jpeg(&picture, 92).ok(),
        ImageFormat::Png => images::png(&picture).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Resource;
    use image::{DynamicImage, Rgb, RgbImage};

    fn jpeg(width: u32, height: u32, colour: [u8; 3]) -> Vec<u8> {
        images::jpeg(&DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb(colour))), 90).unwrap()
    }

    fn book() -> Book {
        let page = "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>One</title></head><body><p>Text</p></body></html>";
        let chapter = Chapter {
            path: "text/one.xhtml".into(),
            title: "One".into(),
            auxiliary: false,
            viewport: None,
            layout: Vec::new(),
            styles: Vec::new(),
            document: parse_content(page.into()).unwrap().document,
        };
        Book { chapters: vec![chapter], ..Book::default() }
    }

    #[test]
    fn a_book_without_cover_gets_a_page() {
        let mut book = book();
        let mut warnings = Vec::new();
        book.set_cover(&jpeg(60, 90, [200, 30, 30]), &mut warnings);
        assert!(warnings.is_empty());
        assert_eq!(book.cover.as_deref(), Some("images/cover.jpg"));
        assert_eq!(book.chapters.len(), 2);
        assert!(book.shows("images/cover.jpg"));
    }

    #[test]
    fn a_cover_is_replaced_in_place_and_kind() {
        let mut book = book();
        let old = jpeg(10, 10, [0, 0, 0]);
        book.resources.push(Resource {
            path: "c.jpg".into(),
            media_type: "image/jpeg".into(),
            data: old.clone().into(),
        });
        book.cover = Some("c.jpg".into());
        let png = images::png(&DynamicImage::new_rgb8(30, 40)).unwrap();
        book.set_cover(&png, &mut Vec::new());
        assert_eq!(book.cover.as_deref(), Some("c.jpg"));
        assert_eq!(book.resources.len(), 1);
        assert_eq!(media::sniff(&book.resources[0].data.bytes()), Some("image/jpeg"));
        assert_ne!(book.resources[0].data.bytes(), old);
    }

    #[test]
    fn rejects_what_is_not_a_picture() {
        let mut warnings = Vec::new();
        book().set_cover(b"hello", &mut warnings);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn pictures_fit_a_grey_screen() {
        let mut book = book();
        let data = jpeg(4000, 3000, [10, 120, 250]);
        book.resources.push(Resource {
            path: "a.jpg".into(),
            media_type: "image/jpeg".into(),
            data: data.into(),
        });
        book.fit_pictures(Profile::Kindle, true);
        let picture = image::load_from_memory(&book.resources[0].data.bytes()).unwrap();
        assert_eq!((picture.width(), picture.height()), (1680, 1260));
        assert_eq!(picture.color().channel_count(), 1);
    }
}
