# Measurements

2026-12-19, 16-thread laptop, 8 worker threads, warm file cache. Wall time of the
whole process. Books are public domain or private test copies; none is included.

## The converter

60 EPUBs, public domain and private, 8 threads. For all 60, the text, the links and
the contents of the AZW3 match the source (`corpus` test). A 61st file is a
truncated ZIP and is refused.

EPUBCheck 5.4.0 on the EPUBs written: 58 without errors. The other two use the
CSS property `direction`, as their sources do.

Best of 5 runs, in seconds, whole process:

| Book | Size | to EPUB | to AZW3 |
|---|---|---|---|
| The Time Machine | 0.5 MB | 0.02 | 0.06 |
| War and Peace, one file | 1.2 MB | 0.07 | 0.03 |
| Shakespeare, complete | 2.9 MB | 0.05 | 0.09 |
| Pride and Prejudice, illustrated | 24.9 MB | 0.05 | 0.08 |

## Cost of an intermediate model (EPUB to AZW3)

59 EPUBs, median of 7 runs each, in `experiments/lcm-routes`.

| Route | Sum of 59 books | Median against direct | Output |
|---|---|---|---|
| Direct | 5.09 s | 1.00 | reference |
| Through the model, in memory | 5.21 s | 1.03 | identical records, 59 of 59 |
| Write the file, read it back, convert | 5.83 s | 1.09 | identical records, 59 of 59 |
| Starting from a saved file | 5.01 s | 0.98 | identical records, 59 of 59 |

Size of the saved files: 1.06 times the EPUBs with zstd level 3 and 1.05 with
level 9 (sum of all books), so the file is not smaller than an EPUB.

Limits: the model in this experiment keeps the XHTML and CSS of the book. It says
nothing yet about PDF or DOCX as a source, or PDF as a target.

## Reading text from PDF in pure Rust

`experiments/pdf-text` (hayro 0.10) against `pdftotext -raw`, 13 PDFs with text.
Letters found in common: 99.8 % or more in 12, and 98.1 % in one where 5,851 glyphs have
no Unicode value. One thread is between 1.3 and 7 times faster than `pdftotext`; eight
threads read a 1,123-page book in 0.11 s. Three scanned PDFs have no text in either.

This covers reading glyphs only, not paragraphs, columns, titles or tables.
