"""excel_headings.py <folder>: list the headings and lines that excel_headings.ps1 shows on each page, for the first font.

All places are in units of 1/600 inch. Lines are the middles of the black ones that are 8 units thick, labels their left end
and baseline.
"""
import sys
from pathlib import Path

import pymupdf

UNITS = 600 / 72


def main(folder):
    cases = [line.split("\t") for line in (folder / "headings.tsv").read_text("utf8").splitlines()[1:]]
    rows = ["sheet\tscale\theadings\tgrid\tback\tfirst\tlast\tupright\tlevel\thair\tlabels"]
    for case, page in zip((case for case in cases if case[0] == "0"), pymupdf.open(folder / "headings0.pdf"), strict=True):
        filled = [d["rect"] for d in page.get_drawings() if d["type"] == "f" and d["fill"] == (0, 0, 0)]
        thick = lambda rect, size: 7.5 < getattr(rect, size) * UNITS < 8.5
        # Borders of cells are as thick at 100 percent, but lie on lines of the headings or of the grid.
        upright = sorted({round((r.x0 + r.x1) / 2 * UNITS) for r in filled if thick(r, "width") and r.height > r.width})
        level = sorted({round((r.y0 + r.y1) / 2 * UNITS) for r in filled if thick(r, "height") and r.width > r.height})
        hair = len({round(r.x0 * UNITS) for r in filled if r.width * UNITS < 1.5})
        spans = [s for block in page.get_text("dict")["blocks"] for line in block.get("lines", []) for s in line["spans"]]
        labels = [f"{s['text'].strip()}:{s['origin'][0] * UNITS:.0f}:{s['origin'][1] * UNITS:.0f}" for s in spans if s["text"].strip()[:1] not in ("x", "")]
        rows.append("\t".join([*case[3:], *(" ".join(map(str, places)) for places in (upright, level)), str(hair), " ".join(labels)]))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
