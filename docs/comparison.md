# Comparison with other converters

2026-12-22. AMD Ryzen 7 5800H (8 cores, 16 threads), 22 GB of memory, Fedora 44, warm
file cache, one conversion at a time.

| Program | Version |
|---|---|
| lyceum-cli | 0.1.0 |
| Calibre | 9.20.0 |
| Pandoc | 3.15 |
| boko | 0.6.0 |
| MuPDF | 1.28.2 |
| LibreOffice | 26.2.7 |
| EPUBCheck | 5.4.0 |

## Method

The books are in the public domain, from Project Gutenberg. Each program runs with its
own defaults, and only for the pairs of formats it handles. Repeat it with:

```sh
scripts/compare.py --books books --out out
```

- **Time**: the whole process, the fastest of three runs. After a run of more than 5 s
  there is no other.
- **Memory**: the most the largest process took. Programs that start others use more.
- **EPUBCheck errors**: in the EPUB written. The four EPUBs themselves have 1, 2, 1 and 1.
- **Words missing**: words of the source, counted with repetition, that are not in the
  result. boko reads the AZW3 files back and `pdftotext` the PDFs, whose own reading
  accounts for some of the few words missing.

It measures time, validity and text. It does not measure how a page looks, and it was
made by the authors of one of the contestants: the script is there to be checked.

## EPUB to EPUB

| Book | Program | Time | Memory | EPUBCheck errors | Words missing |
|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.01 s | 62 MB | 0 | 0.00 % |
| Alice in Wonderland | boko | 0.00 s | 7 MB | 1 | 0.00 % |
| Alice in Wonderland | Calibre | 0.56 s | 108 MB | 57 | 0.00 % |
| Alice in Wonderland | Pandoc | 0.28 s | 165 MB | 14 | 0.00 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.04 s | 222 MB | 0 | 0.00 % |
| Pride and Prejudice, 160 pictures | boko | 0.03 s | 8 MB | 1 | 0.00 % |
| Pride and Prejudice, 160 pictures | Calibre | 1.65 s | 150 MB | 123 | 0.00 % |
| Pride and Prejudice, 160 pictures | Pandoc | 2.02 s | 244 MB | 135 | 0.00 % |
| War and Peace | lyceum-cli | 0.02 s | 99 MB | 0 | 0.00 % |
| War and Peace | boko | 0.07 s | 8 MB | 1 | 0.00 % |
| War and Peace | Calibre | 3.33 s | 149 MB | 57 | 0.00 % |
| War and Peace | Pandoc | 13.47 s | 472 MB | 384 | 0.00 % |
| Shakespeare, complete | lyceum-cli | 0.06 s | 196 MB | 0 | 0.00 % |
| Shakespeare, complete | boko | 0.12 s | 9 MB | 1 | 0.00 % |
| Shakespeare, complete | Calibre | 9.79 s | 366 MB | 57 | 0.00 % |
| Shakespeare, complete | Pandoc | 25.50 s | 806 MB | 843 | 0.00 % |

## EPUB to AZW3

| Book | Program | Time | Memory | Words missing |
|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.02 s | 57 MB | 0.06 % |
| Alice in Wonderland | boko | 0.00 s | 9 MB | 0.06 % |
| Alice in Wonderland | Calibre | 0.77 s | 135 MB | 0.04 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.08 s | 211 MB | 0.01 % |
| Pride and Prejudice, 160 pictures | boko | 0.04 s | 39 MB | 0.01 % |
| Pride and Prejudice, 160 pictures | Calibre | 1.53 s | 213 MB | 0.01 % |
| War and Peace | lyceum-cli | 0.04 s | 87 MB | 0.00 % |
| War and Peace | boko | 0.08 s | 39 MB | 0.00 % |
| War and Peace | Calibre | 4.02 s | 223 MB | 0.00 % |
| Shakespeare, complete | lyceum-cli | 0.10 s | 203 MB | 0.00 % |
| Shakespeare, complete | boko | 0.21 s | 71 MB | 0.00 % |
| Shakespeare, complete | Calibre | 25.79 s | 574 MB | 0.00 % |

## EPUB to PDF

| Book | Program | Time | Memory | Words missing |
|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.05 s | 106 MB | 0.09 % |
| Alice in Wonderland | Calibre | 2.12 s | 263 MB | 0.07 % |
| Alice in Wonderland | MuPDF | 0.10 s | 32 MB | 0.07 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.21 s | 365 MB | 0.04 % |
| Pride and Prejudice, 160 pictures | Calibre | 3.59 s | 383 MB | 0.03 % |
| Pride and Prejudice, 160 pictures | MuPDF | 0.42 s | 89 MB | 0.04 % |
| War and Peace | lyceum-cli | 0.61 s | 292 MB | 0.03 % |
| War and Peace | Calibre | 29.10 s | 468 MB | 0.05 % |
| War and Peace | MuPDF | 1.42 s | 142 MB | 0.04 % |
| Shakespeare, complete | lyceum-cli | 1.07 s | 513 MB | 0.01 % |
| Shakespeare, complete | Calibre | 32.38 s | 730 MB | 0.02 % |
| Shakespeare, complete | MuPDF | 3.47 s | 248 MB | 0.01 % |

## EPUB to DOCX

| Book | Program | Time | Memory | Words missing |
|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.01 s | 47 MB | 0.00 % |
| Alice in Wonderland | Calibre | 1.26 s | 153 MB | 0.00 % |
| Alice in Wonderland | Pandoc | 0.18 s | 143 MB | 0.00 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.06 s | 211 MB | 0.00 % |
| Pride and Prejudice, 160 pictures | Calibre | 3.40 s | 182 MB | 0.00 % |
| Pride and Prejudice, 160 pictures | Pandoc | 1.48 s | 220 MB | 0.00 % |
| War and Peace | lyceum-cli | 0.09 s | 96 MB | 0.00 % |
| War and Peace | Calibre | 9.58 s | 305 MB | 0.00 % |
| War and Peace | Pandoc | 11.07 s | 322 MB | 0.00 % |
| Shakespeare, complete | lyceum-cli | 0.23 s | 269 MB | 0.00 % |
| Shakespeare, complete | Calibre | 39.86 s | 840 MB | 0.00 % |
| Shakespeare, complete | Pandoc | 19.40 s | 535 MB | 0.00 % |

## DOCX to EPUB

The DOCX files were written by Pandoc.

| Book | Program | Time | Memory | EPUBCheck errors | Words missing |
|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.05 s | 83 MB | 0 | 0.00 % |
| Alice in Wonderland | Calibre | 1.28 s | 149 MB | 0 | 0.00 % |
| Alice in Wonderland | Pandoc | 0.36 s | 191 MB | 0 | 0.00 % |
| Alice in Wonderland | LibreOffice | 1.80 s | 178 MB | 0 | 0.00 % |
| War and Peace | lyceum-cli | 0.15 s | 123 MB | 0 | 0.00 % |
| War and Peace | Calibre | 31.88 s | 481 MB | 0 | 0.00 % |
| War and Peace | Pandoc | 6.79 s | 550 MB | 0 | 0.00 % |
| War and Peace | LibreOffice | 5.40 s | 222 MB | 0 | 0.00 % |

## DOCX to PDF

| Book | Program | Time | Memory | Words missing |
|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.08 s | 78 MB | 0.07 % |
| Alice in Wonderland | Calibre | 3.41 s | 263 MB | 0.07 % |
| Alice in Wonderland | LibreOffice | 1.90 s | 201 MB | 0.07 % |
| War and Peace | lyceum-cli | 0.64 s | 370 MB | 0.03 % |
| War and Peace | Calibre | 54.51 s | 557 MB | 0.04 % |
| War and Peace | LibreOffice | 9.44 s | 285 MB | 0.04 % |

## PDF to EPUB

Counting words says little here, since a good conversion takes out page numbers and
running titles. So books whose EPUB is known were made into PDFs by other programs and
read back. A paragraph counts when it comes out with exactly the words of the original,
no more and no fewer (F1 of all the blocks of text). Titles and captions count as
paragraphs too.

| Book | Made | Program | Time | Memory | EPUBCheck errors | Whole paragraphs |
|---|---|---|---|---|---|---|
| Alice in Wonderland | PDF by MuPDF | lyceum-cli | 0.09 s | 117 MB | 0 | 92.4 % |
| Alice in Wonderland | PDF by MuPDF | Calibre | 1.81 s | 168 MB | 0 | 88.6 % |
| Alice in Wonderland | PDF by Calibre | lyceum-cli | 0.04 s | 120 MB | 0 | 94.0 % |
| Alice in Wonderland | PDF by Calibre | Calibre | 1.29 s | 168 MB | 0 | 87.7 % |
| Pride and Prejudice | PDF by MuPDF | lyceum-cli | 0.49 s | 581 MB | 0 | 90.0 % |
| Pride and Prejudice | PDF by MuPDF | Calibre | 5.71 s | 205 MB | 0 | 87.9 % |
| Pride and Prejudice | PDF by Calibre | lyceum-cli | 0.47 s | 536 MB | 0 | 91.6 % |
| Pride and Prejudice | PDF by Calibre | Calibre | 5.17 s | 214 MB | 60 | 87.7 % |
| War and Peace | PDF by MuPDF | lyceum-cli | 0.49 s | 443 MB | 0 | 99.0 % |
| War and Peace | PDF by MuPDF | Calibre | 15.89 s | 318 MB | 0 | 99.4 % |
| War and Peace | PDF by Calibre | lyceum-cli | 0.40 s | 323 MB | 0 | 97.7 % |
| War and Peace | PDF by Calibre | Calibre | 14.78 s | 316 MB | 50 | 99.3 % |

Calibre does better on *War and Peace*, this converter on the other two, with more
titles and pictures. From its own PDFs of the two longer ones, Calibre writes EPUBs with 50 and 60 errors.

A real textbook, *Calculus Made Easy*, set in LaTeX, 1.0 s against 6.2 s for Calibre:

| Program | Words of 4 letters or more missing | Formulas |
|---|---|---|
| lyceum-cli | 4.8 % | pictures of the formulas |
| Calibre | 5.0 % | their letters, as loose text that has lost the fractions |

Most of those words are the running titles, rightly left out. With formulas as pictures
they look as printed but cannot be searched or grow with the text: a choice, not a win.
