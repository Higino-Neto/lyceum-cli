# lyceum-convert for JavaScript

Converts e-books in Node or in the browser, where the book never leaves the reader's
machine: reads EPUB, PDF, Kindle (AZW3, KFX, MOBI), DOCX, DOC, FB2, HTML, Markdown and
more, and writes EPUB, AZW3, KFX, MOBI, PDF, DOCX, ODT, RTF, FB2, HTML and others.

`lyceum-convert-nodejs`:

```js
const fs = require("node:fs");
const { convert, Options } = require("lyceum-convert-nodejs");

const result = convert(fs.readFileSync("book.pdf"), "epub", new Options());
fs.writeFileSync("book.epub", result.takeData());
```

`lyceum-convert-web`:

```js
import init, { convert, Options } from "lyceum-convert-web";

await init();
const book = new Uint8Array(await file.arrayBuffer());
const result = convert(book, "epub", new Options());
```

It blocks while it works, so call it in a worker. It uses one thread, and large PDFs take
several times longer than with the command. The file has 18 MB, 8 MB compressed. The
formats of devices no longer made (LIT, LRF, PDB, PML, RB, SNB, TCR) are only in the
command and in the Rust library.

The interface may still change. The command, the options and the limits are in the
[repository](https://github.com/Higino-Neto/lyceum-cli).

MIT or Apache 2.0, at your choice. The fonts inside are under the SIL Open Font License.
