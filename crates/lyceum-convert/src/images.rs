//! Pictures for devices that only show some kinds, up to some size.
use crate::util::media;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{imageops, DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use memchr::memmem;
use resvg::{tiny_skia, usvg};
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

/// What a device takes.
pub(crate) struct Limits {
    pub formats: &'static [&'static str],
    pub edge: u32,
    pub bytes: usize,
}

/// Finds another file of the book, for drawings that use pictures.
pub(crate) type Lookup<'a> = dyn Fn(&str) -> Option<std::borrow::Cow<'a, [u8]>> + Send + Sync + 'a;

#[derive(Debug)]
pub(crate) struct Unreadable;

/// New bytes and their type, or `None` when the picture can go as it is.
pub(crate) fn prepare(
    data: &[u8],
    media_type: &str,
    limits: &Limits,
    lookup: &Lookup,
) -> Result<Option<(Vec<u8>, &'static str)>, Unreadable> {
    if media_type == "image/svg+xml" {
        return encode(draw(data, limits.edge, lookup)?, limits).map(Some);
    }
    let format = image::guess_format(data).map_err(|_| Unreadable)?;
    let accepted = limits.formats.contains(&format.to_mime_type()) && data.len() <= limits.bytes;
    // The header tells the size; a broken rest is for the device to judge.
    let (width, height) =
        ImageReader::with_format(Cursor::new(data), format).into_dimensions().map_err(|_| Unreadable)?;
    let ink = format == ImageFormat::Jpeg && jpeg_components(data) == Some(4);
    if accepted && !ink && width.max(height) <= limits.edge {
        return Ok(None);
    }
    let picture = decode(data, format)?;
    encode(shrink(picture, limits.edge, limits.edge), limits).map(Some)
}

/// The picture made for a screen of `width` by `height` pixels, turned to
/// fit the way it is drawn, and grey for a grey screen. Keeps its kind;
/// `None` when it is right as it is, or of a kind this does not rewrite.
pub(crate) fn fit(
    data: &[u8],
    (width, height): (u32, u32),
    grey: bool,
) -> Result<Option<Vec<u8>>, Unreadable> {
    let format = image::guess_format(data).map_err(|_| Unreadable)?;
    if !matches!(format, ImageFormat::Jpeg | ImageFormat::Png) {
        return Ok(None);
    }
    let decoder =
        ImageReader::with_format(Cursor::new(data), format).into_decoder().map_err(|_| Unreadable)?;
    let (w, h) = decoder.dimensions();
    let (width, height) = if w > h { (width.max(height), width.min(height)) } else { (width, height) };
    let large = w > width || h > height;
    if !large && !grey {
        return Ok(None);
    }
    let picture = decode(data, format)?;
    let colour = grey && has_colour(&picture);
    if !large && !colour {
        return Ok(None);
    }
    let mut picture = shrink(picture, width, height);
    if colour {
        picture = if picture.color().has_alpha() {
            DynamicImage::ImageLumaA8(picture.to_luma_alpha8())
        } else {
            DynamicImage::ImageLuma8(picture.to_luma8())
        };
    }
    let out = if format == ImageFormat::Png { png(&picture)? } else { jpeg(&picture, 88)? };
    // Shrinking a small file can make it larger.
    Ok((out.len() < data.len() || large).then_some(out))
}

/// Some pixel is not a shade of grey.
fn has_colour(picture: &DynamicImage) -> bool {
    if !matches!(picture.color().channel_count(), 3 | 4) {
        return false;
    }
    let pixels = picture.to_rgb8();
    let near = |a: u8, b: u8| a.abs_diff(b) <= 6;
    pixels.pixels().any(|p| !near(p[0], p[1]) || !near(p[1], p[2]))
}

/// A small JPEG of a picture, at most as large as asked.
pub(crate) fn thumbnail(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>, Unreadable> {
    let format = image::guess_format(data).map_err(|_| Unreadable)?;
    jpeg(&shrink(decode(data, format)?, width, height), 85)
}

fn decode(data: &[u8], format: ImageFormat) -> Result<DynamicImage, Unreadable> {
    let mut decoder =
        ImageReader::with_format(Cursor::new(data), format).into_decoder().map_err(|_| Unreadable)?;
    let orientation = decoder.orientation();
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|_| Unreadable)?;
    if let Ok(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    Ok(picture)
}

/// Fits a picture in a box, never making it larger.
fn shrink(picture: DynamicImage, width: u32, height: u32) -> DynamicImage {
    if picture.width() <= width && picture.height() <= height {
        return picture;
    }
    // Averaging down to twice the size first makes the good filter cheap.
    let picture =
        if picture.width() > width * 4 { picture.thumbnail(width * 2, height * 2) } else { picture };
    picture.resize(width, height, imageops::FilterType::Lanczos3)
}

fn encode(picture: DynamicImage, limits: &Limits) -> Result<(Vec<u8>, &'static str), Unreadable> {
    if picture.color().has_alpha() {
        let pixels = picture.to_rgba8();
        if pixels.pixels().any(|p| p[3] != 255) {
            return Ok((png(&DynamicImage::ImageRgba8(pixels))?, "image/png"));
        }
    }
    let mut out = jpeg(&picture, 88)?;
    for quality in [75, 60] {
        if out.len() > limits.bytes {
            out = jpeg(&picture, quality)?;
        }
    }
    Ok((out, "image/jpeg"))
}

pub(crate) fn png(picture: &DynamicImage) -> Result<Vec<u8>, Unreadable> {
    let mut out = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
    picture.write_with_encoder(encoder).map(|()| out).map_err(|_| Unreadable)
}

/// Transparent parts become white.
pub(crate) fn jpeg(picture: &DynamicImage, quality: u8) -> Result<Vec<u8>, Unreadable> {
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, quality);
    let result = if let DynamicImage::ImageLuma8(grey) = picture {
        grey.write_with_encoder(encoder)
    } else if picture.color().has_alpha() {
        let pixels = picture.to_rgba8();
        let over = |c: u8, a: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32) + 127) / 255) as u8;
        let flat = image::RgbImage::from_fn(pixels.width(), pixels.height(), |x, y| {
            let [r, g, b, a] = pixels.get_pixel(x, y).0;
            image::Rgb([over(r, a), over(g, a), over(b, a)])
        });
        flat.write_with_encoder(encoder)
    } else {
        picture.to_rgb8().write_with_encoder(encoder)
    };
    result.map(|()| out).map_err(|_| Unreadable)
}

/// Number of colour components, from the frame header: 4 means printing inks,
/// which devices show in wrong colours or not at all.
pub(crate) fn jpeg_components(data: &[u8]) -> Option<u8> {
    let mut at = 2;
    loop {
        let marker = *data.get(at + 1).filter(|_| data[at] == 0xff)?;
        match marker {
            0xff => at += 1,
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => return data.get(at + 9).copied(),
            0xd9 | 0xda => return None,
            _ => at += 2 + u16::from_be_bytes([*data.get(at + 2)?, *data.get(at + 3)?]) as usize,
        }
    }
}

/// Fonts of the machine, read only when a drawing has text.
pub(crate) fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let load = || {
        #[allow(unused_mut)]
        let mut fonts = usvg::fontdb::Database::new();
        #[cfg(feature = "system-fonts")]
        fonts.load_system_fonts();
        Arc::new(fonts)
    };
    FONTS.get_or_init(load).clone()
}

/// Width and height in pixels, as shown.
pub(crate) fn dimensions(data: &[u8], media_type: &str) -> Option<(f32, f32)> {
    if media_type == "image/svg+xml" {
        let tree = vector(data, &|_| None, None).ok()?;
        return Some((tree.size().width(), tree.size().height()));
    }
    let format = image::guess_format(data).ok()?;
    let mut decoder = ImageReader::with_format(Cursor::new(data), format).into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let turned = decoder.orientation().is_ok_and(|o| o.to_exif() > 4);
    let (width, height) = (width as f32, height as f32);
    Some(if turned { (height, width) } else { (width, height) })
}

/// A cover for a book that has none: title, author and series in the
/// library's own serif, on one of a few sober colours chosen by the title.
pub(crate) fn draw_cover(metadata: &crate::book::Metadata) -> Option<Vec<u8>> {
    const PALETTES: [(&str, &str, &str); 5] = [
        ("#1f2a44", "#f4ecd8", "#c9a227"),
        ("#5a1f2b", "#f6efe2", "#d8b26e"),
        ("#23402f", "#f2eddc", "#c8b273"),
        ("#2b2b2e", "#f1ece2", "#b9965b"),
        ("#3b2f4a", "#f3ede0", "#cdb06a"),
    ];
    let (width, height) = (1200.0f32, 1800.0f32);
    let title = if metadata.title.trim().is_empty() { "Untitled" } else { metadata.title.trim() };
    let authors: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    let hash = title.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    let (background, ink, accent) = PALETTES[hash as usize % PALETTES.len()];
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");

    // The largest size at which the title takes at most four lines.
    let wrap = |text: &str, size: f32| -> Vec<String> {
        let room = ((width - 260.0) / (size * 0.52)) as usize;
        let mut lines: Vec<String> = Vec::new();
        for word in text.split_whitespace() {
            match lines.last_mut() {
                Some(line) if line.chars().count() + 1 + word.chars().count() <= room => {
                    line.push(' ');
                    line.push_str(word);
                }
                _ => lines.push(word.to_owned()),
            }
        }
        lines
    };
    let (size, lines) = [124.0, 104.0, 88.0, 74.0, 62.0, 52.0]
        .iter()
        .map(|&size| (size, wrap(title, size)))
        .find(|(size, lines)| {
            let room = ((width - 260.0) / (size * 0.52)) as usize;
            lines.len() <= 4 && lines.iter().all(|l| l.chars().count() <= room)
        })
        .unwrap_or_else(|| (52.0, wrap(title, 52.0).into_iter().take(6).collect()));
    let leading = size * 1.18;
    let block = leading * lines.len() as f32;
    let top = height * 0.42 - block / 2.0 + size * 0.8;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\
         <rect width=\"{width}\" height=\"{height}\" fill=\"{background}\"/>\
         <rect x=\"60\" y=\"60\" width=\"{}\" height=\"{}\" fill=\"none\" stroke=\"{accent}\" stroke-width=\"3\"/>\
         <g font-family=\"Libertinus Serif\" text-anchor=\"middle\" fill=\"{ink}\">",
        width - 120.0,
        height - 120.0
    );
    if let Some(series) = &metadata.series {
        let mut name = series.name.clone();
        if let Some(position) = &series.position {
            name = format!("{name} · {position}");
        }
        svg.push_str(&format!(
            "<text x=\"{}\" y=\"230\" font-size=\"40\" letter-spacing=\"4\" fill=\"{accent}\">{}</text>",
            width / 2.0,
            escape(&name.to_uppercase())
        ));
    }
    for (i, line) in lines.iter().enumerate() {
        svg.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" font-size=\"{size}\" font-weight=\"bold\">{}</text>",
            width / 2.0,
            top + leading * i as f32,
            escape(line)
        ));
    }
    let rule = top + block - size * 0.4 + 40.0;
    svg.push_str(&format!(
        "<line x1=\"{}\" x2=\"{}\" y1=\"{rule}\" y2=\"{rule}\" stroke=\"{accent}\" stroke-width=\"4\"/>",
        width / 2.0 - 120.0,
        width / 2.0 + 120.0
    ));
    let byline = authors.join(" · ");
    if !byline.is_empty() {
        let author_size = if byline.chars().count() > 34 { 42.0 } else { 56.0 };
        svg.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" font-size=\"{author_size}\" font-style=\"italic\">{}</text>",
            width / 2.0,
            rule + 110.0,
            escape(&byline)
        ));
    }
    svg.push_str("</g></svg>");

    let mut fonts = usvg::fontdb::Database::new();
    for data in crate::layout::fonts::bundled_serif() {
        fonts.load_font_data(data.to_vec());
    }
    let options = usvg::Options { fontdb: Arc::new(fonts), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(&svg, &options).ok()?;
    let mut map = tiny_skia::Pixmap::new(width as u32, height as u32)?;
    resvg::render(&tree, tiny_skia::Transform::identity(), &mut map.as_mut());
    let pixels = map.pixels().iter().flat_map(|p| {
        let p = p.demultiply();
        [p.red(), p.green(), p.blue()]
    });
    let picture = image::RgbImage::from_raw(map.width(), map.height(), pixels.collect())?;
    jpeg(&DynamicImage::ImageRgb8(picture), 90).ok()
}

/// Whether the file says its picture must be turned before it is shown.
pub(crate) fn is_turned(data: &[u8]) -> bool {
    let Ok(format) = image::guess_format(data) else { return false };
    let decoder = ImageReader::with_format(Cursor::new(data), format).into_decoder();
    decoder.is_ok_and(|mut d| d.orientation().is_ok_and(|o| o.to_exif() > 1))
}

/// Reads a picture of any kind as pixels.
pub(crate) fn open(data: &[u8]) -> Result<DynamicImage, Unreadable> {
    decode(data, image::guess_format(data).map_err(|_| Unreadable)?)
}

/// Reads an SVG without opening any file for it. `rules` go over its own colours.
pub(crate) fn vector(data: &[u8], lookup: &Lookup, rules: Option<String>) -> Result<usvg::Tree, Unreadable> {
    let holds = |needle: &[u8]| memmem::find(data, needle).is_some();
    let mut options = usvg::Options { dpi: 96.0, style_sheet: rules, ..usvg::Options::default() };
    if holds(b"<text") {
        options.fontdb = fonts();
    }
    // The default opens files from disk: a book must not.
    options.image_href_resolver.resolve_string = Box::new(|href, _| {
        let data = Arc::new(lookup(href)?.to_vec());
        Some(match media::sniff(&data)? {
            "image/jpeg" => usvg::ImageKind::JPEG(data),
            "image/png" => usvg::ImageKind::PNG(data),
            "image/gif" => usvg::ImageKind::GIF(data),
            "image/webp" => usvg::ImageKind::WEBP(data),
            _ => return None,
        })
    });
    usvg::Tree::from_data(data, &options).map_err(|_| Unreadable)
}

fn draw(data: &[u8], max_edge: u32, lookup: &Lookup) -> Result<DynamicImage, Unreadable> {
    let holds = |needle: &[u8]| memmem::find(data, needle).is_some();
    let tree = vector(data, lookup, None)?;
    let (width, height) = (tree.size().width(), tree.size().height());
    let edge = width.max(height);
    // MathJax draws 1000 units per em, whatever size it declares; 80 pixels
    // per em are sharp on any reader.
    let wanted = if holds(b"id=\"MJX-") { (edge * 0.08).ceil() } else { edge }.min(max_edge as f32);
    let scale = (wanted / edge).min(1.0);
    let pixels = |length: f32| ((length * scale).round() as u32).max(1);
    let mut map = tiny_skia::Pixmap::new(pixels(width), pixels(height)).ok_or(Unreadable)?;
    let fit = tiny_skia::Transform::from_scale(map.width() as f32 / width, map.height() as f32 / height);
    resvg::render(&tree, fit, &mut map.as_mut());
    let (width, height) = (map.width(), map.height());
    let pixels = map.pixels().iter().flat_map(|p| {
        let p = p.demultiply();
        [p.red(), p.green(), p.blue(), p.alpha()]
    });
    RgbaImage::from_raw(width, height, pixels.collect()).map(DynamicImage::ImageRgba8).ok_or(Unreadable)
}

/// A PNG of few colours for old devices, made smaller until it takes no
/// more than `bytes`.
#[cfg(feature = "old-formats")]
pub(crate) fn palette_png(data: &[u8], edge: u32, bytes: usize) -> Result<Vec<u8>, Unreadable> {
    let format = image::guess_format(data).map_err(|_| Unreadable)?;
    if format == ImageFormat::Png && data.len() <= bytes {
        let size = dimensions(data, "image/png").ok_or(Unreadable)?;
        if size.0.max(size.1) <= edge as f32 {
            return Ok(data.to_vec());
        }
    }
    let mut picture = shrink(decode(data, format)?, edge, edge);
    loop {
        let mut pixels = picture.to_rgba8();
        // What is transparent shows the white of the page.
        for pixel in pixels.pixels_mut() {
            let a = u32::from(pixel[3]);
            for n in 0..3 {
                pixel[n] = ((u32::from(pixel[n]) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            pixel[3] = 255;
        }
        let colors = color_quant::NeuQuant::new(10, 256, pixels.as_raw());
        let indexes: Vec<u8> = pixels.pixels().map(|p| colors.index_of(&p.0) as u8).collect();
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, pixels.width(), pixels.height());
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(colors.color_map_rgb());
        encoder.set_compression(png::Compression::High);
        let written = encoder.write_header().and_then(|mut w| w.write_image_data(&indexes));
        written.map_err(|_| Unreadable)?;
        if out.len() <= bytes || pixels.width().max(pixels.height()) < 32 {
            return Ok(out);
        }
        let (width, height) = (picture.width() * 4 / 5, picture.height() * 4 / 5);
        picture = shrink(picture, width.max(1), height.max(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits { formats: &["image/png"], edge: 100, bytes: 10_000 };

    fn png(width: u32, height: u32) -> Vec<u8> {
        encode(DynamicImage::new_rgba8(width, height), &LIMITS).ok().unwrap().0
    }

    fn prepared(data: &[u8], kind: &str) -> Option<(Vec<u8>, &'static str)> {
        prepare(data, kind, &LIMITS, &|_| None).ok().unwrap()
    }

    #[test]
    fn touches_only_what_it_must() {
        assert!(prepared(&png(100, 10), "image/png").is_none());
        let (small, kind) = prepared(&png(400, 200), "image/png").unwrap();
        let small = image::load_from_memory(&small).unwrap();
        assert_eq!((kind, small.width(), small.height()), ("image/png", 100, 50));
        assert!(prepare(b"not a picture", "image/png", &LIMITS, &|_| None).is_err());
    }

    #[test]
    fn draws_svg_without_opening_files() {
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'><rect width='20' height='10' fill='red'/>\
                   <image href='/etc/hostname' width='5' height='5'/></svg>";
        let (data, kind) = prepared(svg.as_bytes(), "image/svg+xml").unwrap();
        assert_eq!((kind, image::load_from_memory(&data).unwrap().width()), ("image/jpeg", 20));
    }

    #[test]
    fn reads_jpeg_headers_safely() {
        let data = jpeg(&DynamicImage::new_rgb8(8, 8), 80).ok().unwrap();
        assert_eq!(jpeg_components(&data), Some(3));
        for end in 0..data.len().min(200) {
            jpeg_components(&data[..end]);
        }
    }
}
