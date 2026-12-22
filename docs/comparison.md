# Comparison with other converters

2026-12-22. AMD Ryzen 7 5800H (8 cores, 16 threads), 22 GB of memory, Fedora 44, warm
file cache, one conversion at a time.

| Program | Version |
|---|---|
| lyceum-cli | 0.2.0 |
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
scripts/compare.py --books books --out out --json docs/comparison.json
scripts/chart.py
```

- **Time**: the whole process, start-up included, the fastest of three runs. There are ten
  runs when they take less than half a second, and one when it takes more than five.
- **Against lyceum-cli**: how many times as long the program took.
- **Memory**: the most the largest process took. Programs that start others use more.
- **EPUBCheck errors**: in the EPUB written. The four EPUBs themselves have 1, 2, 1 and 1.
- **Words missing**: words of the source, counted with repetition, that are not in the
  result. boko reads the AZW3 files back and `pdftotext` the PDFs, whose own reading
  accounts for some of the few words missing.

The other programs were measured on a quiet machine, and lyceum-cli 0.2.0 hours later with
other work running on it, so its times are if anything too long. Run in turns with 0.1.0,
it takes the same time, except from DOCX to EPUB: *War and Peace* went from 0.16 to 0.21
seconds, the price of 40 MB less memory.

Every number is in [comparison.json](comparison.json). It measures time, validity and text. It does not measure how a page looks, and it was
made by the authors of one of the contestants: the script is there to be checked.

## In short

How many times as long as lyceum-cli each program took, over the conversions both can do:

| Program | Conversions | Least | Median | Most |
|---|---|---|---|---|
| Calibre | 27 | 6.2× | 34× | 169× |
| Pandoc | 10 | 4.3× | 50× | 495× |
| LibreOffice | 4 | 10× | 19× | 21× |
| MuPDF | 4 | 1.5× | 1.6× | 2.3× |
| boko | 8 | 0.2× | 1.3× | 2.8× |

boko is faster on the shortest book, and slower on the two longest.

## Structure

What a reader steers by, in the EPUBs written. From EPUB to EPUB, every program keeps all links,
and none leads nowhere.

| From | Program | Headings | Links that work | Links that lead nowhere |
|---|---|---|---|---|
| *War and Peace*, DOCX | the original | 387 | 382 | 0 |
| | lyceum-cli | 388 | 382 | 0 |
| | Calibre | 387 | 382 | 0 |
| | Pandoc | 389 | 382 | 0 |
| | LibreOffice | 0 | 0 | 0 |
| *Pride and Prejudice*, PDF by Calibre | the original | 66 | 166 | 0 |
| | lyceum-cli | 81 | 165 | 0 |
| | Calibre | 61 | 109 | 47 |

Where this converter is behind: from *Pride and Prejudice* as MuPDF
prints it, a PDF without an outline, it finds 29 of the 63 entries of the contents, and
Calibre 60.

## EPUB to EPUB

| Book | Program | Time | Against lyceum-cli | Memory | EPUBCheck errors | Words missing |
|---|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.008 s |  | 18 MB | 0 | 0.00 % |
| Alice in Wonderland | Calibre | 0.573 s | 72× | 108 MB | 57 | 0.00 % |
| Alice in Wonderland | Pandoc | 0.284 s | 36× | 165 MB | 14 | 0.00 % |
| Alice in Wonderland | boko | 0.006 s | 0.8× | 7 MB | 1 | 0.00 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.031 s |  | 31 MB | 0 | 0.00 % |
| Pride and Prejudice, 160 pictures | Calibre | 1.66 s | 53× | 150 MB | 123 | 0.00 % |
| Pride and Prejudice, 160 pictures | Pandoc | 2.02 s | 65× | 244 MB | 135 | 0.00 % |
| Pride and Prejudice, 160 pictures | boko | 0.031 s | 1.0× | 8 MB | 1 | 0.00 % |
| War and Peace | lyceum-cli | 0.027 s |  | 33 MB | 0 | 0.00 % |
| War and Peace | Calibre | 3.31 s | 121× | 149 MB | 57 | 0.00 % |
| War and Peace | Pandoc | 13.50 s | 495× | 473 MB | 384 | 0.00 % |
| War and Peace | boko | 0.076 s | 2.8× | 8 MB | 1 | 0.00 % |
| Shakespeare, complete | lyceum-cli | 0.058 s |  | 56 MB | 0 | 0.00 % |
| Shakespeare, complete | Calibre | 9.81 s | 169× | 367 MB | 57 | 0.00 % |
| Shakespeare, complete | Pandoc | 24.20 s | 416× | 807 MB | 843 | 0.00 % |
| Shakespeare, complete | boko | 0.123 s | 2.1× | 9 MB | 1 | 0.00 % |

## EPUB to AZW3

| Book | Program | Time | Against lyceum-cli | Memory | Words missing |
|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.033 s |  | 27 MB | 0.06 % |
| Alice in Wonderland | Calibre | 0.654 s | 20× | 136 MB | 0.04 % |
| Alice in Wonderland | boko | 0.008 s | 0.2× | 9 MB | 0.06 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.092 s |  | 51 MB | 0.01 % |
| Pride and Prejudice, 160 pictures | Calibre | 1.34 s | 15× | 212 MB | 0.01 % |
| Pride and Prejudice, 160 pictures | boko | 0.046 s | 0.5× | 39 MB | 0.01 % |
| War and Peace | lyceum-cli | 0.049 s |  | 39 MB | 0.00 % |
| War and Peace | Calibre | 3.75 s | 76× | 223 MB | 0.00 % |
| War and Peace | boko | 0.088 s | 1.8× | 40 MB | 0.00 % |
| Shakespeare, complete | lyceum-cli | 0.127 s |  | 82 MB | 0.00 % |
| Shakespeare, complete | Calibre | 12.92 s | 102× | 574 MB | 0.00 % |
| Shakespeare, complete | boko | 0.210 s | 1.7× | 71 MB | 0.00 % |

## EPUB to PDF

| Book | Program | Time | Against lyceum-cli | Memory | Words missing |
|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.060 s |  | 42 MB | 0.09 % |
| Alice in Wonderland | Calibre | 2.11 s | 35× | 262 MB | 0.07 % |
| Alice in Wonderland | MuPDF | 0.100 s | 1.7× | 32 MB | 0.07 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.280 s |  | 160 MB | 0.04 % |
| Pride and Prejudice, 160 pictures | Calibre | 3.60 s | 13× | 382 MB | 0.03 % |
| Pride and Prejudice, 160 pictures | MuPDF | 0.429 s | 1.5× | 88 MB | 0.04 % |
| War and Peace | lyceum-cli | 0.873 s |  | 168 MB | 0.03 % |
| War and Peace | Calibre | 29.33 s | 34× | 467 MB | 0.05 % |
| War and Peace | MuPDF | 1.42 s | 1.6× | 141 MB | 0.04 % |
| Shakespeare, complete | lyceum-cli | 1.51 s |  | 282 MB | 0.01 % |
| Shakespeare, complete | Calibre | 32.39 s | 21× | 729 MB | 0.02 % |
| Shakespeare, complete | MuPDF | 3.47 s | 2.3× | 249 MB | 0.01 % |

## EPUB to DOCX

| Book | Program | Time | Against lyceum-cli | Memory | Words missing |
|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.013 s |  | 18 MB | 0.00 % |
| Alice in Wonderland | Calibre | 1.25 s | 99× | 153 MB | 0.00 % |
| Alice in Wonderland | Pandoc | 0.179 s | 14× | 143 MB | 0.00 % |
| Pride and Prejudice, 160 pictures | lyceum-cli | 0.059 s |  | 37 MB | 0.00 % |
| Pride and Prejudice, 160 pictures | Calibre | 3.41 s | 57× | 182 MB | 0.00 % |
| Pride and Prejudice, 160 pictures | Pandoc | 1.49 s | 25× | 220 MB | 0.00 % |
| War and Peace | lyceum-cli | 0.113 s |  | 39 MB | 0.00 % |
| War and Peace | Calibre | 9.64 s | 85× | 305 MB | 0.00 % |
| War and Peace | Pandoc | 11.09 s | 98× | 322 MB | 0.00 % |
| Shakespeare, complete | lyceum-cli | 0.276 s |  | 86 MB | 0.00 % |
| Shakespeare, complete | Calibre | 39.57 s | 144× | 840 MB | 0.00 % |
| Shakespeare, complete | Pandoc | 19.21 s | 70× | 535 MB | 0.00 % |

## DOCX to EPUB

The DOCX files were written by Pandoc.

| Book | Program | Time | Against lyceum-cli | Memory | EPUBCheck errors | Words missing |
|---|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.086 s |  | 41 MB | 0 | 0.00 % |
| Alice in Wonderland | Calibre | 1.29 s | 15× | 148 MB | 0 | 0.00 % |
| Alice in Wonderland | Pandoc | 0.370 s | 4.3× | 191 MB | 0 | 0.00 % |
| Alice in Wonderland | LibreOffice | 1.80 s | 21× | 178 MB | 0 | 0.00 % |
| War and Peace | lyceum-cli | 0.257 s |  | 67 MB | 0 | 0.00 % |
| War and Peace | Calibre | 31.70 s | 123× | 480 MB | 0 | 0.00 % |
| War and Peace | Pandoc | 6.83 s | 27× | 550 MB | 0 | 0.00 % |
| War and Peace | LibreOffice | 5.40 s | 21× | 221 MB | 0 | 0.00 % |

## DOCX to PDF

| Book | Program | Time | Against lyceum-cli | Memory | Words missing |
|---|---|---|---|---|---|
| Alice in Wonderland | lyceum-cli | 0.116 s |  | 39 MB | 0.07 % |
| Alice in Wonderland | Calibre | 3.40 s | 29× | 263 MB | 0.07 % |
| Alice in Wonderland | LibreOffice | 1.90 s | 16× | 200 MB | 0.07 % |
| War and Peace | lyceum-cli | 0.953 s |  | 190 MB | 0.03 % |
| War and Peace | Calibre | 55.06 s | 58× | 557 MB | 0.04 % |
| War and Peace | LibreOffice | 9.60 s | 10× | 285 MB | 0.04 % |

## PDF to EPUB

Counting words says little here, since a good conversion takes out page numbers and
running titles. So books whose EPUB is known were made into PDFs by other programs and
read back. A paragraph counts when it comes out with exactly the words of the original,
no more and no fewer (F1 of all the blocks of text). Titles and captions count as
paragraphs too.

| Book | Program | Time | Against lyceum-cli | Memory | EPUBCheck errors | Whole paragraphs |
|---|---|---|---|---|---|---|
| Alice in Wonderland, PDF by MuPDF | lyceum-cli | 0.122 s |  | 45 MB | 0 | 92.4 % |
| Alice in Wonderland, PDF by MuPDF | Calibre | 1.80 s | 15× | 168 MB | 0 | 88.6 % |
| Alice in Wonderland, PDF by Calibre | lyceum-cli | 0.049 s |  | 35 MB | 0 | 94.0 % |
| Alice in Wonderland, PDF by Calibre | Calibre | 1.29 s | 27× | 168 MB | 0 | 87.7 % |
| Pride and Prejudice, PDF by MuPDF | lyceum-cli | 0.647 s |  | 302 MB | 0 | 90.0 % |
| Pride and Prejudice, PDF by MuPDF | Calibre | 5.75 s | 8.9× | 206 MB | 0 | 87.9 % |
| Pride and Prejudice, PDF by Calibre | lyceum-cli | 0.570 s |  | 285 MB | 0 | 91.6 % |
| Pride and Prejudice, PDF by Calibre | Calibre | 5.20 s | 9.1× | 214 MB | 60 | 87.7 % |
| War and Peace, PDF by MuPDF | lyceum-cli | 0.774 s |  | 260 MB | 0 | 99.0 % |
| War and Peace, PDF by MuPDF | Calibre | 15.98 s | 21× | 318 MB | 0 | 99.4 % |
| War and Peace, PDF by Calibre | lyceum-cli | 0.698 s |  | 209 MB | 0 | 97.7 % |
| War and Peace, PDF by Calibre | Calibre | 14.68 s | 21× | 316 MB | 50 | 99.3 % |

Calibre does better on *War and Peace*, this converter on the other two. From its own PDFs of the two longer ones, Calibre writes EPUBs with 50 and 60 errors.

A real textbook, *Calculus Made Easy*, set in LaTeX, 1.0 s against 6.2 s for Calibre:

| Program | Words of 4 letters or more missing | Formulas |
|---|---|---|
| lyceum-cli | 4.8 % | pictures of the formulas |
| Calibre | 5.0 % | their letters, as loose text that has lost the fractions |

Most of those words are the running titles, rightly left out. With formulas as pictures
they look as printed but cannot be searched or grow with the text: a choice, not a win.
