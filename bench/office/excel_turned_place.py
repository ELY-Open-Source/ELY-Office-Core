"""excel_turned_place.py <folder>: list where excel_turned_place.ps1 shows the lines of turned cells, in 1/600 inch.

Every cell lists the start of the baseline of each line from its upper left corner. Letters below each other list the first
one and the last one of every column.
"""
import sys
from pathlib import Path

import pymupdf

UNIT = 600 / 72
# Cells of the first column and the first row have borders, which show the edges.
ROWS = 5


def edges(places):
    found = []
    for place in sorted(places):
        if not found or place - found[-1] > 12:
            found.append(place)
    return found


def pages(document):
    for page in document:
        drawn = [drawing["rect"] for drawing in page.get_drawings()]
        lefts = edges(rect.x0 * UNIT for rect in drawn if rect.width < 2 and rect.height < 30)
        tops = edges(rect.y0 * UNIT for rect in drawn if rect.height < 2 and rect.width > 3)
        lines = []
        for block in page.get_text("rawdict")["blocks"]:
            for line in block.get("lines", []):
                letters = [c for span in line["spans"] for c in span["chars"] if c["c"].strip()]
                lines += [[(c["c"], *(v * UNIT for v in c["origin"])) for c in letters]] if letters else []
        yield lefts, tops, lines


def columns(letters, left, right, top, bottom):
    own = {}
    for letter, x, y in letters:
        if left <= x < right and top < y <= bottom + 2:
            own.setdefault(round((x - left) / 100), []).append((y, x))
    return [end for key in sorted(own) for end in (min(own[key]), max(own[key]))]


def main(folder):
    cases = [line.split("\t") for line in (folder / "turned_place.tsv").read_text("utf8").splitlines()]
    shown = list(pages(pymupdf.open(folder / "turned_place.pdf")))
    lefts = max((page[0] for page in shown), key=len)
    rows = ["\t".join(cases[0][3:] + ["width", "height", "places"])]
    for row, column, number, *case in cases[1:]:
        _, tops, lines = shown[(int(row) - 2) // ROWS]
        place = (int(row) - 2) % ROWS + 1
        left, right, top, bottom = *lefts[int(column) - 1 : int(column) + 1], *tops[place : place + 2]
        if case[1] == "-4166" and case[2] != "5":
            found = columns([c for line in lines for c in line], left, right, top, bottom)
            found = [(x, y) for y, x in found]
        else:
            first = next(i for i, line in enumerate(lines) if number in "".join(c[0] for c in line))
            second = lines[first + 1 : first + 2] if case[0] == "lines" and case[2] != "5" else []
            found = [line[0][1:] for line in lines[first : first + 1] + second]
        places = " ".join(f"{round(x - left)}/{round(y - top)}" for x, y in found)
        rows.append("\t".join([*case, str(round(right - left)), str(round(bottom - top)), places]))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
