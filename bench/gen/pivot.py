"""One million records summarised by 10 regions, 1,000 items and 12 months with two totals."""
from gen.kernel import book, cell, put, reads, run
from gen.million import digest
from gen.ooxml import HEAD, REL
from gen.steps import common, step
from gen.wire import Rng, Zip, escape
from gen.xlsx import MAIN, Cells, column, printed, row, worksheet, write

RECORDS, REGIONS, ITEMS, MONTHS, ADDED = 1_000_000, 10, 1000, 12, 1000
FIELDS = ("地区", "项目", "月份", "数量", "金额")
TOTALS = ("数量合计", "金额合计")
TOP = 6
SHEET = "spreadsheetml."


def _name(field, index):
    return (f"R{index:02d}", f"R{index // 100:02d}-{index:04d}", f"M{index + 1:02d}")[field]


def _records(rng):
    data = [(n % ITEMS, n // ITEMS, rng.between(1, 99), rng.between(1, 99999)) if n < ITEMS * MONTHS else
            (rng.below(ITEMS), rng.below(MONTHS), rng.between(1, 99), rng.between(1, 99999)) for n in range(RECORDS)]
    return rng.shuffle(data)


def summarise(records):
    """Item rows, region subtotals and the grand total. Each row is 12 months and a total, two values apiece."""
    width = 2 * MONTHS + 2
    items = [[0] * width for _ in range(ITEMS)]
    for item, month, count, amount in records:
        line = items[item]
        line[2 * month] += count
        line[2 * month + 1] += amount
        line[-2] += count
        line[-1] += amount
    regions = [[sum(column) for column in zip(*items[r * 100:r * 100 + 100])] for r in range(REGIONS)]
    return items, regions, [sum(column) for column in zip(*regions)]


def _facts(table):
    items, regions, grand = table
    return {"items_sha256": digest(",".join(map(str, line)) for line in items), "regions": regions, "grand": grand}


def _where(item=None, region=None):
    """The sheet row of an item, a region or the grand total in the default outline layout."""
    if item is not None:
        return TOP + item + item // 100 + 1
    return TOP + 101 * region if region is not None else TOP + 101 * REGIONS


def _sheet(cells, table):
    items, regions, grand = table
    names = [column(c) for c in range(1, 2 * MONTHS + 3)]

    def line(number, label, values):
        return row(number, cells.text(f"A{number}", label), *(cells.number(f"{c}{number}", v) for c, v in zip(names, values)))

    yield row(1, cells.text("A1", "透视结果"))
    yield row(3, cells.text("B3", "列标签"))
    yield row(4, *(cells.text(f"{names[2 * m]}4", _name(2, m)) for m in range(MONTHS)),
              cells.text(f"{names[-2]}4", "总计 数量"), cells.text(f"{names[-1]}4", "总计 金额"))
    yield row(5, cells.text("A5", "行标签"), *(cells.text(f"{names[i]}5", TOTALS[i % 2]) for i in range(2 * MONTHS)))
    for r in range(REGIONS):
        yield line(_where(region=r), _name(0, r), regions[r])
        for i in range(r * 100, r * 100 + 100):
            yield line(_where(item=i), _name(1, i), items[i])
    yield line(_where(), "总计", grand)


def _cache():
    counts = (REGIONS, ITEMS, MONTHS)
    fields = "".join(f'<cacheField name="{escape(FIELDS[f])}" numFmtId="0"><sharedItems count="{counts[f]}">'
                     + "".join(f'<s v="{_name(f, i)}"/>' for i in range(counts[f])) + "</sharedItems></cacheField>"
                     for f in range(3))
    fields += "".join(f'<cacheField name="{FIELDS[f]}" numFmtId="0"><sharedItems containsSemiMixedTypes="0" containsString="0" '
                      f'containsNumber="1" containsInteger="1" minValue="1" maxValue="{top}"/></cacheField>'
                      for f, top in ((3, 99), (4, 99999)))
    return (f'{HEAD}<pivotCacheDefinition xmlns="{MAIN}" xmlns:r="{REL}" r:id="rId1" createdVersion="6" refreshedVersion="6" '
            f'minRefreshableVersion="3" recordCount="{RECORDS}"><cacheSource type="worksheet"><worksheetSource '
            f'ref="A1:E{RECORDS + 1}" sheet="Data"/></cacheSource><cacheFields count="5">{fields}</cacheFields>'
            "</pivotCacheDefinition>")


def _cache_records(records):
    yield f'{HEAD}<pivotCacheRecords xmlns="{MAIN}" xmlns:r="{REL}" count="{RECORDS}">'
    for item, month, count, amount in records:
        yield f'<r><x v="{item // 100}"/><x v="{item}"/><x v="{month}"/><n v="{count}"/><n v="{amount}"/></r>'
    yield "</pivotCacheRecords>"


def _definition():
    def axis(kind, count):
        items = "".join(f'<item x="{i}"/>' for i in range(count))
        return f'<pivotField axis="{kind}" showAll="0"><items count="{count + 1}">{items}<item t="default"/></items></pivotField>'

    rows = "".join(f'<i><x v="{r}"/></i>' + "".join(f'<i r="1"><x v="{i}"/></i>' for i in range(r * 100, r * 100 + 100))
                   for r in range(REGIONS))
    columns = "".join(f'<i><x v="{m}"/><x/></i><i r="1" i="1"><x v="1"/></i>' for m in range(MONTHS))
    return f"""{HEAD}<pivotTableDefinition xmlns="{MAIN}" name="Pivot" cacheId="1" applyNumberFormats="0" applyBorderFormats="0"
applyFontFormats="0" applyPatternFormats="0" applyAlignmentFormats="0" applyWidthHeightFormats="1" dataCaption="值"
updatedVersion="6" minRefreshableVersion="3" createdVersion="6" indent="0" outline="1" outlineData="1">
<location ref="A3:{column(2 * MONTHS + 2)}{_where()}" firstHeaderRow="1" firstDataRow="3" firstDataCol="1"/>
<pivotFields count="5">{axis("axisRow", REGIONS)}{axis("axisRow", ITEMS)}{axis("axisCol", MONTHS)}
<pivotField dataField="1" showAll="0"/><pivotField dataField="1" showAll="0"/></pivotFields>
<rowFields count="2"><field x="0"/><field x="1"/></rowFields>
<rowItems count="{REGIONS + ITEMS + 1}">{rows}<i t="grand"><x/></i></rowItems>
<colFields count="2"><field x="2"/><field x="-2"/></colFields>
<colItems count="{2 * MONTHS + 2}">{columns}<i t="grand"><x/></i><i t="grand" i="1"><x/></i></colItems>
<dataFields count="2"><dataField name="{TOTALS[0]}" fld="3" baseField="0" baseItem="0"/>
<dataField name="{TOTALS[1]}" fld="4" baseField="0" baseItem="0"/></dataFields>
<pivotTableStyleInfo name="PivotStyleLight16" showRowHeaders="1" showColHeaders="1" showRowStripes="0" showColStripes="0"/>
</pivotTableDefinition>"""


def _data_rows(cells, records):
    yield row(1, *(cells.text(f"{c}1", name, 1) for c, name in zip("ABCDE", FIELDS)))
    names = [[cells.strings(_name(f, i)) for i in range(n)] for f, n in enumerate((REGIONS, ITEMS, MONTHS))]
    cells.strings.uses += 3 * RECORDS - REGIONS - ITEMS - MONTHS
    for r, (item, month, count, amount) in enumerate(records, 2):
        yield (f'<row r="{r}"><c r="A{r}" t="s"><v>{names[0][item // 100]}</v></c><c r="B{r}" t="s"><v>{names[1][item]}</v></c>'
               f'<c r="C{r}" t="s"><v>{names[2][month]}</v></c><c r="D{r}"><v>{count}</v></c><c r="E{r}"><v>{amount}</v></c></row>')


def t3_pivot(path, key):
    rng = Rng(key)
    records = _records(rng)
    table = summarise(records)
    cells = Cells()
    extra = {
        "xl/pivotTables/pivotTable1.xml": (SHEET + "pivotTable", _definition()),
        "xl/pivotCache/pivotCacheDefinition1.xml": (SHEET + "pivotCacheDefinition", _cache()),
        "xl/pivotCache/pivotCacheRecords1.xml": (SHEET + "pivotCacheRecords", _cache_records(records)),
    }
    links = {"xl/pivotTables/pivotTable1.xml": [("rId1", "pivotCacheDefinition", "../pivotCache/pivotCacheDefinition1.xml")],
             "xl/pivotCache/pivotCacheDefinition1.xml": [("rId1", "pivotCacheRecords", "pivotCacheRecords1.xml")]}
    with Zip(path) as archive:
        write(archive, {"Pivot": worksheet(_sheet(cells, table)), "Data": worksheet(_data_rows(cells, records))}, cells,
              names=printed("Pivot", "A1:H201"), tail='<pivotCaches><pivotCache cacheId="1" r:id="cache"/></pivotCaches>',
              extra=extra, links=[("cache", "pivotCacheDefinition", "pivotCache/pivotCacheDefinition1.xml")],
              sheet_links={"Pivot": [("rId1", "pivotTable", "../pivotTables/pivotTable1.xml")]}, part_links=links)
    last = RECORDS + 1
    pick = rng.below(RECORDS)
    item, month, _, amount = records[pick]
    letters = (column(2 * month + 2), column(2 * MONTHS + 2))
    touched = [f"Pivot!{c}{r}" for r in (_where(item=item), _where(region=item // 100), _where()) for c in letters]
    old = {f"Pivot!{letters[1]}{_where()}": table[2][-1]}
    added = [(rng.below(ITEMS), rng.below(MONTHS), rng.between(1, 99), rng.between(1, 99999)) for _ in range(ADDED)]
    listed = [[_name(0, i // 100), _name(1, i), _name(2, m), c, a] for i, m, c, a in added]
    raised = [(i, m, c, a + (1000 if n == pick else 0)) for n, (i, m, c, a) in enumerate(records)]
    fresh = summarise(raised)
    layout = {"source": f"Data!A1:E{last}", "rows": FIELDS[:2], "columns": FIELDS[2:3], "values": [[f, "sum"] for f in FIELDS[3:]]}
    batch = {
        "paste": [step("paste", {"cells": 4000}, at="Data!N1", rows=[[4 * r + c for c in range(4)] for r in range(1000)])],
        "replace": [step("replace_all", {"count": 1}, find="透视结果", text="透视汇总", scope="workbook")],
        "typing": [step("type", {"cells": 1000}, at="Data!T1", events=1000, rate_hz=0, keys="1\n")],
    }
    same = sum(r[3] == records[-1][3] for r in records)
    traces = common({"at": "Pivot!A1", "before": "透视结果", "after": "透视汇总"},
                    {"at": f"Data!E{last}", "text": str(records[-1][3]), "count": same, "range": f"Data!E2:E{last}"}, 5,
                    ["xl/sharedStrings.xml"], batch, {"first": "Data!A1", "last": f"Data!A{last}"}, "Pivot!A1:H201")
    traces |= {
        "pivot.build": [step("create_pivot", _facts(table), at="new_sheet!A3", **layout)],
        "pivot.reopen": [step("open", {"status": "current", **_facts(table)}, process="idle")],
        "pivot.refresh": [step("set_cell", {"status": "stale", "cells": old}, at=f"Data!E{pick + 2}", value=amount + 1000),
                          step("refresh_pivot", {"status": "current", "changed": touched, **_facts(fresh)},
                               pivot="Pivot")],
        "pivot.extend": [step("paste", {"cells": 5 * ADDED}, at=f"Data!A{last + 1}", rows=listed),
                         step("set_pivot_source", {"status": "stale", "cells": old}, pivot="Pivot",
                              source=f"Data!A1:E{last + ADDED}"),
                         step("refresh_pivot", {"status": "current", **_facts(summarise(records + added))}, pivot="Pivot")],
    }
    target, expect = reads({f"Pivot!{letters[1]}{_where(item=item)}": fresh[0][item][-1],
                            f"Pivot!{letters[1]}{_where(region=item // 100)}": fresh[1][item // 100][-1],
                            f"Pivot!{letters[1]}{_where()}": fresh[2][-1]})
    kernel = book({"at": "Pivot!A1", "before": "透视结果", "after": "透视汇总"},
                  {f"Data!E{last}": records[-1][3], **old}, 5, "Pivot!AE1")
    kernel["pivot.refresh"] = run("pivot_refresh", {
        "cell": cell("Pivot!A3"), "anchor": cell("Pivot!A3"), "edits": [put(f"Data!E{pick + 2}", amount + 1000)], **target}, expect,
        rule="special")
    return {"kernel": kernel, "facts": {"records": RECORDS, "row_groups": ITEMS, "subtotals": REGIONS, "column_groups": MONTHS, "values": 2,
                      **_facts(table)}, "traces": traces}
