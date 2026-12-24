//! What a person would notice: text, links, contents, pictures, metadata.
mod support;

use lyceum_convert::book::{Node, Series};
use lyceum_convert::{convert, convert_from, read, write, Error, Format, Options, Warning};
use support::{check, entry, kindle, page, sample, text_of, zip, CONTAINER};

#[test]
fn reads_an_epub() {
    let (book, warnings) = read(&sample()).unwrap();
    let m = &book.metadata;
    assert_eq!((m.title.as_str(), m.language()), ("Coração & Razão", "pt-BR"));
    assert_eq!(m.authors().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Ana Lima", "Rui Sá"]);
    assert_eq!(m.identifier("isbn"), Some("9780306406157"));
    assert_eq!(m.series, Some(Series { name: "Série".into(), position: Some("2".into()) }));
    assert_eq!(book.cover.as_deref(), Some("OPS/cover.png"));
    let fim = "/OPS/text/dois b.xhtml#fim";
    let toc = [
        entry("Um", "/OPS/text/um.xhtml", 1),
        entry("Seção", "/OPS/text/um.xhtml#sec", 2),
        entry("Parte", fim, 1),
        entry("Fim", fim, 2),
    ];
    assert_eq!(book.toc, toc);
    assert_eq!(book.pages.iter().map(|p| p.label.as_str()).collect::<Vec<_>>(), ["i", "1"]);
    assert_eq!(book.chapters.iter().map(|c| c.auxiliary).collect::<Vec<_>>(), [false, true, false]);
    assert!(warnings.contains(&Warning::BrokenLinks { count: 1 }));
    let sheet = text_of(book.resources.iter().find(|r| r.is_stylesheet()).unwrap());
    assert!(!sheet.contains("missing.css") && sheet.contains("url(\"../cover.png\")"), "{sheet}");
}

#[test]
fn epub_to_epub_keeps_the_book() {
    let first = convert(&sample(), Format::Epub, &Options::default()).unwrap();
    let (before, _) = read(&sample()).unwrap();
    let (after, warnings) = read(&first.data).unwrap();
    assert_eq!(warnings, []);
    assert_eq!(before.metadata, after.metadata);
    assert_eq!((&before.toc, &before.pages, &before.cover), (&after.toc, &after.pages, &after.cover));
    // A second pass has nothing left to change.
    let second = write(&after, Format::Epub, &Options::default()).unwrap();
    assert!(first.data == second.data);
}

#[test]
fn epub_to_azw3_keeps_the_book() {
    let data = sample();
    let (book, _) = read(&data).unwrap();
    let result = convert(&data, Format::Azw3, &Options::default()).unwrap();
    let kindle = kindle::read(&result.data);
    check::kindle_matches(&book, &kindle);

    assert_eq!(kindle.fact(503), ["Coração & Razão"]);
    assert_eq!(kindle.fact(100), ["Ana Lima", "Rui Sá"]);
    assert_eq!(kindle.fact(104), ["9780306406157"]);
    assert!(kindle.resource(1).starts_with(b"\x89PNG"));
    assert_eq!(kindle.flows.len(), 2);
    let css = &kindle.flows[0];
    assert!(
        css.contains("h1 { font-size: 2em; background: url(\"kindle:embed:0001?mime=image/png\"); }"),
        "{css}"
    );
    assert!(!css.contains("body"), "{css}");
    let html = &kindle.chapters[0].html;
    assert!(html.contains("<body class=\"main\" aid=\"0\">"));
    assert!(html.contains("<p style=\"font-size: 1.5em\""));
    assert_eq!(result.sidecars[0].0, "apnx");
    assert!(result.sidecars[0].1.windows(17).any(|w| w == b"(1,r,1),(2,a,1)\"}"));
}

#[test]
fn accents_at_the_ends_of_records_move_nothing() {
    let (mut book, _) = read(&sample()).unwrap();
    let long = "Coração é razão, não ilusão. ".repeat(3000);
    let mut whole = page(&format!("<p>{long}</p>"));
    whole.push('\n');
    book.chapters[0] = read(&zip(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/book.opf", br#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>A</dc:title></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/></spine></package>"#),
        ("OPS/a.xhtml", whole.as_bytes()),
    ]))
    .unwrap()
    .0
    .chapters
    .remove(0);
    // Reading it checks that every record is whole.
    let azw3 = write(&book, Format::Azw3, &Options::default()).unwrap();
    let text = String::from_utf8(kindle::read(&azw3.data).text).unwrap();
    assert!(text.contains(long.trim_end()));
}

#[test]
fn azw3_reads_back_as_the_book() {
    let (before, _) = read(&sample()).unwrap();
    let azw3 = convert(&sample(), Format::Azw3, &Options::default()).unwrap().data;
    assert_eq!(Format::detect(&azw3), Some(Format::Azw3));
    let (after, _) = read(&azw3).unwrap();
    assert_eq!(after.metadata.title, before.metadata.title);
    assert_eq!(after.metadata.authors().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Ana Lima", "Rui Sá"]);
    assert_eq!(after.metadata.identifier("isbn"), Some("9780306406157"));
    let titles =
        |b: &lyceum_convert::book::Book| b.toc.iter().map(|e| (e.title.clone(), e.level)).collect::<Vec<_>>();
    assert_eq!(titles(&after), titles(&before));
    assert!(after.cover.is_some());
    assert_eq!(letters(&after).matches("Eraumavezumdoistrês").count(), 1200);
    // Every entry of the contents leads somewhere, and it reads back as a valid EPUB.
    let epub = write(&after, Format::Epub, &Options::default()).unwrap();
    let (again, warnings) = read(&epub.data).unwrap();
    assert!(!warnings.iter().any(|w| matches!(w, Warning::BrokenLinks { .. })), "{warnings:?}");
    assert_eq!(titles(&again), titles(&before));
}

#[test]
fn text_and_web_outputs_read_back() {
    let (before, _) = read(&sample()).unwrap();
    let titles = |b: &lyceum_convert::book::Book| b.toc.iter().map(|e| e.title.clone()).collect::<Vec<_>>();
    for format in
        [Format::Html, Format::Htmlz, Format::Markdown, Format::Txt, Format::Fb2, Format::Fbz, Format::Docx]
    {
        let data = convert(&sample(), format, &Options::default()).unwrap().data;
        let (after, _) = lyceum_convert::read_as(&data, Some(format)).unwrap();
        assert_eq!(letters(&after).matches("Eraumavezumdoistrês").count(), 1200, "{format}");
        if format != Format::Txt {
            assert_eq!(after.metadata.title, before.metadata.title, "{format}");
        }
        // A web page carries the contents; Markdown only its titles.
        match format {
            Format::Html | Format::Htmlz => assert_eq!(titles(&after), titles(&before), "{format}"),
            Format::Markdown | Format::Fb2 | Format::Fbz | Format::Docx => {
                assert_eq!(titles(&after), ["Um", "Seção"], "{format}")
            }
            _ => {}
        }
        if matches!(
            format,
            Format::Html | Format::Htmlz | Format::Markdown | Format::Fb2 | Format::Fbz | Format::Docx
        ) {
            assert!(after.resources.iter().any(|r| r.media_type == "image/png"), "{format}");
        }
    }
}

#[test]
fn contents_follow_the_titles_chosen() {
    let body = "<p class='c'>Um</p><p>Texto um.</p><p class='c'>Dois</p><p>Texto dois.</p>";
    let mut options = Options::default();
    options.set("toc-1", "p.c").unwrap();
    options.set("break-before", "p.c").unwrap();
    let out = convert(&rough(body), Format::Epub, &options).unwrap();
    let (book, _) = read(&out.data).unwrap();
    let titles: Vec<&str> = book.toc.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["Um", "Dois"]);
    assert_ne!(book.toc[0].href.split('#').next(), book.toc[1].href.split('#').next());
}

#[test]
fn kindle_books_show_formulas_as_pictures() {
    let body = "<p>A square <math><msup><mi>x</mi><mn>2</mn></msup></math> and</p>\
                <math display='block'><mfrac><mn>1</mn><mi>n</mi></mfrac></math>";
    let out = convert(&rough(body), Format::Azw3, &Options::default()).unwrap();
    assert!(!out.warnings.iter().any(|w| w.to_string().contains("formula")), "{:?}", out.warnings);
    let (book, _) = read(&out.data).unwrap();
    let is_formula = |c: &lyceum_convert::book::Chapter| {
        let doc = &c.document;
        doc.descendants(0).filter(|(_, e)| doc.attribute(e, "class") == Some("formula")).count()
    };
    let formulas: usize = book.chapters.iter().map(is_formula).sum();
    assert_eq!(formulas, 2);
}

#[test]
fn polish_takes_out_files_nothing_uses() {
    let opf = "<package><metadata/><manifest><item id='a' href='a.html' media-type='text/html'/>\
               <item id='s' href='s.css' media-type='text/css'/><item id='u' href='unused.css' media-type='text/css'/>\
               </manifest><spine><itemref idref='a'/></spine></package>";
    let book = zip(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/book.opf", opf.as_bytes()),
        (
            "OPS/a.html",
            b"<html><head><link rel='stylesheet' href='s.css'/></head><body><p>Hi</p></body></html>",
        ),
        ("OPS/s.css", b"p { color: red }"),
        ("OPS/unused.css", b"p { color: blue }"),
    ]);
    let options = Options { polish: true, no_drawn_cover: true, ..Options::default() };
    let out = convert(&book, Format::Epub, &options).unwrap();
    let (book, _) = read(&out.data).unwrap();
    let paths: Vec<&str> = book.resources.iter().map(|r| r.path.as_str()).collect();
    assert!(paths.iter().any(|p| p.ends_with("s.css")), "{paths:?}");
    assert!(!paths.iter().any(|p| p.ends_with("unused.css")), "{paths:?}");
}

#[test]
fn hostile_nesting_neither_panics_nor_crawls() {
    let lists =
        format!("<html><body><ul>{}y{}</ul></body></html>", "<li><ul>".repeat(600), "</ul></li>".repeat(600));
    let quotes = format!("# T\n\n{} x\n{}y\n", ">".repeat(50_000), "- ".repeat(20_000));
    let started = std::time::Instant::now();
    for to in [Format::Pdf, Format::Epub, Format::Azw3, Format::Docx] {
        convert_from(lists.as_bytes(), Some(Format::Html), to, &Options::default()).unwrap();
        convert_from(quotes.as_bytes(), Some(Format::Markdown), to, &Options::default()).unwrap();
    }
    assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
}

#[test]
fn reads_what_is_left_of_an_epub_cut_short() {
    let page =
        |t: &str| format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>{t}</p></body></html>");
    let (one, two) = (page("The first chapter survives."), page("So does the second."));
    let container = br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
    let whole = zip(&[
        ("META-INF/container.xml", container),
        ("one.xhtml", one.as_bytes()),
        ("two.xhtml", two.as_bytes()),
        ("content.opf", b"<package/>"),
    ]);
    // A download cut in the package document, before the directory at the end.
    let cut = &whole[..memchr::memmem::rfind(&whole, b"PK\x03\x04").unwrap() + 20];
    let (book, _) = read(cut).unwrap();
    let all: String = book.chapters.iter().map(|c| c.document.text_content(0)).collect();
    assert!(all.contains("first chapter") && all.contains("second"), "{all}");
}

#[test]
fn reads_text_handed_out_in_a_zip() {
    let text = "Chapter 1\n\nIt was a dark and stormy night, and the rain fell in torrents.\n";
    let archive = zip(&[("book/wagahai.txt", text.as_bytes()), ("readme.txt", b"x")]);
    assert_eq!(Format::detect(&archive), Some(Format::Txt));
    let (book, _) = read(&archive).unwrap();
    let all: String = book.chapters.iter().map(|c| c.document.text_content(0)).collect();
    assert!(all.contains("stormy night"), "{all}");
}

#[test]
fn draws_a_cover_when_there_is_none() {
    let bare = rough("<h1>Um</h1><p>Texto.</p>");
    let (book, _) = read(&convert(&bare, Format::Epub, &Options::default()).unwrap().data).unwrap();
    let cover = book.cover.as_deref().expect("a drawn cover");
    assert!(book.resources.iter().any(|r| r.path == cover && r.media_type == "image/jpeg"));
    let mut plain = Options::default();
    plain.set("draw-cover", "no").unwrap();
    let (book, _) = read(&convert(&bare, Format::Epub, &plain).unwrap().data).unwrap();
    assert!(book.cover.is_none());
}

#[test]
fn says_where_the_text_starts() {
    let data = convert(&sample(), Format::Epub, &Options::default()).unwrap().data;
    let (book, _) = read(&data).unwrap();
    let start = book.start.expect("a start");
    assert!(start.starts_with("/OPS/text/um.xhtml"), "{start}");
}

#[test]
fn word_keeps_notes_as_footnotes() {
    let data = convert(&sample(), Format::Docx, &Options::default()).unwrap().data;
    let (book, _) = lyceum_convert::read_as(&data, Some(Format::Docx)).unwrap();
    let text = |c: &lyceum_convert::book::Chapter| c.document.text_content(c.document.body());
    let notes: Vec<String> = book.chapters.iter().filter(|c| c.auxiliary).map(text).collect();
    assert_eq!(notes.len(), 1, "one file of notes");
    assert!(notes[0].contains("Uma nota."), "{notes:?}");
    assert!(!notes[0].contains('↩'), "the way back is left out");
    let main: String = book.chapters.iter().filter(|c| !c.auxiliary).map(text).collect();
    assert!(!main.contains("Uma nota."), "the note is not also in the text");
}

#[test]
fn the_same_input_gives_the_same_bytes() {
    for format in [Format::Epub, Format::Azw3, Format::Pdf] {
        let one = convert(&sample(), format, &Options::default()).unwrap();
        let two = convert(&sample(), format, &Options::default()).unwrap();
        assert!(one.data == two.data && one.sidecars == two.sidecars);
    }
}

/// A book with one chapter and no manners.
fn rough(body: &str) -> Vec<u8> {
    let opf = "<package><metadata/><manifest><item id='a' href='a.html' media-type='text/html'/></manifest>\
               <spine><itemref idref='a'/></spine></package>";
    zip(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("OPS/book.opf", opf.as_bytes()),
        ("OPS/a.html", body.as_bytes()),
    ])
}

#[test]
fn rough_books_convert_too() {
    let bodies = [
        page(""),
        page("<p>a"),
        "just text & <b>more".to_owned(),
        page("<h1 id='x y'>Title</h1><a href='#x%20y'>up</a><img src='http://example.org/a.png' alt='gone'/>"),
        page(&format!("<p>{}</p>", "word ".repeat(10_000))),
        page(&format!("<p title='{}'>x</p>", "long ".repeat(4000))),
        page(&"<div><p>deep".repeat(700)),
        page("<p id='a'/><p id='a'>twice</p><svg xmlns='http://www.w3.org/2000/svg'/><video src='a.mp4'>no</video>"),
    ];
    for body in bodies {
        let data = rough(&body);
        let (book, _) = read(&data).unwrap();
        let epub = write(&book, Format::Epub, &Options::default()).unwrap();
        read(&epub.data).unwrap();
        let azw3 = write(&book, Format::Azw3, &Options::default()).unwrap();
        kindle::read(&azw3.data);
        let pdf = write(&book, Format::Pdf, &Options::default()).unwrap();
        let blank = letters(&book).is_empty();
        assert!(read(&pdf.data).is_ok() || blank);
        if !body.contains("http://example.org") {
            check::kindle_matches(&book, &kindle::read(&azw3.data));
        }
    }
}

#[test]
fn says_what_is_wrong() {
    let read = |data: &[u8]| read(data).err().unwrap();
    assert_eq!(read(b"\x00\x01\x02\x03hello\x00"), Error::UnknownFormat);
    assert_eq!(read(&zip(&[("a.bin", b"hello")])), Error::UnknownFormat);
    // Cut before any page: nothing left to salvage.
    assert!(matches!(read(&sample()[..120]), Error::Damaged(_)));
    let mut azw3 = convert(&sample(), Format::Azw3, &Options::default()).unwrap().data;
    let first = u32::from_be_bytes(azw3[78..82].try_into().unwrap()) as usize;
    azw3[first + 13] = 2;
    assert_eq!(read(&azw3), Error::Protected);
    let locked = "<encryption><EncryptedData><EncryptionMethod Algorithm='aes'/><CipherData><CipherReference URI='OPS/a.html'/>\
                  </CipherData></EncryptedData></encryption>";
    let data = zip(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("META-INF/encryption.xml", locked.as_bytes()),
        ("OPS/a.html", b"?"),
    ]);
    assert_eq!(read(&data), Error::Protected);
}

const PROSE: &str = "<h1>Primeiro capítulo</h1>\
    <p>O vento levou as folhas secas pela rua vazia, e ninguém, nem mesmo o velho guarda da esquina, \
    parou para olhar o espetáculo que a tarde oferecia de graça a quem quisesse.</p>\
    <p>Depois choveu. A água desceu pelas calhas, encheu os vasos esquecidos no quintal e deixou no ar \
    aquele cheiro de terra molhada que todos conhecem, mas que poucos sabem descrever com palavras.</p>\
    <p>— E agora? — perguntou a menina.</p>\
    <ul><li>Esperar a chuva passar</li><li>Sair assim mesmo</li></ul>\
    <table border='1'><tr><th>Dia</th><th>Chuva</th></tr><tr><td>Segunda</td><td>12 mm</td></tr></table>\
    <h2>Outra parte</h2><p>Veja o <a href='https://example.org/'>sítio</a> e volte.</p>";

/// Letters and digits only: line ends, hyphens and bullets do not count.
fn letters(book: &lyceum_convert::book::Book) -> String {
    let text: String = book.chapters.iter().map(|c| c.document.text_content(0)).collect();
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

#[test]
fn epub_to_pdf_and_back_keeps_the_book() {
    let (before, _) = read(&sample()).unwrap();
    let pdf = convert(&sample(), Format::Pdf, &Options::default()).unwrap();
    assert!(pdf.data.starts_with(b"%PDF-"));
    let (after, _) = read(&pdf.data).unwrap();
    assert_eq!(after.metadata.title, before.metadata.title);
    assert_eq!(after.metadata.language(), "pt-BR");
    assert_eq!(after.metadata.authors().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Ana Lima", "Rui Sá"]);
    let titles = |b: &lyceum_convert::book::Book| b.toc.iter().map(|e| e.title.clone()).collect::<Vec<_>>();
    assert_eq!(titles(&after), titles(&before));
    let count = |b, word| letters(b).matches(word).count();
    assert_eq!(count(&after, "Eraumavezumdoistrês"), 1200);
    for word in ["Vejaanotaofimawebenada", "Umanota", "FimVolta"] {
        assert_eq!(count(&after, word), 1, "{word}");
    }
}

#[test]
fn paragraphs_survive_a_pdf() {
    let data = rough(&page(PROSE));
    let (before, _) = read(&data).unwrap();
    let pdf = convert(&data, Format::Pdf, &Options::default()).unwrap();
    let (after, _) = read(&pdf.data).unwrap();
    assert_eq!(letters(&after), letters(&before));
    let count = |book: &lyceum_convert::book::Book, name: &str| -> usize {
        let documents = book.chapters.iter().map(|c| &c.document);
        documents
            .map(|d| d.nodes().iter().filter(|n| matches!(n, Node::Open(e) if d.name(e) == name)).count())
            .sum()
    };
    for name in ["h1", "h2", "li", "td", "a"] {
        assert_eq!(count(&after, name), count(&before, name), "{name}");
    }
    let has = |words: &str| {
        let documents = after.chapters.iter().map(|c| &c.document);
        documents.flat_map(|d| d.nodes().iter().enumerate().map(move |n| (d, n))).any(|(d, (i, n))| {
            matches!(n, Node::Open(e) if d.name(e) == "p") && d.text_content(i).trim() == words
        })
    };
    assert!(has("— E agora? — perguntou a menina."));
}

#[test]
fn formulas_are_drawn() {
    let math = "<p>a</p><math xmlns='http://www.w3.org/1998/Math/MathML' display='block'><mfrac><msqrt><mn>7351</mn></msqrt>\
                <mrow><mo>(</mo><mtable><mtr><mtd><mn>1</mn></mtd></mtr><mtr><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn>\
                </mtd></mtr></mtable><mo>)</mo></mrow></mfrac></math><p>b</p>";
    let deep = format!(
        "<math xmlns='http://www.w3.org/1998/Math/MathML'>{}<mn>1</mn>{}</math>",
        "<msqrt>".repeat(400),
        "</msqrt>".repeat(400)
    );
    let with = convert(&rough(&page(math)), Format::Pdf, &Options::default()).unwrap();
    assert!(!with
        .warnings
        .iter()
        .any(|w| matches!(w, Warning::Unsupported { .. } | Warning::Removed { .. })));
    convert(&rough(&page(&deep)), Format::Pdf, &Options::default()).unwrap();
}

#[test]
fn pages_have_the_size_asked_for() {
    let mut options = Options::default();
    options.paper.width = 300.0;
    options.paper.height = 400.0;
    options.paper.margins = [f32::NAN, -5.0, 1e9, 20.0];
    let pdf = convert(&rough(&page(PROSE)), Format::Pdf, &options).unwrap().data;
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.contains("/MediaBox[0 0 300 400]"));
}

#[test]
fn text_hidden_behind_a_picture_is_reported() {
    let body = "<img src='a.png' alt=''/><p style='position:absolute;width:1px;height:1px;clip:rect(0 0 0 0)'>oculto</p>";
    let result = convert(&rough(&page(body)), Format::Pdf, &Options::default()).unwrap();
    assert!(result.warnings.contains(&Warning::Removed { what: "hidden letters".into(), count: 6 }));
}

/// Whatever the bytes, the answer is a book or an error.
#[test]
fn damaged_epubs_never_panic() {
    damage(&sample(), 300, &[Format::Epub, Format::Azw3]);
    let azw3 = convert(&sample(), Format::Azw3, &Options::default()).unwrap().data;
    damage(&azw3, 300, &[Format::Epub]);
    let rtf = br#"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Times;}}{\stylesheet{\s1 heading 1;}}{\info{\title T}}
\pard\s1 Um\par\pard Caf\'e9 \u8212? {\b negrito}{\footnote \pard Nota.\par}\par
\trowd\clmrg\cellx1000\cellx2000\pard\intbl A\cell B\cell\row
{\field{\*\fldinst HYPERLINK "https://example.org"}{\fldrslt link}}\par
{\pict\pngblip\picwgoal300 89504e470d0a1a0a}\par}"#;
    damage(rtf, 300, &[Format::Epub]);
    damage(&sample(), 12, &[Format::Pdf]);
}

#[test]
fn damaged_pdfs_never_panic() {
    let good = convert(&rough(&page(PROSE)), Format::Pdf, &Options::default()).unwrap().data;
    damage(&good, 40, &[Format::Epub]);
}

fn damage(good: &[u8], rounds: usize, formats: &[Format]) {
    let mut noise = 7u32;
    let mut random = |below: usize| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (noise >> 8) as usize % below
    };
    for round in 0..rounds {
        let mut data = good.to_vec();
        for _ in 0..1 + round % 12 {
            let at = random(data.len());
            match random(4) {
                0 => data[at] = random(256) as u8,
                1 => data[at] = b"<>&\"'/;#{}"[random(10)],
                2 => drop(data.drain(at..(at + random(40)).min(good.len()).min(data.len()).max(at))),
                _ => data[at] ^= 1 << random(8),
            }
        }
        if let Ok((book, _)) = read(&data) {
            for format in formats {
                write(&book, *format, &Options::default()).unwrap();
            }
        }
    }
}

/// Converts every EPUB of a folder: `LYCEUM_CORPUS=/books cargo test --release -- --ignored`.
#[test]
#[ignore = "needs a folder of books"]
fn corpus() {
    let folder = std::env::var("LYCEUM_CORPUS").expect("LYCEUM_CORPUS is the folder of books");
    let mut folders = vec![std::path::PathBuf::from(folder)];
    let (mut converted, mut refused) = (0, 0);
    while let Some(folder) = folders.pop() {
        for file in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()) {
            if file.is_dir() {
                folders.push(file);
            } else if file.extension().is_some_and(|e| e == "epub") {
                println!("{}", file.display());
                match read(&std::fs::read(&file).unwrap()) {
                    Ok((book, _)) => {
                        let azw3 = write(&book, Format::Azw3, &Options::default()).unwrap();
                        check::kindle_matches(&book, &kindle::read(&azw3.data));
                        let epub = write(&book, Format::Epub, &Options::default()).unwrap();
                        let (mut again, _) = read(&epub.data).unwrap();
                        if book.metadata.identifiers.is_empty() {
                            // An EPUB must have one, so it was made up.
                            again.metadata.identifiers.clear();
                        }
                        assert_eq!(again.metadata, book.metadata);
                        assert!(again.toc == book.toc && again.cover == book.cover);
                        converted += 1;
                    }
                    Err(error) => {
                        println!("  {error}");
                        refused += 1;
                    }
                }
            }
        }
    }
    println!("{converted} converted, {refused} refused");
}

/// Labels are found by what the file says: `(1,a,1)` counts 1, 2, 3.
fn page_map(data: &[u8], options: &Options) -> (usize, String) {
    let result = convert(data, Format::Azw3, options).unwrap();
    let file = &result.sidecars[0].1;
    let number = |at: usize, size: usize| file[at..at + size].iter().fold(0, |n, b| n << 8 | *b as usize);
    let at = number(4, 4);
    let header = String::from_utf8_lossy(&file[at + 8..at + 8 + number(at + 2, 2)]).into_owned();
    (number(at + 4, 2), header.split("\"pageMap\":").nth(1).unwrap().to_owned())
}

#[test]
fn a_kindle_gets_the_pages_of_the_printed_edition() {
    let words = "<p>Uma linha qualquer do livro.</p>".repeat(900);
    let plain = rough(&page(&words));
    let mut options = Options::default();
    assert_eq!(page_map(&plain, &options), (21, "\"(1,a,1)\"}".into()));
    options.page_count = Some(37);
    assert_eq!(page_map(&plain, &options), (37, "\"(1,a,1)\"}".into()));
    // What the book marks wins.
    let mark =
        |n: usize| format!("<p>Texto <span role='doc-pagebreak' id='p{n}' title='Page {n}'/> do livro.</p>");
    let marked: String = (5..9).map(mark).collect();
    assert_eq!(page_map(&rough(&page(&marked)), &options), (4, "\"(1,a,5)\"}".into()));
}

#[test]
fn a_scrap_of_text_named_as_a_book_is_refused() {
    let scrap = b"404 not found";
    for named in [Format::Pdf, Format::Epub, Format::Docx, Format::Azw3, Format::Cbz] {
        let result = convert_from(scrap, Some(named), Format::Epub, &Options::default());
        assert!(matches!(result, Err(Error::Damaged(_))), "{named}");
    }
    for named in [None, Some(Format::Txt), Some(Format::Html), Some(Format::Rtf)] {
        convert_from(scrap, named, Format::Epub, &Options::default()).unwrap();
    }
}

/// One book in many clothes: what each reader makes of the same few facts.
#[test]
fn reads_light_markup_and_archives() {
    let cases: [(&str, Format, &str); 6] = [
        ("a.textile", Format::Textile, "h1. Title One\n\nSome *bold* words.\n\nh1. Title Two\n\nMore."),
        ("a.rst", Format::Rst, "Title One\n=========\n\nSome **bold** words.\n\nTitle Two\n=========\n\n.. note:: More.\n"),
        ("a.adoc", Format::Asciidoc, "== Title One\n\nSome *bold* words.\n\n== Title Two\n\nMore."),
        ("a.org", Format::Org, "#+TITLE: x\n* Title One\nSome *bold* words.\n* Title Two\nMore."),
        (
            "a.ipynb",
            Format::Ipynb,
            "{\"cells\":[{\"cell_type\":\"markdown\",\"source\":[\"# Title One\\n\",\"Some **bold** words.\\n\",\"# Title Two\\n\",\"More.\"]}]}",
        ),
        (
            "a.dbk",
            Format::Docbook,
            "<book><title>x</title><chapter><title>Title One</title><para>Some <emphasis role='bold'>bold</emphasis> words.</para></chapter><chapter><title>Title Two</title><para>More.</para></chapter></book>",
        ),
    ];
    for (name, format, source) in cases {
        assert_eq!(Format::from_name(name), Some(format), "{name}");
        assert_eq!(Format::detect(source.as_bytes()), Some(format), "{name}");
        let (book, _) = lyceum_convert::read_as(source.as_bytes(), Some(format)).unwrap();
        let titles: Vec<&str> =
            book.toc.iter().map(|t| t.title.as_str()).filter(|t| t.starts_with("Title")).collect();
        assert_eq!(titles, ["Title One", "Title Two"], "{name}");
        let html =
            String::from_utf8(lyceum_convert::write(&book, Format::Html, &Options::default()).unwrap().data);
        assert!(html.unwrap().contains("<strong>bold</strong> words."), "{name}");
        // Cut anywhere, it is still a book or an error, never a panic.
        for end in (0..source.len()).step_by(7).filter(|&e| source.is_char_boundary(e)) {
            let _ = lyceum_convert::read_as(&source.as_bytes()[..end], Some(format));
        }
    }
}

#[test]
fn comics_go_round() {
    let picture = support::picture();
    let comic = support::zip(&[("2.png", &picture), ("10.png", &picture), ("1.png", &picture)]);
    let list = b"a.cbz:First\nb.cbz:Second\n";
    let several = support::zip(&[("comics.txt", list), ("a.cbz", &comic), ("b.cbz", &comic)]);
    assert_eq!(Format::detect(&several), Some(Format::Cbc));
    let (book, _) = lyceum_convert::read(&several).unwrap();
    assert_eq!(book.chapters.len(), 6);
    assert_eq!(book.toc.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["First", "Second"]);
    let back = lyceum_convert::write(&book, Format::Cbz, &Options::default()).unwrap().data;
    assert_eq!(Format::detect(&back), Some(Format::Cbz));
    assert_eq!(lyceum_convert::read(&back).unwrap().0.chapters.len(), 6);
    let text = convert(b"Only words here.", Format::Cbz, &Options::default());
    assert!(text.is_err());
}

#[test]
fn pages_bring_the_files_next_to_them() {
    let picture = support::picture();
    let open = move |path: &str| match path {
        "img/a.png" => Some(picture.clone()),
        "two.html" => {
            Some(b"<html><body><h1>Two</h1><p>Back to <a href='one.html'>one</a></p></body></html>".to_vec())
        }
        "s.css" => Some(b"p { color: red }".to_vec()),
        _ => None,
    };
    let nearby = lyceum_convert::Nearby { name: "one.html".into(), open: std::sync::Arc::new(open) };
    let options = Options { nearby: Some(nearby), ..Options::default() };
    let page = b"<html><head><title>T</title><link rel='stylesheet' href='s.css'/></head><body><h1>One</h1>\
        <img src='img/a.png'/><a href='two.html'>next</a><a href='../../etc/passwd'>x</a></body></html>";
    let made = convert(page, Format::Epub, &options).unwrap();
    let (book, _) = lyceum_convert::read(&made.data).unwrap();
    assert_eq!(book.toc.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
    assert!(book.resources.iter().any(|r| r.path == "img/a.png"));
    let markdown = b"# One\n\n![x](img/a.png)\n";
    let made =
        lyceum_convert::convert_from(markdown, Some(Format::Markdown), Format::Epub, &options).unwrap();
    assert!(lyceum_convert::read(&made.data).unwrap().0.resources.iter().any(|r| r.path.ends_with("a.png")));
    // A folder, as a ZIP and back.
    let folder = convert(&support::sample(), Format::Oeb, &Options::default()).unwrap();
    let files = lyceum_convert::unzip(&folder.data).unwrap();
    assert!(files.iter().any(|f| f.0.ends_with(".opf")) && !files.iter().any(|f| f.0 == "mimetype"));
    assert!(lyceum_convert::read(&folder.data).unwrap().0.toc.len() > 1);
}

#[test]
fn word_processors_get_the_whole_book() {
    let html = "<html><body><h1>One</h1><p>Before <b>bold</b> 😀 <a href='#t'>there</a></p>\
        <table border='1'><tr><td>a<p>b</p></td><td rowspan='2'>c</td></tr><tr><td>d</td></tr></table>\
        <ol start='3'><li>three<ul><li>inner</li></ul></li><li>four</li></ol><p>After</p>\
        <ol><li>first</li></ol><h1 id='t'>Two</h1><p><ruby>漢<rt>かん</rt></ruby> {x} \\y</p></body></html>";
    let (book, _) = lyceum_convert::read(html.as_bytes()).unwrap();
    for format in [Format::Rtf, Format::Odt, Format::Docx] {
        let made = lyceum_convert::write(&book, format, &Options::default()).unwrap().data;
        assert_eq!(Format::detect(&made), Some(format));
        let (back, _) = lyceum_convert::read(&made).unwrap();
        assert_eq!(
            back.toc.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["One", "Two"],
            "{format:?}"
        );
        let text = lyceum_convert::write(&back, Format::Txt, &Options::default()).unwrap().data;
        let text = String::from_utf8(text).unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
        for part in [
            "Before bold 😀 there",
            "a b c",
            "3. three",
            "4. four",
            "After",
            "1. first",
            "漢（かん） {x} \\y",
        ] {
            assert!(text.contains(part), "{format:?} lost {part:?}: {text}");
        }
    }
}

#[test]
fn old_kindles_and_old_readers() {
    let html = "<html><body><section><h1 id='1st'>One</h1><p>Go <a href='#two'>on</a><a epub:type='noteref' href='#n'>*</a></p>\
        <ol start='4'><li>four</li></ol><a href='https://a.b/'><p>block</p></a><blockquote>said</blockquote>\
        <table><tbody><tr><td>é</td></tr></tbody><tfoot><tr><td>foot</td></tr></tfoot></table></section>\
        <h1 id='two'>Two</h1><p>Back to <a href='#1st'>one</a>. <u>under</u></p><aside epub:type='footnote' id='n'>a note</aside></body></html>";
    let (book, _) = lyceum_convert::read(html.as_bytes()).unwrap();
    let mobi = lyceum_convert::write(&book, Format::Mobi, &Options::default()).unwrap().data;
    assert_eq!(Format::detect(&mobi), Some(Format::Mobi));
    let old = Options { epub_2: true, ..Options::default() };
    let epub = lyceum_convert::write(&book, Format::Epub, &old).unwrap().data;
    let files = lyceum_convert::unzip(&epub).unwrap();
    assert!(!files.iter().any(|f| f.0.contains("nav")));
    let page = files
        .iter()
        .filter(|f| f.0.ends_with("html"))
        .map(|f| String::from_utf8_lossy(&f.1))
        .collect::<String>();
    for gone in ["<section", "epub:", "<aside", "<u>", "<ol", "start="] {
        assert!(!page.contains(gone), "{gone} stayed: {page}");
    }
    assert!(
        page.contains("x-1st") && page.contains("4. four") && page.contains("<blockquote><div>said"),
        "{page}"
    );
    for (data, name) in [(mobi, "mobi"), (epub, "epub 2")] {
        let (back, _) = lyceum_convert::read(&data).unwrap();
        assert_eq!(back.toc.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["One", "Two"], "{name}");
        let text = lyceum_convert::write(&back, Format::Txt, &Options::default()).unwrap().data;
        let text = String::from_utf8(text).unwrap();
        for part in ["on", "4. four", "block", "said", "é", "foot", "under", "a note"] {
            assert!(text.contains(part), "{name} lost {part:?}: {text}");
        }
    }
}

/// A help file whose files are not packed.
fn help(files: &[(&str, &[u8])]) -> Vec<u8> {
    let number = |n: usize| [(n >> 14) as u8 | 128, (n >> 7) as u8 | 128, n as u8 & 127];
    let (mut list, mut content) = (Vec::new(), Vec::new());
    for (name, data) in files {
        list.push(name.len() as u8);
        list.extend_from_slice(name.as_bytes());
        list.push(0);
        list.extend(number(content.len()));
        list.extend(number(data.len()));
        content.extend_from_slice(data);
    }
    const CHUNK: usize = 4096;
    let mut out = vec![0; 0x60];
    out[..4].copy_from_slice(b"ITSF");
    out[4] = 3;
    out[0x14..0x18].copy_from_slice(&0x419u32.to_le_bytes());
    out[0x48] = 0x60;
    out[0x58..0x5c].copy_from_slice(&((0x60 + 0x54 + CHUNK) as u32).to_le_bytes());
    let mut directory = vec![0; 0x54];
    directory[..4].copy_from_slice(b"ITSP");
    directory[8] = 0x54;
    directory[16..20].copy_from_slice(&(CHUNK as u32).to_le_bytes());
    directory[44] = 1;
    let mut chunk = vec![0; 20];
    chunk[..4].copy_from_slice(b"PMGL");
    chunk[4..8].copy_from_slice(&((CHUNK - 20 - list.len()) as u32).to_le_bytes());
    chunk.extend(list);
    chunk.resize(CHUNK, 0);
    [out, directory, chunk, content].concat()
}

#[test]
fn reads_compiled_help() {
    let list = b"<ul><li><object type='text/sitemap'><param name='Name' value='A &amp; B'><param name='Local' value='Two.htm#x'></object>\
        <ul><li><object type='text/sitemap'><param name='Name' value='\xcf\xf0\xe8'><param name='Local' value='one.htm'></object></ul></ul>";
    let mut system = vec![3, 0, 0, 0, 3, 0, 5, 0];
    system.extend_from_slice(b"Help\0");
    let file = help(&[
        ("/#SYSTEM", &system),
        ("/list.hhc", list),
        (
            "/one.htm",
            b"<p>\xcf\xf0\xe8\xe2\xe5\xf2 <a href='mk:@MSITStore:C:\\a.chm::/two.htm'>there</a><li>loose",
        ),
        ("/three.htm", b"<p>not listed"),
        ("/two.htm", b"<ul><p id=x>second<li>item</ul>"),
        ("/frames.htm", b"<frameset><frame src='one.htm'></frameset>"),
    ]);
    assert_eq!(Format::detect(&file), Some(Format::Chm));
    let (book, warnings) = read(&file).unwrap();
    assert_eq!(warnings, []);
    assert_eq!((book.metadata.title.as_str(), book.metadata.language()), ("Help", "ru"));
    let toc: Vec<_> = book.toc.iter().map(|t| (t.title.as_str(), t.href.as_str(), t.level)).collect();
    assert_eq!(toc, [("A & B", "/two.htm#x", 1), ("При", "/one.htm", 2)]);
    let text = write(&book, Format::Txt, &Options::default()).unwrap().data;
    let text = String::from_utf8(text).unwrap();
    let places = ["second", "item", "Привет there", "loose", "not listed"].map(|p| text.find(p).unwrap());
    assert!(places.is_sorted(), "{text}");
    for end in (0..file.len()).step_by(97) {
        let _ = read(&file[..end]);
    }
}

#[test]
fn reads_the_text_of_scans() {
    // One page of 600 by 800 dots; the boxes of words with a tail reach lower.
    let lines = [
        "The people of the village were divi-",
        "ded that year about the bridge, and",
        "nobody could say why the old mayor",
        "kept so quiet when they asked him.",
    ];
    let text = lines.join("\n");
    let mut zones: Vec<u8> = vec![0, 0, text.len() as u8];
    zones.extend_from_slice(text.as_bytes());
    zones.push(1);
    let mut zone = |kind: u8, place: [i32; 4], start: i32, length: usize, children: usize| {
        zones.push(kind);
        for value in place.into_iter().chain([start]) {
            zones.extend_from_slice(&((value + 0x8000) as u16).to_be_bytes());
        }
        zones.extend_from_slice(&(length as u32).to_be_bytes()[1..]);
        zones.extend_from_slice(&(children as u32).to_be_bytes()[1..]);
    };
    zone(1, [0, 0, 600, 800], 0, text.len(), lines.len());
    for (i, line) in lines.iter().enumerate() {
        let words: Vec<&str> = line.split(' ').collect();
        let place = if i == 0 { [50, 50, 500, 30] } else { [0, 15, 500, 30] };
        zone(5, place, i32::from(i > 0), line.len(), words.len());
        for (n, word) in words.iter().enumerate() {
            let tail = if word.contains(['p', 'g', 'y', 'q', ',']) { 0 } else { 7 };
            let before = n.checked_sub(1).map(|b| words[b].contains(['p', 'g', 'y', 'q', ',']));
            // Each place counts from the one before: the first from the top, the rest from the bottom.
            let y = match before {
                None => 0,
                Some(true) => tail,
                Some(false) => tail - 7,
            };
            let height = 30 - tail;
            zone(
                6,
                [if n == 0 { 0 } else { 12 }, y, 12 * word.len() as i32, height],
                i32::from(n > 0),
                word.len(),
                0,
            );
        }
    }
    let chunk = |name: &[u8], data: &[u8]| {
        let mut out = [name, &(data.len() as u32).to_be_bytes(), data].concat();
        out.resize(out.len() + data.len() % 2, 0);
        out
    };
    let info = [2, 88, 3, 32, 24, 0, 100, 0, 22, 1];
    let pages = [b"DJVU".to_vec(), chunk(b"INFO", &info), chunk(b"TXTa", &zones)].concat();
    let file = [b"AT&T".to_vec(), chunk(b"FORM", &pages)].concat();
    assert_eq!(Format::detect(&file), Some(Format::Djvu));
    let pdf = convert(&file, Format::Pdf, &Options::default()).unwrap().data;
    assert!(pdf.starts_with(b"%PDF"));
    for end in 0..file.len() {
        let _ = read(&file[..end]);
    }
    let (book, _) = read(&file).unwrap();
    let text = write(&book, Format::Txt, &Options::default()).unwrap().data;
    let text = String::from_utf8(text).unwrap();
    assert!(text.contains("were divided that year about the bridge, and nobody could"), "{text}");
}

#[test]
fn kfx_keeps_the_book() {
    let source = "<html lang='en'><head><title>Sample</title></head><body><h1 id='top'>One</h1>\
        <p>Before \u{1d538} <b>bold</b>, <a href='https://example.org/'>out</a> and <a href='#two'>in</a>.</p>\
        <ul><li>first</li><li>second<ol start='3'><li>deep</li></ol></li></ul>\
        <table><tr><th>head</th><td rowspan='2'>tall</td></tr><tr><td>low</td></tr></table>\
        <h1 id='two'>Two</h1><p><ruby>\u{6f22}<rt>kan</rt></ruby></p></body></html>";
    let (book, _) = read(source.as_bytes()).unwrap();
    let file = write(&book, Format::Kfx, &Options::default()).unwrap().data;
    assert_eq!(Format::detect(&file), Some(Format::Kfx));
    let (back, warnings) = read(&file).unwrap();
    assert_eq!(warnings, []);
    assert_eq!((back.metadata.title.as_str(), back.metadata.language()), ("Sample", "en"));
    let titles = |book: &lyceum_convert::book::Book| -> Vec<_> {
        book.toc.iter().map(|t| (t.title.clone(), t.level)).collect()
    };
    assert_eq!(titles(&back), titles(&book));
    assert_eq!(letters(&back), letters(&book));
    let html = write(&back, Format::Html, &Options::default()).unwrap().data;
    let html = String::from_utf8(html).unwrap();
    for part in ["start=\"3\"", "rowspan=\"2\"", "https://example.org/", "<rt>kan</rt>"] {
        assert!(html.contains(part), "{part} in {html}");
    }
    for end in (0..file.len()).step_by(61) {
        let _ = read(&file[..end]);
        let mut torn = file.clone();
        torn[end] ^= 0x55;
        let _ = read(&torn);
    }
}

#[cfg(feature = "old-formats")]
#[test]
fn old_formats_keep_the_book() {
    let dot = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let source = format!(
        "<html lang='en'><head><title>Sample</title><meta name='author' content='Ann Lee'></head><body>\
         <h1 id='top'>One</h1><p>Before \u{3b1} caf\u{e9} \\ {{b}} <b>bold</b> <i>it</i> and <a href='#two'>in</a>.</p>\
         <ul><li>first</li><li>second</li></ul><p><img src='{dot}' alt=''></p>\
         <table><tr><th>head</th><td>cell</td></tr></table><h1 id='two'>Two</h1><p>End &lt;here&gt; &amp; now</p></body></html>"
    );
    let (book, _) = read(source.as_bytes()).unwrap();
    let words = |text: &str| -> String { text.chars().filter(|c| c.is_alphanumeric()).collect() };
    for format in [
        Format::Lit,
        Format::Lrf,
        Format::Pdb,
        Format::Pml,
        Format::Pmlz,
        Format::Rb,
        Format::Snb,
        Format::Tcr,
    ] {
        let file = write(&book, format, &Options::default()).unwrap().data;
        assert_eq!(Format::detect(&file), Some(format));
        let (back, warnings) = read(&file).unwrap();
        // Most have no place for the language.
        assert!(
            warnings.iter().all(|w| matches!(w, Warning::GuessedLanguage { .. })),
            "{format}: {warnings:?}"
        );
        let all = words(&letters(&back));
        for part in ["One", "Before\u{3b1}caf\u{e9}bbolditandin", "second", "head", "cell", "Endherenow"] {
            assert!(all.contains(part), "{part} of {format} in {all}");
        }
        if format != Format::Tcr {
            assert_eq!(back.metadata.title, "Sample", "{format}");
            assert_eq!(back.metadata.authors().next().map(|a| a.name.as_str()), Some("Ann Lee"), "{format}");
        }
        if !matches!(format, Format::Tcr | Format::Rb) {
            let titles: Vec<_> = back.toc.iter().map(|t| t.title.as_str()).collect();
            assert_eq!(titles, ["One", "Two"], "{format}");
        }
        if !matches!(format, Format::Tcr | Format::Pml) {
            assert!(back.resources.iter().any(|r| r.media_type.starts_with("image/")), "{format}");
        }
        for end in (0..file.len()).step_by(1 + file.len() / 60) {
            let _ = read(&file[..end]);
            let mut torn = file.clone();
            torn[end] ^= 0x55;
            let _ = read(&torn);
        }
    }
}

#[test]
fn reads_old_word_documents() {
    let file = include_bytes!("support/word.doc");
    assert_eq!(Format::detect(file), Some(Format::Doc));
    let (book, warnings) = read(file).unwrap();
    assert_eq!(warnings, []);
    assert_eq!((book.metadata.title.as_str(), book.metadata.language()), ("Sample", "en-US"));
    assert_eq!(book.toc.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
    assert_eq!(book.resources.iter().filter(|r| r.media_type == "image/png").count(), 1);
    let html = String::from_utf8(write(&book, Format::Html, &Options::default()).unwrap().data).unwrap();
    for part in [
        "Before \u{3b1} caf\u{e9} <b>bold</b> <i>it</i>",
        "https://example.org/",
        "rowspan=\"2\"",
        "colspan=\"2\"",
        "1.</span> first",
        "The note.",
    ] {
        assert!(html.contains(part), "{part} in {html}");
    }
    for end in (0..file.len()).step_by(37) {
        let _ = read(&file[..end]);
        let mut torn = file.to_vec();
        torn[end] ^= 0x55;
        let _ = read(&torn);
    }
}
