"""excel_protection.py: ask Excel which cells are locked and which formulas are hidden, for each way a cell format can say so.

Each row of the sheet has one cell format. Run it through .tools/office.py, which starts Excel once.
"""
import itertools
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "bench/out/excel-protection"
OFFICE = ROOT.parents[1] / "office.py"
MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
APPLY = ["", ' applyProtection="0"', ' applyProtection="1"']
OWN = ["", "<protection/>", '<protection locked="0"/>', '<protection hidden="1"/>', '<protection locked="0" hidden="1"/>', '<protection locked="1" hidden="0"/>']
# The last three formats refer to a style that unlocks and hides.
PARENT = [0, 1]


def build(path):
    cases = list(itertools.product(PARENT, APPLY, OWN))
    xfs = ['<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>']
    for parent, apply, own in cases:
        xfs.append(f'<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="{parent}"{apply}>{own}</xf>')
    rows = "".join(f'<row r="{i}"><c r="A{i}" s="{i}"><f>1+{i}</f><v>{i + 1}</v></c></row>' for i in range(1, len(cases) + 1))
    parts = {
        "[Content_Types].xml": '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>',
        "_rels/.rels": f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": f'<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/styles" Target="styles.xml"/></Relationships>',
        "xl/styles.xml": f'<styleSheet xmlns="{MAIN}"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="0" fillId="0" borderId="0"><protection locked="0" hidden="1"/></xf></cellStyleXfs><cellXfs count="{len(xfs)}">{"".join(xfs)}</cellXfs><cellStyles count="2"><cellStyle name="Normal" xfId="0" builtinId="0"/><cellStyle name="Open" xfId="1"/></cellStyles></styleSheet>',
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{MAIN}"><sheetData>{rows}</sheetData><sheetProtection sheet="1"/></worksheet>',
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as book:
        for name, text in parts.items():
            book.writestr(zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0)), '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>' + text)
    return cases


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    books = [Path(p).resolve() for p in sys.argv[1:]]
    if not books:
        books = [OUT / "protection.xlsx"]
        for i, case in enumerate(build(books[0]), 1):
            print(i, *case)
    script = Path(__file__).with_name("excel_protection.ps1")
    subprocess.run([sys.executable, "-B", OFFICE, "excel", "300", "pwsh", "-NoProfile", "-File", script, "-Out", OUT / "answers.tsv", "-Books", ";".join(map(str, books))], check=True)
