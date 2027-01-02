"""excel_glyphs.py <folder> <out.tsv>: the width of each character in the pages of excel_glyphs.ps1, in 1/600 inch.

Each text repeats one character 13 times. Excel's PDF writer leaves out small corrections, so only the distance over twelve
steps tells the width, never a single step.

All widths follow one rule. The type size is rounded to whole units first. Then the width is the entry of the hdmx table for
that size, or else the rounded width from the size on that the LTSH table names, or else the width after the hinting of
Windows before ClearType. A font whose PANOSE calls it monospaced gives Chinese characters twice their rounded half width.
"""
import sys
from collections import Counter, defaultdict
from pathlib import Path

import pymupdf
from fontTools.ttLib import TTFont

FONTS = Path("C:/Windows/Fonts")
FILES = {"Calibri": "calibri.ttf", "Arial": "arial.ttf", "Times New Roman": "times.ttf", "Verdana": "verdana.ttf", "Courier New": "cour.ttf",
         "Segoe UI": "segoeui.ttf", "SimHei": "simhei.ttf", "KaiTi": "simkai.ttf", "SimSun": "simsun.ttc", "DengXian": "Deng.ttf"}
SIZES = [8, 9, 10, 11, 12, 14, 18, 24]
STEPS = 12


def widths(path, name=None):
    """Type size in units and character to the distances of its texts, of one font or of all."""
    found = defaultdict(list)
    for page in pymupdf.open(path):
        for block in page.get_text("rawdict")["blocks"]:
            for line in block.get("lines", []):
                chars = [(c["c"], c["origin"][0], round(span["size"] * 600 / 72)) for span in line["spans"] if name in (None, span["font"]) for c in span["chars"]]
                if len(chars) == STEPS + 1 and len({c[0] for c in chars}) == 1:
                    found[chars[0][2], chars[0][0]].append((chars[-1][1] - chars[0][1]) * 600 / 72 / STEPS)
    return found


def main(folder, out):
    rows = ["font\tunits per em\tsize\tcharacter\tadvance\twidth\thdmx\tlinear from"]
    for name, file in FILES.items():
        font = TTFont(FONTS / file, fontNumber=0) if file.endswith("ttc") else TTFont(FONTS / file)
        names, metrics, per_em = font.getBestCmap(), font["hmtx"], font["head"].unitsPerEm
        device = font["hdmx"].hdmx if "hdmx" in font else {}
        linear = font["LTSH"].yPels if "LTSH" in font else {}
        found = widths(folder / f"{name.replace(' ', '')}.pdf")
        for size in SIZES:
            em = round(size * 600 / 72)
            for (units, mark), steps in sorted(found.items()):
                if units == em and ord(mark) in names:
                    glyph, width = names[ord(mark)], sum(steps) / len(steps)
                    assert abs(width - round(width)) < 0.05, (name, size, mark, width)
                    table = device[em][glyph] if em in device else "-"
                    rows.append(f"{name}\t{per_em}\t{size}\tU+{ord(mark):04X}\t{metrics[glyph][0]}\t{round(width)}\t{table}\t{linear.get(glyph, '-')}")
    out.write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")
    print(len(rows) - 1, Counter(row.split("\t")[0] for row in rows[1:]))


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
