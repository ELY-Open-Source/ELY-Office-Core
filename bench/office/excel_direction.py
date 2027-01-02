"""excel_direction.py <folder>: list the side and the order that excel_direction.ps1 shows for each cell.

Every line is its side (L, R or C) and its characters from left to right without spaces: A for letters and digits of Arabic
and Hebrew, L for other letters, 9 for other digits, and the rest as they are. Equal ones stand once.
"""
import sys
from itertools import groupby
from pathlib import Path

import pymupdf


def kind(character):
    if "\u0590" <= character <= "\u08ff" or character >= "\ufb00":
        return "A"
    return "L" if character.isalpha() else "9" if character.isdigit() else character


def cells(document):
    for page in document:
        drawn = [drawing["rect"] for drawing in page.get_drawings()]
        upright = [rect for rect in drawn if rect.height > 20 and rect.width < 2]
        left, right = min(rect.x0 for rect in upright), max(rect.x1 for rect in upright)
        edges = []
        for y in sorted(rect.y0 for rect in drawn if rect.width > 100 and rect.height < 2):
            if not edges or y - edges[-1] > 5:
                edges.append(y)
        blocks = page.get_text("rawdict")["blocks"]
        spans = [span for block in blocks for line in block.get("lines", []) for span in line["spans"]]
        characters = [character for span in spans for character in span["chars"] if character["c"].strip()]
        for top, bottom in zip(edges, edges[1:]):
            own = [c for c in characters if top < c["origin"][1] < bottom + 0.5 and left < c["bbox"][0] < right]
            lines = []
            for _, line in groupby(sorted(own, key=lambda c: c["origin"][1]), lambda c: round(c["origin"][1] / 3)):
                line = sorted(line, key=lambda c: c["bbox"][0])
                lean = line[0]["bbox"][0] - left - (right - line[-1]["bbox"][2])
                side = "C" if abs(lean) < 16 else "L" if lean < 0 else "R"
                lines.append(side + "".join(key for key, _ in groupby(kind(c["c"]) for c in line)))
            yield lines


def main(folder):
    cases = (folder / "direction.tsv").read_text("utf8").splitlines()
    rows = [cases[0] + "\tlines"]
    for case, lines in zip(cases[1:], cells(pymupdf.open(folder / "direction.pdf")), strict=True):
        rows.append(case + "\t" + " ".join(lines))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
