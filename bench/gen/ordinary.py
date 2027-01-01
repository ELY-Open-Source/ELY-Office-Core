"""T1: 100,000 filled cells on five sheets, 10,000 formulas, styles, a filter and two charts, as XLSX and ODS."""
from gen import ods
from gen.flow import WORDS
from gen.kernel import book, cell, incremental, reads, run
from gen.million import digest
from gen.odf import meta, root, save
from gen.steps import common, step
from gen.wire import Rng, Zip
from gen.xlsx import BAND, HEADER, MONEY, Cells, chart, drawing, printed, row, worksheet, write

ORDERS, MODELS, CELLS = 9000, 1000, 100_000
REGIONS = ("华东", "华北", "华南", "西南", "西北", "东北")
MONTHS = tuple(f"{m} 月" for m in range(1, 13))
MODEL_HEADS = ("序号", "系数", "偏移", "结果")
TITLES = ("模型结果", "订单金额")
ORDER_HEADS = ("编号", "地区", "产品", "日期", "数量", "单价", "折扣", "金额")
INPUT, RAISED = 3, 7
AREA = "A1:H201"
LONG_ROWS, FIELD, SCANNED = 5000, 90, 64 << 20


def _content(key):
    rng = Rng(key)
    ids = rng.shuffle(list(range(1, ORDERS + 1)))
    orders = [(i, rng.pick(REGIONS), f"P{rng.between(1, 400):04d}", 45658 + rng.below(365), rng.between(1, 500),
               rng.between(100, 99999), rng.between(0, 99)) for i in ids]
    models = [(n, rng.between(1, 900), rng.between(-500, 500)) for n in range(1, MODELS + 1)]
    used = 8 * (ORDERS + 1) + 4 * (MODELS + 1) + 2 + 2 * 13
    notes = [(n, f"{rng.pick(REGIONS)}-{rng.between(100000, 999999)}") for n in range(1, (CELLS - used) // 2 + 1)]
    return orders, models, notes


def _sheets(orders, models, notes, cells):
    def order_rows():
        yield row(1, *(cells.text(f"{c}1", name, HEADER) for c, name in zip("ABCDEFGH", ORDER_HEADS)))
        for r, (i, region, product, day, count, price, cut) in enumerate(orders, 2):
            yield row(r, cells.number(f"A{r}", i), cells.text(f"B{r}", region), cells.text(f"C{r}", product),
                      cells.number(f"D{r}", day, 3), cells.number(f"E{r}", count), cells.number(f"F{r}", price, MONEY),
                      cells.number(f"G{r}", cut), cells.formula(f"H{r}", f"E{r}*F{r}-G{r}", count * price - cut, MONEY))

    def model_rows():
        yield row(1, *(cells.text(f"{c}1", name, HEADER) for c, name in zip("ABCD", MODEL_HEADS)))
        for r, (n, factor, offset) in enumerate(models, 2):
            yield row(r, cells.number(f"A{r}", n), cells.number(f"B{r}", factor), cells.number(f"C{r}", offset),
                      cells.formula(f"D{r}", f"Params!$B$1*B{r}+C{r}", INPUT * factor + offset, BAND))

    view = ('<sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" '
            'state="frozen"/></sheetView></sheetViews>')
    return {
        "Orders": worksheet(order_rows(), view=view, after=f'<autoFilter ref="A1:H{ORDERS + 1}"/>',
                            columns='<cols><col min="1" max="8" width="9" customWidth="1"/></cols>'),
        "Model": worksheet(model_rows()),
        "Params": worksheet([row(1, cells.text("A1", "系数"), cells.number("B1", INPUT, BAND))]),
        "Notes": worksheet(row(n, cells.number(f"A{n}", n), cells.text(f"B{n}", text)) for n, text in notes),
        "Report": worksheet([row(1, cells.text("A1", "月份", HEADER), cells.text("B1", "目标", HEADER)),
                             *(row(m + 2, cells.text(f"A{m + 2}", name), cells.number(f"B{m + 2}", 1000 * (m + 1)))
                               for m, name in enumerate(MONTHS))], drawing='<drawing r:id="rId1"/>'),
    }


def _series(models, orders):
    return [INPUT * f + o for _, f, o in models[:12]], [o[4] * o[5] - o[6] for o in orders[:12]]


def _charts(models, orders):
    results, amounts = _series(models, orders)
    names = ("Report!$A$2:$A$13", MONTHS)
    return [chart(TITLES[0], "bar", names, ("Model!$D$2:$D$13", results)),
            chart(TITLES[1], "line", names, ("Orders!$H$2:$H$13", amounts))]


def _ods_content(orders, models, notes, version, extended):
    text, number, row = ods.text, ods.number, ods.row
    yield root("document-content", version, extended) + ods.AUTOMATIC + "<office:body><office:spreadsheet>"
    yield from ods.table("Orders", 8, (
        row(*(text(h, "Head") for h in ORDER_HEADS)) if r == 1 else
        row(number(o[0]), text(o[1]), text(o[2]), ods.date(o[3]), number(o[4]), number(o[5], "Money"), number(o[6]),
            number(o[4] * o[5] - o[6], "Money", f"E{r}*F{r}-G{r}"))
        for r, o in enumerate([None, *orders], 1)), area="Orders.A1:Orders.H201")
    yield from ods.table("Model", 4, (
        row(*(text(h, "Head") for h in MODEL_HEADS)) if r == 1 else
        row(number(m[0]), number(m[1]), number(m[2]),
            number(INPUT * m[1] + m[2], "Band", f"Params!$B$1*B{r}+C{r}"))
        for r, m in enumerate([None, *models], 1)))
    yield from ods.table("Params", 2, [row(text("系数"), number(INPUT, "Band"))])
    yield from ods.table("Notes", 2, (row(number(n), text(value)) for n, value in notes))
    frames = "".join(
        f'<draw:frame draw:name="Chart {i}" draw:z-index="{i}" svg:x="8cm" svg:y="{1 + 10 * (i - 1)}cm" svg:width="16cm" '
        f'svg:height="9cm"><draw:object xlink:href="./Object {i}" xlink:type="simple" xlink:show="embed" '
        'xlink:actuate="onLoad"/></draw:frame>' for i in (1, 2))
    yield from ods.table("Report", 2, [row(text("月份", "Head"), text("目标", "Head")),
                                       *(row(text(m), number(1000 * (n + 1))) for n, m in enumerate(MONTHS))],
                         f"<table:shapes>{frames}</table:shapes>")
    yield (f'<table:database-ranges><table:database-range table:name="Orders" table:target-range-address='
           f'"Orders.A1:Orders.H{ORDERS + 1}" table:display-filter-buttons="true"/></table:database-ranges>')
    yield "</office:spreadsheet></office:body></office:document-content>"


def _write_ods(archive, orders, models, notes, version, extended):
    names = "Report.$A$2:Report.$A$13"
    results, amounts = _series(models, orders)
    parts = {
        "content.xml": _ods_content(orders, models, notes, version, extended),
        "styles.xml": ods.styles(version, extended), "meta.xml": meta(version, extended),
        "Object 1/content.xml": ods.chart("bar", TITLES[0], MONTHS, results, (names, "Model.$D$2:Model.$D$13"), version,
                                          extended),
        "Object 2/content.xml": ods.chart("line", TITLES[1], MONTHS, amounts, (names, "Orders.$H$2:Orders.$H$13"), version,
                                          extended),
    }
    save(archive, "spreadsheet", version, extended, parts, objects=[("Object 1", "chart"), ("Object 2", "chart")])


def _split(name, rows, mark, texts, shown, more=None):
    """Splits column B of the notes, and searches the same bytes alone, repeated to a fixed size."""
    area = {"range": ["Notes", 0, 1, rows, 1], "delimiter": mark, **(more or {})}
    target, expect = reads(shown)
    joined = "".join(f"{text}\n" for text in texts)
    copies = -(-SCANNED // len(joined.encode()))
    stops = sum(joined.count(c) for c in (mark, '"', "\n")) * copies
    return {f"split.{name}": run("split_text", {**area, **target, "to": cell("Notes!D1"), "cell": cell("Notes!D1")}, expect),
            f"split.{name}.scan": run("scan_text", {**area, "bytes": SCANNED}, {"stops": stops})}


def _splits(key, notes):
    """One short code per row as stored in the file, and records of eight long fields, one of them quoted."""
    rng = Rng(key, "split")
    fields = ["".join(rng.pick(WORDS) for _ in range(FIELD // 2)) for _ in range(8)]
    fields[3] = f"{fields[3]},{fields[4]}"
    text = ",".join(f'"{f}"' if "," in f else f for f in fields)
    (region, code), count = notes[-1][1].split("-"), len(notes)
    return {**_split("short", count, "-", [n[1] for n in notes], {f"Notes!D{count}": region, f"Notes!E{count}": code}),
            **_split("long", LONG_ROWS, ",", [text] * LONG_ROWS, {"Notes!D1": fields[0], f"Notes!G{LONG_ROWS}": fields[3],
                                                                  f"Notes!K{LONG_ROWS}": fields[7]}, {"text": text})}


def t1(path, key, *, open_document=False, version="1.4", extended=False):
    orders, models, notes = _content(key)
    with Zip(path) as archive:
        if open_document:
            _write_ods(archive, orders, models, notes, version, extended)
        else:
            cells = Cells()
            extra = {f"xl/charts/chart{i}.xml": ("drawingml.chart", c) for i, c in enumerate(_charts(models, orders), 1)}
            extra["xl/drawings/drawing1.xml"] = ("drawing", drawing(2))
            links = {"xl/drawings/drawing1.xml": [(f"rId{i}", "chart", f"../charts/chart{i}.xml") for i in (1, 2)]}
            names = printed("Orders", AREA) + (f'<definedName name="_xlnm._FilterDatabase" localSheetId="0" hidden="1">Orders!$A$1:$H${ORDERS + 1}'
                     '</definedName>')
            write(archive, _sheets(orders, models, notes, cells), cells, names=names, extra=extra,
                  sheet_links={"Report": [("rId1", "drawing", "../drawings/drawing1.xml")]}, part_links=links)
    last = ORDERS + 1
    before = [INPUT * f + o for _, f, o in models]
    after = [RAISED * f + o for _, f, o in models]
    change = step("set_cell", {"work": {"invalidated": MODELS, "evaluated": MODELS, "changed": MODELS},
                               "sum": {"range": f"Model!D2:D{MODELS + 1}", "value": sum(after)},
                               "cells": {"Model!D2": after[0], f"Model!D{MODELS + 1}": after[-1]}},
                  at="Params!B1", value=RAISED)
    ranked = sorted(orders, key=lambda o: (-o[4], o[0]))
    kept = [o for o in orders if o[1] == REGIONS[0]]
    fill = [o[4] + o[6] for o in orders]
    head = {"at": "Notes!B1", "before": notes[0][1], "after": "首屏已编辑"}
    tail = {"at": f"Notes!B{len(notes)}", "text": notes[-1][1],
            "count": sum(n[1] == notes[-1][1] for n in notes), "range": f"Notes!B1:B{len(notes)}"}
    counted = sum(o[1] == REGIONS[1] for o in orders)
    batch = {
        "paste": [step("paste", {"cells": 4000}, at="Report!N1", rows=[[4 * r + c for c in range(4)] for r in range(1000)])],
        "replace": [step("replace_all", {"count": counted}, find=REGIONS[1], text="华中", range=f"Orders!B2:B{last}")],
        "typing": [step("type", {"cells": 1000}, at="Report!T1", events=1000, rate_hz=0, keys="1\n")],
    }
    parts = ["content.xml"] if open_document else ["xl/sharedStrings.xml", "xl/worksheets/sheet4.xml"]
    rows = {"Orders": last, "Model": MODELS + 1, "Params": 1, "Notes": len(notes), "Report": 13}
    traces = common(head, tail, 5, parts, batch,
                    {"first": "Orders!A1", "last": f"Orders!A{last}"}, f"Orders!{AREA}")
    table = f"Orders!A1:H{last}"
    traces |= {
        "calculate.edit": [change],
        "fill": [step("fill", {"formulas": ORDERS, "sum": {"range": f"Orders!I2:I{last}", "value": sum(fill)},
                               "cells": {"Orders!I2": fill[0], f"Orders!I{last}": fill[-1]}},
                      range=f"Orders!I2:I{last}", formula="E2+G2")],
        "filter": [step("filter", {"visible": len(kept), "order_sha256": digest(o[0] for o in kept)}, range=table,
                        column="B", equals=REGIONS[0]), step("clear_filter", {"visible": ORDERS})],
        "sort": [step("sort", {"order_sha256": digest(o[0] for o in ranked), "formulas": "own_row",
                               "first": [o[0] for o in ranked[:5]], "last": [o[0] for o in ranked[-5:]],
                               "sum": {"range": f"Orders!H2:H{last}", "value": sum(o[4] * o[5] - o[6] for o in orders)}},
                      range=table, header=True, keys=[["E", "descending"], ["A", "ascending"]])],
        "chart.refresh": [change, step("read_chart", {"values": after[:12]}, sheet="Report", chart=1),
                          step("read_chart", {"values": _series(models, orders)[1]}, sheet="Report", chart=2)],
    }
    facts = {"cells": CELLS, "formulas": ORDERS + MODELS, "dependent_formulas": MODELS, "sheets": 5, "charts": 2,
             "rows": rows, "sums": {f"Model!D2:D{MODELS + 1}": sum(before),
                                    f"Orders!H2:H{last}": sum(o[4] * o[5] - o[6] for o in orders)},
             "order_sha256": digest(o[0] for o in orders)}
    top = [INPUT * f + o for _, f, o in (models[0], models[-1])]
    ends = ["Model!D2", f"Model!D{MODELS + 1}"]
    kernel = book({"at": "Orders!A1", "before": ORDER_HEADS[0], "after": "首屏已编辑"},
                  {f"Notes!B{len(notes)}": notes[-1][1], **dict(zip(ends, top))}, 5, "Orders!K1")
    kernel |= incremental("calculate.edit", [("Params!B1", RAISED)], dict(zip(ends, (after[0], after[-1]))), MODELS)
    shown = {"cell": cell("Orders!A1")}
    target, expect = reads({"Orders!A2": ranked[0][0], "Orders!H2": ranked[0][4] * ranked[0][5] - ranked[0][6],
                            f"Orders!A{last}": ranked[-1][0]})
    kernel["sort"] = run("sort", {**shown, **target, "range": ["Orders", 1, 0, ORDERS, 8], "keys": [[4, True], [0, False]]}, expect)
    kernel["filter"] = run("filter", {**shown, "range": ["Orders", 0, 0, last, 8], "filter_column": 1, "filter_value": REGIONS[0]},
                           {"visible_rows": len(kept)})
    target, expect = reads({"Orders!K2": orders[0][4], f"Orders!M{last}": orders[-1][6]})
    kernel["paste"] = run("paste", {**shown, **target, "range": ["Orders", 1, 4, ORDERS, 3], "to": cell("Orders!K2")}, expect)
    if not open_document:
        kernel |= _splits(key, notes)
    return {"facts": facts, "traces": traces, "kernel": kernel}
