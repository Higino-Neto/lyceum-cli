# Using it inside another program

Three ways, from the simplest. All of them take the same options and write the same
bytes for the same book.

| | Good for | You ship |
|---|---|---|
| The command | any language, servers, scripts | one file for each system |
| The Rust library | Rust programs | nothing more |
| WebAssembly | browsers, Node, where no binary may run | one `.wasm` file |

## The command

Download the binary for each system you support from the
[releases](https://github.com/Higino-Neto/lyceum-cli/releases) and put it next to
your program. It needs no runtime, no installed fonts, no settings folder and no
network. On Linux it is static: it runs on Debian, Alpine and an empty container
alike.

What it promises:

- **Files or pipes.** `lyceum-cli convert INPUT OUTPUT`, or a dash for standard input
  and output: `lyceum-cli convert --to epub - < book.pdf > book.epub`.
- **One line of JSON for each book** with `--json`, on standard output:

  ```json
  {"input":"a.pdf","output":"a.epub","format":"epub","seconds":0.084,"ok":true,"warnings":[]}
  {"input":"b.pdf","output":"b.epub","format":"epub","seconds":0.001,"ok":false,"error":{"exitCode":4,"code":"format","message":"…"}}
  ```

- **Exit status** 0 when every book was converted; 1 when one was not; 2 wrong usage;
  3 an input cannot be read; 4 a format that cannot be read or written; 6 an output
  cannot be written.
- **No half files.** The new book is written beside its destination and renamed.
- **The same bytes every time**, when `SOURCE_DATE_EPOCH` is set. Good for caches.

Books from strangers: a book never makes the command read another file or open a
connection. There is no time limit of its own, so give one to the process, as below.

### Python

```python
import json, subprocess

def convert(source, target, *options):
    run = subprocess.run(
        ["lyceum-cli", "convert", "--json", *options, source, target],
        capture_output=True, text=True, timeout=120,
    )
    if not run.stdout:
        raise RuntimeError(run.stderr.strip())
    report = json.loads(run.stdout)
    if not report["ok"]:
        raise RuntimeError(report["error"]["message"])
    return report["warnings"]

convert("book.pdf", "book.epub")
convert("book.epub", "book.pdf", "--page", "6x9in", "--font-size", "11")
```

### Node

```js
import { execFile } from "node:child_process";
import { promisify } from "node:util";

const run = promisify(execFile);
const { stdout } = await run("lyceum-cli", ["convert", "--json", "book.docx", "book.epub"], { timeout: 120_000 });
console.log(JSON.parse(stdout).warnings);
```

It rejects when the exit status is not 0; the report is then in `error.stdout`.

### A container

```dockerfile
FROM alpine
ADD https://github.com/Higino-Neto/lyceum-cli/releases/latest/download/lyceum-cli-x86_64-unknown-linux-musl.tar.gz /tmp/
RUN tar -xzf /tmp/lyceum-cli-*.tar.gz -C /tmp && mv /tmp/lyceum-cli-*/lyceum-cli /usr/local/bin/ && rm -r /tmp/lyceum-cli-*
```

## The Rust library

```toml
[dependencies]
lyceum-convert = { git = "https://github.com/Higino-Neto/lyceum-cli", tag = "v0.2.0" }
```

```rust
use lyceum_convert::{convert, Format, Options};

let mut options = Options::default();
options.set("text-size", "110")?;
let book = convert(&std::fs::read("book.epub")?, Format::Azw3, &options)?;
std::fs::write("book.azw3", &book.data)?;
for warning in &book.warnings {
    eprintln!("{warning}");
}
```

`read` and `write` are the two halves; the `Book` in between can be changed.
[Architecture](architecture.md) says what is in it.

## WebAssembly

Each release has two npm packages: `nodejs` and `web`.

```sh
npm install https://github.com/Higino-Neto/lyceum-cli/releases/latest/download/lyceum-convert-nodejs.tgz
```

```js
const fs = require("node:fs");
const { convert, Options } = require("lyceum-convert-nodejs");

const options = new Options();
options.set("text-size", "110");
const result = convert(fs.readFileSync("book.epub"), "azw3", options);
fs.writeFileSync("book.azw3", result.takeData());
```

In a browser the book never leaves the reader's machine:

```js
import init, { convert, Options } from "lyceum-convert-web";

await init();
const book = new Uint8Array(await file.arrayBuffer());
const result = convert(book, "epub", new Options());
const link = URL.createObjectURL(new Blob([result.takeData()], { type: "application/epub+zip" }));
```

It blocks while it works, so call it in a worker. It uses one thread, which makes
large PDFs several times slower than the command, and has no system fonts: give one
with `options.addFont(bytes)` for scripts the built-in fonts lack. The file has
18 MB, 8 MB compressed.

## Licence

MIT or Apache 2.0, at your choice: it can go inside a closed or a commercial program,
which only has to keep the notice. The fonts inside are under the SIL Open Font
License, which allows the same.
