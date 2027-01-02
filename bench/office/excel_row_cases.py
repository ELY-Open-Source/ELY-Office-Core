"""excel_row_cases.py write|show: rows with one cell of each font in workbooks with other default fonts.

write makes the workbooks and jobs.json for excel_size.ps1, which asks Excel for the heights. Together with the rows of
excel_size_cases.py these are the answers in tests/excel/look/rows.tsv. Needs font_cases.py.
"""
import collections
import json
import sys
from pathlib import Path

import font_cases as f

out = Path(__file__).resolve().parents[2] / "bench/out/excel-rows/cases"
out.mkdir(parents=True, exist_ok=True)
FONTS = ["Calibri", "Arial", "Times New Roman", "Cambria", "SimSun", "DengXian", "Microsoft YaHei", "KaiTi", "Aptos Narrow"]
CASES = [(n, s, st, t) for n in FONTS for s in (11, 14, 20, 36) for st in ("", "b", "i") for t in ("x", "汉", "")]
BASES = [("Calibri", 11), ("SimSun", 11), ("DengXian", 11), ("Aptos Narrow", 11), ("Calibri", 6)]
if sys.argv[1] == "write":
    jobs = []
    for b, (base, bs) in enumerate(BASES):
        s = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
        fonts = f'<font><sz val="{bs}"/><name val="{base}"/></font>' + "".join(f'<font>{"<b/>" if st == "b" else "<i/>" if st == "i" else ""}<sz val="{sz}"/><name val="{n}"/></font>' for n, sz, st, _ in CASES)
        xfs = "".join(f'<xf fontId="{i}" applyFont="1" xfId="0"/>' for i in range(len(CASES) + 1))
        rows = "".join(f'<row r="{r}"><c r="A{r}" s="{r}"' + (f' t="inlineStr"><is><t>{c[3]}</t></is></c>' if c[3] else "/>") + "</row>" for r, c in enumerate(CASES, 1))
        p = out / f"b{b}.xlsx"
        f.pack(p, {"[Content_Types].xml": f.types(**{"xl/workbook.xml": "spreadsheetml.sheet.main", "xl/worksheets/sheet1.xml": "spreadsheetml.worksheet", "xl/styles.xml": "spreadsheetml.styles"}),
            "_rels/.rels": f.rels(("officeDocument", "xl/workbook.xml")), "xl/_rels/workbook.xml.rels": f.rels(("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml")),
            "xl/workbook.xml": f'<workbook {s} xmlns:r="{f.DOC}"><sheets><sheet name="Rows" sheetId="1" r:id="rId1"/></sheets></workbook>',
            "xl/styles.xml": f'<styleSheet {s}><fonts>{fonts}</fonts><fills><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders><border/></borders><cellStyleXfs><xf fontId="0"/></cellStyleXfs><cellXfs>{xfs}</cellXfs></styleSheet>',
            "xl/worksheets/sheet1.xml": f'<worksheet {s}><sheetData>{rows}</sheetData></worksheet>'})
        jobs.append(dict(path=str(p.resolve()), pdf=str((out / f"b{b}.pdf").resolve()), out=str((out / f"b{b}.json").resolve()), columns=1, rows=len(CASES) + 2))
    (out / "jobs.json").write_text(json.dumps(jobs)); print(len(CASES), "rows", len(jobs), "books"); sys.exit()
T = collections.defaultdict(dict)
for b, base in enumerate(BASES):
    d = json.load(open(out / f"b{b}.json", encoding="utf8")); print(base, "default", d["height"], "empty rows below", d["rows"][-2:])
    for c, h in zip(CASES, d["rows"]): T[c][base] = round(h * 2)
for n in FONTS:
    for s in (11, 14, 20, 36):
        print(n, s, " | ".join(f"{st or 'r'}{t or '-'} " + "/".join(str(T[(n, s, st, t)][b]) for b in BASES) for st in ("", "b", "i") for t in ("x", "汉", "")))
