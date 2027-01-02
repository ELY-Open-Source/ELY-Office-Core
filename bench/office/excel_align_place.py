"""excel_align_place.py <folder> align|indent: list where excel_align_place.ps1 and excel_indent.ps1 show the text of each cell.

Each line of a cell has the distance of its first letter to the middle of the left border in units of 1/600 inch.
"""
import sys
from itertools import groupby
from pathlib import Path

import pymupdf

UNITS = 600 / 72


def cells(path):
    for page in pymupdf.open(path):
        drawn = [drawing["rect"] for drawing in page.get_drawings()]
        # Every border has a second outline without width.
        upright = [(rect.x0 + rect.x1) / 2 for rect in drawn if rect.height > 15 and 0.3 < rect.width < 3]
        left, edges = min(upright), []
        for y in sorted(rect.y0 for rect in drawn if rect.width > 60 and rect.height < 3):
            if not edges or y - edges[-1] > 5:
                edges.append(y)
        spans = [s for block in page.get_text("rawdict")["blocks"] for line in block.get("lines", []) for s in line["spans"]]
        characters = [c for span in spans for c in span["chars"] if c["c"].strip()]
        for top, bottom in zip(edges, edges[1:]):
            own = sorted((c for c in characters if top < c["origin"][1] < bottom + 0.5), key=lambda c: c["origin"][1])
            lines = [list(line) for _, line in groupby(own, lambda c: round(c["origin"][1]))]
            yield [min(c["origin"][0] for c in line) - left for line in lines]


def main(folder, name):
    cases = (folder / f"{name}.tsv").read_text("utf8").splitlines()
    books = [folder / "align.pdf"] if name == "align" else [folder / f"indent{index}.pdf" for index in range(8)]
    found = [lines for book in books for lines in cells(book)]
    rows = [cases[0] + "\tplaces"]
    for case, lines in zip(cases[1:], found, strict=True):
        rows.append(case + "\t" + " ".join(f"{place * UNITS:.1f}" for place in lines))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]), sys.argv[2])
