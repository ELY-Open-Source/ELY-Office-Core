"""excel_print_sizes.py <folder>: list the type sizes of excel_print_sizes.ps1 in units of a printer with 600 dpi."""
import re
import sys
from pathlib import Path

import pymupdf

SIZES = [half / 2 for half in range(8, 61)]


def main(folder):
    rows = []
    for path in folder.glob("z*.pdf"):
        found = {}
        for number, page in enumerate(pymupdf.open(path)):
            lines = [line for block in page.get_text("dict")["blocks"] for line in block.get("lines", [])]
            for span in (span for line in lines for span in line["spans"]):
                key = span["font"].split("+")[-1][:5], number, round(span["origin"][1], 1)
                found[key] = round(span["size"] * 600 / 72)
        for font in ("Times", "Arial", "Calib"):
            units = [found[key] for key in sorted(found) if key[0] == font]
            scale = int(re.search(r"\d+", path.name)[0])
            rows.append([(scale, size, unit) for size, unit in zip(SIZES, units, strict=True)])
    if any(rows[i] != rows[i - i % 3] for i in range(len(rows))):
        raise SystemExit("the fonts differ")
    lines = [f"{scale}\t{size:g}\t{unit}" for row in sorted(rows[::3]) for scale, size, unit in row]
    (folder / "print_sizes.tsv").write_text("scale\tsize\tunits\n" + "\n".join(lines) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
