//! Pictures out of a PDF: its own when they can be used as they are, or a part
//! of a page drawn anew.
use super::extract::{settings, Area};
use crate::images;
use crate::util::gate::Gate;
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    interpret_page, BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageData,
    ImageDrawProps, InterpreterCache, SoftMask,
};
use hayro::hayro_syntax::object::{Name, Object};
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, BezPath, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::{Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit};
use hayro::{render_into, RenderCache, RenderSettings};
use image::{DynamicImage, GrayImage, RgbImage, RgbaImage};

/// Longest side of a drawn picture.
const MAX_SIDE: f32 = 2600.0;

pub struct Picture {
    pub data: Vec<u8>,
    pub media_type: &'static str,
}

/// For pictures being drawn or unpacked by all threads: a page takes some 20 MB.
static GATE: Gate = Gate::new(96 << 20);

/// Draws parts of a page, `scale` pixels to a point, and gives each to `finish`.
pub fn areas<'a, T>(
    page: &'a Page<'a>,
    areas: &[Area],
    scale: f32,
    finish: impl Fn(DynamicImage) -> T,
) -> Vec<Option<T>> {
    let Some(all) = areas.iter().copied().reduce(|a, b| a.union(&b)) else { return Vec::new() };
    let all = all.grow(1.0);
    let scale = scale.min(MAX_SIDE / all.width().max(all.height()).max(1.0));
    let (width, height) = ((all.width() * scale).ceil(), (all.height() * scale).ceil());
    if !(1.0..=16000.0).contains(&width) || !(1.0..=16000.0).contains(&height) {
        return areas.iter().map(|_| None).collect();
    }
    let bytes = width as usize * height as usize * 6;
    GATE.pass(bytes, || {
        let mut context = RenderContext::new(width as u16, height as u16);
        let transform = Affine::scale(scale as f64)
            * Affine::translate((-all.x0 as f64, -all.y0 as f64))
            * page.initial_transform(true).to_kurbo();
        render_into(
            page,
            &RenderCache::new(),
            &settings(),
            &RenderSettings::default(),
            &mut context,
            transform,
        );
        context.flush();
        let mut pixmap = Pixmap::new(context.width(), context.height());
        let clear = RasterizerSettings { target_init: TargetInit::Clear(WHITE), ..Default::default() };
        context.render_with(&mut pixmap, &mut Resources::default(), clear);
        let (width, height) = (pixmap.width() as u32, pixmap.height() as u32);
        let whole = pixmap.data_as_u8_slice();
        let cut = |area: &Area| {
            let x = ((area.x0 - all.x0) * scale).max(0.0) as u32;
            let y = ((area.y0 - all.y0) * scale).max(0.0) as u32;
            let w = ((area.width() * scale).ceil() as u32).min(width.saturating_sub(x));
            let h = ((area.height() * scale).ceil() as u32).min(height.saturating_sub(y));
            if w == 0 || h == 0 {
                return None;
            }
            let mut part = Vec::with_capacity(w as usize * h as usize * 4);
            for row in y as usize..(y + h) as usize {
                let start = (row * width as usize + x as usize) * 4;
                part.extend_from_slice(whole.get(start..start + w as usize * 4)?);
            }
            RgbaImage::from_raw(w, h, part).map(DynamicImage::ImageRgba8).map(&finish)
        };
        areas.iter().map(cut).collect()
    })
}

/// The smallest file that keeps a drawing sharp or a photo good.
pub fn encode(picture: DynamicImage) -> Option<Picture> {
    let picture = match picture {
        DynamicImage::ImageLuma8(gray) => return encode_gray(gray),
        DynamicImage::ImageRgb8(rgb) => {
            let gray = rgb.pixels().all(|p| p.0[0].abs_diff(p.0[1]) < 3 && p.0[1].abs_diff(p.0[2]) < 3);
            let picture = DynamicImage::ImageRgb8(rgb);
            if gray {
                return encode_gray(picture.into_luma8());
            }
            let png = images::png(&picture).ok()?;
            return smaller(png, picture, false);
        }
        other => other,
    };
    let rgba = picture.into_rgba8();
    let clear = rgba.pixels().any(|p| p.0[3] < 255);
    let gray = !clear && rgba.pixels().all(|p| p.0[0].abs_diff(p.0[1]) < 3 && p.0[1].abs_diff(p.0[2]) < 3);
    let picture = DynamicImage::ImageRgba8(rgba);
    let picture = match (clear, gray) {
        (true, _) => picture,
        (_, true) => return encode_gray(picture.into_luma8()),
        _ => DynamicImage::ImageRgb8(picture.into_rgb8()),
    };
    let png = images::png(&picture).ok()?;
    smaller(png, picture, clear)
}

fn encode_gray(picture: GrayImage) -> Option<Picture> {
    let picture = shrink(picture);
    let png = few_grays(&picture)?;
    smaller(png, DynamicImage::ImageLuma8(picture), false)
}

fn smaller(png: Vec<u8>, picture: DynamicImage, clear: bool) -> Option<Picture> {
    let pixels = picture.width() as usize * picture.height() as usize;
    // More than that to a pixel is a photo, and even more so a scanned one.
    if !clear && png.len() > pixels / 8 && png.len() > 30_000 {
        let jpeg = images::jpeg(&picture, 86).ok()?;
        if jpeg.len() < png.len() * 2 / 3 || png.len() > pixels / 3 {
            return Some(Picture { data: jpeg, media_type: "image/jpeg" });
        }
    }
    Some(Picture { data: png, media_type: "image/png" })
}

/// Scans have more dots than any reader can show.
fn shrink(picture: GrayImage) -> GrayImage {
    const SIDE: f32 = 2400.0;
    let (width, height) = picture.dimensions();
    let by = (width.max(height) as f32 / SIDE).round() as usize;
    if by < 2 {
        return picture;
    }
    let (w, h) = (width as usize / by, height as usize / by);
    if w == 0 || h == 0 {
        return picture;
    }
    let rows = picture.as_raw().chunks_exact(width as usize);
    let rows: Vec<&[u8]> = rows.collect();
    let mut out = Vec::with_capacity(w * h);
    let mut sums = vec![0u32; w];
    for group in rows.chunks_exact(by) {
        sums.fill(0);
        for row in group {
            sums.iter_mut()
                .zip(row.chunks_exact(by))
                .for_each(|(sum, dots)| *sum += dots.iter().map(|d| *d as u32).sum::<u32>());
        }
        out.extend(sums.iter().map(|sum| (sum / (by * by) as u32) as u8));
    }
    GrayImage::from_raw(w as u32, (out.len() / w) as u32, out).unwrap_or(picture)
}

/// Black on white with soft edges needs no more than sixteen grays, and without
/// them no more than two: a fraction of the space.
fn few_grays(picture: &GrayImage) -> Option<Vec<u8>> {
    let two = picture.as_raw().iter().all(|v| matches!(v, 0 | 255));
    let (bits, depth) = if two { (1, png::BitDepth::One) } else { (4, png::BitDepth::Four) };
    let each = 8 / bits;
    let most = (1u16 << bits) - 1;
    let level = |v: u8| ((v as u16 * most + 127) / 255) as u8;
    let width = picture.width() as usize;
    let mut rows = Vec::with_capacity(width.div_ceil(each) * picture.height() as usize);
    for row in picture.as_raw().chunks_exact(width) {
        for dots in row.chunks(each) {
            let byte = dots.iter().fold(0u8, |byte, v| byte << bits | level(*v));
            rows.push(byte << (bits * (each - dots.len())));
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, picture.width(), picture.height());
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(depth);
    encoder.set_filter(png::Filter::NoFilter);
    encoder.write_header().ok()?.write_image_data(&rows).ok()?;
    Some(out)
}

/// The pictures with these positions on the page, as the file holds them.
pub fn pictures<'a>(page: &Page<'a>, wanted: &[usize]) -> Vec<Option<Picture>> {
    let mut collector = Collector { wanted, order: 0, found: wanted.iter().map(|_| None).collect() };
    let cache = InterpreterCache::new();
    let transform = page.initial_transform(true).to_kurbo();
    let mut context = Context::new(transform, Rect::new(0.0, 0.0, 1e4, 1e4), &cache, page.xref(), settings());
    interpret_page(page, &mut context, &mut collector);
    collector.found
}

struct Collector<'w> {
    wanted: &'w [usize],
    order: usize,
    found: Vec<Option<Picture>>,
}

/// A JPEG that any reader shows with the right colours can be copied.
fn copy(image: &Image) -> Option<Picture> {
    let Image::Raster(raster) = image else { return None };
    let stream = raster.stream();
    let dict = stream.dict();
    let plain = [&b"SMask"[..], b"Mask", b"Decode", b"DecodeParms"].iter().all(|k| !dict.contains_key(k));
    let filter = match dict.get::<Object>(b"Filter")? {
        Object::Name(name) => name.to_vec(),
        Object::Array(list) if list.raw_iter().count() == 1 => list.iter::<Name>().next()?.to_vec(),
        _ => return None,
    };
    if !plain || !matches!(filter.as_slice(), b"DCTDecode" | b"DCT") {
        return None;
    }
    let space = dict.get::<Object>(b"ColorSpace")?;
    let simple = match &space {
        Object::Name(name) => matches!(&**name, b"DeviceRGB" | b"DeviceGray"),
        Object::Array(array) => {
            array.iter::<Name>().next().is_some_and(|n| matches!(&*n, b"ICCBased" | b"CalRGB" | b"CalGray"))
        }
        _ => false,
    };
    let data = stream.raw_data().into_owned();
    let usual = matches!(images::jpeg_components(&data), Some(1 | 3));
    (simple && usual).then_some(Picture { data, media_type: "image/jpeg" })
}

fn decode(image: &Image) -> Option<Picture> {
    let Image::Raster(raster) = image else { return None };
    let bytes = raster.width() as usize * raster.height() as usize * 6;
    let mut out = None;
    GATE.pass(bytes, || {
        raster.with_rgba(
            |color, alpha| {
                let (w, h) = (color.width(), color.height());
                let base = match color {
                    ImageData::Rgb(d) => RgbImage::from_raw(w, h, d.data).map(DynamicImage::ImageRgb8),
                    ImageData::Luma(d) => GrayImage::from_raw(w, h, d.data).map(DynamicImage::ImageLuma8),
                };
                let Some(base) = base else { return };
                out = match alpha.filter(|a| a.width == w && a.height == h) {
                    Some(alpha) => {
                        let mut rgba = base.into_rgba8();
                        rgba.pixels_mut().zip(alpha.data).for_each(|(p, a)| p.0[3] = a);
                        encode(DynamicImage::ImageRgba8(rgba))
                    }
                    None => encode(base),
                };
            },
            Some((2400, 2400)),
        )
    });
    out
}

impl<'a> Device<'a> for Collector<'_> {
    fn draw_image(&mut self, image: Image<'a, '_>, _: ImageDrawProps<'a>) {
        if let Some(at) = self.wanted.iter().position(|&w| w == self.order) {
            self.found[at] = copy(&image).or_else(|| decode(&image));
        }
        self.order += 1;
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_glyph_run(&mut self, _: &GlyphRun<'_, 'a>, _: DrawProps<'a>, _: &DrawMode) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}
