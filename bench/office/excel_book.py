"""Write formula cases as XLSX with only the standard library, so that no reader checks its own writer."""
import csv
import re
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

from excel_cases import ERRORS, ROOT, fixture

MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
LINK = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
SHEET = "application/vnd.openxmlformats-officedocument.spreadsheetml"
BLOCK = 8
ACROSS = {"S": 20, "A": 16}
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'

with (ROOT / "specs/functions.tsv").open(encoding="utf-8", newline="") as _src:
    _rows = list(csv.DictReader(_src, delimiter="\t", quoting=csv.QUOTE_NONE))
PREFIX = {row["function"]: row["namespace"] for row in _rows if row["namespace"] not in ("builtin", "-")}
# LOG10 alone is a cell, TRUE and FALSE are values, and Excel stores the others here without a prefix.
PLAIN = ("LOG10", "TRUE", "FALSE", "LET", "LAMBDA", "ISO.CEILING", "NETWORKDAYS.INTL", "WORKDAY.INTL")
BARE = {row["function"]: "_xleta." + row["function"] for row in _rows if row["function"] not in PLAIN}


def column(index):
    name = ""
    while index:
        index, rest = divmod(index - 1, 26)
        name = chr(65 + rest) + name
    return name


def stored(formula):
    """The form a file holds: future functions, LAMBDA parameters and functions passed as values carry prefixes."""
    def outside(text):
        text = re.sub(r"\b([A-Z][A-Z0-9.]*)\(", lambda m: PREFIX.get(m[1], "") + m[0], text)
        text = re.sub(r"\[(v[a-z])\]", r"_xlop.\1", text)
        text = re.sub(r"(?<![\w.!:$#])([A-Z][A-Z0-9.]*)(?![\w.!:$(])", lambda m: BARE.get(m[1], m[1]), text)
        return re.sub(r"(?<!\.)\bv[a-z]\b", r"_xlpm.\g<0>", text)
    return "".join(part if part.startswith('"') else outside(part)
                   for part in re.split(r'("(?:[^"]|"")*")', formula[1:]))


def place(cases):
    """Give each case a cell: single results on sheet S, results that may spill in a block on sheet A."""
    used = {"S": 0, "A": 0}
    for group, function, formula, span in cases:
        sheet = "S" if span == (1, 1) else "A"
        size = 1 if sheet == "S" else BLOCK
        row, col = divmod(used[sheet], ACROSS[sheet])
        used[sheet] += 1
        yield sheet, row * size + 1, col * size + 1, function, formula


def cell(ref, value):
    if isinstance(value, bool):
        return f'<c r="{ref}" t="b"><v>{int(value)}</v></c>'
    if isinstance(value, (int, float)):
        return f'<c r="{ref}"><v>{value!r}</v></c>'
    if value in ERRORS:
        return f'<c r="{ref}" t="e"><v>{value}</v></c>'
    if value == "" or value.startswith('="'):
        source = escape(value[1:] or '""')
        return f'<c r="{ref}" t="str"><f>{source}</f></c>'
    return f'<c r="{ref}" t="inlineStr"><is><t xml:space="preserve">{escape(value)}</t></is></c>'


def sheet_xml(cells):
    rows = {}
    for (row, col), xml in cells:
        rows.setdefault(row, []).append((col, xml))
    body = "".join(f'<row r="{row}">' + "".join(xml for _, xml in sorted(line)) + "</row>"
                   for row, line in sorted(rows.items()))
    return f'{HEAD}<worksheet xmlns="{MAIN}"><sheetData>{body}</sheetData></worksheet>'


def inputs():
    for ref, value in fixture():
        letters, row = re.fullmatch(r"([A-Z]+)(\d+)", ref).groups()
        number = 0
        for letter in letters:
            number = number * 26 + ord(letter) - 64
        yield (int(row), number), cell(ref, value)


def write(path, placed, date1904=False, dynamic=True):
    sheets = {"D": list(inputs()), "S": [], "A": []}
    for sheet, row, col, _, formula in placed:
        ref = f"{column(col)}{row}"
        source = escape(stored(formula))
        kind = f' t="array" ref="{ref}"' if dynamic else ""
        sheets[sheet].append(((row, col), f'<c r="{ref}"{" cm=\"1\"" if dynamic else ""}><f{kind}>{source}</f></c>'))
    names = [name for name in sheets if sheets[name]]
    parts = {f"xl/worksheets/sheet{i}.xml": sheet_xml(sheets[name]) for i, name in enumerate(names, 1)}
    types = "".join(f'<Override PartName="/{part}" ContentType="{SHEET}.worksheet+xml"/>' for part in parts)
    links = "".join(f'<Relationship Id="rId{i}" Type="{LINK}/worksheet" Target="worksheets/sheet{i}.xml"/>'
                    for i in range(1, len(names) + 1))
    parts["xl/metadata.xml"] = (
        f'{HEAD}<metadata xmlns="{MAIN}" xmlns:xda="http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray">'
        '<metadataTypes count="1"><metadataType name="XLDAPR" minSupportedVersion="120000" copy="1" pasteAll="1" '
        'pasteValues="1" merge="1" splitFirst="1" rowColShift="1" clearFormats="1" clearComments="1" assign="1" '
        'coerce="1" cellMeta="1"/></metadataTypes><futureMetadata name="XLDAPR" count="1"><bk><extLst>'
        '<ext uri="{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}"><xda:dynamicArrayProperties fDynamic="1" fCollapsed="0"/>'
        '</ext></extLst></bk></futureMetadata><cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata></metadata>')
    parts["xl/workbook.xml"] = (
        f'{HEAD}<workbook xmlns="{MAIN}" xmlns:r="{LINK}"><workbookPr{" date1904=\"1\"" if date1904 else ""}/><sheets>'
        + "".join(f'<sheet name="{name}" sheetId="{i}" r:id="rId{i}"/>' for i, name in enumerate(names, 1))
        + '</sheets><calcPr calcId="191029"/></workbook>')
    parts["xl/_rels/workbook.xml.rels"] = (
        f'{HEAD}<Relationships xmlns="{PACKAGE}/relationships">{links}<Relationship Id="rId99" '
        f'Type="{LINK}/sheetMetadata" Target="metadata.xml"/></Relationships>')
    parts["_rels/.rels"] = (
        f'{HEAD}<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{LINK}/officeDocument" '
        'Target="xl/workbook.xml"/></Relationships>')
    parts["[Content_Types].xml"] = (
        f'{HEAD}<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" '
        'ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" '
        f'ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{SHEET}.sheet.main+xml"/>'
        f'<Override PartName="/xl/metadata.xml" ContentType="{SHEET}.sheetMetadata+xml"/>{types}</Types>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as out:
        for name, text in parts.items():
            out.writestr(name, text)
    return Path(path)
