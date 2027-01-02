"""excel_turned_order.py <folder>: list the order of the letters that excel_turned_order.ps1 shows for each quarter turn.

The signs are those of excel_direction.py, read along the line of the text. Other turns have no sign.
"""
import sys
from itertools import groupby
from pathlib import Path

import pymupdf
from excel_direction import kind


def edges(places):
    found = []
    for place in sorted(places):
        if not found or place - found[-1] > 8:
            found.append(place)
    return found


def cells(document):
    """Every cell of the pages, which follow each other downwards and are all divided like the first."""
    drawn = [drawing["rect"] for drawing in document[0].get_drawings()]
    lefts = edges(rect.x0 for rect in drawn if rect.height > 40 and rect.width < 3)
    tops = edges(rect.y0 for rect in drawn if rect.width > 30 and rect.height < 3)
    for page in document:
        lines = [line for block in page.get_text("rawdict")["blocks"] for line in block.get("lines", [])]
        letters = [(c["c"], c["origin"], line["dir"]) for line in lines for span in line["spans"] for c in span["chars"]]
        for top, bottom in zip(tops, tops[1:]):
            row = []
            for left, right in zip(lefts, lefts[1:]):
                own = [c for c in letters if c[0].strip() and left - 1 <= c[1][0] < right and top < c[1][1] <= bottom + 1]
                own.sort(key=lambda c: c[1][0] * c[2][0] + c[1][1] * c[2][1])
                row.append("".join(key for key, _ in groupby(kind(c[0]) for c in own)))
            yield row


def main(folder):
    cases = (folder / "turned.tsv").read_text("utf8").splitlines()
    shown = list(cells(pymupdf.open(folder / "turned.pdf")))
    rows = [cases[0] + "\tletters"]
    for case in cases[1:]:
        row, column, _, turn, *_ = case.split("\t")
        quarter = turn in ("90", "-90", "0")
        rows.append(case + "\t" + (shown[int(row) - 1][int(column) - 1] if quarter else ""))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
