from xml.sax.saxutils import escape, quoteattr

from fixtures.office import LABELS, package, relationships


SHEET = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
DRAW = "http://schemas.openxmlformats.org/drawingml/2006"
MIME = "application/vnd.openxmlformats-officedocument."
HEADERS = tuple(LABELS[key] for key in ("group_label", "qty_label", "price_label", "amount_label"))
ROWS = (("A", 2, 12500, 25000), ("B", 3, 4000, 12000), ("A", 1, 8000, 8000))


def _text(ref, value):
    return f'<c r="{ref}" t="inlineStr"><is><t>{escape(value)}</t></is></c>'


def _data():
    header = "".join(_text(col + "1", name) for col, name in zip("ABCD", HEADERS))
    rows = [f'<row r="1">{header}</row>']
    for n, (group, quantity, price, amount) in enumerate(ROWS, 2):
        rows.append(
            f'<row r="{n}">{_text(f"A{n}", group)}'
            f'<c r="B{n}"><v>{quantity}</v></c><c r="C{n}"><v>{price}</v></c>'
            f'<c r="D{n}"><f>B{n}*C{n}</f><v>{amount}</v></c></row>'
        )
    return f'<worksheet xmlns="{SHEET}"><sheetData>{"".join(rows)}</sheetData></worksheet>'


def _summary(cached):
    value = "<v>7</v>" if cached else ""
    return f"""<worksheet xmlns="{SHEET}" xmlns:r="{REL}">
  <sheetData>
    <row r="1">{_text("A1", LABELS["total_label"])}<c r="B1"><f>SUM(Data!D2:D4)</f><v>45000</v></c></row>
    <row r="2">{_text("A2", LABELS["rate_label"])}<c r="B2"><f>[1]Rates!$A$1</f>{value}</c></row>
  </sheetData>
  <drawing r:id="rId1"/>
</worksheet>"""


def _external(cached):
    data = (
        '<sheetDataSet><sheetData sheetId="0"><row r="1"><cell r="A1" t="n"><v>7</v></cell>'
        '</row></sheetData></sheetDataSet>'
    ) if cached else ""
    return f"""<externalLink xmlns="{SHEET}" xmlns:r="{REL}">
  <externalBook r:id="rId1"><sheetNames><sheetName val="Rates"/></sheetNames>{data}</externalBook>
</externalLink>"""


def _drawing():
    return f"""<xdr:wsDr xmlns:xdr="{DRAW}/spreadsheetDrawing" xmlns:a="{DRAW}/main"
    xmlns:c="{DRAW}/chart" xmlns:r="{REL}">
  <xdr:oneCellAnchor>
    <xdr:from>
      <xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>3</xdr:row><xdr:rowOff>0</xdr:rowOff>
    </xdr:from>
    <xdr:ext cx="4572000" cy="2743200"/>
    <xdr:graphicFrame>
      <xdr:nvGraphicFramePr>
        <xdr:cNvPr id="2" name={quoteattr(HEADERS[3])}/><xdr:cNvGraphicFramePr/>
      </xdr:nvGraphicFramePr>
      <xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm>
      <a:graphic><a:graphicData uri="{DRAW}/chart"><c:chart r:id="rId1"/></a:graphicData></a:graphic>
    </xdr:graphicFrame>
    <xdr:clientData/>
  </xdr:oneCellAnchor>
</xdr:wsDr>"""


def _points(column):
    return "".join(f'<c:pt idx="{i}"><c:v>{row[column]}</c:v></c:pt>' for i, row in enumerate(ROWS))


def _chart():
    return f"""<c:chartSpace xmlns:c="{DRAW}/chart">
  <c:chart><c:plotArea>
    <c:barChart>
      <c:barDir val="col"/><c:grouping val="clustered"/>
      <c:ser>
        <c:idx val="0"/><c:order val="0"/><c:tx><c:v>{escape(HEADERS[3])}</c:v></c:tx>
        <c:cat><c:strRef><c:f>Data!$A$2:$A$4</c:f>
          <c:strCache><c:ptCount val="3"/>{_points(0)}</c:strCache>
        </c:strRef></c:cat>
        <c:val><c:numRef><c:f>Data!$D$2:$D$4</c:f>
          <c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="3"/>{_points(3)}</c:numCache>
        </c:numRef></c:val>
      </c:ser>
      <c:axId val="1"/><c:axId val="2"/>
    </c:barChart>
    <c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
    <c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>
  </c:plotArea></c:chart>
</c:chartSpace>"""


def _pivot_cache():
    numbers = "".join(
        f'<cacheField name={quoteattr(label)}><sharedItems containsSemiMixedTypes="0" '
        'containsString="0" containsNumber="1" containsInteger="1"/></cacheField>'
        for label in HEADERS[1:]
    )
    return f"""<pivotCacheDefinition xmlns="{SHEET}" xmlns:r="{REL}" r:id="rId1"
    recordCount="3" saveData="1" refreshOnLoad="0" enableRefresh="1">
  <cacheSource type="worksheet"><worksheetSource sheet="Data" ref="A1:D4"/></cacheSource>
  <cacheFields count="4">
    <cacheField name={quoteattr(HEADERS[0])}>
      <sharedItems count="2"><s v="A"/><s v="B"/></sharedItems>
    </cacheField>{numbers}
  </cacheFields>
</pivotCacheDefinition>"""


def _pivot_records():
    records = "".join(
        f'<r><x v="{"AB".index(group)}"/><n v="{qty}"/><n v="{price}"/><n v="{amount}"/></r>'
        for group, qty, price, amount in ROWS
    )
    return f'<pivotCacheRecords xmlns="{SHEET}" count="3">{records}</pivotCacheRecords>'


def _pivot_table():
    total = quoteattr(LABELS["total_label"])
    return f"""<pivotTableDefinition xmlns="{SHEET}" name="Pivot" cacheId="1" dataCaption={total}
    rowGrandTotals="0" colGrandTotals="0" compact="0" compactData="0">
  <location ref="A1:B3" firstHeaderRow="1" firstDataRow="1" firstDataCol="1"/>
  <pivotFields count="4">
    <pivotField axis="axisRow" defaultSubtotal="0" compact="0">
      <items count="2"><item x="0"/><item x="1"/></items>
    </pivotField>
    <pivotField/><pivotField/><pivotField dataField="1"/>
  </pivotFields>
  <rowFields count="1"><field x="0"/></rowFields>
  <rowItems count="2"><i><x v="0"/></i><i><x v="1"/></i></rowItems>
  <colItems count="1"><i><x/></i></colItems>
  <dataFields count="1"><dataField name={total} fld="3" subtotal="sum"/></dataFields>
</pivotTableDefinition>"""


def _pivot_sheet():
    return f"""<worksheet xmlns="{SHEET}"><sheetData>
  <row r="1">{_text("A1", HEADERS[0])}{_text("B1", LABELS["total_label"])}</row>
  <row r="2">{_text("A2", "A")}<c r="B2"><v>33000</v></c></row>
  <row r="3">{_text("A3", "B")}<c r="B3"><v>12000</v></c></row>
</sheetData></worksheet>"""


def analysis(*, cached=True) -> bytes:
    workbook = f"""<workbook xmlns="{SHEET}" xmlns:r="{REL}">
  <workbookPr updateLinks="never" refreshAllConnections="0"/>
  <sheets>
    <sheet name="Data" sheetId="1" r:id="rId1"/>
    <sheet name="Summary" sheetId="2" r:id="rId2"/>
    <sheet name="Pivot" sheetId="3" r:id="rId3"/>
  </sheets>
  <externalReferences><externalReference r:id="rId4"/></externalReferences>
  <calcPr calcMode="auto"/>
  <pivotCaches><pivotCache cacheId="1" r:id="rId5"/></pivotCaches>
</workbook>"""
    parts = {
        "_rels/.rels": relationships(("rId1", "officeDocument", "xl/workbook.xml")),
        "xl/workbook.xml": workbook,
        "xl/_rels/workbook.xml.rels": relationships(
            ("rId1", "worksheet", "worksheets/sheet1.xml"),
            ("rId2", "worksheet", "worksheets/sheet2.xml"),
            ("rId3", "worksheet", "worksheets/sheet3.xml"),
            ("rId4", "externalLink", "externalLinks/externalLink1.xml"),
            ("rId5", "pivotCacheDefinition", "pivotCache/pivotCacheDefinition1.xml"),
        ),
        "xl/worksheets/sheet1.xml": _data(),
        "xl/worksheets/sheet2.xml": _summary(cached),
        "xl/worksheets/sheet3.xml": _pivot_sheet(),
        "xl/worksheets/_rels/sheet2.xml.rels": relationships(
            ("rId1", "drawing", "../drawings/drawing1.xml"),
        ),
        "xl/drawings/drawing1.xml": _drawing(),
        "xl/drawings/_rels/drawing1.xml.rels": relationships(
            ("rId1", "chart", "../charts/chart1.xml"),
        ),
        "xl/charts/chart1.xml": _chart(),
        "xl/worksheets/_rels/sheet3.xml.rels": relationships(
            ("rId1", "pivotTable", "../pivotTables/pivotTable1.xml"),
        ),
        "xl/pivotTables/pivotTable1.xml": _pivot_table(),
        "xl/pivotTables/_rels/pivotTable1.xml.rels": relationships(
            ("rId1", "pivotCacheDefinition", "../pivotCache/pivotCacheDefinition1.xml"),
        ),
        "xl/pivotCache/pivotCacheDefinition1.xml": _pivot_cache(),
        "xl/pivotCache/_rels/pivotCacheDefinition1.xml.rels": relationships(
            ("rId1", "pivotCacheRecords", "pivotCacheRecords1.xml"),
        ),
        "xl/pivotCache/pivotCacheRecords1.xml": _pivot_records(),
        "xl/externalLinks/externalLink1.xml": _external(cached),
        "xl/externalLinks/_rels/externalLink1.xml.rels": relationships(
            ("rId1", "externalLinkPath", "rates.xlsx", "External"),
        ),
    }
    spreadsheet = MIME + "spreadsheetml."
    types = {
        "xl/workbook.xml": spreadsheet + "sheet.main+xml",
        "xl/worksheets/sheet1.xml": spreadsheet + "worksheet+xml",
        "xl/worksheets/sheet2.xml": spreadsheet + "worksheet+xml",
        "xl/worksheets/sheet3.xml": spreadsheet + "worksheet+xml",
        "xl/drawings/drawing1.xml": MIME + "drawing+xml",
        "xl/charts/chart1.xml": MIME + "drawingml.chart+xml",
        "xl/pivotTables/pivotTable1.xml": spreadsheet + "pivotTable+xml",
        "xl/pivotCache/pivotCacheDefinition1.xml": spreadsheet + "pivotCacheDefinition+xml",
        "xl/pivotCache/pivotCacheRecords1.xml": spreadsheet + "pivotCacheRecords+xml",
        "xl/externalLinks/externalLink1.xml": spreadsheet + "externalLink+xml",
    }
    return package(parts, types)


def sheet_name(length):
    name = "1" * length
    parts = {
        "_rels/.rels": relationships(("rId1", "officeDocument", "xl/workbook.xml")),
        "xl/workbook.xml": f"""<workbook xmlns="{SHEET}" xmlns:r="{REL}">
          <sheets><sheet name="{name}" sheetId="1" r:id="rId1"/></sheets>
        </workbook>""",
        "xl/_rels/workbook.xml.rels": relationships(("rId1", "worksheet", "worksheets/sheet1.xml")),
        "xl/worksheets/sheet1.xml": f'<worksheet xmlns="{SHEET}"><sheetData/></worksheet>',
    }
    return package(parts, {
        "xl/workbook.xml": MIME + "spreadsheetml.sheet.main+xml",
        "xl/worksheets/sheet1.xml": MIME + "spreadsheetml.worksheet+xml",
    })
