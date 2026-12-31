import re

from gen.ooxml import DRAW, HEAD, REL, save, theme
from gen.wire import escape

MAIN = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
SHEET = "spreadsheetml."
HEADER, MONEY, DATE, BAND = 1, 2, 3, 4


def column(index):
    name = ""
    index += 1
    while index:
        index, rest = divmod(index - 1, 26)
        name = chr(65 + rest) + name
    return name


class Strings:
    def __init__(self):
        self.index = {}
        self.uses = 0

    def __call__(self, text):
        self.uses += 1
        return self.index.setdefault(text, len(self.index))

    def part(self):
        yield f'{HEAD}<sst xmlns="{MAIN}" count="{self.uses}" uniqueCount="{len(self.index)}">'
        for text in self.index:
            yield f"<si><t>{escape(text)}</t></si>"
        yield "</sst>"


class Cells:
    """Cell markup helpers bound to one shared string table."""

    def __init__(self):
        self.strings = Strings()

    def text(self, ref, value, style=0):
        mark = f' s="{style}"' if style else ""
        return f'<c r="{ref}"{mark} t="s"><v>{self.strings(value)}</v></c>'

    @staticmethod
    def number(ref, value, style=0):
        return f'<c r="{ref}" s="{style}"><v>{value}</v></c>' if style else f'<c r="{ref}"><v>{value}</v></c>'

    @staticmethod
    def formula(ref, code, value=None, style=0):
        """A `str` value is cached as text, or as an error when it starts with '#'. None leaves no cache."""
        kind = "" if not isinstance(value, str) else ' t="e"' if value.startswith("#") else ' t="str"'
        mark = f' s="{style}"' if style else ""
        cached = "" if value is None else f"<v>{escape(str(value))}</v>"
        return f'<c r="{ref}"{mark}{kind}><f>{escape(code)}</f>{cached}</c>'


def row(number, *cells):
    return f'<row r="{number}">{"".join(cells)}</row>'


def styles():
    fills = "".join(f'<fill><patternFill patternType="solid"><fgColor rgb="FF{c}"/><bgColor indexed="64"/></patternFill></fill>'
                    for c in ("D9E8EC", "F6EFE2"))
    return f"""{HEAD}<styleSheet xmlns="{MAIN}"><fonts count="2">
<font><sz val="11"/><name val="Calibri"/><family val="2"/></font>
<font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts>
<fills count="4"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>{fills}</fills>
<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
<cellXfs count="5"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
<xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/>
<xf numFmtId="4" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
<xf numFmtId="14" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/>
<xf numFmtId="3" fontId="0" fillId="3" borderId="0" xfId="0" applyNumberFormat="1" applyFill="1"/></cellXfs>
<cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"""


def worksheet(rows, *, size="", view="", columns="", after="", drawing=""):
    """Rows are 15 pt high, so 48 of them fill a portrait A4 page between the margins below."""
    size = f'<dimension ref="{size}"/>' if size else ""
    yield (f'{HEAD}<worksheet xmlns="{MAIN}" xmlns:r="{REL}">{size}{view}'
           f'<sheetFormatPr defaultRowHeight="15" customHeight="1"/>{columns}<sheetData>')
    yield from rows
    yield (f'</sheetData>{after}<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>'
           f'<pageSetup paperSize="9" orientation="portrait"/>{drawing}</worksheet>')


def printed(sheet, area, index=0):
    start, stop = area.split(":")
    fixed = ":".join(re.sub(r"([A-Z]+)(\d+)", r"$\1$\2", ref) for ref in (start, stop))
    return f'<definedName name="_xlnm.Print_Area" localSheetId="{index}">{sheet}!{fixed}</definedName>'


def chart(title, kind, categories, values, external=""):
    """`categories` and `values` are (reference, cached list) pairs."""
    points = "".join(f'<c:pt idx="{i}"><c:v>{escape(str(v))}</c:v></c:pt>' for i, v in enumerate(categories[1]))
    numbers = "".join(f'<c:pt idx="{i}"><c:v>{v}</c:v></c:pt>' for i, v in enumerate(values[1]))
    size = len(values[1])
    head = '<c:barDir val="col"/><c:grouping val="clustered"/>' if kind == "bar" else '<c:grouping val="standard"/>'
    tail = '<c:gapWidth val="150"/>' if kind == "bar" else '<c:marker val="1"/>'
    return f"""{HEAD}<c:chartSpace xmlns:c="{DRAW}/chart" xmlns:a="{DRAW}/main" xmlns:r="{REL}"><c:roundedCorners val="0"/>
<c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:rPr lang="zh-CN"/><a:t>{escape(title)}</a:t></a:r></a:p></c:rich>
</c:tx><c:overlay val="0"/></c:title><c:autoTitleDeleted val="0"/><c:plotArea><c:layout/><c:{kind}Chart>{head}<c:varyColors val="0"/>
<c:ser><c:idx val="0"/><c:order val="0"/><c:tx><c:v>{escape(title)}</c:v></c:tx>
<c:cat><c:strRef><c:f>{categories[0]}</c:f><c:strCache><c:ptCount val="{size}"/>{points}</c:strCache></c:strRef></c:cat>
<c:val><c:numRef><c:f>{values[0]}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{size}"/>{numbers}
</c:numCache></c:numRef></c:val></c:ser>{tail}<c:axId val="1"/><c:axId val="2"/></c:{kind}Chart>
<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/>
<c:tickLblPos val="nextTo"/><c:crossAx val="2"/><c:crosses val="autoZero"/></c:catAx>
<c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/>
<c:majorGridlines/><c:numFmt formatCode="General" sourceLinked="1"/><c:tickLblPos val="nextTo"/><c:crossAx val="1"/>
<c:crosses val="autoZero"/></c:valAx></c:plotArea><c:legend><c:legendPos val="b"/><c:overlay val="0"/></c:legend>
<c:plotVisOnly val="1"/><c:dispBlanksAs val="gap"/></c:chart>{external}</c:chartSpace>"""


def drawing(count):
    frames = "".join(f"""<xdr:twoCellAnchor><xdr:from><xdr:col>4</xdr:col><xdr:colOff>0</xdr:colOff>
<xdr:row>{18 * i}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>12</xdr:col><xdr:colOff>0</xdr:colOff>
<xdr:row>{18 * i + 16}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to><xdr:graphicFrame macro=""><xdr:nvGraphicFramePr>
<xdr:cNvPr id="{i + 2}" name="Chart {i + 1}"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>
<xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{DRAW}/chart">
<c:chart xmlns:c="{DRAW}/chart" r:id="rId{i + 1}"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/>
</xdr:twoCellAnchor>""" for i in range(count))
    return f'{HEAD}<xdr:wsDr xmlns:xdr="{DRAW}/spreadsheetDrawing" xmlns:a="{DRAW}/main" xmlns:r="{REL}">{frames}</xdr:wsDr>'


def write(archive, sheets, cells, *, names="", calc="", tail="", extra=None, links=(), sheet_links=None,
          part_links=None, kind="sheet.main"):
    """`sheets` maps names to worksheet iterables. `extra` maps part names to (content type, content)."""
    book = [f'{HEAD}<workbook xmlns="{MAIN}" xmlns:r="{REL}"><workbookPr/><sheets>']
    parts, kinds, relations = {}, {}, dict(part_links or {})
    rows = [("styles", "styles", "styles.xml"), ("theme", "theme", "theme/theme1.xml")]
    for i, (name, content) in enumerate(sheets.items(), 1):
        book.append(f'<sheet name="{escape(name)}" sheetId="{i}" r:id="sheet{i}"/>')
        part = f"xl/worksheets/sheet{i}.xml"
        parts[part], kinds[part] = content, SHEET + "worksheet"
        rows.append((f"sheet{i}", "worksheet", f"worksheets/sheet{i}.xml"))
        if sheet_links and name in sheet_links:
            relations[part] = sheet_links[name]
    book.append("</sheets>")
    if names:
        book.append(f"<definedNames>{names}</definedNames>")
    book.append(f'<calcPr calcId="191029"{calc}/>{tail}</workbook>')
    parts["xl/workbook.xml"], kinds["xl/workbook.xml"] = "".join(book), SHEET + kind
    parts["xl/styles.xml"], kinds["xl/styles.xml"] = styles(), SHEET + "styles"
    parts["xl/theme/theme1.xml"], kinds["xl/theme/theme1.xml"] = theme(), "theme"
    for name, (content_type, content) in (extra or {}).items():
        parts[name] = content
        if content_type:
            kinds[name] = content_type
    # This generator runs after the sheets above it, when the table is complete.
    parts["xl/sharedStrings.xml"], kinds["xl/sharedStrings.xml"] = cells.strings.part(), SHEET + "sharedStrings"
    rows.append(("strings", "sharedStrings", "sharedStrings.xml"))
    relations["xl/workbook.xml"] = [*rows, *links]
    save(archive, "xl/workbook.xml", kinds, parts, relations)
