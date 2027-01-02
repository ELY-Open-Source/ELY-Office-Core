"""excel_line_styles.py <folder>: list where the upper borders of excel_line_styles.ps1 are drawn, in 1/600 inch.

Every line holds the scale of the page, the row of the cell, the height of the border's middle and, along it, the start and
the length of every drawn part. The double line is left out.
"""
import sys
from pathlib import Path

import numpy as np
import pymupdf


def runs(ink):
    edges = np.flatnonzero(np.diff(np.concatenate([[0], ink.astype(int), [0]])))
    return [(int(a), int(b - a)) for a, b in zip(edges[::2], edges[1::2])]


def main(folder):
    rows = ["scale\trow\tmiddle\tparts"]
    for scale in (50, 60, 63, 70, 75, 85, 90, 100, 110, 130, 150, 175):
        page = pymupdf.open(folder / f"styles-{scale}.pdf")[0]
        picture = page.get_pixmap(dpi=600, colorspace=pymupdf.csGRAY, alpha=False)
        ink = np.frombuffer(picture.samples, np.uint8).reshape(picture.height, picture.stride) < 128
        # The cells of column A, whose left border is the first ink of the page.
        left = int(np.flatnonzero(ink.any(0))[0])
        span = slice(left + scale * 30 // 100, left + scale * 380 // 100)
        sides = runs(ink[:, span].any(1))
        # Dots may be drawn apart from each other, upper and lower border take turns.
        for index, (top, height) in enumerate(sides[: 2 * 12 : 2]):
            middle = top + height // 2
            parts = runs(ink[middle, left : left + scale * 430 // 100])
            rows.append(f"{scale}\t{2 * index + 2}\t{middle}\t" + " ".join(f"{left + a}+{n}" for a, n in parts))
    (folder / "line_styles.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
