"""excel_size_cases.py make|ask|keep|all: ask Excel for column widths and row heights under several default fonts.

make writes one workbook for each default font and size, ask lets Excel list the sizes it uses on screen and export the
sheet as PDF, whose border lines give the sizes on paper. ask needs Excel. keep writes the widths on screen into the test data.
"""
import json
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "bench/out/excel-size"
OFFICE = ROOT.parents[1] / "office.py"
NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
FONTS = ["Calibri", "Arial", "Times New Roman", "Verdana", "Cambria", "Courier New", "Tahoma", "DengXian", "SimSun", "Microsoft YaHei"]
SIZES = [8, 9, 10, 11, 12, 14, 16, 20]
# None leaves the column to the default width of the sheet.
WIDTHS = [None, 1, 2.5, 5, 8.43, 8.7265625, 10, 13.7109375, 20.5]
# The fonts of the rows: none, then sizes of the same font and another font.
ROWS = [None, 6, 9, 14, 18, 24, 36]


def book(font, size):
    fonts = [f'<font><sz val="{s}"/><name val="{font}"/></font>' for s in [size] + ROWS[1:]]
    xfs = [f'<xf fontId="{i}" borderId="1" applyFont="1" applyBorder="1"/>' for i in range(len(fonts))]
    side = "".join(f'<{s} style="thin"/>' for s in ("left", "right", "top", "bottom"))
    styles = (f'<styleSheet xmlns="{NS}"><fonts>{"".join(fonts)}</fonts><fills><fill><patternFill patternType="none"/></fill>'
              f'<fill><patternFill patternType="gray125"/></fill></fills><borders><border/><border>{side}</border></borders>'
              f'<cellStyleXfs><xf fontId="0"/></cellStyleXfs><cellXfs><xf fontId="0" xfId="0"/>{"".join(xfs)}</cellXfs></styleSheet>')
    cols = "".join(f'<col min="{i}" max="{i}" width="{w}" customWidth="1"/>' for i, w in enumerate(WIDTHS, 1) if w)
    rows = "".join(f'<row r="{r}">' + "".join(f'<c r="{chr(64 + c)}{r}" s="{r}"' + (' t="inlineStr"><is><t>x</t></is></c>' if c == 1 else "/>")
                                              for c in range(1, len(WIDTHS) + 1)) + "</row>" for r in range(1, len(ROWS) + 1))
    sheet = (f'<worksheet xmlns="{NS}"><cols>{cols}</cols><sheetData>{rows}</sheetData>'
             '<pageMargins left="0.25" right="0.25" top="0.25" bottom="0.25" header="0" footer="0"/><pageSetup paperSize="8" orientation="landscape"/></worksheet>')
    kinds = {"workbook": "sheet.main", "worksheets/sheet1": "worksheet", "styles": "styles"}
    types = "".join(f'<Override PartName="/xl/{p}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.{k}+xml"/>' for p, k in kinds.items())
    links = "".join(f'<Relationship Id="rId{i}" Type="{REL}/{t}" Target="{p}"/>' for i, (t, p) in enumerate((("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml")), 1))
    return {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{types}</Types>',
        "_rels/.rels": f'<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": f'<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="Size" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="{PACKAGE}/relationships">{links}</Relationships>',
        "xl/styles.xml": styles, "xl/worksheets/sheet1.xml": sheet,
    }


def cases():
    return [(f"{font.replace(' ', '')}-{size}", font, size) for font in FONTS for size in SIZES]


def make():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, font, size in cases():
        with zipfile.ZipFile(OUT / f"{name}.xlsx", "w", zipfile.ZIP_DEFLATED) as out:
            for path, xml in book(font, size).items():
                out.writestr(path, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n' + xml)


def ask():
    jobs = [{"path": str(OUT / f"{n}.xlsx"), "pdf": str(OUT / f"{n}.pdf"), "out": str(OUT / f"{n}.json"), "columns": len(WIDTHS), "rows": len(ROWS)} for n, *_ in cases()]
    (OUT / "jobs.json").write_text(json.dumps(jobs), encoding="utf-8")
    subprocess.run([sys.executable, OFFICE, "excel", "1100", "pwsh", "-NoProfile", "-File", Path(__file__).with_name("excel_size.ps1"), "-Jobs", OUT / "jobs.json"], check=True)


def keep():
    """Every stored width with the digit of its font and the column, both in pixels of the screen."""
    answers = set()
    for name, *_ in cases():
        columns = json.loads((OUT / f"{name}.json").read_text("utf-8"))["columns"]
        # Excel names points. Its screen had two pixels for each.
        pixels = [round(points * 2) for _, points in columns]
        digit = pixels[WIDTHS.index(10)] // 10
        answers |= {(digit, width, count) for width, count in zip(WIDTHS, pixels) if width}
    lines = ["digit\twidth\tpixels"] + ["\t".join(map(str, row)) for row in sorted(answers)]
    (ROOT / "tests/excel/look/columns.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    for step in {"make": [make], "ask": [ask], "keep": [keep], "all": [make, ask, keep]}[sys.argv[1]]:
        step()
