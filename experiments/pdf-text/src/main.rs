use hayro_cmap::BfString; use hayro_interpret::{font::GlyphRun, *}; use hayro_syntax::Pdf; use kurbo::{Affine, BezPath, Point, Rect}; use rayon::prelude::*;
#[derive(Default)] struct T { s: String, miss: usize, n: usize, mc: usize, img: usize, acc: f64 }
impl Device<'_> for T {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {} fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_glyph_run(&mut self, r: &GlyphRun<'_, '_>, p: DrawProps<'_>, _: &DrawMode) { for g in r.glyphs() { self.n += 1; self.acc += (p.transform * g.transform() * Point::ZERO).x; match g.as_unicode() { Some(BfString::Char(c)) => self.s.push(c), Some(BfString::String(x)) => self.s.push_str(&x), None => self.miss += 1 } } }
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) { self.img += 1 } fn pop_clip(&mut self) {} fn pop_transparency_group(&mut self) {}
    fn begin_marked_content(&mut self, _: &[u8], _: Option<&hayro_syntax::object::Dict<'_>>) { self.mc += 1 }
}
fn main() {
    let a: Vec<String> = std::env::args().collect(); rayon::ThreadPoolBuilder::new().num_threads(a[2].parse().unwrap()).build_global().unwrap();
    let t = std::time::Instant::now(); let pdf = Pdf::new(std::fs::read(&a[1]).unwrap()).map_err(|_| "open").unwrap(); let n = pdf.pages().len();
    let idx: Vec<usize> = (0..n).collect();
    let out: Vec<T> = idx.par_chunks(16).flat_map_iter(|c| { let cache = InterpreterCache::new(); let pdf = &pdf; c.iter().map(move |&i| { let mut x = Context::new(Affine::IDENTITY, Rect::new(0., 0., 1., 1.), &cache, pdf.xref(), InterpreterSettings::default()); let mut d = T::default(); interpret_page(&pdf.pages()[i], &mut x, &mut d); d }).collect::<Vec<_>>() }).collect();
    let g: usize = out.iter().map(|d| d.n).sum(); let m: usize = out.iter().map(|d| d.miss).sum();
    eprintln!("pages {n} glyphs {g} nounicode {m} marked {} images {} ms {:.0}", out.iter().map(|d| d.mc).sum::<usize>(), out.iter().map(|d| d.img).sum::<usize>(), t.elapsed().as_secs_f64() * 1e3);
    print!("{}", out.iter().map(|d| d.s.as_str()).collect::<Vec<_>>().join("\u{c}"));
}
