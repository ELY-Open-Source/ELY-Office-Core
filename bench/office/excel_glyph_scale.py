"""excel_glyph_scale.py <folder> <widths.tsv> <lines.tsv> <tracks.tsv>: what the pages of excel_glyph_scale.ps1 show.

The type size is rounded to 1/600 inch after the scale of the page, and the widths follow the rule in excel_glyphs.py at that
size. Wrapped lines break by these widths, so a page at another scale can break them elsewhere. Rows and columns are rounded
to whole units after the scale as well.
"""
import sys
from collections import defaultdict
from pathlib import Path

import pymupdf
from excel_glyphs import FILES, FONTS, widths
from fontTools.ttLib import TTFont

ZOOMS = (100, 110, 130, 90, 75, 63, 50)
SIZES = (10, 11, 16)
NAMES = {"Calibri": "Calibri", "ArialMT": "Arial", "TimesNewRomanPSMT": "Times New Roman"}
COLUMNS = (14, 17, 21, 26, 33, 41, 50, 62)
START = "The quick"
# The same columns at full size in 1/600 inch, from the rule in eoc-table/src/grid/metrics.rs.
COLUMN_UNITS = (673, 811, 995, 1225, 1547, 1915, 2329, 2881)


def units(size, zoom):
    return int(size * zoom / 100 * 600 / 72 + 0.5)


def glyph_rows(folder):
    rows = ["scale\tfont\tunits per em\tsize\tcharacter\tadvance\twidth\thdmx\tlinear from"]
    for zoom in ZOOMS:
        for shown, name in NAMES.items():
            font = TTFont(FONTS / FILES[name])
            names, metrics, per_em = font.getBestCmap(), font["hmtx"], font["head"].unitsPerEm
            device = font["hdmx"].hdmx if "hdmx" in font else {}
            linear = font["LTSH"].yPels if "LTSH" in font else {}
            found = widths(folder / f"glyphs-{zoom}.pdf", shown)
            for size in SIZES:
                em = units(size, zoom)
                for (seen, mark), steps in sorted(found.items()):
                    if seen != em:
                        continue
                    glyph, width = names[ord(mark)], sum(steps) / len(steps)
                    assert abs(width - round(width)) < 0.05, (name, zoom, size, mark, width)
                    table = device[em][glyph] if em in device else "-"
                    rows.append(f"{zoom}\t{name}\t{per_em}\t{size}\tU+{ord(mark):04X}\t{metrics[glyph][0]}\t{round(width)}\t{table}\t{linear.get(glyph, '-')}")
    return rows


def line_rows(folder):
    rows = ["scale\tfont\tsize\tcolumn width\tlines"]
    for zoom in ZOOMS:
        cells = defaultdict(list)
        for page in pymupdf.open(folder / f"wraps-{zoom}.pdf"):
            spans = [(round(s["origin"][0], 1), s["origin"][1], s) for b in page.get_text("dict")["blocks"] for l in b.get("lines", []) for s in l["spans"]]
            texts = []
            for _, y, span in sorted(spans, key=lambda item: item[:2]):
                if span["text"].startswith(START):
                    texts.append([])
                texts[-1].append((y, span))
            for text in texts:
                lines = defaultdict(str)
                for y, span in text:
                    lines[round(y)] += span["text"]
                first = text[0][1]
                size = min(SIZES, key=lambda size: abs(units(size, zoom) - first["size"] * 600 / 72))
                cells[NAMES[first["font"]], size].append([lines[y].strip() for y in sorted(lines)])
        for (name, size), found in cells.items():
            # Narrower columns break a text into more lines, and equal counts stand in the order of their first line.
            found.sort(key=lambda lines: (-len(lines), len(lines[0])))
            assert len(found) == len(COLUMNS), (zoom, name, size)
            rows.extend(f"{zoom}\t{name}\t{size}\t{column}\t{'|'.join(lines)}" for column, lines in zip(COLUMNS, found))
    return rows


def track_rows(folder):
    """Distances between equal rows and between the texts of neighboring columns, in 1/600 inch."""
    rows, full = ["kind\tscale\tat full size\tprinted"], {}
    for zoom in ZOOMS:
        steps, lefts = defaultdict(list), defaultdict(list)
        for page in pymupdf.open(folder / f"glyphs-{zoom}.pdf"):
            lines = defaultdict(set)
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    span = line["spans"][0]
                    size = min(SIZES, key=lambda size: abs(units(size, zoom) - span["size"] * 600 / 72))
                    lines[span["font"], size].add(round(span["origin"][1] * 600 / 72, 2))
            for key, found in lines.items():
                found = sorted(found)
                steps[key].extend(b - a for a, b in zip(found, found[1:]))
        for key, found in steps.items():
            # A text that the reader splits into two lines adds nothing, and a font change ends a run.
            usual = [step for step in found if step < 1.5 * min(found)]
            height = round(sum(usual) / len(usual))
            full.setdefault(key, height)
            rows.append(f"row\t{zoom}\t{full[key]}\t{height}")
        for number, page in enumerate(pymupdf.open(folder / f"wraps-{zoom}.pdf")):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", []):
                    span = line["spans"][0]
                    if span["text"].startswith(START) and span["font"] == "ArialMT" and round(span["size"] * 600 / 72) == units(10, zoom):
                        lefts[number].append(span["origin"][0] * 600 / 72)
        for left in lefts.values():
            left.sort()
            widths = [round(b - a) for a, b in zip(left, left[1:])]
            # Each width of the sheet stands for itself: the nearest one at full size is its own.
            for width in widths:
                own = min(COLUMN_UNITS, key=lambda at_full: abs(at_full * zoom / 100 - width))
                rows.append(f"column\t{zoom}\t{own}\t{width}")
    return rows


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    for out, rows in zip(sys.argv[2:], (glyph_rows(folder), line_rows(folder), track_rows(folder))):
        Path(out).write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")
        print(out, len(rows) - 1)
