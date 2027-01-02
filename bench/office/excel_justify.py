"""excel_justify.py <folder>: list the baselines of the wrapped texts of excel_justify.ps1, in 1/600 inch from the upper edge
of their cells, and how far the ends of each line lie from the edges of a cell that is aligned to the right.
"""
import sys
from collections import defaultdict
from pathlib import Path

import pymupdf

UNIT = 600 / 72
# Fills lie this far to the right of and below the cells.
SHIFT = 4


def spots(page, *colors):
    drawn = (drawing for drawing in page.get_drawings() if drawing["type"] == "f")
    return [drawing["rect"] * UNIT for drawing in drawn if tuple(drawing["fill"]) in colors]


def main(folder):
    cases = [line.split("\t") for line in (folder / "justify.tsv").read_text("utf8").splitlines()[1:]]
    rows, number = ["font\tsize\ttext\tvertical\theight\tbaselines\tright"], 0
    for page in pymupdf.open(folder / "justify-100.pdf"):
        edges = sorted({round(edge) for rect in spots(page, (0, 1, 0), (0, 0, 1)) for edge in (rect.x0, rect.x1)})
        lefts = [edge for index, edge in enumerate(edges) if index == 0 or edge - edges[index - 1] > 20]
        letters = [c for block in page.get_text("rawdict")["blocks"] for line in block.get("lines", []) for span in line["spans"] for c in span["chars"]]
        letters = [(c["origin"][1] * UNIT, c["origin"][0] * UNIT, c["bbox"][2] * UNIT) for c in letters if c["c"].strip()]
        # One fill covers all rows of a page.
        for fill in spots(page, (1, 1, 0)):
            count = round(fill.height / 619)
            for index in range(count):
                top = fill.y0 + fill.height * index / count
                bottom = fill.y0 + fill.height * (index + 1) / count
                lines = defaultdict(list)
                for y, x, end in letters:
                    if top - 2 <= y < bottom - 2 and lefts[2] <= x < lefts[3]:
                        lines[round(y - top + SHIFT)].append((x, end))
                right = [round(lefts[3] - max(end for _, end in line)) for _, line in sorted(lines.items())]
                _, font, size, text, vertical = cases[number]
                number += 1
                places = [" ".join(map(str, values)) for values in (sorted(lines), right)]
                rows.append("\t".join([font, size, text.rstrip(), vertical, str(round(bottom - top)), *places]))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
