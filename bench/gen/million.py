"""T2: one million rows by the eight column rules of PRD section 12.3."""
from hashlib import sha256

from gen.kernel import book, calculated, cell, one_thread, passes, reads, run
from gen.steps import common, ladder, step
from gen.wire import Rng, Zip
from gen.xlsx import Cells, printed, row, worksheet, write

ROWS = 1_000_000
CHANGED = 500_000
HEADERS = ("编号", "组别", "数量", "单价", "折扣", "有效", "行金额", "计入金额")
VARIANTS = {"base": "", "manual": ' calcMode="manual"', "no_cache": "", "stale": ' fullCalcOnLoad="1"', "no_chain": ""}


def price(i):
    return (1 + i % 10) * (100 + i % 997) - i % 5


def totals(rows, factor=1):
    """Exact integer sums taken over record numbers, never over the generated file."""
    groups = [0] * 100
    amount = active = 0
    for i in range(1, rows + 1):
        value = price(i)
        amount += value
        if i % 7:
            active += 1
            groups[i % 100] += value * factor
    return {"active": active, "amount": amount, "groups": groups, "total": sum(groups)}


def _rows(cells, order, cached):
    yield row(1, *(cells.text(f"{c}1", name, 1) for c, name in zip("ABCDEFGH", HEADERS)))
    keys = [cells.strings(f"K{n:02d}") for n in range(100)]
    cells.strings.uses += len(order) - 100
    last = len(order) + 1
    first_g = f'<f t="shared" ref="G2:G{last}" si="0">C2*D2-E2</f>'
    first_h = f'<f t="shared" ref="H2:H{last}" si="1">IF(F2=1,G2*Params!$A$1,0)</f>'
    stale = 1 if cached == "stale" else 0
    for r, i in enumerate(order, 2):
        value = price(i)
        flag = 1 if i % 7 else 0
        g = first_g if r == 2 else '<f t="shared" si="0"/>'
        h = first_h if r == 2 else '<f t="shared" si="1"/>'
        if cached:
            g += f"<v>{value + stale}</v>"
            h += f"<v>{value * flag + stale}</v>"
        yield (f'<row r="{r}"><c r="A{r}"><v>{i}</v></c><c r="B{r}" t="s"><v>{keys[i % 100]}</v></c>'
               f'<c r="C{r}"><v>{1 + i % 10}</v></c><c r="D{r}"><v>{100 + i % 997}</v></c><c r="E{r}"><v>{i % 5}</v></c>'
               f'<c r="F{r}"><v>{flag}</v></c><c r="G{r}">{g}</c><c r="H{r}">{h}</c></row>')


def _summary(cells, last, result, cached):
    stale = 1 if cached == "stale" else 0

    def formula(ref, code, value):
        return cells.formula(ref, code, value + stale if cached else None)

    yield row(1, cells.text("A1", "组别", 1), cells.text("B1", "计入金额", 1))
    for n, value in enumerate(result["groups"]):
        r = n + 2
        yield row(r, cells.text(f"A{r}", f"K{n:02d}"), formula(
            f"B{r}", f"SUMIFS(Data!$H$2:$H${last},Data!$B$2:$B${last},A{r})", value))
    yield row(102, cells.text("A102", "合计"), formula("B102", "SUM(B2:B101)", result["total"]),
              formula("C102", f"SUM(Data!H2:H{last})", result["total"]),
              formula("D102", f"COUNTIF(Data!F2:F{last},1)", result["active"]))


def _chain(last):
    yield '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
    yield '<calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">'
    for r in range(2, last + 1):
        yield f'<c r="G{r}" i="1"/><c r="H{r}" i="1"/>'
    for r in range(2, 103):
        yield f'<c r="B{r}" i="3"/>'
    yield '<c r="C102" i="3"/><c r="D102" i="3"/></calcChain>'


def digest(values):
    return sha256("\n".join(map(str, values)).encode()).hexdigest()


def write_book(path, order, variant):
    last = len(order) + 1
    cached = {"no_cache": "", "stale": "stale"}.get(variant, "correct")
    result = totals(len(order))
    cells = Cells()
    sheets = {
        "Data": worksheet(_rows(cells, order, cached), size=f"A1:H{last}",
                          columns='<cols><col min="1" max="8" width="9" customWidth="1"/></cols>'),
        "Params": worksheet([row(1, cells.number("A1", 1))]),
        "Summary": worksheet(_summary(cells, last, result, cached)),
        "Sparse": worksheet([row(1048576, cells.number("XFD1048576", 42))]),
    }
    chain = variant != "no_chain"
    extra = {"xl/calcChain.xml": ("spreadsheetml.calcChain", _chain(last))} if chain else {}
    links = [("chain", "calcChain", "calcChain.xml")] if chain else []
    with Zip(path) as archive:
        write(archive, sheets, cells, names=printed("Data", "A1:H201"), calc=VARIANTS[variant], extra=extra, links=links)
    return result


def _groups(result, **changes):
    groups = list(result["groups"])
    for key, delta in changes.items():
        groups[int(key[1:])] += delta
    return {"groups": groups, "group_total": sum(groups), "data_total": sum(groups), "active": result["active"]}


def _kernel(rows, order, ranked, result, detail, d_cell, b_cell, regroup, raised, doubled, visible):
    last = rows + 1
    sums = ["Summary!B102", "Summary!C102"]
    total = result["total"]
    group, next_group, moved = regroup
    at = detail["row"]
    price_edit = [(d_cell, detail["D"])]
    priced = {f"Data!G{at}": detail["G"], f"Data!H{at}": detail["H"], f"Summary!B{group + 2}": raised["groups"][group],
              **dict.fromkeys(sums, raised["group_total"])}
    double = [("Params!A1", 2)]
    grown = {f"Data!G{at}": price(order[at - 2]), "Summary!B2": doubled["groups"][0], **dict.fromkeys(sums, doubled["group_total"])}
    every = 2 * rows + 103
    known = {f"Data!A{last}": order[-1], "Sparse!XFD1048576": 42, "Summary!D102": result["active"], **dict.fromkeys(sums, total)}
    out = book({"at": "Data!A1", "before": HEADERS[0], "after": "记录号"}, known, 5, "Data!K1")
    ready = calculated("fully_available", price_edit, {**known, **priced})
    groups = result["groups"]
    full = calculated("calculate_full", double, grown, every, rule="special")
    out |= {
        "ready.edit.cold": {**ready, "state": "process_cold", "rule": "special"}, "ready.edit.hot": {**ready, "state": "hot"},
        **passes("calculate.edit", calculated("calculate_edit", price_edit, priced, rule="special")),
        **passes("calculate.parameter", calculated("calculate_edit", double, grown, rule="special")),
        "calculate.regroup": calculated("calculate_edit", [(b_cell, f"K{next_group:02d}")], {
            f"Summary!B{group + 2}": groups[group] - moved, f"Summary!B{next_group + 2}": groups[next_group] + moved,
            **dict.fromkeys(sums, total)}),
        "calculate.dirty": calculated("calculate_pending", price_edit, priced),
        "calculate.all": full, "calculate.all.repeated": {**full, "pass": "repeated"}, "calculate.all.threads": one_thread(full),
        "calculate.rebuild": {**full, "operation": "calculate_rebuild"},
        "calculate.idle": calculated("calculate_unchanged", [], dict.fromkeys(sums, total), 0),
        "calculate.cancel": run("cancel_calculation", {"delay_ms": 200}, {"version_kept": True}),
    }
    shown = {"cell": cell("Data!A1")}
    ends = {f"Data!{c}{r}": v for r, i in ((2, ranked[0]), (last, ranked[-1]))
            for c, v in (("A", i), ("G", price(i)), ("H", price(i) if i % 7 else 0))}
    target, expect = reads({**ends, **dict.fromkeys(sums, total)})
    out["sort"] = run("sort", {**shown, **target, "range": ["Data", 1, 0, rows, 8], "keys": [[1, False], [3, True], [0, False]]},
                      expect, rule="special")
    out["filter"] = run("filter", {**shown, "range": ["Data", 0, 0, last, 8], "filter_column": 5, "filter_value": "1"},
                        {"visible_rows": visible})
    for name, edits in (("edit", price_edit), ("parameter", double)):
        target = {**shown, "edits": [[*cell(ref), value] for ref, value in edits]}
        out[f"save.{name}"] = run("save", target, {"reopened_matches": True}, rule="special")
    return out


def t2(path, key, variant="base", rows=ROWS):
    order = Rng(key).shuffle(list(range(1, rows + 1)))
    result = write_book(path, order, variant)
    changed = min(CHANGED, rows // 2)
    at = order.index(changed) + 2
    last = rows + 1
    unit = 1 + changed % 10 if changed % 7 else 0
    group, next_group = changed % 100, (changed + 1) % 100
    moved = price(changed) if changed % 7 else 0
    same = _groups(result)
    raised = _groups(result, **{f"K{group:02d}": unit})
    doubled = {**same, "groups": [2 * g for g in same["groups"]], "group_total": 2 * same["group_total"],
               "data_total": 2 * same["data_total"]}
    regrouped = _groups(result, **{f"K{group:02d}": -moved})
    regrouped = _groups({**result, "groups": regrouped["groups"]}, **{f"K{next_group:02d}": moved})
    detail = {"row": at, "D": 101 + changed % 997, "G": price(changed) + 1 + changed % 10, "H": moved + unit}
    d_cell, b_cell = f"Data!D{at}", f"Data!B{at}"
    raise_price = step("set_cell", {**raised, "detail": detail, "work": {
        "detail_evaluated": 2, "summary_evaluated_max": 102, "changed": 5}}, at=d_cell, value=detail["D"])
    double = step("set_cell", {**doubled, "amount": result["amount"], "work": {
        "G_evaluated": 0, "H_evaluated": rows, "H_changed": result["active"]}}, at="Params!A1", value=2)
    ranked = sorted(range(1, rows + 1), key=lambda i: (i % 100, -(100 + i % 997), i))
    kept = [i for i in ranked if i % 7]
    sort = step("sort", {"order_sha256": digest(ranked), "first": ranked[:5], "last": ranked[-5:],
                         "formulas": "own_row", **same}, range=f"Data!A1:H{last}", header=True,
                keys=[["B", "ascending"], ["D", "descending"], ["A", "ascending"]])
    select = step("filter", {"visible": len(kept), "order_sha256": digest(kept)}, range=f"Data!A1:H{last}", column="F",
                  equals=1)
    head = {"at": "Data!A1", "before": HEADERS[0], "after": "记录号"}
    tail = {"at": f"Data!A{last}", "text": str(order[-1]), "range": f"Data!A2:A{last}"}
    batch = {
        "paste": [step("paste", {"cells": 8000}, at="Sparse!A1", rows=[[r * 8 + c for c in range(8)] for r in range(1000)])],
        "replace": [step("replace_all", {"count": rows // 100 + 1, "group_total": result["total"]}, find="K07",
                         text="Q07", scope="workbook")],
        "typing": [step("type", {"cells": 1000}, at="Sparse!J1", events=1000, rate_hz=0, keys="1\n")],
    }
    view = {"first": "Data!A1", "last": f"Data!A{last}"}
    traces = common(head, tail, 5, ["xl/sharedStrings.xml", "xl/worksheets/sheet1.xml"], batch, view, "Data!A1:H201")
    probe = [step("read", {"value": order[-1]}, at=f"Data!A{last}"), step("read", {"value": 42}, at="Sparse!XFD1048576"),
             step("read", {"value": result["active"]}, at="Summary!D102")]
    save_reopen = [step("save", {"changed": {"cells": [d_cell]}}), step("close"), step("open", process="idle")]
    traces |= {
        "table.ready": [step("open", process="new"), *probe, raise_price],
        "calculate.edit": [raise_price], "calculate.parameter": [double],
        "calculate.regroup": [step("set_cell", {**regrouped, "moved": moved}, at=b_cell, value=f"K{next_group:02d}")],
        "calculate.dirty": [step("set_calculation", mode="manual"), {**raise_price, "expect": {"pending": True}},
                            step("calculate", raise_price["expect"], scope="dirty")],
        "calculate.all": [step("set_calculation", mode="manual"), {**double, "expect": {"pending": True}},
                          step("calculate", {**double["expect"], "work": {"evaluated": 2 * rows + 103}}, scope="all")],
        "calculate.rebuild": [step("set_calculation", mode="manual"), {**double, "expect": {"pending": True}},
                              step("calculate", {**double["expect"], "work": {"evaluated": 2 * rows + 103}},
                                   scope="rebuild")],
        "calculate.idle": [step("calculate", same, scope="dirty")],
        "sort": [sort], "filter": [select, step("clear_filter", {"visible": rows})],
        "sort_filter": [sort, select, step("clear_filter", {"visible": rows, "order_sha256": digest(ranked)})],
        "goto.first": [step("open", process="idle"), step("goto", {"value": order[-1]}, at=f"Data!A{last}")],
        "goto.remote": [step("goto", {"value": 42}, at="Sparse!XFD1048576"), step("goto", at="Data!A1"),
                        step("goto", {"value": 42}, at="Sparse!XFD1048576", repeat=True)],
        "save.edit": [raise_price, *save_reopen, step("read", {"value": raised["group_total"]}, at="Summary!B102")],
        "save.parameter": [double, *save_reopen, step("read", {"value": doubled["group_total"]}, at="Summary!B102")],
        "scroll.ladder": ladder("cells", "Data!A2"),
        "whole": [step("open", process="new"), double, sort, step("save"), step("close", {"locked": False}), step("wait", ms=30_000),
                  step("read_memory")],
        "open.parameter.save": [step("open", process="new"), double, *save_reopen,
                                step("read", {"value": doubled["data_total"]}, at="Summary!C102")],
    }
    kernel = _kernel(rows, order, ranked, result, detail, d_cell, b_cell, (group, next_group, moved), raised, doubled, len(kept))
    if variant in ("no_cache", "stale"):
        shown = None if variant == "no_cache" else result["total"] + 1
        traces = {"open.recalculate": [step("open", {"cached": shown}, process="idle"),
                                       step("read", {"value": result["total"]}, at="Summary!B102"), *probe]}
        kernel = {"ready.hot": kernel["ready.hot"]}
    elif variant == "no_chain":
        traces = {"open.no_chain": [step("open", process="idle"), *probe, raise_price]}
        kernel = {"ready.edit.hot": kernel["ready.edit.hot"], "calculate.rebuild": kernel["calculate.rebuild"]}
    elif variant == "manual":
        wanted = ("calculate.dirty", "calculate.all", "calculate.rebuild", "calculate.idle")
        traces = {name: traces[name][1:] if name != "calculate.idle" else traces[name] for name in wanted}
        kernel = {name: kernel[name] for name in ("calculate.dirty", "calculate.all", "calculate.rebuild")}
        traces["open.manual"] = [step("open", {"mode": "manual"}, process="idle")]
    facts = {"rows": rows, "cells": 8 * rows, "formulas": 2 * rows + 103, "order_sha256": digest(order),
             "amount": result["amount"], "changed_id": changed, "changed_row": at, "last_id": order[-1], **same,
             "mode": "manual" if variant == "manual" else "automatic"}
    return {"facts": facts, "traces": traces, "kernel": kernel}
