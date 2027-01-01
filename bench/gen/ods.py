import re

from gen.odf import root
from gen.wire import escape

REFERENCE = re.compile(r"(?:(\w+)!)?(\$?[A-Z]+\$?\d+)")


def _formula(code):
    return "of:=" + REFERENCE.sub(lambda m: f"[{'$' + m[1] if m[1] else ''}.{m[2]}]", code)


def text(value, style=""):
    mark = f' table:style-name="{style}"' if style else ""
    return f'<table:table-cell{mark} office:value-type="string"><text:p>{escape(value)}</text:p></table:table-cell>'


def number(value, style="", code=None):
    mark = f' table:style-name="{style}"' if style else ""
    math = f' table:formula="{escape(_formula(code))}"' if code else ""
    return f'<table:table-cell{mark}{math} office:value-type="float" office:value="{value}"><text:p>{value}</text:p></table:table-cell>'


def date(serial):
    # Serial 45658 is 2025-01-01. The generated range stays inside that year.
    day, month = serial - 45658, 1
    for length in (31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31):
        if day < length:
            break
        day -= length
        month += 1
    value = f"2025-{month:02d}-{day + 1:02d}"
    return (f'<table:table-cell table:style-name="Day" office:value-type="date" office:date-value="{value}">'
            f'<text:p>{value}</text:p></table:table-cell>')


def row(*cells):
    return f'<table:table-row table:style-name="Line">{"".join(cells)}</table:table-row>'


def table(name, columns, rows, shapes="", area=""):
    limit = f' table:print-ranges="{area}"' if area else ""
    yield (f'<table:table table:name="{name}"{limit}>{shapes}<table:table-column table:style-name="Column" '
           f'table:number-columns-repeated="{columns}"/>')
    yield from rows
    yield "</table:table>"


def styles(version, extended):
    return f"""{root("document-styles", version, extended)}<office:styles>
<style:default-style style:family="table-cell"><style:text-properties fo:font-size="11pt" style:font-size-asian="11pt"/>
</style:default-style><style:style style:name="Default" style:family="table-cell"/></office:styles>
<office:automatic-styles><style:page-layout style:name="Page"><style:page-layout-properties fo:page-width="21cm"
fo:page-height="29.7cm" fo:margin="2cm"/></style:page-layout></office:automatic-styles><office:master-styles>
<style:master-page style:name="Default" style:page-layout-name="Page"/></office:master-styles></office:document-styles>"""


AUTOMATIC = """<office:automatic-styles><style:style style:name="Column" style:family="table-column">
<style:table-column-properties style:column-width="2cm"/></style:style><style:style style:name="Line"
style:family="table-row"><style:table-row-properties style:row-height="15pt" style:use-optimal-row-height="false"/></style:style>
<number:date-style style:name="N1"><number:year number:style="long"/>
<number:text>-</number:text><number:month number:style="long"/><number:text>-</number:text>
<number:day number:style="long"/></number:date-style>
<number:number-style style:name="N2"><number:number number:decimal-places="2" number:min-integer-digits="1"
number:grouping="true"/></number:number-style>
<style:style style:name="Head" style:family="table-cell" style:parent-style-name="Default"><style:table-cell-properties
fo:background-color="#d9e8ec"/><style:text-properties fo:font-weight="bold" style:font-weight-asian="bold"/></style:style>
<style:style style:name="Day" style:family="table-cell" style:parent-style-name="Default" style:data-style-name="N1"/>
<style:style style:name="Money" style:family="table-cell" style:parent-style-name="Default" style:data-style-name="N2"/>
<style:style style:name="Band" style:family="table-cell" style:parent-style-name="Default"><style:table-cell-properties
fo:background-color="#f6efe2"/></style:style></office:automatic-styles>"""


def chart(kind, title, labels, values, ranges, version, extended):
    """A chart document with its own data table. `ranges` binds it to cells of the enclosing workbook."""
    categories, data = ranges or ("local-table.$A$2:.$A$%d" % (len(values) + 1), "local-table.$B$2:.$B$%d" % (len(values) + 1))
    # ODF 1.4 part 3, 19.916.3: only "." names the chart's own table. Without it the enclosing document is meant.
    source = "" if ranges else ' xlink:href="." xlink:type="simple"'

    def plain(*cells):
        return f'<table:table-row>{"".join(cells)}</table:table-row>'

    body = "".join(plain(text(label), number(value)) for label, value in zip(labels, values))
    return f"""{root("document-content", version, extended)}<office:automatic-styles>
<style:style style:name="Axis" style:family="chart"><style:chart-properties chart:display-label="true"/></style:style>
</office:automatic-styles><office:body><office:chart><chart:chart chart:class="chart:{kind}"{source} svg:width="16cm"
svg:height="9cm"><chart:title><text:p>{escape(title)}</text:p></chart:title><chart:legend chart:legend-position="bottom"/>
<chart:plot-area><chart:axis chart:dimension="x" chart:name="primary-x" chart:style-name="Axis">
<chart:categories table:cell-range-address="{categories}"/></chart:axis>
<chart:axis chart:dimension="y" chart:name="primary-y" chart:style-name="Axis"><chart:grid chart:class="major"/></chart:axis>
<chart:series chart:values-cell-range-address="{data}" chart:class="chart:{kind}">
<chart:data-point chart:repeated="{len(values)}"/></chart:series></chart:plot-area>
<table:table table:name="local-table"><table:table-header-columns><table:table-column/></table:table-header-columns>
<table:table-columns><table:table-column/></table:table-columns><table:table-header-rows>{plain(text(""), text(title))}
</table:table-header-rows><table:table-rows>{body}</table:table-rows></table:table></chart:chart></office:chart>
</office:body></office:document-content>"""
