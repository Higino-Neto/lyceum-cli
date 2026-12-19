//! Throwaway experiment: book <-> columnar model <-> bytes.
use crate::epub::*;
use crate::xml::{Attr, Doc, Element, Span, Tok};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

#[derive(Default)]
pub struct Columns { pub s: [Vec<u8>; 5] } // head, shapes, ops, values, text
const HEAD: usize = 0; const SHAPES: usize = 1; const OPS: usize = 2; const VALS: usize = 3; const TEXT: usize = 4;

fn num(o: &mut Vec<u8>, mut v: usize) { while v >= 64 { o.push((v & 63) as u8 | 64); v >>= 6 } o.push(v as u8) }
fn st(o: &mut Vec<u8>, s: &str) { num(o, s.len()); o.extend_from_slice(s.as_bytes()) }
struct R<'a>(&'a [u8], usize);
impl<'a> R<'a> {
    fn num(&mut self) -> usize { let (mut v, mut k) = (0, 0); loop { let b = self.0[self.1]; self.1 += 1; v |= ((b & 63) as usize) << k; if b < 64 { return v } k += 6 } }
    fn st(&mut self) -> &'a str { let n = self.num(); self.1 += n; std::str::from_utf8(&self.0[self.1 - n..self.1]).unwrap() }
    fn span(&mut self, base: usize) -> Span { let n = self.num(); let a = base + self.1; self.1 += n; Span(a as u32, (a + n) as u32) }
}
fn unique(n: &str) -> bool { matches!(n, "id" | "href" | "src" | "title" | "alt" | "aria-label" | "xlink:href" | "d") }

pub fn encode(c: &Chapter) -> Columns {
    let d = &c.doc; let mut o = Columns::default();
    let h = &mut o.s[HEAD];
    st(h, &c.id); st(h, &c.href); st(h, &c.title); num(h, c.body.start); num(h, c.body.end); num(h, d.toks.len());
    num(h, d.namespaces.len()); d.namespaces.iter().for_each(|n| st(h, n));
    let mut table: FxHashMap<Vec<u8>, usize> = FxHashMap::default(); let mut key = Vec::new();
    o.s[TEXT].reserve(d.src.len());
    for t in &d.toks {
        let mut lit = |op: usize, s: Span| { let s = d.s(s); num(&mut o.s[OPS], op); num(&mut o.s[OPS], s.len()); o.s[TEXT].extend_from_slice(s.as_bytes()) };
        match t {
            Tok::Close => num(&mut o.s[OPS], 0), Tok::Text(s) => lit(1, *s), Tok::Cdata(s) => lit(2, *s), Tok::Comment(s) => lit(3, *s),
            Tok::Pi(s) => lit(4, *s), Tok::Image(s) => lit(5, *s), Tok::Dead => num(&mut o.s[OPS], 6),
            Tok::Open(e) => {
                key.clear(); st(&mut key, d.s(e.name)); num(&mut key, e.prefix as usize); num(&mut key, e.ns as usize); num(&mut key, e.attr_count as usize);
                for a in d.attrs(e) {
                    let n = d.s(a.name); st(&mut key, n); num(&mut key, a.prefix as usize); num(&mut key, a.ns as usize);
                    if unique(n) { key.push(1); st(&mut o.s[VALS], d.s(a.value)) } else { key.push(0); st(&mut key, d.s(a.value)) }
                }
                let id = match table.get(&key) { Some(&i) => i, None => { let i = table.len(); o.s[SHAPES].extend_from_slice(&key); table.insert(key.clone(), i); i } };
                num(&mut o.s[OPS], id + 7);
            }
        }
    }
    num(&mut o.s[HEAD], table.len());
    o
}

pub fn decode(c: &Columns) -> Chapter {
    let mut h = R(&c.s[HEAD], 0);
    let (id, href, title) = (h.st().to_string(), h.st().to_string(), h.st().to_string());
    let body = h.num()..h.num(); let ntok = h.num(); let namespaces = (0..h.num()).map(|_| h.st().to_string()).collect(); let nshape = h.num();
    let (tb, vb) = (c.s[SHAPES].len(), c.s[SHAPES].len() + c.s[TEXT].len());
    let mut src = Vec::with_capacity(vb + c.s[VALS].len()); src.extend_from_slice(&c.s[SHAPES]); src.extend_from_slice(&c.s[TEXT]); src.extend_from_slice(&c.s[VALS]);
    let mut d = Doc { src: String::from_utf8(src).expect("utf8 columns"), toks: Vec::with_capacity(ntok), namespaces, ..Doc::default() };
    let mut r = R(&c.s[SHAPES], 0); let mut protos: Vec<(Element, Vec<(Attr, bool)>)> = Vec::with_capacity(nshape);
    for _ in 0..nshape {
        let name = r.span(0); let (prefix, ns, n) = (r.num() as u16, r.num() as u16, r.num() as u32);
        let at = (0..n).map(|_| { let name = r.span(0); let (prefix, ns) = (r.num() as u16, r.num() as u16); let u = r.num() == 1; (Attr { name, prefix, ns, value: if u { Span(0, 0) } else { r.span(0) } }, u) }).collect();
        protos.push((Element { name, prefix, ns, attrs: 0, attr_count: n }, at));
    }
    let (mut o, mut v, mut t) = (R(&c.s[OPS], 0), R(&c.s[VALS], 0), tb);
    for _ in 0..ntok {
        let op = o.num(); let mut lit = || { let n = o.num(); t += n; Span((t - n) as u32, t as u32) };
        d.toks.push(match op { 0 => Tok::Close, 1 => Tok::Text(lit()), 2 => Tok::Cdata(lit()), 3 => Tok::Comment(lit()), 4 => Tok::Pi(lit()), 5 => Tok::Image(lit()), 6 => Tok::Dead,
            _ => { let (e, at) = &protos[op - 7]; let start = d.attrs.len() as u32;
                for (a, u) in at { d.attrs.push(Attr { value: if *u { v.span(vb) } else { a.value }, ..*a }) }
                Tok::Open(Element { attrs: start, ..*e }) } });
    }
    Chapter { id, href, title, doc: d, body }
}

fn pack(b: &[u8], level: i32) -> Vec<u8> { if level == 0 { b.to_vec() } else { zstd::bulk::compress(b, level).unwrap() } }
fn unpack(b: &[u8], n: usize, level: i32) -> Vec<u8> { if level == 0 { b.to_vec() } else { zstd::bulk::decompress(b, n).unwrap() } }

pub fn write(b: &Book, level: i32) -> Vec<u8> {
    let ch: Vec<Vec<u8>> = b.chapters.par_iter().map(|c| { let c = encode(c); let mut o = Vec::new(); for s in &c.s { num(&mut o, s.len()); let p = pack(s, level); num(&mut o, p.len()); o.extend(p) } o }).collect();
    let mut o = Vec::new(); let m = &b.metadata;
    o.push(level as u8);
    for s in [&m.title, &m.language, &m.identifier, &m.isbn, &m.asin, &m.publisher, &m.description, &m.publish_date, &m.contributor, &m.rights] { st(&mut o, s) }
    for l in [&m.authors, &m.subjects] { num(&mut o, l.len()); l.iter().for_each(|s| st(&mut o, s)) }
    num(&mut o, b.toc.len()); for t in &b.toc { st(&mut o, &t.href); st(&mut o, &t.title); num(&mut o, t.level) }
    num(&mut o, b.pages.len()); for t in &b.pages { st(&mut o, &t.href); st(&mut o, &t.label); st(&mut o, &t.anchor) }
    let z = |r: &Resource| !matches!(r.media_type.as_str(), "image/jpeg" | "image/png" | "image/gif" | "image/webp");
    let rs: Vec<Option<Vec<u8>>> = b.resources.par_iter().map(|r| z(r).then(|| pack(&r.data, level))).collect();
    num(&mut o, b.resources.len());
    for (r, p) in b.resources.iter().zip(&rs) { let d = p.as_ref().unwrap_or(&r.data); st(&mut o, &r.id); st(&mut o, &r.href); st(&mut o, &r.media_type); o.push(r.cover as u8 | (p.is_some() as u8) << 1); num(&mut o, r.data.len()); num(&mut o, d.len()); o.extend_from_slice(d) }
    num(&mut o, ch.len()); for c in ch { num(&mut o, c.len()); o.extend(c) }
    o
}

pub fn read(data: &[u8]) -> Book {
    let mut r = R(data, 1); let level = data[0] as i32;
    let mut f = || r.st().to_string();
    let mut m = Metadata { title: f(), language: f(), identifier: f(), isbn: f(), asin: f(), publisher: f(), description: f(), publish_date: f(), contributor: f(), rights: f(), ..Default::default() };
    m.authors = (0..r.num()).map(|_| r.st().into()).collect(); m.subjects = (0..r.num()).map(|_| r.st().into()).collect();
    let toc = (0..r.num()).map(|_| TocItem { href: r.st().into(), title: r.st().into(), level: r.num() }).collect();
    let pages = (0..r.num()).map(|_| Page { href: r.st().into(), label: r.st().into(), anchor: r.st().into() }).collect();
    let raw: Vec<_> = (0..r.num()).map(|_| { let (id, href, mt, fl, n, p) = (r.st(), r.st(), r.st(), r.num(), r.num(), r.num()); r.1 += p; (id, href, mt, fl, n, &data[r.1 - p..r.1]) }).collect();
    let chs: Vec<&[u8]> = (0..r.num()).map(|_| { let n = r.num(); r.1 += n; &data[r.1 - n..r.1] }).collect();
    let resources = raw.par_iter().map(|&(id, href, mt, fl, n, d)| Resource { id: id.into(), href: href.into(), media_type: mt.into(), cover: fl & 1 != 0, thumbnail: false, data: if fl & 2 != 0 { unpack(d, n, level) } else { d.to_vec() } }).collect();
    let chapters = chs.par_iter().map(|c| { let mut r = R(c, 0); let mut k = Columns::default(); for s in &mut k.s { let n = r.num(); let p = r.num(); r.1 += p; *s = unpack(&c[r.1 - p..r.1], n, level) } decode(&k) }).collect();
    Book { metadata: m, chapters, toc, pages, resources, warnings: vec![] }
}
