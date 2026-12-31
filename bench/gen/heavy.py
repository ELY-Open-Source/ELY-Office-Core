"""T3: lookup, dependency, range, dynamic array and pivot loads."""
from itertools import accumulate

from gen.kernel import book, calculated, incremental, one_thread, passes
from gen.million import digest
from gen.pivot import t3_pivot
from gen.steps import common, step
from gen.wire import Rng, Zip
from gen.xlsx import Cells, column, printed, row, worksheet, write

KEYS, QUERIES, EDGE = 200_000, 100_000, 100
CHAIN, CHAINS, LEVELS = 100_000, 1000, 100
SCAN, GROUPS = 1_000_000, 500
SPILL = 200_000


def _last(at, values):
    """The last value of a column and how often that whole-cell value occurs in it."""
    sheet, cell = at.split("!")
    letters = cell.rstrip("0123456789")
    return {"at": at, "text": str(values[-1]), "count": values.count(values[-1]), "range": f"{sheet}!{letters}1:{cell}"}


def _shared(sheet, area, probe, last, scratch="AA"):
    batch = {
        "paste": [step("paste", {"cells": 4000}, at=f"{sheet}!{scratch}1",
                       rows=[[4 * r + c for c in range(4)] for r in range(1000)])],
        "replace": [step("replace_all", {"count": 1}, find=probe["before"], text=probe["after"], scope="workbook")],
        "typing": [step("type", {"cells": 1000}, at=f"{sheet}!{scratch}2001", events=1000, rate_hz=0, keys="1\n")],
    }
    view = {"first": f"{sheet}!A1", "last": last["at"]}
    return common(probe, last, 5, ["xl/sharedStrings.xml"], batch, view, f"{sheet}!{area}")


def _kernel(probe, known, scratch="AA1"):
    return book(probe, known, 5, f"{probe['at'].split('!')[0]}!{scratch}")


def lookup(path, key, engine):
    """100,000 exact cross-sheet lookups over 200,000 distinct text keys, plus duplicate and missing keys."""
    rng = Rng(key)
    names = rng.shuffle([f"K{n:06d}-{(n * 7919) % 1000:03d}" for n in range(1, KEYS + 1)])
    values = [rng.between(1, 9_999_999) for _ in names]
    picks = [rng.below(KEYS) for _ in range(QUERIES)]
    repeats = [(f"DUP-{n % EDGE:03d}", rng.between(1, 99999)) for n in range(2 * EDGE)]
    first, last = {}, {}
    for name, value in repeats:
        first.setdefault(name, value)
        last[name] = value
    asked = [f"DUP-{n:03d}" for n in range(EDGE)] + [f"MISSING-{n:03d}" for n in range(EDGE)]
    keys, results = f"Keys!$A$2:$A${KEYS + 1}", f"Keys!$B$2:$B${KEYS + 1}"

    def code(cell, keys, results, final=False):
        if engine == "xlookup":
            return f"_xlfn.XLOOKUP({cell},{keys},{results}{',,0,-1' if final else ''})"
        if final:
            row_number = f"SUMPRODUCT(MAX(({keys}={cell})*ROW({keys})))-1"
            return f"IF(COUNTIF({keys},{cell})=0,NA(),INDEX({results},{row_number}))"
        return f"INDEX({results},MATCH({cell},{keys},0))"

    cells = Cells()

    def key_rows():
        yield row(1, cells.text("A1", "键", 1), cells.text("B1", "值", 1))
        for r, (name, value) in enumerate(zip(names, values), 2):
            yield row(r, cells.text(f"A{r}", name), cells.number(f"B{r}", value))

    def query_rows():
        total = sum(values[p] for p in picks)
        yield row(1, cells.text("A1", "查询键", 1), cells.text("B1", "结果", 1),
                  cells.formula("D1", f"SUM(B2:B{QUERIES + 1})", total))
        for r, p in enumerate(picks, 2):
            yield row(r, cells.text(f"A{r}", names[p]), cells.formula(f"B{r}", code(f"A{r}", keys, results), values[p]))

    def edge_rows():
        yield row(1, *(cells.text(f"{c}1", t, 1) for c, t in zip("ABDEF", ("键", "值", "询问", "首个", "末个"))))
        area = [f"${c}$2:${c}${2 * EDGE + 1}" for c in "AB"]
        for r in range(2, 2 * EDGE + 2):
            name, value = repeats[r - 2]
            wanted = asked[r - 2]
            yield row(r, cells.text(f"A{r}", name), cells.number(f"B{r}", value), cells.text(f"D{r}", wanted),
                      cells.formula(f"E{r}", code(f"D{r}", *area), first.get(wanted, "#N/A")),
                      cells.formula(f"F{r}", code(f"D{r}", *area, True), last.get(wanted, "#N/A")))

    sheets = {"Query": worksheet(query_rows()), "Keys": worksheet(key_rows()), "Edge": worksheet(edge_rows())}
    with Zip(path) as archive:
        write(archive, sheets, cells, names=printed("Query", "A1:D201"))
    uses = {}
    for r, p in enumerate(picks, 2):
        uses.setdefault(p, []).append(r)
    target = max(uses, key=lambda p: (len(uses[p]), -p))
    users = [f"Query!B{r}" for r in uses[target]]
    total = sum(values[p] for p in picks)
    count = len(users)
    answers = digest(values[p] for p in picks)
    order = sorted(range(KEYS), key=lambda p: names[p])
    probe = {"at": "Query!A1", "before": "查询键", "after": "查找键"}
    traces = _shared("Query", "A1:D201", probe, _last(f"Keys!A{KEYS + 1}", names))
    edges = {"first": first, "last": last, "missing": "#N/A", "first_column": "Edge!E2:E201", "last_column": "Edge!F2:F201"}
    same = {"total": total, "results_sha256": answers, "edges": edges}
    traces |= {
        "lookup.first": [step("calculate", {**same, "work": {"lookups": QUERIES + 4 * EDGE}}, scope="rebuild")],
        "lookup.repeat": [step("calculate", same, scope="all")],
        "lookup.key": [step("set_cell", {"cells": dict.fromkeys(users, "#N/A"), "total": "#N/A", "changed": count + 1},
                            at=f"Keys!A{target + 2}", value="RENAMED"), step("undo", same)],
        "lookup.value": [step("set_cell", {"cells": dict.fromkeys(users, values[target] + 1), "total": total + count,
                                            "changed": count + 1}, at=f"Keys!B{target + 2}", value=values[target] + 1)],
        "lookup.insert_row": [step("insert_rows", {**same, "last_key_row": KEYS + 2}, at="Keys!2", count=1)],
        "lookup.reorder": [step("sort", {**same, "order_sha256": digest(names[p] for p in order)},
                                range=f"Keys!A1:B{KEYS + 1}", header=True, keys=[["A", "ascending"]])],
    }
    kernel = _kernel(probe, {"Query!D1": total, f"Keys!A{KEYS + 1}": names[-1]})
    checks = {"Query!D1": total, **{f"Edge!{c}{r}": v for r in (2, EDGE + 1, EDGE + 2) for c, table in (("E", first), ("F", last))
                                    for v in [table.get(asked[r - 2], "#N/A")]}}
    idle = next(p for p in range(KEYS) if p not in uses)
    base = calculated("calculate_rebuild", [], checks, QUERIES + 4 * EDGE + 1, rule="special")
    value = calculated("calculate_edit", [(f"Keys!B{target + 2}", values[target] + 1)],
                       {users[0]: values[target] + 1, users[-1]: values[target] + 1, "Query!D1": total + count}, rule="special")
    kernel |= {"lookup.first": base, "lookup.repeat": {**base, "operation": "calculate_full", "pass": "repeated"},
               **passes("lookup.value", value, [(f"Keys!A{idle + 2}", "UNUSED")]),
               "lookup.key": calculated("calculate_edit", [(f"Keys!A{target + 2}", "RENAMED")],
                                        {users[0]: "#N/A", "Query!D1": "#N/A"}, rule="special")}
    facts = {"engine": engine, "keys": KEYS, "queries": QUERIES, "formulas": QUERIES + 4 * EDGE + 1, "duplicates": EDGE,
             "missing": EDGE, **same}
    return {"facts": facts, "traces": traces, "kernel": kernel}


def serial_chain(path, key):
    """A1 is an input. A2 to A100001 each add column B to the cell above."""
    rng = Rng(key)
    steps = [rng.between(-9, 9) or 1 for _ in range(CHAIN)]
    values = list(accumulate(steps, initial=rng.between(1, 1000)))
    start, end = values[0], values[-1]
    cells = Cells()

    def rows():
        yield row(1, cells.number("A1", start), cells.text("C1", "串行链"))
        for r, (delta, value) in enumerate(zip(steps, values[1:]), 2):
            code = f'<f t="shared" ref="A2:A{CHAIN + 1}" si="0">A1+B2</f>' if r == 2 else '<f t="shared" si="0"/>'
            yield row(r, f'<c r="A{r}">{code}<v>{value}</v></c>', cells.number(f"B{r}", delta))

    with Zip(path) as archive:
        write(archive, {"Chain": worksheet(rows())}, cells, names=printed("Chain", "A1:D201"))
    last, middle = f"Chain!A{CHAIN + 1}", CHAIN // 2 + 1
    probe = {"at": "Chain!C1", "before": "串行链", "after": "长链条"}
    traces = _shared("Chain", "A1:D201", probe,
                     _last(last, values))

    def change(at, value, work):
        return [step("set_cell", {"cells": {last: end + 7}, "work": {"evaluated": work, "changed": work}}, at=at, value=value),
                step("undo", {"cells": {last: end}})]

    traces |= {"chain.head": change("Chain!A1", start + 7, CHAIN),
               "chain.middle": change(f"Chain!B{middle}", steps[middle - 2] + 7, CHAIN + 2 - middle),
               "chain.end": change(f"Chain!B{CHAIN + 1}", steps[-1] + 7, 1),
               "chain.all": [step("calculate", {"cells": {last: end}, "work": {"evaluated": CHAIN}}, scope="all")]}
    kernel = _kernel(probe, {last: end})
    for name, at, value, work in (("head", "Chain!A1", start, CHAIN), ("middle", f"Chain!B{middle}", steps[middle - 2], CHAIN + 2 - middle),
                                  ("end", f"Chain!B{CHAIN + 1}", steps[-1], 1)):
        kernel |= incremental(f"chain.{name}", [(at, value + 7)], {last: end + 7}, work, rule="special")
    kernel["chain.all"] = calculated("calculate_full", [], {last: end}, CHAIN)
    return {"facts": {"formulas": CHAIN, "chains": 1, "levels": CHAIN, "start": start, "end": end}, "traces": traces,
            "kernel": kernel}


def parallel_chains(path, key):
    """1,000 columns, one input on row 1 and 100 dependent levels below it."""
    rng = Rng(key)
    heads = [rng.between(1, 1_000_000) for _ in range(CHAINS)]
    names = [column(c) for c in range(CHAINS)]
    cells = Cells()

    def rows():
        yield row(1, *(cells.number(f"{n}1", h) for n, h in zip(names, heads)))
        for r in range(2, LEVELS + 2):
            yield row(r, *(f'<c r="{n}{r}">' + (f'<f t="shared" ref="{n}2:{n}{LEVELS + 1}" si="{c}">{n}1+1</f>' if r == 2 else
                           f'<f t="shared" si="{c}"/>') + f"<v>{h + r - 1}</v></c>"
                           for c, (n, h) in enumerate(zip(names, heads))))
        yield row(LEVELS + 5, cells.text(f"A{LEVELS + 5}", "独立链"))

    with Zip(path) as archive:
        write(archive, {"Chains": worksheet(rows())}, cells, names=printed("Chains", "A1:H201"))
    foot = LEVELS + 1
    total = sum(heads) + CHAINS * LEVELS
    pick = rng.below(CHAINS)
    probe = {"at": f"Chains!A{LEVELS + 5}", "before": "独立链", "after": "并行链"}
    traces = _shared("Chains", "A1:H201", probe,
                     {"at": f"Chains!{names[-1]}{foot}", "text": str(heads[-1] + LEVELS), "count": heads.count(heads[-1]),
                      "range": f"Chains!A{foot}:{names[-1]}{foot}"}, scratch="AMA")
    ends = {"range": f"Chains!A{foot}:{names[-1]}{foot}"}
    traces |= {
        "chains.one": [step("set_cell", {"cells": {f"Chains!{names[pick]}{foot}": heads[pick] + 5 + LEVELS},
                                         "work": {"evaluated": LEVELS, "changed": LEVELS}},
                            at=f"Chains!{names[pick]}1", value=heads[pick] + 5)],
        "chains.every": [step("paste", {"sum": {**ends, "value": total + 5 * CHAINS},
                                        "work": {"evaluated": CHAINS * LEVELS, "changed": CHAINS * LEVELS}},
                              at="Chains!A1", rows=[[h + 5 for h in heads]])],
        "chains.all": [step("calculate", {"sum": {**ends, "value": total}, "work": {"evaluated": CHAINS * LEVELS}},
                            scope="all")],
    }
    tail = f"Chains!{names[-1]}{foot}"
    kernel = _kernel({"at": "Chains!A1", "before": heads[0], "after": heads[0] + 1}, {tail: heads[-1] + LEVELS}, "AMA1")
    whole = calculated("calculate_full", [], {f"Chains!A{foot}": heads[0] + LEVELS, tail: heads[-1] + LEVELS}, CHAINS * LEVELS)
    kernel |= {
        **incremental("chains.one", [(f"Chains!{names[pick]}1", heads[pick] + 5)],
                      {f"Chains!{names[pick]}{foot}": heads[pick] + 5 + LEVELS}, LEVELS),
        "chains.all": whole, "chains.all.threads": one_thread(whole),
    }
    return {"kernel": kernel, "facts": {"formulas": CHAINS * LEVELS, "chains": CHAINS, "levels": LEVELS, "sum": {**ends, "value": total}},
            "traces": traces}


def references(path, key):
    """Names, OFFSET and INDIRECT that change target."""
    rng = Rng(key)
    size = 1000
    left, right = ([rng.between(1, 10_000) for _ in range(size)] for _ in range(2))
    a, b = sum(left), sum(right)
    codes = ("SUM(Picked)", f'SUM(INDIRECT("Data!"&A1&"1:"&A1&"{size}"))', f"SUM(OFFSET(Data!$A$1,0,B1,{size},1))")
    cells = Cells()
    sheets = {
        "Links": worksheet([row(1, cells.text("A1", "A"), cells.number("B1", 0), cells.text("C1", "引用改向")),
                            row(2, *(cells.formula(f"{c}2", code, a) for c, code in zip("ABC", codes)))]),
        "Data": worksheet(row(r, cells.number(f"A{r}", x), cells.number(f"B{r}", y))
                          for r, (x, y) in enumerate(zip(left, right), 1)),
    }
    names = printed("Links", "A1:D201") + f'<definedName name="Picked">Data!$A$1:$A${size}</definedName>'
    with Zip(path) as archive:
        write(archive, sheets, cells, names=names)
    probe = {"at": "Links!C1", "before": "引用改向", "after": "目标切换"}
    traces = _shared("Links", "A1:D201", probe,
                     _last(f"Data!B{size}", right))
    traces |= {
        "references.name": [step("set_name", {"cells": {"Links!A2": b, "Links!B2": a, "Links!C2": a}}, name="Picked",
                                 refers_to=f"Data!$B$1:$B${size}"),
                            step("set_cell", {"cells": {"Links!A2": b + 1, "Links!B2": a}}, at="Data!B1", value=right[0] + 1)],
        "references.indirect": [step("set_cell", {"cells": {"Links!A2": a, "Links!B2": b, "Links!C2": a}}, at="Links!A1",
                                     value="B"),
                                step("set_cell", {"cells": {"Links!A2": a + 1, "Links!B2": b}}, at="Data!A1",
                                     value=left[0] + 1)],
        "references.offset": [step("set_cell", {"cells": {"Links!A2": a, "Links!B2": a, "Links!C2": b}}, at="Links!B1",
                                   value=1),
                              step("set_cell", {"cells": {"Links!C2": b + 1}}, at="Data!B1", value=right[0] + 1)],
    }
    kernel = _kernel(probe, {f"Data!B{size}": right[-1], "Links!A2": a}) | {
        "references.indirect": calculated("calculate_edit", [("Links!A1", "B")], {"Links!A2": a, "Links!B2": b, "Links!C2": a}),
        "references.offset": calculated("calculate_edit", [("Links!B1", 1)], {"Links!A2": a, "Links!B2": a, "Links!C2": b}),
        "references.value": calculated("calculate_edit", [("Data!A1", left[0] + 1)],
                                       {"Links!A2": a + 1, "Links!B2": a + 1, "Links!C2": a + 1}),
    }
    return {"facts": {"formulas": 3, "sums": {"A": a, "B": b}}, "traces": traces, "kernel": kernel}


def loops(path, key):
    """One loop that converges and one that only stops at the limit, with iteration off or on."""
    goal = 10 * Rng(key).between(1, 100)
    # Halving the distance to the goal is exact in binary, so the result after n steps is known without rounding.
    iterations = next(n for n in range(1, 100) if goal * 1000 < 2 ** n)
    settled = goal - goal / 2 ** iterations
    cells = Cells()
    sheet = [row(1, cells.formula("A1", "(A1+B1)/2", 0), cells.number("B1", goal), cells.text("D1", "循环引用")),
             row(3, cells.formula("A3", "A3+C3", 0), cells.number("C3", 0))]
    with Zip(path) as archive:
        write(archive, {"Loop": worksheet(sheet)}, cells, names=printed("Loop", "A1:D201"))
    probe = {"at": "Loop!D1", "before": "循环引用", "after": "循环处理"}
    traces = _shared("Loop", "A1:D201", probe, {"at": "Loop!B1", "text": str(goal), "range": "Loop!B1:B1"})
    located = {"cycles": [["Loop!A1"], ["Loop!A3"]], "converged": False}
    traces |= {
        "loop.off": [step("calculate", located, scope="all")],
        "loop.converges": [step("set_iteration", on=True, count=100, delta="0.001"),
                           step("calculate", {"cells": {"Loop!A1": settled, "Loop!A3": 0}, "iterations": iterations,
                                              "converged": True, "tolerance": 0.001}, scope="all")],
        "loop.limit": [step("set_iteration", on=True, count=100, delta="0.001"),
                       step("set_cell", {"cells": {"Loop!A3": 100}, "iterations": 100, "converged": False},
                            at="Loop!C3", value=1)],
    }
    return {"facts": {"formulas": 2, "loops": 2, "goal": goal, "iterations": iterations}, "traces": traces,
            "kernel": _kernel(probe, {"Loop!B1": goal})}


def scan(path, key, whole):
    """1,000 conditional sums share one million rows, half by text and half by a numeric threshold."""
    rng = Rng(key)
    data = [(rng.below(GROUPS), rng.below(GROUPS), rng.between(1, 9999)) for _ in range(SCAN)]
    by_text, by_number = [0] * GROUPS, [0] * GROUPS
    for group, level, amount in data:
        by_text[group] += amount
        by_number[level] += amount
    above, total = [0] * GROUPS, 0
    for level in range(GROUPS - 1, -1, -1):
        total += by_number[level]
        above[level] = total
    last = SCAN + 1
    text, number, amounts = (f"Data!${c}:${c}" if whole else f"Data!${c}$2:${c}${last}" for c in "ABC")
    cells = Cells()

    def data_rows():
        yield row(1, *(cells.text(f"{c}1", t, 1) for c, t in zip("ABC", ("组别", "级别", "金额"))))
        names = [cells.strings(f"G{n:03d}") for n in range(GROUPS)]
        cells.strings.uses += SCAN - GROUPS
        for r, (group, level, amount) in enumerate(data, 2):
            yield (f'<row r="{r}"><c r="A{r}" t="s"><v>{names[group]}</v></c><c r="B{r}"><v>{level}</v></c>'
                   f'<c r="C{r}"><v>{amount}</v></c></row>')

    def sums():
        yield row(1, cells.text("A1", "条件", 1), cells.text("B1", "合计", 1))
        for n in range(GROUPS):
            yield row(n + 2, cells.text(f"A{n + 2}", f"G{n:03d}"),
                      cells.formula(f"B{n + 2}", f"SUMIFS({amounts},{text},A{n + 2})", by_text[n]))
        for n in range(GROUPS):
            r = n + GROUPS + 2
            yield row(r, cells.number(f"A{r}", n), cells.formula(f"B{r}", f'SUMIFS({amounts},{number},">="&A{r})', above[n]))

    with Zip(path) as archive:
        write(archive, {"Sums": worksheet(sums()), "Data": worksheet(data_rows())}, cells, names=printed("Sums", "A1:D201"))
    probe = {"at": "Sums!B1", "before": "合计", "after": "汇总"}
    traces = _shared("Sums", "A1:D201", probe,
                     _last(f"Data!C{last}", [d[2] for d in data]))
    pick = rng.below(SCAN)
    group, level, amount = data[pick]
    target = (group + 1) % GROUPS
    same = {"text_sums_sha256": digest(by_text), "number_sums_sha256": digest(above)}
    regrouped = {f"Sums!B{group + 2}": by_text[group] - amount, f"Sums!B{target + 2}": by_text[target] + amount}
    added = {f"Sums!B{r}": v for r, v in (
        (2, by_text[0] + 500), (GROUPS + 2, above[0] + 500), (GROUPS + 9, above[7] + 500), (GROUPS + 10, above[8]))}
    outside = [("A", "G000"), ("B", 7), ("C", 500)]
    appended = [step("set_cell", at=f"Data!{c}{last + 1}", value=v) for c, v in outside]
    appended[-1]["expect"] = ({"cells": added, "work": {"changed": 9}} if whole else {**same, "work": {"evaluated": 0}})
    traces |= {
        "scan.first": [step("calculate", same, scope="rebuild")], "scan.repeat": [step("calculate", same, scope="all")],
        "scan.condition": [step("set_cell", {"cells": regrouped, "work": {"changed": 2}}, at=f"Data!A{pick + 2}",
                                value=f"G{target:03d}")],
        "scan.outside": appended,
    }
    some = {f"Sums!B{n}": v for n, v in ((2, by_text[0]), (GROUPS + 1, by_text[-1]), (GROUPS + 2, above[0]), (2 * GROUPS + 1, above[-1]))}
    base = calculated("calculate_rebuild", [], some, 2 * GROUPS, rule="special")
    kept = {f"Sums!B{r}": v for r, v in ((2, by_text[0]), (GROUPS + 2, above[0]), (GROUPS + 9, above[7]), (GROUPS + 10, above[8]))}
    kernel = _kernel(probe, some) | {
        "scan.first": base, "scan.repeat": {**base, "operation": "calculate_full", "pass": "repeated"}, "scan.threads": one_thread(base),
        "scan.condition": calculated("calculate_edit", [(f"Data!A{pick + 2}", f"G{target:03d}")], regrouped, rule="special"),
        **incremental("scan.outside", [(f"Data!{c}{last + 1}", v) for c, v in outside], added if whole else kept,
                      None if whole else 0),
    }
    facts = {"rows": SCAN, "formulas": 2 * GROUPS, "ranges": "columns" if whole else "cells", **same,
             "text_sums": by_text, "number_sums": above}
    return {"facts": facts, "traces": traces, "kernel": kernel}


METADATA = """<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<metadata xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
xmlns:xda="http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray"><metadataTypes count="1">
<metadataType name="XLDAPR" minSupportedVersion="120000" copy="1" pasteAll="1" pasteValues="1" merge="1" splitFirst="1"
rowColShift="1" clearFormats="1" clearComments="1" assign="1" coerce="1" cellMeta="1"/></metadataTypes>
<futureMetadata name="XLDAPR" count="1"><bk><extLst><ext uri="{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}">
<xda:dynamicArrayProperties fDynamic="1" fCollapsed="0"/></ext></extLst></bk></futureMetadata>
<cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata></metadata>"""


def arrays(path, key):
    """FILTER, SORT and UNIQUE over 200,000 by 4 cells. The first filter keeps exactly 100,000 rows."""
    rng = Rng(key)
    amounts = rng.shuffle(list(range(1, SPILL + 1)))
    ranks = rng.shuffle(list(range(1, SPILL + 1)))
    data = [(n + 1, f"U{rng.below(1000):03d}", amounts[n], ranks[n]) for n in range(SPILL)]
    last = SPILL + 1
    cells = Cells()

    def put(ref, value):
        return cells.text(ref, value) if isinstance(value, str) else cells.number(ref, value)

    def source():
        yield row(1, *(cells.text(f"{c}1", t, 1) for c, t in zip("ABCD", ("编号", "类别", "金额", "名次"))))
        for r, record in enumerate(data, 2):
            yield row(r, *(put(f"{c}{r}", v) for c, v in zip("ABCD", record)))

    def spilled(code, records):
        width = "ABCD"[len(records[0]) - 1]
        for r, record in enumerate(records, 1):
            # Spilled cells hold formula results, so their text is stored in place and not in the shared table.
            out = [f'<c r="{c}{r}" t="str"><v>{v}</v></c>' if isinstance(v, str) else cells.number(f"{c}{r}", v)
                   for c, v in zip("ABCD", record)]
            if r == 1:
                kind = ' t="str"' if isinstance(record[0], str) else ""
                out[0] = (f'<c r="A1" cm="1"{kind}><f t="array" ref="A1:{width}{len(records)}">{code}</f>'
                          f"<v>{record[0]}</v></c>")
            yield row(r, *out)

    def summary(kept):
        return [len(kept), sum(r[2] for r in kept)]

    def keep(limit):
        return [r for r in data if r[3] <= limit]

    kept, ranked = keep(SPILL // 2), sorted(data, key=lambda r: -r[2])
    unique = list(dict.fromkeys(r[1] for r in data))
    count, total = summary(kept)
    anchor = "_xlfn.ANCHORARRAY(Kept!$A$1)"
    check = [("A2", f"ROWS({anchor})", count), ("B2", f"SUM(INDEX({anchor},0,3))", total),
             ("C2", "INDEX(_xlfn.ANCHORARRAY(Sorted!$A$1),1,3)", SPILL),
             ("D2", "ROWS(_xlfn.ANCHORARRAY(Unique!$A$1))", len(unique))]
    sheets = {
        "Check": worksheet([row(1, cells.number("A1", SPILL // 2), cells.text("B1", "筛选上限")),
                            row(2, *(cells.formula(*c) for c in check))]),
        "Data": worksheet(source()),
        "Kept": worksheet(spilled(f"_xlfn._xlws.FILTER(Data!A2:D{last},Data!D2:D{last}&lt;=Check!A1)", kept)),
        "Sorted": worksheet(spilled(f"_xlfn._xlws.SORT(Data!A2:D{last},3,-1)", ranked)),
        "Unique": worksheet(spilled(f"_xlfn.UNIQUE(Data!B2:B{last})", [(u,) for u in unique])),
    }
    with Zip(path) as archive:
        write(archive, sheets, cells, names=printed("Check", "A1:D201"),
              extra={"xl/metadata.xml": ("spreadsheetml.sheetMetadata", METADATA)},
              links=[("metadata", "sheetMetadata", "metadata.xml")])
    probe = {"at": "Check!B1", "before": "筛选上限", "after": "保留上限"}
    traces = _shared("Check", "A1:D201", probe,
                     _last(f"Data!A{last}", [d[0] for d in data]))

    def resize(limit):
        rows = keep(limit)
        size, amount = summary(rows)
        return step("set_cell", {"spill": {"at": "Kept!A1", "rows": size, "columns": 4, "sha256": digest(r[0] for r in rows)},
                                 "cells": {"Check!A2": size, "Check!B2": amount}, "empty_from": f"Kept!A{size + 1}"},
                    at="Check!A1", value=limit)

    start = resize(SPILL // 2)["expect"]
    blocked = {"cells": {"Kept!A1": "#SPILL!", "Kept!C50": "BLOCK"}, "any_error": ["Check!A2", "Check!B2"],
               "empty_from": "Kept!A2", "except": ["Kept!C50"]}
    block = step("set_cell", blocked, at="Kept!C50", value="BLOCK")
    traces |= {
        "array.grow": [resize(150_000), step("undo", start)], "array.shrink": [resize(5000), step("undo", start)],
        "array.block": [block, step("clear", start, range="Kept!C50")], "array.block_undo": [block, step("undo", start)],
        "array.all": [step("calculate", {**start, "sorted_sha256": digest(r[0] for r in ranked),
                                         "unique_sha256": digest(unique)}, scope="all")],
    }
    facts = {"rows": SPILL, "columns": 4, "kept": count, "unique": len(unique), "formulas": 7, **start,
             "sorted_sha256": digest(r[0] for r in ranked), "unique_sha256": digest(unique)}

    def limited(limit):
        rows = keep(limit)
        size, amount = summary(rows)
        return calculated("calculate_edit", [("Check!A1", limit)], {
            "Kept!A1": rows[0][0], f"Kept!A{size}": rows[-1][0], f"Kept!A{size + 1}": None, "Check!A2": size, "Check!B2": amount},
            rule="special")

    tops = {"Check!A2": count, "Check!B2": total, "Check!C2": SPILL, "Check!D2": len(unique)}
    kernel = _kernel(probe, tops) | {
        "array.grow": limited(150_000), "array.shrink": limited(5000),
        "array.block": calculated("calculate_edit", [("Kept!C50", "BLOCK")], {"Kept!A1": "#SPILL!", "Kept!A2": None, "Kept!C50": "BLOCK"}),
        "array.all": calculated("calculate_full", [], tops),
    }
    return {"facts": facts, "traces": traces, "kernel": kernel}


BUILDERS = {
    "xlookup": lambda path, key: lookup(path, key, "xlookup"), "match": lambda path, key: lookup(path, key, "match"),
    "serial": serial_chain, "parallel": parallel_chains, "references": references, "loops": loops,
    "scan_cells": lambda path, key: scan(path, key, False), "scan_columns": lambda path, key: scan(path, key, True),
    "arrays": arrays, "pivot": t3_pivot,
}
