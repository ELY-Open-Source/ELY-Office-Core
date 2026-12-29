from xml.sax.saxutils import escape

from fixtures.office import LABELS, package, relationships, rgb_png


W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
DRAWING = "http://schemas.openxmlformats.org/drawingml/2006/"
MIME = "application/vnd.openxmlformats-officedocument.wordprocessingml."
ROOT_RELS = relationships(("rId1", "officeDocument", "word/document.xml"))
MARGINS = """<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"
         w:header="720" w:footer="720" w:gutter="0"/>"""
PAGE = f'<w:pgSz w:w="12240" w:h="15840"/>\n{MARGINS}'


def _document(body):
    return f"""<w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:a="{DRAWING}main"
    xmlns:wp="{DRAWING}wordprocessingDrawing" xmlns:pic="{DRAWING}picture">
    <w:body>{body}</w:body></w:document>"""


def _label(key):
    return f"<w:r><w:t>{escape(LABELS[key])}</w:t></w:r>"


def _quadrants_png():
    top = bytes.fromhex("16345a") * 8 + bytes.fromhex("47b2ab") * 8
    bottom = bytes.fromhex("f7c478") * 8 + bytes.fromhex("bf5342") * 8
    return rgb_png(16, 16, top * 8 + bottom * 8)


def _floating_mark():
    return f"""<w:r><w:drawing>
    <wp:anchor simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1"
               allowOverlap="0" distT="0" distB="0" distL="91440" distR="0">
      <wp:simplePos x="0" y="0"/>
      <wp:positionH relativeFrom="margin"><wp:align>right</wp:align></wp:positionH>
      <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
      <wp:extent cx="457200" cy="457200"/>
      <wp:wrapSquare wrapText="bothSides"/>
      <wp:docPr id="1" name="quadrants.png"/>
      <a:graphic><a:graphicData uri="{DRAWING}picture"><pic:pic>
        <pic:nvPicPr><pic:cNvPr id="2" name="quadrants.png"/><pic:cNvPicPr/></pic:nvPicPr>
        <pic:blipFill><a:blip r:embed="rId5"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
        <pic:spPr>
          <a:xfrm><a:off x="0" y="0"/><a:ext cx="457200" cy="457200"/></a:xfrm>
          <a:prstGeom prst="rect"><a:avLst/></a:prstGeom>
        </pic:spPr>
      </pic:pic></a:graphicData></a:graphic>
    </wp:anchor></w:drawing></w:r>"""


def _table():
    def row(first, second, header=False):
        repeat = "<w:tblHeader/>" if header else ""
        return f"""<w:tr>
        <w:trPr><w:cantSplit/><w:trHeight w:val="480" w:hRule="exact"/>{repeat}</w:trPr>
        <w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/></w:tcPr><w:p>{first}</w:p></w:tc>
        <w:tc><w:tcPr><w:tcW w:w="7920" w:type="dxa"/></w:tcPr><w:p>{second}</w:p></w:tc>
        </w:tr>"""

    heading = row(_label("contract_row"), _label("contract_entry"), header=True)
    rows = "".join(row(f"<w:r><w:t>{i}</w:t></w:r>", _label("contract_item")) for i in range(1, 45))
    return f"""<w:tbl>
    <w:tblPr><w:tblW w:w="9360" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
    <w:tblGrid><w:gridCol w:w="1440"/><w:gridCol w:w="7920"/></w:tblGrid>
    {heading}{rows}</w:tbl>"""


def contract() -> bytes:
    section = f"""<w:sectPr><w:headerReference w:type="default" r:id="rId2"/>
        <w:type w:val="nextPage"/>{PAGE}</w:sectPr>"""
    author = 'w:author="EOC" w:date="2026-01-01T12:00:00Z"'
    body = f"""
    <w:p>{_label("contract_subject")}{_floating_mark()}</w:p>
    <w:p>
      <w:del w:id="1" {author}><w:r><w:delText>{escape(LABELS["contract_old"])}</w:delText></w:r></w:del>
      <w:ins w:id="2" {author}>{_label("contract_new")}</w:ins>
    </w:p>
    <w:p>
      <w:commentRangeStart w:id="3"/>{_label("contract_target")}<w:commentRangeEnd w:id="3"/>
      <w:r><w:commentReference w:id="3"/><w:tab/></w:r>
      <w:bookmarkStart w:id="4" w:name="Payment"/><w:r><w:t>1250.00</w:t></w:r><w:bookmarkEnd w:id="4"/>
      <w:r><w:footnoteReference w:id="1"/></w:r>
    </w:p>
    <w:p><w:pPr>{section}</w:pPr>{_label("contract_control")}<w:r><w:tab/><w:t>1250.00</w:t></w:r></w:p>
    {_table()}<w:p/>{section}"""
    parts = {
        "_rels/.rels": ROOT_RELS,
        "word/document.xml": _document(body),
        "word/_rels/document.xml.rels": relationships(
            ("rId1", "settings", "settings.xml"),
            ("rId2", "header", "header1.xml"),
            ("rId3", "comments", "comments.xml"),
            ("rId4", "footnotes", "footnotes.xml"),
            ("rId5", "image", "media/quadrants.png"),
        ),
        "word/settings.xml": f"""<w:settings xmlns:w="{W}"><w:trackRevisions/>
            <w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr></w:settings>""",
        "word/header1.xml": f'<w:hdr xmlns:w="{W}"><w:p>{_label("contract_header")}</w:p></w:hdr>',
        "word/comments.xml": f"""<w:comments xmlns:w="{W}"><w:comment w:id="3" {author}>
            <w:p>{_label("contract_comment")}</w:p></w:comment></w:comments>""",
        "word/footnotes.xml": f"""<w:footnotes xmlns:w="{W}">
            <w:footnote w:id="-1" w:type="separator"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:id="0" w:type="continuationSeparator">
              <w:p><w:r><w:continuationSeparator/></w:r></w:p>
            </w:footnote>
            <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:tab/></w:r>
              {_label("contract_footnote")}</w:p></w:footnote>
            </w:footnotes>""",
        "word/media/quadrants.png": _quadrants_png(),
    }
    return package(parts, {
        "word/document.xml": MIME + "document.main+xml",
        "word/settings.xml": MIME + "settings+xml",
        "word/header1.xml": MIME + "header+xml",
        "word/comments.xml": MIME + "comments+xml",
        "word/footnotes.xml": MIME + "footnotes+xml",
        "word/media/quadrants.png": "image/png",
    })


def headless(order="R-17") -> bytes:
    font = "EOCMissingFontFixture"
    body = f"""
    <w:p>{_label("order_label")}<w:r><w:tab/></w:r>
      <w:bookmarkStart w:id="1" w:name="OrderNo"/><w:r><w:t>{escape(order)}</w:t></w:r><w:bookmarkEnd w:id="1"/>
    </w:p>
    <w:p><w:bookmarkStart w:id="2" w:name="FontProbe"/>
      <w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/></w:rPr>
      <w:t>{escape(LABELS["font_probe"])}</w:t></w:r><w:bookmarkEnd w:id="2"/>
    </w:p>
    <w:sectPr>{PAGE}</w:sectPr>"""
    return package(
        {"_rels/.rels": ROOT_RELS, "word/document.xml": _document(body)},
        {"word/document.xml": MIME + "document.main+xml"},
    )


def page_width(twips):
    page = f'<w:pgSz w:w="{twips}" w:h="15840" w:orient="landscape"/>'
    body = f'<w:p/><w:sectPr>{page}{MARGINS}</w:sectPr>'
    parts = {
        "_rels/.rels": ROOT_RELS,
        "word/document.xml": _document(body),
        "word/_rels/document.xml.rels": relationships(("rId1", "settings", "settings.xml")),
        "word/settings.xml": f"""<w:settings xmlns:w="{W}"><w:compat>
          <w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>
        </w:compat></w:settings>""",
    }
    return package(parts, {
        "word/document.xml": MIME + "document.main+xml",
        "word/settings.xml": MIME + "settings+xml",
    })
