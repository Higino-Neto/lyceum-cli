# Principles

1. **The main formats done very well, the others well enough to save a
   book.** PDF, EPUB and DOCX come first. A format is added when the previous ones are
   solid.
2. **One model, no pair converters by default.** A reader produces the model, a
   writer consumes it. A dedicated A to B route needs a measurement showing that
   the model costs more than 25 % and more than 100 ms on real books.
3. **No silent loss.** Whatever a reader or writer cannot represent is reported.
   Speed never justifies losing text.
4. **Input is hostile.** Size, depth and time limits; no panic on broken files.
   Documents never make the converter read the disk or the network: a link to
   `file:///` or `https://` media is reported and left out.
5. **Pure Rust in the core**, so the same code runs natively and in WebAssembly.
   Faster native (C) codecs may be optional features, never a requirement.
6. **Clean provenance.** Other converters may be used as local test oracles. Their
   code is not copied, and none is a dependency.
7. **Claims are measured.** A speed or quality claim names the files, the machine
   and the command.
