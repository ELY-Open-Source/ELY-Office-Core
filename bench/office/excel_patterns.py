"""excel_patterns.py <folder>: list the tile of every pattern of excel_patterns.ps1, eight rows from the top of the page.

The tile is laid from the corner of the paper and has eight units of 1/600 inch at every scale.
"""
import re
import sys
from pathlib import Path

import pymupdf


def tiles(path):
    document = pymupdf.open(path)
    height = document[0].rect.height
    for number in range(1, document.xref_length()):
        entry = document.xref_object(number, compressed=True)
        if "/PatternType 1" not in entry:
            continue
        place = re.search(r"/Matrix\[1 0 0 1 0 ([\d.]+)\]/XStep \.96/YStep \.96", entry)
        if place is None or abs(float(place[1]) - height) > 0.01:
            raise SystemExit(f"another tile: {entry}")
        picture = pymupdf.Pixmap(document, int(re.search(r"/Image\d+ (\d+) 0 R", entry)[1]))
        rows = [picture.samples[y * picture.stride :: picture.n][:8] for y in range(8)]
        yield " ".join(f"{sum((value < 128) << (7 - x) for x, value in enumerate(row)):02x}" for row in rows)


def main(folder):
    found = [list(tiles(path)) for path in sorted(folder.glob("*.pdf"))]
    if any(other != found[0] for other in found):
        raise SystemExit("the scales differ")
    rows = [f"{index + 2}\t{tile}" for index, tile in enumerate(found[0])]
    (folder / "patterns.tsv").write_text("row\ttile\n" + "\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
