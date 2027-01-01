"""excel_bars.py: list the data bars in the PDF of excel_icon_place.ps1 as shares of their cells, into tests/excel/look/bars.tsv."""
import collections
from pathlib import Path

import pymupdf

import excel_freeze

OUT = Path(__file__).resolve().parents[2] / "bench/out/excel-icons"
# Cells begin at the margins of the page. A bar has two lines of 0.96 pt on its left and one on its right.
LEFT, TOP, LINE = 50.4, 54.0, 0.96


def main():
    cases = [line.split("\t") for line in (OUT / "place.tsv").read_text().splitlines()[1:]]
    cases = [case for case in cases if case[0] == "bars"]
    pages = [page for page in pymupdf.open(OUT / "place.pdf")][3:6]
    rows = ["# column, rule, list of values, row, then the ends of the bar and the axis as shares of the cell"]
    first = 0
    for page in pages:
        text = [span for block in page.get_text("dict")["blocks"] for line in block.get("lines", []) for span in line["spans"]]
        lines = sorted({round(span["origin"][1], 1) for span in text if span["text"].strip()})
        height = (lines[-1] - lines[0]) / (len(lines) - 1)
        columns = min(11, len(cases) - first)
        bars, axes = collections.defaultdict(list), {}
        shapes = [(d["rect"], d["fill"]) for d in page.get_drawings() if d.get("fill")]
        shapes += [(pymupdf.Rect(i["bbox"]), None) for i in page.get_image_info()]
        for box, color in shapes:
            column = int(((box.x0 + box.x1) / 2 - LEFT) // 64.8)
            row = int(((box.y0 + box.y1) / 2 - TOP) // height)
            start = LEFT + 64.8 * column + 2 * LINE
            share = [(x - start) / (64.8 - 3 * LINE) for x in (box.x0, box.x1)]
            if color == (0.0, 0.0, 0.0):
                axes[column] = sum(share) / 2
            elif box.height > 8 and box.width > LINE + 0.05:
                bars[column, row].append(share)
        for column in range(columns):
            for row in range(10):
                found = bars.get((column, row))
                ends = "-\t-" if not found else f"{min(s[0] for s in found):.3f}\t{max(s[1] for s in found):.3f}"
                axis = f"{axes[column]:.3f}" if column in axes else "-"
                _, number, rule, values, *_ = cases[first + column]
                rows.append(f"{number}\t{rule}\t{values}\t{row + 1}\t{ends}\t{axis}")
        first += columns
    (OUT / "bars.tsv").write_text("\n".join(rows) + "\n", encoding="utf-8", newline="\n")
    excel_freeze.freeze(OUT / "bars.tsv")
    (OUT / "bars.xlsx").write_bytes((OUT / "place.xlsx").read_bytes())
    excel_freeze.freeze(OUT / "bars.xlsx")


if __name__ == "__main__":
    main()
