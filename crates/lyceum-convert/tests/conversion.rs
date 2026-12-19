//! What a person would notice: text, links, contents, pictures, metadata.
mod support;

use lyceum_convert::book::Series;
use lyceum_convert::{convert, read, write, Error, Format, Options, Warning};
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
fn the_same_input_gives_the_same_bytes() {
    for format in [Format::Epub, Format::Azw3] {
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
        if !body.contains("http://example.org") {
            check::kindle_matches(&book, &kindle::read(&azw3.data));
        }
    }
}

#[test]
fn says_what_is_wrong() {
    let read = |data: &[u8]| read(data).err().unwrap();
    assert_eq!(read(b"hello"), Error::UnknownFormat);
    assert_eq!(read(&zip(&[("a.txt", b"hello")])), Error::UnknownFormat);
    assert!(matches!(read(&sample()[..5000]), Error::Damaged(_)));
    let azw3 = convert(&sample(), Format::Azw3, &Options::default()).unwrap().data;
    assert!(matches!(read(&azw3), Error::Unsupported { format: Format::Azw3, writing: false }));
    let locked = "<encryption><EncryptedData><EncryptionMethod Algorithm='aes'/><CipherData><CipherReference URI='OPS/a.html'/>\
                  </CipherData></EncryptedData></encryption>";
    let data = zip(&[
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("META-INF/encryption.xml", locked.as_bytes()),
        ("OPS/a.html", b"?"),
    ]);
    assert_eq!(read(&data), Error::Protected);
}

/// Whatever the bytes, the answer is a book or an error.
#[test]
fn damaged_files_never_panic() {
    let good = sample();
    let mut noise = 7u32;
    let mut random = |below: usize| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (noise >> 8) as usize % below
    };
    for round in 0..300 {
        let mut data = good.clone();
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
            for format in [Format::Epub, Format::Azw3] {
                write(&book, format, &Options::default()).unwrap();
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
