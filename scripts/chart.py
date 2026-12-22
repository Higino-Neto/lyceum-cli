#!/usr/bin/env python3
"""Draws the charts of the README, docs/speed-light.svg and docs/speed-dark.svg,
from the numbers scripts/compare.py --json left in docs/comparison.json."""
import json
from pathlib import Path

DOCS = Path(__file__).resolve().parent.parent / "docs"
PANELS = [("docx-epub", "DOCX to EPUB"), ("epub-pdf", "EPUB to PDF"), ("pdf-back", "PDF to EPUB"), ("epub-azw3", "EPUB to Kindle (AZW3)")]
THEMES = {
    "light": dict(ink="#191919", soft="#666666", ours="#257de0", other="#c4c4c4", ground="#ffffff"),
    "dark": dict(ink="#efefef", soft="#9c9c9c", ours="#338ced", other="#555555", ground="#191919"),
}
records = json.loads((DOCS / "comparison.json").read_text())
WIDTH, LEFT, SPAN, ROW = 760, 118, 470, 24


def seconds(value):
    return f"{value:.2f} s" if value < 1 else f"{value:.1f} s"


def draw(colours):
    out, y = [], 34
    out.append(f'<text x="0" y="16" class="title">Seconds to convert War and Peace (570,000 words)</text>')
    for task, title in PANELS:
        rows = [r for r in records if r["task"] == task and r["book"].startswith("War and Peace") and "PDF by MuPDF" not in r["book"]]
        rows.sort(key=lambda r: r["seconds"])
        ours = next(r["seconds"] for r in rows if r["tool"] == "lyceum-cli")
        longest = max(r["seconds"] for r in rows)
        y += 26
        out.append(f'<text x="0" y="{y}" class="panel">{title}</text>')
        y += 8
        for r in rows:
            mine = r["tool"] == "lyceum-cli"
            width = max(2, SPAN * r["seconds"] / longest)
            times = "" if mine else f' <tspan class="soft">{r["seconds"] / ours:.0f}× the time</tspan>'
            out.append(f'<text x="{LEFT - 10}" y="{y + 16}" text-anchor="end" class="{"mine" if mine else "name"}">{r["tool"]}</text>')
            radius = min(4, width / 2)
            out.append(f'<path d="M{LEFT} {y + 4}h{width - radius:.1f}a{radius:.1f} {radius:.1f} 0 0 1 {radius:.1f} {radius:.1f}v{16 - 2 * radius:.1f}a{radius:.1f} {radius:.1f} 0 0 1 -{radius:.1f} {radius:.1f}h-{width - radius:.1f}z" fill="{colours["ours" if mine else "other"]}"/>')
            out.append(f'<text x="{LEFT + width + 8:.1f}" y="{y + 16}" class="{"mine" if mine else "name"}">{seconds(r["seconds"])}{times}</text>')
            y += ROW
    style = (f'text{{font:13px system-ui,-apple-system,"Segoe UI",sans-serif;fill:{colours["ink"]}}}'
             f'.title{{font-size:16px;font-weight:600}}.panel,.mine{{font-weight:600}}.soft{{fill:{colours["soft"]}}}')
    height = y + 10
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-16 -8 {WIDTH + 32} {height + 16}" width="{WIDTH + 32}" role="img" '
            f'aria-label="Bar chart: seconds each program takes to convert War and Peace"><style>{style}</style>'
            f'<rect x="-16" y="-8" width="{WIDTH + 32}" height="{height + 16}" rx="8" fill="{colours["ground"]}"/>{"".join(out)}</svg>\n')


for theme, colours in THEMES.items():
    (DOCS / f"speed-{theme}.svg").write_text(draw(colours))
