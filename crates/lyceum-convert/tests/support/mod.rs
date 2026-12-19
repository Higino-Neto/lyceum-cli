//! Helpers for the tests: makes small EPUBs and takes AZW3 files apart.
#![allow(dead_code)]
pub mod check;
pub mod kindle;

use lyceum_convert::book::{Resource, TocEntry};
use std::io::Write;

pub const CONTAINER: &str =
    "<container><rootfiles><rootfile full-path='OPS/book.opf'/></rootfiles></container>";

/// A ZIP archive with nothing compressed.
pub fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let start = out.len() as u32;
        let mut common = Vec::new();
        common.extend([20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0]);
        common.extend(crc32(data).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((data.len() as u32).to_le_bytes());
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(*data);
        directory.extend(b"PK\x01\x02\x14\0");
        directory.extend(&common);
        directory.extend([0; 10]);
        directory.extend(start.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.write_all(&[0, 0]).unwrap();
    out
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ byte as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 })
    })
}

/// A red square, as a PNG.
pub fn picture() -> Vec<u8> {
    const PNG: &str = "89504e470d0a1a0a0000000d494844520000000100000001080200000090\
        7753de0000000c49444154789c63f8cfc0000003010100c9fe92ef0000000049454e44ae426082";
    let hex: Vec<u8> = PNG.bytes().filter(u8::is_ascii_hexdigit).collect();
    hex.chunks(2).map(|h| u8::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap()).collect()
}

pub fn page(body: &str) -> String {
    format!(
        "<?xml version='1.0'?><html xmlns='http://www.w3.org/1999/xhtml' xmlns:epub='http://www.idpf.org/2007/ops' \
         xmlns:xlink='http://www.w3.org/1999/xlink'><head><title>Page</title>\
         <link rel='stylesheet' href='style.css'/></head><body class='main'>{body}</body></html>"
    )
}

/// A book with a bit of everything, in two chapters and a file of notes.
pub fn sample() -> Vec<u8> {
    let opf = "<package version='3.0' unique-identifier='u'><metadata xmlns:dc='http://purl.org/dc/elements/1.1/'>\
        <dc:identifier id='u'>urn:isbn:9780306406157</dc:identifier><dc:title>Coração &amp; Razão</dc:title>\
        <dc:creator id='a'>Ana Lima</dc:creator><meta refines='#a' property='file-as'>Lima, Ana</meta>\
        <dc:creator>Rui Sá</dc:creator><dc:language>pt-BR</dc:language>\
        <meta property='belongs-to-collection' id='c'>Série</meta><meta refines='#c' property='group-position'>2</meta>\
        </metadata><manifest><item id='nav' href='nav.xhtml' media-type='application/xhtml+xml' properties='nav'/>\
        <item id='1' href='text/um.xhtml' media-type='application/xhtml+xml'/>\
        <item id='2' href='text/dois%20b.xhtml' media-type='application/xhtml+xml'/>\
        <item id='n' href='text/notas.xhtml' media-type='application/xhtml+xml'/>\
        <item id='css' href='text/style.css' media-type='text/css'/>\
        <item id='pic' href='cover.png' media-type='image/png' properties='cover-image'/></manifest>\
        <spine><itemref idref='1'/><itemref idref='n' linear='no'/><itemref idref='2'/></spine></package>";
    let nav = "<html xmlns='http://www.w3.org/1999/xhtml' xmlns:epub='http://www.idpf.org/2007/ops'><body>\
        <nav epub:type='toc'><ol><li><a href='text/um.xhtml'>Um</a><ol><li><a href='text/um.xhtml#sec'>Seção</a></li></ol></li>\
        <li><span>Parte</span><ol><li><a href='text/dois%20b.xhtml#fim'>Fim</a></li></ol></li></ol></nav>\
        <nav epub:type='page-list'><ol><li><a href='text/um.xhtml'>i</a></li><li><a href='text/dois%20b.xhtml#fim'>1</a></li>\
        </ol></nav></body></html>";
    let filler = "<p>Era uma vez &lt;um&gt; &amp; “dois” — <i>três</i>.</p>".repeat(600);
    let one = page(&format!(
        "<h1>Um</h1><p id='p'>Veja a <a epub:type='noteref' href='notas.xhtml#n1'>nota</a>, o \
         <a href='dois%20b.xhtml#fim'>fim</a>, <a href='https://example.org/?a=1&amp;b=2'>a web</a> e \
         <a href='nada.xhtml'>nada</a>.</p>{filler}<h2 id='sec'>Seção</h2><img src='../cover.png' alt='capa'/>\
         <svg xmlns='http://www.w3.org/2000/svg'><image xlink:href='../cover.png'/></svg>\
         <svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'><circle id='bola' r='4'/><text>ok</text></svg>\
         <p style='font-size: 24px; position: absolute'>Grande <a href='#bola'>bola</a></p>"
    ));
    let two = page(&format!("{filler}<p id='fim'>Fim. <a href='um.xhtml#p'>Volta</a></p>"));
    let notes = page("<aside epub:type='footnote' id='n1'>Uma nota. <a href='um.xhtml#p'>↩</a></aside>");
    let css = "@import 'missing.css'; body { font-size: 16px } h1 { font-size: 32px; background: url(../cover.png) }";
    zip(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/book.opf", opf.as_bytes()),
        ("OPS/nav.xhtml", nav.as_bytes()),
        ("OPS/text/um.xhtml", one.as_bytes()),
        ("OPS/text/dois b.xhtml", two.as_bytes()),
        ("OPS/text/notas.xhtml", notes.as_bytes()),
        ("OPS/text/style.css", css.as_bytes()),
        ("OPS/cover.png", &picture()),
    ])
}

pub fn entry(title: &str, href: &str, level: usize) -> TocEntry {
    TocEntry { title: title.into(), href: href.into(), level }
}

pub fn text_of(resource: &Resource) -> &str {
    std::str::from_utf8(&resource.data).unwrap()
}
