from gen.flow import EDGE, FLOAT_LINES, LINE, MARGIN_X, MARGIN_Y, PAGE, SIZE
from gen.odf import meta, root, save
from gen.wire import escape

CELLS = (1000, 3706, 1500, 2100)


def _pt(twips):
    whole, rest = divmod(twips, 20)
    return f"{whole}{f'.{rest * 5:02d}'.rstrip('0') if rest else ''}pt"


def _styles(version, extended, header):
    width = _pt(PAGE[0] - 2 * MARGIN_X)
    tab = f'<style:tab-stops><style:tab-stop style:position="{width}" style:type="right" style:leader-style="dotted" ' \
          'style:leader-text="."/></style:tab-stops>'
    # The header area must end where the DOCX body starts: page margin plus header height equals the top margin.
    band = _pt(MARGIN_Y - EDGE)
    return f"""{root("document-styles", version, extended)}
<office:font-face-decls><style:font-face style:name="SimSun" svg:font-family="SimSun"/>
<style:font-face style:name="Latin" svg:font-family="&apos;Times New Roman&apos;"/></office:font-face-decls><office:styles>
<style:default-style style:family="paragraph"><style:text-properties style:font-name="Latin" style:font-name-asian="SimSun" fo:font-size="{_pt(SIZE)}"
style:font-size-asian="{_pt(SIZE)}" fo:language="en" fo:country="US" style:language-asian="zh" style:country-asian="CN"/>
</style:default-style><style:style style:name="Standard" style:family="paragraph"><style:paragraph-properties
fo:line-height="{_pt(LINE)}" fo:margin-top="0pt" fo:margin-bottom="0pt" fo:orphans="0" fo:widows="0"
style:text-autospace="none" style:punctuation-wrap="simple" style:line-break="normal" style:snap-to-layout-grid="false"
fo:text-align="start"/></style:style>
<style:style style:name="Title" style:family="paragraph" style:parent-style-name="Standard">
<style:paragraph-properties fo:text-align="center"/><style:text-properties style:font-weight-asian="bold"/></style:style>
<style:style style:name="H1" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="1">
<style:text-properties fo:font-weight="bold" style:font-weight-asian="bold"/></style:style>
<style:style style:name="H2" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="2">
<style:text-properties fo:font-weight="bold" style:font-weight-asian="bold"/></style:style>
<style:style style:name="T1" style:family="paragraph" style:parent-style-name="Standard">
<style:paragraph-properties>{tab}</style:paragraph-properties></style:style>
<style:style style:name="T2" style:family="paragraph" style:parent-style-name="Standard">
<style:paragraph-properties fo:margin-left="10.5pt">{tab}</style:paragraph-properties></style:style>
</office:styles><office:automatic-styles><style:page-layout style:name="Page"><style:page-layout-properties
fo:page-width="{_pt(PAGE[0])}" fo:page-height="{_pt(PAGE[1])}" fo:margin-top="{_pt(EDGE)}"
fo:margin-bottom="{_pt(EDGE)}" fo:margin-left="{_pt(MARGIN_X)}" fo:margin-right="{_pt(MARGIN_X)}"
style:print-orientation="portrait"/>
<style:header-style><style:header-footer-properties svg:height="{band}" fo:margin-bottom="0pt"/></style:header-style>
<style:footer-style><style:header-footer-properties svg:height="{band}" fo:margin-top="0pt"/></style:footer-style>
</style:page-layout></office:automatic-styles><office:master-styles>
<style:master-page style:name="Standard" style:page-layout-name="Page"><style:header><text:p>{escape(header)}</text:p>
</style:header><style:footer><text:p><text:page-number text:select-page="current">1</text:page-number> /
<text:page-count>1</text:page-count></text:p></style:footer></style:master-page></office:master-styles>
</office:document-styles>"""


def _automatic():
    columns = "".join(f'<style:style style:name="C{i}" style:family="table-column"><style:table-column-properties '
                      f'style:column-width="{_pt(w)}"/></style:style>' for i, w in enumerate(CELLS))
    return f"""<office:automatic-styles>
<style:style style:name="Break" style:family="paragraph" style:parent-style-name="H1">
<style:paragraph-properties fo:break-before="page"/></style:style>
<style:style style:name="Tbl" style:family="table"><style:table-properties style:width="{_pt(sum(CELLS))}"
table:align="left" fo:margin-top="0pt" fo:margin-bottom="0pt"/></style:style>{columns}
<style:style style:name="Row" style:family="table-row"><style:table-row-properties style:row-height="{_pt(LINE)}"
fo:keep-together="always"/></style:style>
<style:style style:name="Cell0" style:family="table-cell"><style:table-cell-properties fo:padding="0pt" fo:border="none"
fo:background-color="#e6eef2"/></style:style>
<style:style style:name="Cell1" style:family="table-cell"><style:table-cell-properties fo:padding="0pt" fo:border="none"/>
</style:style>
<style:style style:name="Photo" style:family="graphic"><style:graphic-properties style:wrap="none"
style:vertical-pos="top" style:vertical-rel="paragraph" style:horizontal-pos="center" style:horizontal-rel="paragraph"
fo:margin="0pt" fo:padding="0pt" fo:border="none"/></style:style></office:automatic-styles>"""


def _table(block):
    out = [f'<table:table table:name="Table{block.key}" table:style-name="Tbl">',
           *(f'<table:table-column table:style-name="C{i}"/>' for i in range(4))]
    for i, row in enumerate(block.rows):
        cells = "".join(f'<table:table-cell table:style-name="Cell{i % 2}" office:value-type="string"><text:p>'
                        f'{escape(text)}</text:p></table:table-cell>' for text in row)
        line = f'<table:table-row table:style-name="Row">{cells}</table:table-row>'
        out.append(f"<table:table-header-rows>{line}</table:table-header-rows>" if i == 0 else line)
    return "".join(out) + "</table:table>"


def _content(blocks, version, extended):
    yield root("document-content", version, extended) + _automatic() + "<office:body><office:text>"
    height = _pt(FLOAT_LINES * LINE)
    width = _pt(FLOAT_LINES * LINE * 4 // 3 // 5 * 5)
    entries = [b for b in blocks if b.kind == "toc"]
    for block in blocks:
        text = escape(block.text)
        if block.kind == "table":
            yield _table(block)
        elif block.kind == "toc":
            if block is entries[0]:
                yield ('<text:table-of-content text:name="Contents" text:protected="false">'
                       '<text:table-of-content-source text:outline-level="2"/><text:index-body>')
            yield (f'<text:p text:style-name="T{block.level}"><text:a xlink:type="simple" xlink:href="#H{block.target.key}">'
                   f'{text}<text:tab/>{block.cached}</text:a></text:p>')
            if block is entries[-1]:
                yield "</text:index-body></text:table-of-content>"
        elif block.kind == "heading":
            style = "Break" if block.fresh else f"H{block.level}"
            yield (f'<text:h text:style-name="{style}" text:outline-level="{block.level}">'
                   f'<text:bookmark text:name="H{block.key}"/>{text}</text:h>')
        else:
            frame = ""
            if block.image:
                frame = (f'<draw:frame draw:style-name="Photo" draw:name="picture{block.image}" text:anchor-type="paragraph" '
                         f'svg:width="{width}" svg:height="{height}" draw:z-index="{block.image}"><draw:image '
                         f'xlink:href="Pictures/image{block.image}.jpg" xlink:type="simple" xlink:show="embed" '
                         'xlink:actuate="onLoad"/></draw:frame>')
            style = "Title" if block.kind == "title" else "Standard"
            yield f'<text:p text:style-name="{style}">{frame}{text}</text:p>'
    yield "</office:text></office:body></office:document-content>"


def write(archive, blocks, sections, images, version, extended, kind="text"):
    parts = {"content.xml": _content(blocks, version, extended),
             "styles.xml": _styles(version, extended, sections[0].get("header", "")), "meta.xml": meta(version, extended)}
    stored = {f"Pictures/image{i}.jpg": data for i, data in enumerate(images, 1)}
    save(archive, kind, version, extended, parts, stored)
