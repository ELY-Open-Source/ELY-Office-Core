"""excel_centered.py <folder>: list how far excel_centered.ps1 shows each table beside the middle of its page, in 1/600 inch."""
import sys
from pathlib import Path

import pymupdf

UNITS = 600 / 72


def main(folder):
    cases = (folder / "centered.tsv").read_text("utf8").splitlines()
    rows = [cases[0] + "\tacross\tdown"]
    for case, page in zip(cases[1:], pymupdf.open(folder / "centered.pdf"), strict=True):
        filled = [d["rect"] for d in page.get_drawings() if d["type"] == "f"]
        upright = sorted((r.x0 + r.x1) / 2 * UNITS for r in filled if 7.5 < r.width * UNITS < 8.5 and r.height > r.width)
        level = sorted((r.y0 + r.y1) / 2 * UNITS for r in filled if 7.5 < r.height * UNITS < 8.5 and r.width > r.height)
        # Only a page with a frame shows where its table ends. The frame lies four units beside the edges.
        if upright:
            off = [places[0] / 2 + places[-1] / 2 - 4 - size * UNITS / 2 for places, size in ((upright, page.rect.width), (level, page.rect.height))]
            rows.append("\t".join([case, *(f"{value:.1f}" for value in off)]))
    (folder / "answers-centered.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
