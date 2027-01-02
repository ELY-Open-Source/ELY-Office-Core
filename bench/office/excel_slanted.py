"""excel_slanted.py <folder>: list the borders on the first page of every sheet of excel_slanted.ps1.

A line names its color and how far its upper end lies to the right of its lower one, in thousandths of its height.
"""
import sys
from pathlib import Path

import pymupdf

COLORS = {(1, 0, 0): "red", (0, 0, 1): "blue", (0, 1, 0): "green", (1, 0, 1): "pink"}


def borders(page):
    """Cell A1 has a black box. Eleven columns of its width fill the page, and lines beyond them are cut away."""
    drawn = [drawing["rect"] for drawing in page.get_drawings() if drawing.get("fill") == (0, 0, 0)]
    edges = sorted(rect.x0 for rect in drawn if rect.width < 1.5)
    limit = edges[0] + 11 * (edges[1] - edges[0])
    found = []
    for drawing in page.get_drawings():
        color = COLORS.get(tuple(drawing.get("color") or drawing.get("fill") or ()))
        rect = drawing["rect"]
        if color is None or rect.x0 > limit:
            continue
        kind, *ends = drawing["items"][0]
        if drawing["type"] == "s" and kind == "l" and rect.width > 1 and rect.height > 1:
            low, high = sorted(ends, key=lambda end: -end.y)
            found.append((round(high.y), low.x, color, round(1000 * (high.x - low.x) / (low.y - high.y))))
        elif drawing["type"] == "f" and kind == "re" and rect.width < 1.5 and rect.height > 5:
            found.append((round(rect.y0), rect.x0, color, 0))
    found.sort()
    return [f"{color}:{lean}" for _, _, color, lean in found]


def main(folder):
    rows = ["sheet\tborders"]
    for sheet, page in enumerate(list(pymupdf.open(folder / "slanted.pdf"))[::2]):
        rows.append(f"{sheet}\t" + " ".join(borders(page)))
    (folder / "slanted.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
