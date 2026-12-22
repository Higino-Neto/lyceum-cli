# lyceum-cli

**Converts e-books up to 160 times faster than Calibre, and writes cleaner files.**
EPUB, Kindle, PDF, Word and thirty more formats, in one 28 MB program that needs nothing
else installed. Free to use inside any product, closed ones too.

```sh
lyceum-cli convert book.pdf book.epub
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/speed-dark.svg">
  <img src="docs/speed-light.svg" alt="Seconds to convert War and Peace. DOCX to EPUB: lyceum-cli 0.26, LibreOffice 5.4, Pandoc 6.8, Calibre 31.7. EPUB to PDF: lyceum-cli 0.87, MuPDF 1.4, Calibre 29.3. PDF to EPUB: lyceum-cli 0.70, Calibre 14.7. EPUB to AZW3: lyceum-cli 0.05, boko 0.09, Calibre 3.7.">
</picture>

## How much faster

Over every conversion that both programs can do, from a short novel to the complete
Shakespeare:

| Against | Typically | At most | Conversions |
|---|---|---|---|
| **Calibre** | **34× faster** | **169×**, the complete Shakespeare from EPUB to EPUB | 27 |
| **Pandoc** | **50× faster** | **495×**, *War and Peace* from EPUB to EPUB | 10 |
| **LibreOffice** | **19× faster** | **21×**, *War and Peace* from DOCX to EPUB | 4 |
| **MuPDF** | **1.6× faster** | **2.3×**, Shakespeare from EPUB to PDF | 4 |
| **boko** | about the same | **2.8× faster** on long books, up to 4.1× slower on short ones | 8 |

All 27 conversions together take Calibre 5 minutes, and lyceum-cli 9 seconds.

## And the quality

| | lyceum-cli | Calibre | Pandoc | boko |
|---|---|---|---|---|
| Errors in four books, EPUB to EPUB ¹ | **0** | 294 | 1,376 | 4 |
| Errors in seven books, PDF to EPUB ¹ | **0** | 112 | – | – |
| Words lost, EPUB to EPUB | **0** | **0** | **0** | **0** |
| Paragraphs that come whole out of a PDF ² | **94 %** | 92 % | – | – |
| Links that survive a PDF ³ | **559 of 560** | 503 of 560 | – | – |
| Chapters found in a PDF without an outline ⁴ | 29 of 63 | **60 of 63** | – | – |
| Memory, *War and Peace* from EPUB to EPUB | 33 MB | 149 MB | 473 MB | **8 MB** |
| Memory, *Pride and Prejudice* with 160 pictures, PDF to EPUB | 285 MB | **214 MB** | – | – |

¹ Counted by EPUBCheck, the official validator. The four original EPUBs have 5 errors.
² Average of six PDFs; Calibre is slightly better on *War and Peace*.
³ The three PDFs that have links.
⁴ The worst case measured, *Pride and Prejudice*.

Ryzen 7 5800H, whole process, each program with its own defaults; this one uses up to 8
threads. [Every number, and the script to repeat them](docs/comparison.md).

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

The command is one file of about 28 MB with no dependencies: ship it next to yours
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

Reads 39 formats and writes 26: every one that Calibre converts between without
plugins, and also Kindle's KFX, old Word documents and ODT out.

| | Read | Write |
|---|---|---|
| EPUB 2 and 3, KEPUB (Kobo), OEB folders | yes | yes |
| Kindle: AZW3, KFX, MOBI | yes | yes |
| Kindle: AZW4 (a PDF inside) | yes | no |
| PDF | yes | yes |
| Word: DOCX | yes | yes |
| Word: DOC, from Word 6 (1993) on | yes | no |
| ODT, RTF | yes | yes |
| HTML, HTMLZ | yes | yes |
| MHTML, CHM (Windows help) | yes | no |
| Markdown, plain text, TXTZ | yes | yes |
| Textile, reStructuredText, AsciiDoc, Org, DocBook, Jupyter | yes | no |
| FB2, FBZ (FictionBook) | yes | yes |
| Comics: CBZ | yes | yes |
| Comics: CBR, CB7, CBC | yes | no |
| DjVu | yes | no |
| Devices no longer made: LIT, LRF, PDB, PML, PMLZ, RB, SNB, TCR | yes | yes |

Any of them converts to any other. `lyceum-cli --list-formats` prints the list, and
`lyceum-cli --help` every option.

What was tried, and what was not: files written here in KFX and in the formats of old
devices were read back by Calibre with the same words, but never opened on the devices
themselves. For DOC, the text of 155 test files, most made by Word, was compared with
what LibreOffice reads: 149 open, and in 129 of them no word is missing. The others differ
mostly in deleted or hidden text, which is left out here.

## What each one does

| | lyceum-cli | Calibre | Pandoc | boko | LibreOffice | MuPDF |
|---|---|---|---|---|---|---|
| EPUB in, out | ✓ ✓ | ✓ ✓ | ✓ ✓ | ✓ ✓ | – ✓ | ✓ – |
| Kindle AZW3 in, out | ✓ ✓ | ✓ ✓ | – | ✓ ✓ | – | not tried |
| Kindle KFX in, out | ✓ ✓ | with plugins | – | ✓ ✓ | – | – |
| PDF to EPUB | ✓ | ✓ | – | – | – | – |
| To PDF | ✓ | ✓ | with another program | – | ✓ | ✓ |
| DOCX in, out | ✓ ✓ | ✓ ✓ | ✓ ✓ | – | ✓ ✓ | not tried |
| Old Word, DOC | ✓ | – | – | – | **✓ ✓** | – |
| Old e-readers (LIT, LRF, PDB…) | ✓ ✓ | ✓ ✓ | – | – | – | – |
| Other formats | most e-book formats | most e-book formats | **most document formats** | few | office formats | few |
| Size on disk | 28 MB | 390 MB | 168 MB | **9 MB** | over 300 MB | 57 MB |
| Library | Rust, WebAssembly | Python, inside Calibre | Haskell | Rust, WebAssembly | UNO | C |
| Licence | **MIT or Apache 2.0** | GPL 3 | GPL 2 or later | GPL 3 or later | MPL 2.0 | AGPL 3 or commercial |

[What the others do and this one does not](docs/parity.md), and what comes next.

### When to take something else

- **[Calibre](https://calibre-ebook.com)** to manage a library with a window, for
  news, and for twenty years of corner cases met. Its options are many more.
- **[Pandoc](https://pandoc.org)** for documents rather than books: LaTeX, wikis,
  citations, filters, slides.
- **[boko](https://github.com/zacharydenton/boko)** where memory is short: it never
  takes more than 80 MB.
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

`--max-memory 400M` keeps a server from running out: fewer books at once, and fewer
threads. Eleven books that took 785 MB together took 293 MB, in 3.9 seconds instead of 2.6.
A single book that needs more than the limit is still converted, alone.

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
- KFX leaves out the book's own fonts, and vertical writing.
- Books sealed with DRM, or with a password, are refused.
- Automatic numbers of lists in Word 6 and 95 documents are not shown.
- Drawings of Windows (WMF, EMF) in Word documents are left out, with a warning.
- MathML in AZW3 becomes pictures of the formulas, set as in a PDF.

## More

[Using it inside another program](docs/embedding.md) ·
[Comparison](docs/comparison.md) ·
[What is missing](docs/parity.md) ·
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
