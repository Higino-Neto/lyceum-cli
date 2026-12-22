#!/usr/bin/env python3
"""Compares lyceum-cli with other converters on the same books.

    scripts/compare.py --books DIR --out DIR [--runs 3] [--only epub-pdf,...]

Fetches the public-domain books it needs into --books, runs every tool that is
installed, and prints Markdown tables: the time of the fastest run, the memory of
the largest process, the errors EPUBCheck finds, and the words of the source that
are missing in the result. PDFs made by others from a book whose text is known are
read back, and the paragraphs that come out whole are counted.

Tools are found on the PATH, or through LYCEUM_CLI, EBOOK_CONVERT, PANDOC, BOKO,
MUTOOL, SOFFICE and EPUBCHECK (a .jar). boko also reads the AZW3 files back. Needs GNU time and pdftotext.
"""
import argparse, collections, html, json, os, posixpath, re, shutil, subprocess, sys, tempfile, time, unicodedata, urllib.parse, urllib.request, zipfile
from pathlib import Path

GUTENBERG = "https://gutenberg.pglaf.org/cache/epub"
BOOKS = {
    "alice.epub": ("Alice in Wonderland", f"{GUTENBERG}/11/pg11-images-3.epub"),
    "pride.epub": ("Pride and Prejudice, 160 pictures", f"{GUTENBERG}/1342/pg1342-images-3.epub"),
    "war.epub": ("War and Peace", f"{GUTENBERG}/2600/pg2600-images-3.epub"),
    "shakespeare.epub": ("Shakespeare, complete", f"{GUTENBERG}/100/pg100-images-3.epub"),
    "calculus.pdf": ("Calculus Made Easy", "https://gutenberg.pglaf.org/3/3/2/8/33283/33283-pdf.pdf"),
}
EPUBS = ["alice.epub", "pride.epub", "war.epub", "shakespeare.epub"]
# (name, inputs, extension written)
TASKS = {
    "epub-epub": (EPUBS, "epub"),
    "epub-azw3": (EPUBS, "azw3"),
    "epub-pdf": (EPUBS, "pdf"),
    "epub-docx": (EPUBS, "docx"),
    "pdf-epub": (["calculus.pdf"], "epub"),
    "pdf-back": ([f"{b}-{t}.pdf" for b in ("alice", "pride", "war") for t in ("mupdf", "calibre")], "epub"),
    "docx-epub": (["alice.docx", "war.docx"], "epub"),
    "docx-pdf": (["alice.docx", "war.docx"], "pdf"),
}


def tool(variable, name):
    return os.environ.get(variable) or shutil.which(name)


def tools():
    """Name -> (command for input and output, pairs it can do)."""
    out = {}
    if ours := tool("LYCEUM_CLI", "lyceum-cli"):
        out["lyceum-cli"] = (lambda i, o: [ours, "convert", "-q", i, o], set(TASKS))
    if calibre := tool("EBOOK_CONVERT", "ebook-convert"):
        out["Calibre"] = (lambda i, o: [calibre, i, o], set(TASKS))
    if pandoc := tool("PANDOC", "pandoc"):
        out["Pandoc"] = (lambda i, o: [pandoc, i, "-o", o], {"epub-epub", "epub-docx", "docx-epub"})
    if boko := tool("BOKO", "boko"):
        out["boko"] = (lambda i, o: [boko, "convert", i, o], {"epub-epub", "epub-azw3"})
    if mutool := tool("MUTOOL", "mutool"):
        out["MuPDF"] = (lambda i, o: [mutool, "convert", "-o", o, i], {"epub-pdf"})
    if office := tool("SOFFICE", "soffice"):
        def libreoffice(i, o):
            profile = Path(o).parent / "office-profile"
            kind = Path(o).suffix[1:]
            return [office, f"-env:UserInstallation=file://{profile}", "--headless", "--convert-to", kind, "--outdir", str(Path(o).parent), i]
        out["LibreOffice"] = (libreoffice, {"docx-epub", "docx-pdf"})
    return out


def words(text):
    text = unicodedata.normalize("NFKC", text).replace("\u00ad", "").replace("’", "'")
    return collections.Counter(re.findall(r"[^\W_]+", text.lower()))


def plain(markup):
    markup = re.sub(r"(?s)<head\b.*?</head>|<!--.*?-->|<\?.*?\?>|<(script|style|annotation)\b.*?</\1>", "", markup)
    markup = re.sub(r"</?(p|div|h\d|li|td|th|tr|br|section|blockquote|dt|dd|figcaption|pre|nav|body)\b[^>]*>", " ", markup)
    return html.unescape(re.sub(r"<[^>]+>", "", markup))


def chapters(path):
    book = zipfile.ZipFile(path)
    container = book.read("META-INF/container.xml").decode("utf8")
    package = re.search(r'full-path="([^"]+)"', container)[1]
    opf = book.read(package).decode("utf8", "replace")
    items = {}
    for item in re.findall(r"<(?:\w+:)?item\b[^>]*>", opf):
        items[re.search(r'\bid="([^"]+)"', item)[1]] = (re.search(r'\bhref="([^"]+)"', item)[1], 'properties="nav' in item)
    out = []
    for ref in re.findall(r'<(?:\w+:)?itemref\b[^>]*idref="([^"]+)"', opf):
        href, nav = items[ref]
        if not nav:  # the contents page some writers add is not the book's text
            name = posixpath.normpath(posixpath.join(posixpath.dirname(package), urllib.parse.unquote(html.unescape(href))))
            out.append(book.read(name).decode("utf8", "replace"))
    return out


def epub_text(path):
    return " ".join(plain(markup) for markup in chapters(path))


def paragraphs(path):
    """Every block of text of an EPUB, as its bare words, counted."""
    out = collections.Counter()
    for markup in chapters(path):
        markup = re.sub(r"(?s)<head\b.*?</head>", "", markup)
        blocks = re.split(r"</?(?:p|div|h\d|li|td|th|tr|section|blockquote|dt|dd|figcaption|figure|pre|nav|body)\b[^>]*>", markup)
        for block in blocks:
            block = plain(re.sub(r"<br\b[^>]*>", " ", block))
            bare = " ".join(re.findall(r"[^\W_]+", unicodedata.normalize("NFKC", block).replace("\u00ad", "").lower()))
            if bare:
                out[bare] += 1
    return out


def whole_paragraphs(source, result):
    """F1 of the paragraphs that come out with exactly the words of the source."""
    before, after = paragraphs(source), paragraphs(result)
    same = sum((before & after).values())
    return f"{100 * 2 * same / max(1, sum(before.values()) + sum(after.values())):.1f} %"


def docx_text(path):
    markup = zipfile.ZipFile(path).read("word/document.xml").decode("utf8")
    markup = re.sub(r"</w:p>|<w:(tab|br)\b[^>]*>", " ", markup)
    return html.unescape(re.sub(r"<[^>]+>", "", markup))


def text(path):
    kind = Path(path).suffix
    if kind == ".epub":
        return epub_text(path)
    if kind == ".docx":
        return docx_text(path)
    if kind == ".pdf":
        raw = subprocess.run(["pdftotext", str(path), "-"], capture_output=True).stdout.decode("utf8", "replace")
        return re.sub(r"(\w)[-\u2010]\n(\w)", r"\1\2", raw)
    if kind == ".azw3" and (boko := tool("BOKO", "boko")):
        with tempfile.TemporaryDirectory() as folder:
            subprocess.run([boko, "convert", str(path), f"{folder}/book.txt"], check=True, capture_output=True)
            return Path(f"{folder}/book.txt").read_text("utf8")
    return None


def missing(source, result):
    """Share of the source's words that the result lacks, counted with repetition."""
    if (after := text(result)) is None:
        return "–"
    before = words(text(source))
    lost = sum((before - words(after)).values())
    return f"{100 * lost / max(1, sum(before.values())):.2f} %"


def epubcheck(path):
    jar = os.environ.get("EPUBCHECK")
    if not jar or Path(path).suffix != ".epub":
        return "–"
    run = subprocess.run(["java", "-jar", jar, "-q", str(path)], capture_output=True, text=True)
    return str(len(re.findall(r"^(?:ERROR|FATAL)", run.stdout + run.stderr, re.M)))


def structure(path):
    """What a reader steers by in an EPUB: contents, headings, pictures, links that lead somewhere."""
    book = zipfile.ZipFile(path)
    names = set(book.namelist())
    package = re.search(r'full-path="([^"]+)"', book.read("META-INF/container.xml").decode("utf8"))[1]
    folder = posixpath.dirname(package)
    opf = book.read(package).decode("utf8", "replace")
    items = {}
    contents = 0
    for item in re.findall(r"<(?:\w+:)?item\b[^>]*>", opf):
        href = urllib.parse.unquote(html.unescape(re.search(r'\bhref="([^"]+)"', item)[1]))
        name = posixpath.normpath(posixpath.join(folder, href))
        items[re.search(r'\bid="([^"]+)"', item)[1]] = (name, 'properties="nav' in item)
        if name in names and 'properties="nav' in item:
            nav = re.search(r'(?s)<nav\b[^>]*epub:type="toc".*?</nav>', book.read(name).decode("utf8", "replace"))
            contents = max(contents, len(re.findall(r"<a\b", nav[0])) if nav else 0)
        elif name in names and "application/x-dtbncx+xml" in item:
            contents = max(contents, len(re.findall(r"<(?:\w+:)?navPoint\b", book.read(name).decode("utf8", "replace"))))
    pages = {}
    for ref in re.findall(r'<(?:\w+:)?itemref\b[^>]*idref="([^"]+)"', opf):
        name, nav = items[ref]
        if not nav and name in names:
            pages[name] = book.read(name).decode("utf8", "replace")
    ids = {name: set(re.findall(r'\b(?:id|name)="([^"]+)"', markup)) for name, markup in pages.items()}
    good = dead = 0
    for name, markup in pages.items():
        for href in re.findall(r'<a\b[^>]*\bhref="([^"]+)"', markup):
            href = html.unescape(href)
            if re.match(r"[a-z][a-z0-9+.-]*:", href, re.I):
                continue
            file, _, anchor = href.partition("#")
            target = posixpath.normpath(posixpath.join(posixpath.dirname(name), urllib.parse.unquote(file))) if file else name
            if target in ids and (not anchor or urllib.parse.unquote(anchor) in ids[target]):
                good += 1
            elif target not in names or anchor:
                dead += 1
    markup = " ".join(pages.values())
    return {"contents": contents, "headings": len(re.findall(r"<h[1-6]\b", markup)),
            "pictures": len(re.findall(r"<(?:img|image)\b", markup)), "links": good, "dead links": dead}


def measure(command, output, runs, limit):
    """Seconds of the fastest run and megabytes of the largest process, or None."""
    best = None
    log = output.parent / "time"
    turn = 0
    while turn < runs:
        turn += 1
        output.unlink(missing_ok=True)
        started = time.perf_counter()
        try:
            run = subprocess.run(["/usr/bin/time", "-f", "%M", "-o", str(log), *command], capture_output=True, timeout=limit,
                                 env={**os.environ, "QT_QPA_PLATFORM": "offscreen"})
        except subprocess.TimeoutExpired:
            return None
        seconds = time.perf_counter() - started
        if run.returncode or not output.exists():
            print("  failed:", (run.stderr or run.stdout).decode("utf8", "replace")[-300:], file=sys.stderr)
            return None
        megabytes = float(log.read_text().split()[-1]) / 1024
        if best is None or seconds < best[0]:
            best = (seconds, megabytes)
        if seconds < 0.5:  # short runs vary more, and cost little
            runs = max(runs, 10)
        elif seconds > 5:
            break
    return best


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--books", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--limit", type=float, default=600, help="seconds allowed for one conversion")
    parser.add_argument("--only", help="tasks, separated by commas: " + ", ".join(TASKS))
    parser.add_argument("--json", type=Path, help="also write every number to this file")
    parser.add_argument("--tools", help="names as they appear in the tables, separated by commas")
    arguments = parser.parse_args()
    books, out = arguments.books.resolve(), arguments.out.resolve()
    books.mkdir(parents=True, exist_ok=True)
    out.mkdir(parents=True, exist_ok=True)
    for name, (_, address) in BOOKS.items():
        if not (books / name).exists():
            print("fetching", address, file=sys.stderr)
            urllib.request.urlretrieve(address, books / name)
    available = tools()
    if arguments.tools:
        available = {name: tool for name, tool in available.items() if name in arguments.tools.split(",")}
    # The DOCX inputs come from Pandoc, so that no contestant reads its own files.
    for name in ("alice", "war"):
        if not (books / f"{name}.docx").exists() and (pandoc := tool("PANDOC", "pandoc")):
            subprocess.run([pandoc, books / f"{name}.epub", "-o", books / f"{name}.docx"], check=True)
    # PDFs to read back, made by others too.
    for name in ("alice", "pride", "war"):
        makers = {"mupdf": ("MUTOOL", "mutool", lambda t, i, o: [t, "convert", "-o", o, i]),
                  "calibre": ("EBOOK_CONVERT", "ebook-convert", lambda t, i, o: [t, i, o])}
        for maker, (variable, program, command) in makers.items():
            made = books / f"{name}-{maker}.pdf"
            if not made.exists() and (found := tool(variable, program)):
                subprocess.run(command(found, books / f"{name}.epub", made), check=True, capture_output=True,
                               env={**os.environ, "QT_QPA_PLATFORM": "offscreen"})
    records = []
    wanted = arguments.only.split(",") if arguments.only else list(TASKS)
    for task in wanted:
        inputs, extension = TASKS[task]
        last = "Whole paragraphs" if task == "pdf-back" else "Words missing"
        print(f"\n### {task}\n\n| Book | Tool | Time | Memory | EPUBCheck errors | {last} |\n|---|---|---|---|---|---|")
        for name in inputs:
            if not (books / name).exists():
                continue
            origin = f"{Path(name).stem.split('-')[0]}.epub"
            title = (BOOKS.get(name) or BOOKS[origin])[0]
            if task == "pdf-back":
                title += ", PDF by " + {"mupdf": "MuPDF", "calibre": "Calibre"}[Path(name).stem.split("-")[1]]
            for label, (command, pairs) in available.items():
                if task not in pairs:
                    continue
                folder = out / label / task
                folder.mkdir(parents=True, exist_ok=True)
                output = folder / f"{Path(name).stem}.{extension}"
                best = measure([str(c) for c in command(str(books / name), str(output))], output, arguments.runs, arguments.limit)
                if best is None:
                    print(f"| {title} | {label} | failed | | | |", flush=True)
                    continue
                errors = epubcheck(output)
                if task == "pdf-back":
                    kept = whole_paragraphs(books / origin, output)
                else:
                    kept = missing(books / name, output)
                print(f"| {title} | {label} | {best[0]:.3f} s | {best[1]:.0f} MB | {errors} | {kept} |", flush=True)
                record = {"task": task, "book": title, "tool": label, "seconds": round(best[0], 4), "megabytes": round(best[1]),
                          "errors": errors, "kept": kept}
                if extension == "epub":
                    record["structure"] = structure(output)
                    source = books / origin  # also of the DOCX and PDF made from it
                    if source.exists():
                        record["source"] = structure(source)
                records.append(record)
                if arguments.json:
                    arguments.json.write_text(json.dumps(records, indent=1, ensure_ascii=False))


if __name__ == "__main__":
    main()
