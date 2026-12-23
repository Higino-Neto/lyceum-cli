# lyceum-convert

Converts e-books in memory or from file to file: reads EPUB, PDF, Kindle (AZW3, KFX,
MOBI), DOCX, DOC, FB2, HTML, Markdown and thirty more formats, and writes 26 of them.
Nothing else has to be installed, and there is no `unsafe` in it.

```rust,no_run
use lyceum_convert::{convert, Format, Options};

let pdf = std::fs::read("book.pdf")?;
let book = convert(&pdf, Format::Epub, &Options::default())?;
std::fs::write("book.epub", &book.data)?;
for warning in &book.warnings {
    eprintln!("{warning}");
}
```

Features, both on by default:

- `old-formats`: books of devices no longer made (LIT, LRF, PDB, PML, RB, SNB, TCR).
- `system-fonts`: SVG pictures with text are drawn with the fonts of the machine.

The interface may still change. The command line, what each format keeps, the limits and
the measurements against other converters are in the
[repository](https://github.com/Higino-Neto/lyceum-cli).

MIT or Apache 2.0, at your choice. The fonts in `fonts` are under the SIL Open Font
License.
