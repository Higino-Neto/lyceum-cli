#!/bin/sh
# Fails when an EPUB of 60 MB of pictures takes more than 45 MB of memory to convert.
# Usage: scripts/memory.sh target/release/lyceum-cli
set -eu
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
python3 - "$folder/big.epub" <<'PY'
import os, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as book:
    book.writestr("mimetype", "application/epub+zip")
    book.writestr("META-INF/container.xml", '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="p.opf" media-type="application/oebps-package+xml"/></rootfiles></container>')
    items = "".join(f'<item id="i{n}" href="{n}.jpg" media-type="image/jpeg"/>' for n in range(60))
    book.writestr("p.opf", f'<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="u"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="u">x</dc:identifier><dc:title>Big</dc:title><dc:language>en</dc:language></metadata><manifest><item id="t" href="t.xhtml" media-type="application/xhtml+xml"/>{items}</manifest><spine><itemref idref="t"/></spine></package>')
    pictures = "".join(f'<p><img src="{n}.jpg" alt=""/></p>' for n in range(60))
    book.writestr("t.xhtml", f'<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Big</title></head><body>{pictures}</body></html>')
    for n in range(60):
        book.writestr(f"{n}.jpg", b"\xff\xd8\xff" + os.urandom(1 << 20))
PY
/usr/bin/time -f %M -o "$folder/memory" "$1" convert -q --draw-cover no "$folder/big.epub" "$folder/out.epub"
taken=$(($(tail -1 "$folder/memory") / 1024))
echo "$taken MB for a book of 60 MB"
[ "$taken" -le 45 ]
