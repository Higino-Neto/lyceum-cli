//! Images the Kindle can show: JPEG, PNG and GIF of a bounded size.
use crate::epub::{Book, Resource};
use fast_image_resize::{images::Image, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat};
use rayon::prelude::*;
use resvg::{tiny_skia, usvg};

const MAX_EDGE: u32 = 2560;
const MAX_BYTES: usize = 1536 * 1024;
const THUMBNAIL: (u32, u32) = (330, 470);

enum Pixels {
    Rgb(Vec<u8>),
    Rgba(Vec<u8>),
}

struct Picture {
    width: u32,
    height: u32,
    pixels: Pixels,
}

fn error<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Decodes a JPEG no smaller than `(width, height)`, skipping what a smaller picture does not need.
fn decode_jpeg(data: &[u8], target: Option<(u32, u32)>) -> Result<Picture, String> {
    let mut d = mozjpeg::Decompress::new_mem(data).map_err(error)?;
    if let Some((w, h)) = target {
        let fit = (d.width() as f64 / w as f64).max(d.height() as f64 / h as f64);
        // Twice the final size keeps the result as sharp as a full decode.
        let eighths = (16.0 / fit).ceil().clamp(1.0, 8.0) as u8;
        d.scale(if eighths <= 1 { 1 } else if eighths <= 2 { 2 } else if eighths <= 4 { 4 } else { 8 });
    }
    let mut image = d.rgb().map_err(error)?;
    let (width, height) = (image.width() as u32, image.height() as u32);
    let pixels: Vec<u8> = image.read_scanlines().map_err(error)?;
    image.finish().map_err(error)?;
    Ok(Picture { width, height, pixels: Pixels::Rgb(pixels) })
}

/// EXIF orientation of a JPEG, 1 when absent.
fn orientation(data: &[u8]) -> u8 {
    let read = || -> Option<u8> {
        let mut at = 2;
        while data.get(at)? == &0xff {
            let (marker, size) = (*data.get(at + 1)?, u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]) as usize);
            if marker == 0xda {
                return None;
            }
            if marker == 0xe1 && data.get(at + 4..at + 10)? == b"Exif\0\0" {
                return Some(image::metadata::Orientation::from_exif_chunk(data.get(at + 10..at + 2 + size)?)?.to_exif());
            }
            at += 2 + size;
        }
        None
    };
    read().unwrap_or(1)
}

impl Picture {
    fn from(image: DynamicImage) -> Picture {
        let (width, height) = (image.width(), image.height());
        let pixels = if image.color().has_alpha() { Pixels::Rgba(image.into_rgba8().into_raw()) } else { Pixels::Rgb(image.into_rgb8().into_raw()) };
        Picture { width, height, pixels }
    }

    fn transparent(&self) -> bool {
        matches!(&self.pixels, Pixels::Rgba(p) if p.chunks_exact(4).any(|p| p[3] != 255))
    }

    fn flatten(self) -> Picture {
        let Pixels::Rgba(p) = self.pixels else { return self };
        let over = |c: u8, a: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
        let rgb = p.chunks_exact(4).flat_map(|p| [over(p[0], p[3]), over(p[1], p[3]), over(p[2], p[3])]).collect();
        Picture { pixels: Pixels::Rgb(rgb), ..self }
    }

    fn rotated(self, orientation: u8) -> Picture {
        let Some(orientation) = image::metadata::Orientation::from_exif(orientation).filter(|_| orientation > 1) else { return self };
        let Pixels::Rgb(p) = self.pixels else { return self };
        let mut image = DynamicImage::ImageRgb8(image::RgbImage::from_raw(self.width, self.height, p).unwrap());
        image.apply_orientation(orientation);
        Picture::from(image)
    }

    fn fit(self, width: u32, height: u32) -> Result<Picture, String> {
        let scale = (width as f64 / self.width as f64).min(height as f64 / self.height as f64);
        if scale >= 1.0 {
            return Ok(self);
        }
        let size = |v: u32| ((v as f64 * scale).round() as u32).max(1);
        let (w, h) = (size(self.width), size(self.height));
        let (kind, rgba, pixels) = match self.pixels {
            Pixels::Rgb(p) => (PixelType::U8x3, false, p),
            Pixels::Rgba(p) => (PixelType::U8x4, true, p),
        };
        let source = Image::from_vec_u8(self.width, self.height, pixels, kind).map_err(error)?;
        let mut out = Image::new(w, h, kind);
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));
        Resizer::new().resize(&source, &mut out, &options).map_err(error)?;
        let pixels = out.into_vec();
        Ok(Picture { width: w, height: h, pixels: if rgba { Pixels::Rgba(pixels) } else { Pixels::Rgb(pixels) } })
    }

    fn jpeg(&self, quality: f32) -> Result<Vec<u8>, String> {
        let Pixels::Rgb(p) = &self.pixels else { return Err("JPEG has no transparency".into()) };
        let mut c = mozjpeg::Compress::new(mozjpeg::ColorSpace::JCS_RGB);
        c.set_size(self.width as usize, self.height as usize);
        c.set_quality(quality);
        let mut c = c.start_compress(Vec::new()).map_err(error)?;
        c.write_scanlines(p).map_err(error)?;
        c.finish().map_err(error)
    }

    fn png(self) -> Result<Vec<u8>, String> {
        let Pixels::Rgba(p) = self.pixels else { return Err("expected transparency".into()) };
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, CompressionType::Level(6), PngFilter::NoFilter)
            .write_image(&p, self.width, self.height, ExtendedColorType::Rgba8)
            .map_err(error)?;
        Ok(out)
    }
}

fn svg_options(text: bool) -> &'static usvg::Options<'static> {
    use std::sync::OnceLock;
    static PLAIN: OnceLock<usvg::Options> = OnceLock::new();
    static FONTS: OnceLock<usvg::Options> = OnceLock::new();
    let options = || usvg::Options { dpi: 72.0, ..usvg::Options::default() };
    if !text {
        return PLAIN.get_or_init(options);
    }
    // Reading the system fonts takes longer than most books: only when needed.
    FONTS.get_or_init(|| {
        let mut o = options();
        o.fontdb_mut().load_system_fonts();
        for (family, generic) in [("Noto Serif", 0), ("Noto Sans", 1)] {
            if generic == 0 { o.fontdb_mut().set_serif_family(family) } else { o.fontdb_mut().set_sans_serif_family(family) }
        }
        o
    })
}

fn draw_svg(data: &[u8], max_edge: u32) -> Result<Picture, String> {
    let find = |needle: &[u8]| memchr::memmem::find(data, needle).is_some();
    let tree = usvg::Tree::from_data(data, svg_options(find(b"<text"))).map_err(error)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let edge = w.max(h);
    // MathJax draws 1000 units per em whatever size it declares; 80 px per em is sharp on a 300 ppi screen.
    let wanted = if find(b"id=\"MJX-") { (edge * 0.08).ceil() } else { edge }.min(max_edge as f32);
    let scale = (wanted / edge).min(1.0);
    let size = |v: f32| ((v * scale).round() as u32).max(1);
    let mut map = tiny_skia::Pixmap::new(size(w), size(h)).ok_or("empty SVG")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(map.width() as f32 / w, map.height() as f32 / h), &mut map.as_mut());
    let (width, height) = (map.width(), map.height());
    let mut pixels = map.take();
    for p in pixels.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8);
        }
    }
    Ok(Picture { width, height, pixels: Pixels::Rgba(pixels) })
}

fn encode(picture: Picture) -> Result<(Vec<u8>, &'static str), String> {
    let picture = picture.fit(MAX_EDGE, MAX_EDGE)?;
    if picture.transparent() {
        return Ok((picture.png()?, "image/png"));
    }
    let picture = picture.flatten();
    let mut out = picture.jpeg(85.0)?;
    for quality in [75.0, 65.0, 55.0] {
        if out.len() <= MAX_BYTES {
            break;
        }
        out = picture.jpeg(quality)?;
    }
    Ok((out, "image/jpeg"))
}

fn png_has_alpha(data: &[u8]) -> bool {
    let end = memchr::memmem::find(data, b"IDAT").unwrap_or(data.len());
    data.get(25).is_some_and(|c| matches!(c, 4 | 6)) || memchr::memmem::find(&data[..end], b"tRNS").is_some()
}

/// New bytes and type, or None when the image can go as it is.
fn prepare(r: &Resource) -> Result<Option<(Vec<u8>, &'static str)>, String> {
    let data = &r.data[..];
    if data.is_empty() {
        return Ok(None);
    }
    let declared = r.media_type.to_ascii_lowercase();
    let safe = matches!(declared.as_str(), "image/jpeg" | "image/png" | "image/gif");
    let small = |w: u32, h: u32| w.max(h) <= MAX_EDGE && data.len() <= MAX_BYTES;
    if data.starts_with(b"\xff\xd8") {
        let d = mozjpeg::Decompress::new_mem(data).map_err(error)?;
        let (w, h) = (d.width() as u32, d.height() as u32);
        if safe && small(w, h) {
            return Ok(None);
        }
        let target = (w.max(h) > MAX_EDGE).then_some((MAX_EDGE, MAX_EDGE));
        return encode(decode_jpeg(data, target)?.rotated(orientation(data))).map(Some);
    }
    let Ok(format) = image::guess_format(data) else {
        return encode(draw_svg(data, MAX_EDGE)?).map(Some);
    };
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(data), format).into_dimensions().map_err(error)?;
    if safe && small(w, h) && (format == ImageFormat::Gif || !png_has_alpha(data)) {
        return Ok(None);
    }
    let picture = Picture::from(image::load_from_memory_with_format(data, format).map_err(error)?);
    if safe && small(w, h) && picture.transparent() {
        return Ok(None);
    }
    encode(picture).map(Some)
}

fn thumbnail(cover: &[u8]) -> Result<Vec<u8>, String> {
    let picture = if cover.starts_with(b"\xff\xd8") {
        decode_jpeg(cover, Some(THUMBNAIL))?.rotated(orientation(cover))
    } else {
        Picture::from(image::load_from_memory(cover).map_err(error)?)
    };
    picture.flatten().fit(THUMBNAIL.0, THUMBNAIL.1)?.jpeg(80.0)
}

pub fn prepare_all(book: &mut Book) {
    if !book.resources.iter().any(|r| r.cover) {
        match crate::cover::draw(&book.metadata.title, &book.metadata.authors.join(" & ")).and_then(|svg| encode(draw_svg(svg.as_bytes(), MAX_EDGE)?)) {
            Ok((data, _)) => book.resources.push(Resource { id: "lyceum-cover".into(), href: "images/lyceum-cover.jpg".into(), media_type: "image/jpeg".into(), cover: true, thumbnail: false, data }),
            Err(e) => book.warnings.push(format!("could not draw a cover: {e}")),
        }
    }
    let images = book.resources.par_iter_mut().filter(|r| r.media_type.starts_with("image/"));
    let warnings: Vec<String> = images
        .filter_map(|r| match prepare(r) {
            Ok(Some((data, kind))) => {
                r.data = data;
                r.media_type = kind.into();
                None
            }
            Ok(None) => None,
            Err(e) => Some(format!("image {} could not be prepared: {e}", r.href)),
        })
        .collect();
    book.warnings.extend(warnings);
    if let Some(cover) = book.resources.iter().find(|r| r.cover) {
        match thumbnail(&cover.data) {
            Ok(data) => {
                let href = cover.href.rsplit_once('.').map_or(cover.href.as_str(), |h| h.0);
                let thumbnail = Resource { id: format!("{}-thumbnail", cover.id), href: format!("{href}-thumbnail.jpg"), media_type: "image/jpeg".into(), cover: false, thumbnail: true, data };
                book.resources.push(thumbnail);
            }
            Err(e) => book.warnings.push(format!("no cover thumbnail: {e}")),
        }
    }
}
