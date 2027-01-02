"""excel_banner.py <folder>: list the font of every header, footer and heading text in the pages of excel_banner.ps1."""
import sys
from pathlib import Path

import pymupdf

HEADINGS = {"1", "2", "A", "B"}
FAMILIES = {"Arial": "Arial", "CourierNew": "Courier New", "TimesNewRoman": "Times New Roman", "Verdana": "Verdana"}


def main(folder):
    rows = ["case\tkind\ttext\tfamily\tsize\tbold\titalic\tcolor"]
    for path in sorted(folder.glob("*.pdf")):
        page = pymupdf.open(path)[0]
        for block in page.get_text("dict")["blocks"]:
            for span in (span for line in block.get("lines", []) for span in line["spans"]):
                text, y = span["text"].strip(), span["origin"][1]
                if text in ("cell", "own"):
                    continue
                kind = "heading" if text in HEADINGS else "footer" if y > page.rect.height / 2 else "header"
                name = span["font"].replace(" ", "")
                family = next(shown for key, shown in FAMILIES.items() if name.startswith(key))
                # The font names of the file say more than its flags, since slanted text can be drawn from an upright font.
                bold, italic = "Bold" in name, "Ital" in name
                # Excel writes sizes in whole steps of its 600 dpi page.
                size = round(span["size"] * 2) / 2
                rows.append(f"{path.stem}\t{kind}\t{text}\t{family}\t{size:g}\t{bold}\t{italic}\t{span['color']:06X}")
    (folder / "banners.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
