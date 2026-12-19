# lyceum-convert (working name)

Converts e-books fast, without losing what is in them. A command line tool and a
Rust library; the library also compiles to WebAssembly.

**Status: early.** The interface may still change, and no licence has been chosen
yet, so for now nobody but the author may reuse the code.

| | Read | Write |
|---|---|---|
| EPUB 2 and 3 | yes | EPUB 3 |
| AZW3 (Kindle KF8) | no | yes |

PDF and DOCX come next: see the [roadmap](docs/roadmap.md).

## Command line

```sh
cargo install --path crates/cli
lyceum-convert book.epub book.azw3
```

Broken books are repaired, and whatever could not be kept is listed as a warning.
Next to an AZW3 goes an `.apnx` with its page numbers; copy it to the Kindle too.

## Library

```rust
use lyceum_convert::{convert, Format, Options};

let result = convert(&epub_bytes, Format::Azw3, &Options::default())?;
std::fs::write("book.azw3", result.data)?;
```

`read` and `write` are the two halves; the `Book` in between can be edited. The
same input gives the same bytes. The library never opens a file or a connection,
whatever a book asks for.

For WebAssembly, turn the default features off (they look for system fonts):

```sh
cargo build -p lyceum-convert --no-default-features --target wasm32-unknown-unknown
```

## Known limits

- Fixed-layout EPUBs become flowing text in AZW3, with a warning.
- AZW3 has no MathML: formulas written in it may show as plain text, with a warning.
- WOFF2 fonts are left out of AZW3, with a warning.
- A book without a cover does not get a made-up one.

## More

[Architecture and how to add a format](docs/architecture.md) ·
[Principles](docs/principles.md) · [Measurements](docs/measurements.md)
