# lyceum-convert

Converts e-books fast, without losing what is in them. A command line tool, a
Rust library and a WebAssembly package.

**Status: early.** The interface may still change.

| | Read | Write |
|---|---|---|
| EPUB 2 and 3 | yes | EPUB 3 |
| KEPUB (Kobo) | as EPUB | yes |
| AZW3 (Kindle KF8), MOBI | yes | AZW3 |
| PDF | yes | yes |
| DOCX (Word) | yes | yes |
| ODT, RTF | yes | no |
| HTML, HTMLZ | yes | yes |
| Markdown, plain text | yes | yes |
| FB2, FBZ (FictionBook) | yes | yes |
| CBZ (comics) | yes | no |

`lyceum-cli --list-formats` prints the same list, and `lyceum-cli --help` every
option.

## Command line

```sh
cargo install --path crates/cli
lyceum-cli convert book.pdf book.epub
lyceum-cli convert book.epub book.pdf --page 6x9in --font-size 11 --margin 18mm
```

Broken books are repaired, and whatever could not be kept is listed as a warning.

Many books at once, in parallel:

```sh
lyceum-cli convert --to epub library/ --output-dir converted/
```

`polish` writes the same book again, smaller and cleaner, without changing what a
reader sees: files nothing uses are taken out and pictures packed tighter, losing
nothing. Any option of `convert` works too:

```sh
lyceum-cli polish book.epub book-polished.epub --punctuation typographic
```

Some options change the look of any e-book: `--text-size 110`, `--line-height 1.5`,
`--paragraphs indent|space`, `--justify yes|no`, `--drop-css color,font-family`,
`--extra-css`, `--linear-tables yes`. The contents can come from CSS selectors
(`--toc-1 "p.chapter"`, `--break-before h2`). A book without a cover gets one with
its title and author (`--draw-cover no` to leave it); `--jacket yes` adds a page with
its details. PDFs take `--header` and `--footer` with `{title}`, `{author}`,
`{section}`, `{page}` and `{pages}`.

### One file, no dependencies

The command needs nothing but itself. For a binary that runs on any Linux, build it
against musl (on Fedora, `dnf install rust-std-static-x86_64-unknown-linux-musl`;
with rustup, `rustup target add x86_64-unknown-linux-musl`):

```sh
cargo build --release -p lyceum-cli --target x86_64-unknown-linux-musl
```
### Page numbers on a Kindle

Next to an AZW3 goes an `.apnx` with the pages of the book: those of the PDF, or of
the printed edition when the EPUB marks them. Otherwise `--pages 320` gives their
number, and without it they are estimated. Over USB, copy `book.azw3` to
`documents/` and `book.apnx` to `documents/book.sdr/`.

**PDF to EPUB** finds paragraphs, columns, titles, lists, tables, notes, figures
and formulas, takes out running titles and page numbers, and keeps the printed
page numbers as a page list. Formulas become pictures.

**EPUB to PDF** follows the book's own CSS and fonts and sets it like a printed
book: justified, hyphenated, with drop caps, notes, tables, MathML, right-to-left
text, links, contents and tags for screen readers.

## Library

```rust
use lyceum_convert::{convert, Format, Options};

let result = convert(&epub_bytes, Format::Azw3, &Options::default())?;
std::fs::write("book.azw3", result.data)?;
```

`read` and `write` are the two halves; the `Book` in between can be edited. The
same input gives the same bytes. The library never opens a file or a connection,
whatever a book asks for.

For JavaScript there is `crates/wasm`. It has no system fonts and one thread; call
it in a worker.

```sh
cargo build -p lyceum-wasm --release --target wasm32-unknown-unknown
wasm-bindgen --target web --out-dir pkg target/wasm32-unknown-unknown/release/lyceum_wasm.wasm
```

## Known limits

- A scanned PDF without a text layer stays as pictures of its pages: there is no
  text recognition here. Text recognised by another program is used, errors included.
- Tables without any lines, and formulas inside a sentence, are the weakest part of
  reading PDF.
- PDF output sets vertical Japanese in horizontal lines and does not place
  `position: absolute` boxes, flex or grid, with a warning for the first.
- Fixed-layout EPUBs become flowing text in AZW3, with a warning.
- MathML in AZW3 becomes pictures of the formulas, set as in a PDF.

## More

[Architecture and how to add a format](docs/architecture.md) ·
[Principles](docs/principles.md) · [Measurements](docs/measurements.md)

## Licence

MIT or Apache 2.0, at your choice. The bundled fonts (Libertinus and JetBrains
Mono) are under the SIL Open Font License, in `crates/lyceum-convert/fonts`.
