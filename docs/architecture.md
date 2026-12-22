# Architecture

```
bytes ──► reader ──► Book ──► writer ──► bytes
                 └─ warnings ─┘
```

- `crates/lyceum-convert`: the library. `crates/cli`: the `lyceum-cli` command.
  `crates/wasm`: the same for JavaScript.
- `experiments/`: throwaway code behind the decisions. Not built, not maintained.

## The model

`Book` (in `src/book`) is the web's own vocabulary already parsed: chapters as
HTML trees, stylesheets as they were written, pictures and fonts as bytes. It adds
what HTML does not say: contents, printed pages, metadata. The top of
`book/mod.rs` lists the rules every `Book` follows. `Book::link` establishes them,
so a writer never meets a link to nowhere or a repeated id.

A `Document` is a flat list of nodes that point into the source text. It costs
little more than the text itself, and going through it is a loop.

## Where things are

| Module | What it does |
|---|---|
| `format.rs` | The formats, how to recognise them, and who handles each |
| `book/` | The model, and `links.rs`, which connects and repairs references |
| `markup/` | XHTML in (a strict parser, then an HTML one for broken files), cleaned, and out |
| `css.rs` | Walks a stylesheet and lets an `Editor` change it |
| `images.rs` | Converts and shrinks pictures for devices with limits |
| `epub/`, `kf8/`, `kfx/`, `pdf/`… | One folder for each format |
| `docx/write.rs` | Also makes the paragraphs and runs that RTF, ODT and the old formats write |
| `doc/` | Takes an old Word document apart and hands the parts to the DOCX reader |
| `old/` | Formats of devices no longer made, behind the feature `old-formats` |
| `layout/` | Sets a book in pages, for any paged output. Knows nothing about PDF |
| `util/` | ZIP, paths, character encodings, text |

## Reading PDF

`pdf/read`, in order: `extract` (glyphs, lines and pictures of each page), `lines`
(words, lines, columns), `furniture` (running titles and page numbers out),
`tables`, `figures`, `formulas`, `blocks` (paragraphs), `structure` (titles,
contents, notes), `html`. What is usual in the whole document (`Habits`) is learned
first, and each decision is weighed against it.

## Setting pages

`layout`, in order: `style` (the cascade), `tree` (boxes), `lines` (line breaks
chosen for the whole paragraph at once), `flow` and `table` (one tall galley for
each chapter), `pages` (cuts the galley where it costs least). `pdf/write.rs` paints
the result.

## Adding a format

1. Add a variant to `Format` in `format.rs`, with its extension and how to detect it.
2. Write `read(&[u8], &mut Vec<Warning>) -> Result<Book, Error>` in a folder of its
   own. Fill in references as the source has them and end with `book.link(...)`.
3. Or write the other half: a function that takes `&Book` and gives a `Conversion`.
   What only this format needs (picture sizes, CSS changes) stays in its folder.
4. Add the arm to `read` or `write` in `format.rs`.
5. Test it through a reader written separately, as `tests/support/kindle.rs` does
   for KF8, and add it to the damaged files test.

## Tests

`cargo test` needs nothing else. To try a folder of your own EPUBs, checking text,
links and contents of every one:

```sh
LYCEUM_CORPUS=~/books cargo test --release --test conversion -- --ignored --nocapture
```
