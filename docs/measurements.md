# Measurements

Against other programs: see the [comparison](comparison.md).

2026-12-19, 16-thread laptop, 8 worker threads, warm file cache. Wall time of the
whole process. Books are public domain or private test copies; none is included.

## The converter

60 EPUBs, public domain and private, 8 threads, when these two writers were finished. For all 60, the text, the links and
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

## PDF to EPUB

47 PDFs (novels, textbooks, papers, scans; up to 1,100 pages), 8 threads: all
converted, EPUBCheck 5.4.0 without errors in all 47.

Paragraphs against the EPUB the PDF was made from (exact text of the whole
paragraph):

| PDF made by | Words found | Paragraphs, F1 |
|---|---|---|
| LaTeX | 0.979 | 0.853 |
| a converter, novel in English | 1.000 | 0.993 |
| a browser, novel in English | 1.000 | 0.953 |
| a converter, play in German | 1.000 | 0.911 |
| a converter, Hebrew with vowel signs | 0.980 | 0.884 |

## EPUB to PDF

61 EPUBs: 33,900 pages in 14 s, the sum of one run each. A 62nd, cut short, is
refused. Letters of the book missing in the PDF, by `pdftotext`: at most 0.04 % in
any book, apart from the parentheses that only show when furigana cannot be drawn.

| Book | Pages | Seconds |
|---|---|---|
| Alice in Wonderland | 97 | 0.06 |
| War and Peace | 1,740 | 0.6 |
| Shakespeare, complete | 5,160 | 1.1 |

EPUB to PDF and back to EPUB, five books: 99.99 % of the words, 99.9 % of them in the
same order.

## Pages of a printed edition

An EPUB without page marks gets estimated ones. Nine EPUBs that do mark the pages of
their edition, as if they did not:

| | Median error | Within 20 % |
|---|---|---|
| 1,800 characters a page for all | 23 % | 4 of 9 |
| 1,250 to 2,050, more for longer books | 7 % | 8 of 9 |

The rule was fitted to these same books. Editions of one text differ more than that:
the true density went from 1,165 to 2,458 characters a page.

## WebAssembly

Node 22, one thread, against the command with 8. The PDFs are the same bytes.

| | WebAssembly | Command |
|---|---|---|
| Alice, to PDF | 0.27 s | 0.06 s |
| War and Peace, to PDF | 4.0 s | 0.6 s |
| LaTeX novel, PDF to EPUB | 0.26 s | 0.08 s |

The file has 18 MB, 8 MB compressed.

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
