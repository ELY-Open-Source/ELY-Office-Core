"""excel_look_cases.py make|ask|freeze|all: ask Excel how it reads stored fonts, colors, fills and runs of cells.

make writes one workbook from plain XML, ask lets Excel open it and lists what it shows for every cell, freeze keeps both
in tests/excel/look for crates/eoc/tests/cell_fonts.rs. ask needs Excel.
"""
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "bench/out/excel-look"
OFFICE = ROOT.parents[1] / "office.py"
NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
# Every slot differs, so an answer names its slot.
THEME = ["101820", "F0F4F8", "1F3A5F", "E8DCC4", "C0392B", "27AE60", "2980B9", "8E44AD", "F39C12", "16A085", "0B5FFF", "7A1FA2"]
SLOTS = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"]
TINTS = ["", "0.7999816888943144", "0.39997558519241921", "-0.249977111117893", "-0.499984740745262", "0.05", "1", "-1"]


def theme():
    colors = "".join(f'<a:{s}><a:srgbClr val="{c}"/></a:{s}>' for s, c in zip(SLOTS, THEME))
    fonts = "".join(f'<a:{k}Font><a:latin typeface="{f}"/><a:ea typeface=""/><a:cs typeface=""/></a:{k}Font>'
                    for k, f in (("major", "Georgia"), ("minor", "Verdana")))
    solid = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    line = f'<a:ln w="6350">{solid}</a:ln>'
    effect = "<a:effectStyle><a:effectLst/></a:effectStyle>"
    return (f'<a:theme xmlns:a="{A}" name="Probe"><a:themeElements><a:clrScheme name="Probe">{colors}</a:clrScheme>'
            f'<a:fontScheme name="Probe">{fonts}</a:fontScheme><a:fmtScheme name="Probe"><a:fillStyleLst>{solid * 3}</a:fillStyleLst>'
            f'<a:lnStyleLst>{line * 3}</a:lnStyleLst><a:effectStyleLst>{effect * 3}</a:effectStyleLst>'
            f'<a:bgFillStyleLst>{solid * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>')


def cases():
    """Name, font, fill, xf attributes, runs."""
    base = '<name val="Arial"/>'
    plain = [
        ("empty font", ""), ("size only", '<sz val="14"/>'), ("name only", base),
        ("minor scheme, other name", '<sz val="12"/><name val="Arial"/><scheme val="minor"/>'),
        ("major scheme, other name", '<sz val="12"/><name val="Arial"/><scheme val="major"/>'),
        ("scheme none", '<sz val="12"/><name val="Arial"/><scheme val="none"/>'),
        ("scheme without name", '<sz val="12"/><scheme val="minor"/>'),
        ("half size", f'<sz val="10.5"/>{base}'), ("odd size", f'<sz val="10.3"/>{base}'), ("small size", f'<sz val="1"/>{base}'),
        ("bold italic", f'<b/><i/><sz val="11"/>{base}'), ("bold off", f'<b val="0"/><i val="0"/><sz val="11"/>{base}'),
        ("strike", f'<strike/><sz val="11"/>{base}'), ("underline", f'<u/><sz val="11"/>{base}'),
        ("double", f'<u val="double"/><sz val="11"/>{base}'), ("accounting", f'<u val="singleAccounting"/><sz val="11"/>{base}'),
        ("super", f'<vertAlign val="superscript"/><sz val="11"/>{base}'), ("sub", f'<vertAlign val="subscript"/><sz val="11"/>{base}'),
        ("no color", f'<sz val="11"/>{base}'), ("auto color", f'<sz val="11"/><color auto="1"/>{base}'),
        ("rgb", f'<sz val="11"/><color rgb="FF336699"/>{base}'), ("rgb alpha 0", f'<sz val="11"/><color rgb="00336699"/>{base}'),
        ("rgb six digits", f'<sz val="11"/><color rgb="336699"/>{base}'),
        ("rgb tint", f'<sz val="11"/><color rgb="FF336699" tint="0.4"/>{base}'),
    ]
    for name, font in plain:
        yield name, font, None, "", None
    for slot in range(12):
        for tint in TINTS:
            color = f'theme="{slot}"' + (f' tint="{tint}"' if tint else "")
            solid = f'<patternFill patternType="solid"><fgColor {color}/><bgColor indexed="64"/></patternFill>'
            yield f"theme {slot} tint {tint or 0}", f'<sz val="11"/><color {color}/>{base}', solid, "", None
    for index in range(66):
        solid = f'<patternFill patternType="solid"><fgColor indexed="{index}"/><bgColor indexed="64"/></patternFill>'
        yield f"indexed {index}", f'<sz val="11"/><color indexed="{index}"/>{base}', solid, "", None
    styled = f'<i/><sz val="16"/><color rgb="FF00AA00"/>{base}'
    yield "applyFont 0", styled, None, 'applyFont="0"', None
    yield "other parent", styled, None, 'xfId="1"', None
    yield "other parent, applyFont 0", styled, None, 'xfId="1" applyFont="0"', None
    runs = [("no rPr", None), ("empty rPr", ""), ("bold", "<b/>"), ("size", '<sz val="20"/>'), ("name", '<rFont val="Courier New"/>'),
            ("color", '<color rgb="FFAA0000"/>'), ("theme", '<color theme="4" tint="-0.249977111117893"/>'),
            ("full", '<b/><i/><sz val="9"/><color rgb="FF0000AA"/><rFont val="Courier New"/>'),
            ("scheme", '<sz val="9"/><rFont val="Courier New"/><scheme val="minor"/>'), ("super", '<vertAlign val="superscript"/>')]
    for name, props in runs:
        yield f"run first: {name}", styled, None, "", [props, '<sz val="8"/><rFont val="Arial"/>']
        yield f"run second: {name}", styled, None, "", ['<sz val="8"/><rFont val="Arial"/>', props]


def make():
    fonts = ['<sz val="11"/><color theme="1"/><name val="Calibri"/><family val="2"/><scheme val="minor"/>',
             '<b/><sz val="18"/><color theme="5"/><name val="Courier New"/>']
    fills = ['<patternFill patternType="none"/>', '<patternFill patternType="gray125"/>']
    xfs = ['<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>']
    rows, names = [], []
    for name, font, fill, extra, runs in cases():
        fonts.append(font)
        if fill:
            fills.append(fill)
        attrs = extra if "xfId" in extra else f'xfId="0" {extra}'
        attrs = attrs if "applyFont" in attrs else f'{attrs} applyFont="1"'
        xfs.append(f'<xf numFmtId="0" fontId="{len(fonts) - 1}" fillId="{len(fills) - 1 if fill else 0}" borderId="0" applyFill="1" {attrs}/>')
        names.append(name)
        if runs:
            text = "".join(f"<r>{'' if p is None else f'<rPr>{p}</rPr>'}<t>{t}</t></r>" for p, t in zip(runs, ("AB", "CD")))
        else:
            text = "<t>ABCD</t>"
        row = len(names)
        rows.append(f'<row r="{row}"><c r="A{row}" s="{len(xfs) - 1}" t="inlineStr"><is>{text}</is></c></row>')
    rows.append(f'<row r="{len(names) + 1}"><c r="A{len(names) + 1}" t="inlineStr"><is><t>ABCD</t></is></c></row>')
    names.append("unstyled")
    styles = (f'<styleSheet xmlns="{NS}"><fonts count="{len(fonts)}">{"".join(f"<font>{f}</font>" for f in fonts)}</fonts>'
              f'<fills count="{len(fills)}">{"".join(f"<fill>{f}</fill>" for f in fills)}</fills><borders count="1"><border/></borders>'
              f'<cellStyleXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0"/></cellStyleXfs>'
              f'<cellXfs count="{len(xfs)}">{"".join(xfs)}</cellXfs><cellStyles count="2"><cellStyle name="Normal" xfId="0" builtinId="0"/>'
              f'<cellStyle name="Probe &amp; style" xfId="1"/></cellStyles></styleSheet>')
    kinds = {"workbook": "sheet.main", "worksheets/sheet1": "worksheet", "styles": "styles"}
    types = "".join(f'<Override PartName="/xl/{p}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.{k}+xml"/>' for p, k in kinds.items())
    parts = {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>{types}'
                               '<Override PartName="/xl/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>',
        "_rels/.rels": f'<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>',
        "xl/workbook.xml": f'<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="Look" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": f'<Relationships xmlns="{PACKAGE}/relationships">'
            + "".join(f'<Relationship Id="rId{i}" Type="{REL}/{t}" Target="{p}"/>' for i, (t, p) in enumerate((("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml"), ("theme", "theme/theme1.xml")), 1))
            + "</Relationships>",
        "xl/theme/theme1.xml": theme(), "xl/styles.xml": styles,
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{NS}"><sheetData>{"".join(rows)}</sheetData></worksheet>',
    }
    OUT.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(OUT / "fonts.xlsx", "w", zipfile.ZIP_DEFLATED) as book:
        for path, xml in parts.items():
            book.writestr(zipfile.ZipInfo(path, (2026, 1, 1, 0, 0, 0)), '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n' + xml)
    (OUT / "fonts.names").write_text("".join(n + "\n" for n in names), encoding="utf-8", newline="\n")


def ask():
    subprocess.run([sys.executable, OFFICE, "excel", "600", "pwsh", "-NoProfile", "-File", Path(__file__).with_name("excel_look.ps1"),
                    "-In", OUT / "fonts.xlsx", "-Out", OUT / "fonts.raw"], check=True)
    names = (OUT / "fonts.names").read_text("utf-8").splitlines()
    lines = (OUT / "fonts.raw").read_text("utf-8").splitlines()
    shown = [lines[0]] + [f"{names[int(line.split(chr(9), 1)[0]) - 1]}\t{line}" for line in lines[1:]]
    (OUT / "fonts.tsv").write_text("".join(s + "\n" for s in shown), encoding="utf-8", newline="\n")


def freeze():
    for suffix in ("xlsx", "tsv"):
        shutil.copyfile(OUT / f"fonts.{suffix}", ROOT / f"tests/excel/look/fonts.{suffix}")


if __name__ == "__main__":
    for step in {"make": [make], "ask": [ask], "freeze": [freeze], "all": [make, ask, freeze]}[sys.argv[1]]:
        step()
