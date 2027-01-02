"""excel_missing_normal.py <folder> [read]: workbooks whose Normal font is stated in many ways, for excel_missing_normal.ps1.

Every font is missing on a PC without the cloud fonts of Office, except for the installed ones at the end, which show what a
replacement would give by itself. read lists the fonts of the headings and of the cells on the pages of Excel, the sizes of
the heading row and of the first row in 1/600 inch, and the default height and the width of column A on screen in points.
"""
import sys
import zipfile
from pathlib import Path

MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
OFFICE = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
# Name, size, family, character set, stored default height, part of the theme that states the font, and whether
# the font has the text color of the theme, as the one of a new workbook.
CASES = [
    *[("Aptos Narrow", size, 2, None, 15) for size in (8, 9, 10, 11, 12, 14, 18, 24)],
    *[("Nowhere Sans", 11, family, None, 15) for family in (None, 0, 1, 2, 3, 4, 5)],
    *[("Nowhere Sans", 11, 2, charset, 15) for charset in (0, 1, 128, 129, 134, 136, 161, 204, 238, 177, 178, 222)],
    *[("Nowhere Serif", size, 1, None, 15) for size in (9, 14)],
    ("Nowhere Mono", 9, 3, None, 15),
    ("Nowhere Mono", 14, 3, None, 15),
    ("Aptos Narrow", 11, None, None, 15),
    ("Aptos Narrow", 11, 1, None, 15),
    *[("Aptos Narrow", 11, 2, None, height) for height in (14.4, 20, 12.75)],
    *[(name, 11, 2, None, 15) for name in ("Arial", "Times New Roman", "Courier New", "Segoe UI", "SimSun")],
    *[("Arial", size, 2, None, 15) for size in (8, 9, 10, 12, 14, 18, 24)],
    *[("Aptos Narrow", size, 2, None, 15, "minor") for size in (8, 9, 10, 11, 12, 14, 18, 24)],
    *[("Nowhere Sans", 11, family, None, 15, "minor") for family in (None, 1, 2, 3)],
    *[("Nowhere Sans", size, 1, None, 15, "minor") for size in (9, 14)],
    ("Nowhere Mono", 14, 3, None, 15, "minor"),
    ("Aptos Narrow", 11, 2, None, 15, "major"),
    *[(name, 11, 2, None, 15, "minor") for name in ("Arial", "Times New Roman", "Calibri")],
    *[("Aptos Narrow", size, 2, None, 15, "minor", True) for size in (8, 9, 10, 11, 12, 14, 18, 24)],
    *[("Nowhere Sans", 11, family, None, 15, "minor", True) for family in (None, 1, 2, 3)],
    *[("Nowhere Sans", size, family, None, 15, "minor", True) for size in (9, 14) for family in (1, 2, 3)],
    ("Aptos Narrow", 11, 2, None, 15, "major", True),
    ("Aptos Narrow", 11, 2, None, 15, None, True),
    *[(name, 11, 2, None, 15, "minor", True) for name in ("Arial", "Times New Roman", "Calibri", "Segoe UI")],
]
# What a theme needs besides its fonts.
COLORS = "".join(f'<a:{name}><a:srgbClr val="{value}"/></a:{name}>' for name, value in zip("dk1 lt1 dk2 lt2 accent1 accent2 accent3 accent4 accent5 accent6 hlink folHlink".split(), ("000000", "FFFFFF", "0E2841", "E8E8E8", "156082", "E97132", "196B24", "0F9ED5", "A02B93", "4EA72E", "467886", "96607D")))
FILL = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
DRAWING = "http://schemas.openxmlformats.org/drawingml/2006/main"


def theme(name):
    font = f'<a:latin typeface="{name}"/><a:ea typeface=""/><a:cs typeface=""/>'
    lines = "".join(f'<a:ln w="{width}">{FILL}</a:ln>' for width in (6350, 12700, 19050))
    effects = "<a:effectStyle><a:effectLst/></a:effectStyle>" * 3
    return f'<a:theme xmlns:a="{DRAWING}" name="Office"><a:themeElements><a:clrScheme name="Office">{COLORS}</a:clrScheme><a:fontScheme name="Office"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="Office"><a:fillStyleLst>{FILL * 3}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{FILL * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>'


def book(path, name, size, family, charset, height, scheme=None, colored=False):
    color = '<color theme="1"/>' if colored else ""
    font = f'<sz val="{size}"/>{color}<name val="{name}"/>'
    font += "" if family is None else f'<family val="{family}"/>'
    font += "" if charset is None else f'<charset val="{charset}"/>'
    font += "" if scheme is None else f'<scheme val="{scheme}"/>'
    rows = "".join(f'<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>x</t></is></c></row>' for r in range(1, 5))
    parts = {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>',
        "_rels/.rels": f'<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{OFFICE}/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": f'<workbook xmlns="{MAIN}" xmlns:r="{OFFICE}"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{OFFICE}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{OFFICE}/styles" Target="styles.xml"/><Relationship Id="rId3" Type="{OFFICE}/theme" Target="theme/theme1.xml"/></Relationships>',
        "xl/styles.xml": f'<styleSheet xmlns="{MAIN}"><fonts count="1"><font>{font}</font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>',
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{MAIN}"><sheetFormatPr defaultRowHeight="{height}"/><cols><col min="2" max="2" width="20.7109375" customWidth="1"/></cols><sheetData>{rows}</sheetData><printOptions headings="1" gridLines="1"/></worksheet>',
    }
    parts["xl/theme/theme1.xml"] = theme(name)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as out:
        for part, text in parts.items():
            out.writestr(zipfile.ZipInfo(part, (1980, 1, 1, 0, 0, 0)), '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + text)


def main(folder):
    folder.mkdir(parents=True, exist_ok=True)
    rows = ["book\tfont\tsize\tfamily\tcharset\tstored height\tscheme\tcolored"]
    for index, case in enumerate(CASES):
        book(folder / f"missing{index}.xlsx", *case)
        rows.append("\t".join([str(index), *("-" if value is None else str(value) for value in (*case, *(None, False)[len(case) - 5 :]))]))
    (folder / "missing.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


# The names that fonts have in a PDF.
NAMES = {"ArialMT": "Arial", "TimesNewRomanPSMT": "Times New Roman", "CourierNewPSMT": "Courier New", "SegoeUI": "Segoe UI"}


def read(folder):
    import pymupdf

    cases = (folder / "missing.tsv").read_text("utf8").splitlines()
    screen = [line.split("\t") for line in (folder / "screen.tsv").read_text("utf8").splitlines()[1:]]
    rows = [cases[0] + "\tlabels\tlabel size\tcells\theading row\trow 1\theight\tcolumn A"]
    for index, case in enumerate(cases[1:]):
        page = pymupdf.open(folder / f"missing{index}.pdf")[0]
        spans = [s for block in page.get_text("dict")["blocks"] for line in block.get("lines", []) for s in line["spans"]]
        # The first letter of a span is enough: A heads the first column, x fills the cells.
        label, cell = (next(s for s in spans if s["text"].strip().startswith(letter)) for letter in "Ax")
        fonts = ["SimSun" if not span["font"].isascii() else NAMES.get(span["font"], span["font"]) for span in (label, cell)]
        level = [d["rect"] for d in page.get_drawings() if d["type"] == "f" and d["rect"].width > d["rect"].height]
        edges = sorted({round((r.y0 + r.y1) / 2 * 600 / 72) for r in level if 7.5 < r.height * 600 / 72 < 8.5})
        sizes = [edges[1] - edges[0], edges[2] - edges[1]]
        rows.append("\t".join([case, fonts[0], f"{label['size']:.0f}", fonts[1], *map(str, sizes), screen[index][2], screen[index][4]]))
    (folder / "answers.tsv").write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    (read if sys.argv[2:] == ["read"] else main)(Path(sys.argv[1]))
