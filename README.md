# lyceum-cli

Converts e-books, fast and without losing what is in them. One command that needs
nothing else installed, a Rust library and a WebAssembly package, free to use inside
any program.

```sh
lyceum-cli convert book.pdf book.epub
```

*War and Peace*, 580,000 words, on the same laptop:

| Seconds | lyceum-cli | boko | MuPDF | LibreOffice | Pandoc | Calibre |
|---|---|---|---|---|---|---|
| PDF to EPUB | **0.5** | – | – | – | – | 15.9 |
| EPUB to PDF | **0.6** | – | 1.4 | – | needs a PDF engine | 29.1 |
| EPUB to AZW3 (Kindle) | **0.04** | 0.08 | – | – | – | 4.0 |
| EPUB to EPUB | **0.03** | 0.07 | – | – | 13.5 | 3.3 |
| EPUB to DOCX | **0.09** | – | – | – | 11.1 | 9.6 |
| DOCX to EPUB | **0.15** | – | – | 5.4 | 6.8 | 31.9 |
| DOCX to PDF | **0.6** | – | not tried | 9.4 | needs a PDF engine | 54.5 |

The fastest of three runs, whole process, with every program's own settings: this one
uses up to 8 processor threads. [How it was measured](docs/comparison.md).

**Status: early.** The interface may still change.

## Install

Linux and macOS:

```sh
curl -fsSL https://github.com/Higino-Neto/lyceum-cli/releases/latest/download/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://github.com/Higino-Neto/lyceum-cli/releases/latest/download/install.ps1 | iex
```

Or take the file for your system from the
[releases](https://github.com/Higino-Neto/lyceum-cli/releases), or build it with Rust
1.92 or later:

```sh
cargo install --git https://github.com/Higino-Neto/lyceum-cli lyceum-cli
```

## Inside your own program

The command is one file of about 25 MB with no dependencies: ship it next to yours
and call it. It reads and writes files or pipes, reports in JSON, and has an exit
status for each kind of failure.

```python
report = subprocess.run(["lyceum-cli", "convert", "--json", "in.pdf", "out.epub"], capture_output=True)
```

There is also a Rust library, and npm packages for Node and the browser, where the
book never leaves the reader's machine. [Using it inside another
program](docs/embedding.md) has the examples and what each way promises.

MIT or Apache 2.0, at your choice, so closed and commercial programs can use it too.

## Formats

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

## Against the alternatives

| | lyceum-cli | Calibre `ebook-convert` | Pandoc | boko | LibreOffice | MuPDF `mutool` |
|---|---|---|---|---|---|---|
| EPUB in, out | yes, yes | yes, yes | yes, yes | yes, yes | no, yes | yes, no |
| Kindle AZW3 in, out | yes, yes | yes, yes | no | yes, yes | no | not tried |
| Kindle KFX | no | with plugins | no | **yes** | no | no |
| PDF to EPUB | yes | yes | no | no | no | no |
| To PDF | yes | yes | with another program | no | yes | yes |
| DOCX in, out | yes, yes | yes, yes | yes, yes | no | yes, yes | not tried |
| Other formats | a few | **the most e-book formats** | **the most document formats** | few | office formats | few |
| Size on disk | 25 MB | 390 MB | 168 MB | 9 MB | over 300 MB | 57 MB |
| Library | Rust, WebAssembly | Python, inside Calibre | Haskell | Rust, WebAssembly | UNO | C |
| Licence | MIT or Apache 2.0 | GPL 3 | GPL 2 or later | GPL 3 or later | MPL 2.0 | AGPL 3 or commercial |

What the measurements say, besides speed:

- **Valid files.** EPUBCheck finds no error in any EPUB written here. From the same
  four EPUBs, which have one or two errors each, boko leaves 1, Calibre 57 to 123 and
  Pandoc 14 to 843. From DOCX, all the programs write valid EPUBs.
- **Text.** Nobody loses it. All keep every word from EPUB to EPUB and to DOCX, and at
  least 99.9 % in PDF.
- **Paragraphs out of a PDF** come whole about as often as with Calibre: 90.0 to 99.0 %
  here and 87.7 to 99.4 % there, over six PDFs. It is better on two of the books, and
  Calibre on the other.
- **Memory.** This is the weak side: 50 to 580 MB, where boko takes 7 to 71 and MuPDF
  32 to 248.

[All the numbers, and how to repeat them](docs/comparison.md).

### When to take something else

- **[Calibre](https://calibre-ebook.com)** to manage a library with a window, for
  older formats like LIT, LRF or PDB, for news, and for twenty years of
  corner cases met. Its options are many more.
- **[Pandoc](https://pandoc.org)** for documents rather than books: LaTeX, wikis,
  citations, filters, slides.
- **[boko](https://github.com/zacharydenton/boko)** for Kindle's KFX, or where memory
  is short.
- **[MuPDF](https://mupdf.com)** to show or draw pages, not only to convert them.
- **Programs with trained models** (such as those on Docling or Marker) for scanned
  PDFs: there is no text recognition here. They need Python, large downloads and minutes
  for a book. They were not measured.

Take this one when conversion has to be quick, to run where nothing can be
installed, or to go inside a program that cannot be GPL.

## Command line

Many books at once, in parallel:

```sh
lyceum-cli convert --to epub library/ --output-dir converted/
```

Broken books are repaired, and whatever could not be kept is listed as a warning.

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

## Known limits

- A scanned PDF without a text layer stays as pictures of its pages: there is no
  text recognition here. Text recognised by another program is used, errors included.
- Tables without any lines, and formulas inside a sentence, are the weakest part of
  reading PDF.
- PDF output sets vertical Japanese in horizontal lines and does not place
  `position: absolute` boxes, with a warning for the first.
- Fixed-layout EPUBs become flowing text in AZW3, with a warning.
- MathML in AZW3 becomes pictures of the formulas, set as in a PDF.

## More

[Using it inside another program](docs/embedding.md) ·
[Comparison](docs/comparison.md) ·
[Architecture and how to add a format](docs/architecture.md) ·
[Principles](docs/principles.md) · [Measurements](docs/measurements.md)

It is the converter of [Lyceum](https://github.com/Higino-Neto/Lyceum), an e-book
library and reader, where it is still in beta. `crates/reader` is the engine that sets
a book's pages again as its reader changes the type.

## Licence

MIT or Apache 2.0, at your choice. The bundled fonts are under the SIL Open Font
License: Libertinus and JetBrains Mono in `crates/lyceum-convert/fonts`, and Literata,
Atkinson Hyperlegible and OpenDyslexic, only in the reader, in `crates/reader/fonts`.
No code comes from the programs compared above.
