from gen.flow import (EDGE, FLOAT_LINES, LINE, MARGIN_X, MARGIN_Y, NOTE_LINE, NOTE_RULE, PAGE, SIZE)
from gen.ooxml import DRAW, HEAD, REL, save
from gen.wire import escape

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
NS = (f'xmlns:w="{W}" xmlns:r="{REL}" xmlns:a="{DRAW}/main" xmlns:wp="{DRAW}/wordprocessingDrawing" '
      f'xmlns:pic="{DRAW}/picture"')
WORD = "wordprocessingml."
AUTHOR = 'w:author="EOC" w:date="2026-01-01T12:00:00Z"'
WIDTH = PAGE[0] - 2 * MARGIN_X
CELLS = (1000, 3706, 1500, 2100)
EMU = 635


def _run(text, properties=""):
    return f'<w:r>{properties}<w:t xml:space="preserve">{escape(text)}</w:t></w:r>' if text else ""


def _field(code, value, locked=False):
    lock = ' w:fldLock="1"' if locked else ""
    return (f'<w:r><w:fldChar w:fldCharType="begin"{lock}/></w:r><w:r><w:instrText xml:space="preserve"> {code} '
            f'</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{_run(str(value))}'
            '<w:r><w:fldChar w:fldCharType="end"/></w:r>')


def _picture(number):
    height = FLOAT_LINES * LINE * EMU
    width = height * 4 // 3
    return f"""<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0"
relativeHeight="{number}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="0"><wp:simplePos x="0" y="0"/>
<wp:positionH relativeFrom="column"><wp:align>center</wp:align></wp:positionH>
<wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
<wp:extent cx="{width}" cy="{height}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapTopAndBottom/>
<wp:docPr id="{number}" name="picture{number}"/><wp:cNvGraphicFramePr/>
<a:graphic><a:graphicData uri="{DRAW}/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{number}" name="picture{number}"/>
<pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="img{number}"/><a:stretch><a:fillRect/></a:stretch>
</pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{width}" cy="{height}"/></a:xfrm>
<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor>
</w:drawing></w:r>"""


def _table(block):
    out = [f'<w:tbl><w:tblPr><w:tblW w:w="{WIDTH}" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblCellMar>'
           '<w:top w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid>',
           *(f'<w:gridCol w:w="{w}"/>' for w in CELLS), "</w:tblGrid>"]
    for i, row in enumerate(block.rows):
        mark = '<w:tblHeader/>' if i == 0 else ""
        out.append(f'<w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="{LINE}" w:hRule="exact"/>{mark}</w:trPr>')
        shade = "" if i % 2 else '<w:shd w:val="clear" w:color="auto" w:fill="E6EEF2"/>'
        for width, text in zip(CELLS, row):
            out.append(f'<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{shade}</w:tcPr><w:p>{_run(text)}</w:p></w:tc>')
        out.append("</w:tr>")
    return "".join(out) + "</w:tbl>"


def _section(index, sections):
    props = sections[index]
    head = f'<w:headerReference w:type="default" r:id="head{index}"/>' if props.get("header") else ""
    foot = '<w:footerReference w:type="default" r:id="foot"/>' if props.get("footer") else ""
    restart = f'<w:pgNumType w:start="{props["restart"]}"/>' if props.get("restart") else ""
    kind = "" if index == 0 else '<w:type w:val="nextPage"/>'
    return f"""<w:sectPr>{head}{foot}{kind}<w:pgSz w:w="{PAGE[0]}" w:h="{PAGE[1]}"/>
<w:pgMar w:top="{MARGIN_Y}" w:right="{MARGIN_X}" w:bottom="{MARGIN_Y}" w:left="{MARGIN_X}" w:header="{EDGE}"
w:footer="{EDGE}" w:gutter="0"/>{restart}</w:sectPr>"""


def _paragraph(block, inner, section, turn):
    style = {"heading": f"Heading{block.level}", "toc": f"TOC{block.level}", "title": "Title"}.get(block.kind)
    props = (f'<w:pStyle w:val="{style}"/>' if style else "") + ("<w:pageBreakBefore/>" if turn else "") + section
    return f'<w:p>{f"<w:pPr>{props}</w:pPr>" if props else ""}{inner}</w:p>'


def _document(blocks, sections):
    yield f"{HEAD}<w:document {NS}><w:body>"
    index = notes = 0
    after_section = False
    entries = [b for b in blocks if b.kind == "toc"]
    for block in blocks:
        if block.kind == "table":
            yield _table(block)
            continue
        text = block.text
        if block.kind == "toc":
            inner = "" if block is not entries[0] else (
                '<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> '
                'TOC \\o "1-2" \\h \\z \\u </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>')
            anchor = f"_Toc{block.target.key}"
            inner += (f'<w:hyperlink w:anchor="{anchor}" w:history="1">{_run(text)}<w:r><w:tab/></w:r>'
                      f'{_field(f"PAGEREF {anchor} " + chr(92) + "h", block.cached)}</w:hyperlink>')
            if block is entries[-1]:
                inner += '<w:r><w:fldChar w:fldCharType="end"/></w:r>'
        elif block.kind == "ref":
            inner = _run(text) + _field(f"PAGEREF Mark{block.target.key}", block.cached, block.locked)
        elif block.change:
            a, b, c = block.change
            inner = (_run(text[:a]) + f'<w:del w:id="{2 * block.key}" {AUTHOR}><w:r><w:delText>{text[a:b]}</w:delText>'
                     f'</w:r></w:del><w:ins w:id="{2 * block.key + 1}" {AUTHOR}>{_run(text[b:c])}</w:ins>' + _run(text[c:]))
        else:
            inner = _run(text)
            if block.kind == "heading" or block.marked:
                name = f"_Toc{block.key}" if block.kind == "heading" else f"Mark{block.key}"
                inner = f'<w:bookmarkStart w:id="{block.key}" w:name="{name}"/>{inner}<w:bookmarkEnd w:id="{block.key}"/>'
            if block.note:
                notes += 1
                inner += f'<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{notes}"/></w:r>'
            if block.image:
                inner = _picture(block.image) + inner
        section = ""
        if block.section_end:
            section = _section(index, sections)
            index += 1
        yield _paragraph(block, inner, section, block.fresh and not after_section)
        after_section = block.section_end
    yield _section(index, sections) + "</w:body></w:document>"


def _style(key, name, props="", run=""):
    return (f'<w:style w:type="paragraph" w:styleId="{key}"><w:name w:val="{name}"/><w:basedOn w:val="Normal"/>'
            f'{f"<w:pPr>{props}</w:pPr>" if props else ""}{f"<w:rPr>{run}</w:rPr>" if run else ""}</w:style>')


def _exact(height):
    return f'<w:spacing w:before="0" w:after="0" w:line="{height}" w:lineRule="exact"/>'


def _styles():
    tab = f'<w:tabs><w:tab w:val="right" w:leader="dot" w:pos="{WIDTH}"/></w:tabs>'
    rows = [
        _style("Heading1", "heading 1", '<w:outlineLvl w:val="0"/>', "<w:b/>"),
        _style("Heading2", "heading 2", '<w:outlineLvl w:val="1"/>', "<w:b/>"),
        _style("Title", "Title", '<w:jc w:val="center"/>', "<w:b/>"),
        _style("TOC1", "toc 1", tab),
        _style("TOC2", "toc 2", tab + '<w:ind w:left="210"/>'),
        _style("FootnoteText", "footnote text", _exact(NOTE_LINE), '<w:sz w:val="16"/>'),
        _style("NoteRule", "note rule", _exact(NOTE_RULE)),
        _style("Header", "header"),
        _style("Footer", "footer", '<w:jc w:val="center"/>'),
    ]
    return f"""{HEAD}<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr>
<w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="SimSun" w:cs="Times New Roman"/>
<w:sz w:val="{SIZE // 10}"/><w:szCs w:val="{SIZE // 10}"/><w:lang w:val="en-US" w:eastAsia="zh-CN"/></w:rPr></w:rPrDefault>
<w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:kinsoku w:val="0"/><w:overflowPunct w:val="0"/>
<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/><w:snapToGrid w:val="0"/>{_exact(LINE)}<w:jc w:val="left"/>
</w:pPr></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
{"".join(rows)}</w:styles>"""


def _notes(blocks):
    def rule(number, kind, mark):
        return (f'<w:footnote w:type="{kind}" w:id="{number}"><w:p><w:pPr><w:pStyle w:val="NoteRule"/></w:pPr>'
                f'<w:r><w:{mark}/></w:r></w:p></w:footnote>')

    out = [f'{HEAD}<w:footnotes xmlns:w="{W}">', rule(-1, "separator", "separator"),
           rule(0, "continuationSeparator", "continuationSeparator")]
    for i, block in enumerate((b for b in blocks if b.note), 1):
        out.append(f'<w:footnote w:id="{i}"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr><w:r><w:rPr>'
                   f'<w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>{_run(block.note)}</w:p></w:footnote>')
    return "".join(out) + "</w:footnotes>"


def header_xml(text, lines=1):
    body = "".join(f'<w:p><w:pPr><w:pStyle w:val="Header"/></w:pPr>{_run(text)}</w:p>' for _ in range(lines))
    return f'{HEAD}<w:hdr {NS}>{body}</w:hdr>'


def write(archive, blocks, sections, images, kind="document.main"):
    """Each block becomes one body child, in order, so block n is the n-th paragraph or table."""
    footer = f'{HEAD}<w:ftr {NS}><w:p><w:pPr><w:pStyle w:val="Footer"/></w:pPr>{_field("PAGE", 1)}{_run(" / ")}' \
             f'{_field("NUMPAGES", 1)}</w:p></w:ftr>'
    parts = {"word/document.xml": _document(blocks, sections), "word/styles.xml": _styles()}
    kinds = {"word/document.xml": WORD + kind, "word/styles.xml": WORD + "styles",
             "word/settings.xml": WORD + "settings"}
    links = [("styles", "styles", "styles.xml"), ("settings", "settings", "settings.xml")]
    rule = ""
    if any(b.note for b in blocks):
        rule = '<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>'
        parts["word/footnotes.xml"] = _notes(blocks)
        kinds["word/footnotes.xml"] = WORD + "footnotes"
        links.append(("notes", "footnotes", "footnotes.xml"))
    parts["word/settings.xml"] = f"""{HEAD}<w:settings xmlns:w="{W}"><w:characterSpacingControl w:val="doNotCompress"/>
{rule}<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word"
w:val="15"/></w:compat></w:settings>"""
    if sections[0].get("footer"):
        parts["word/footer.xml"], kinds["word/footer.xml"] = footer, WORD + "footer"
        links.append(("foot", "footer", "footer.xml"))
    for i, props in enumerate(sections):
        if props.get("header"):
            parts[f"word/header{i}.xml"] = header_xml(props["header"])
            kinds[f"word/header{i}.xml"] = WORD + "header"
            links.append((f"head{i}", "header", f"header{i}.xml"))
    links += [(f"img{i}", "image", f"media/image{i}.jpg") for i in range(1, len(images) + 1)]
    stored = {f"word/media/image{i}.jpg": data for i, data in enumerate(images, 1)}
    save(archive, "word/document.xml", kinds, parts, {"word/document.xml": links}, stored)
