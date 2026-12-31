"""Targets and expected facts for the timing driver, whose object, row and column numbers start at zero."""
import re

PROBE_AGAIN = "重开后编辑"


def run(operation, target, expect, **more):
    """`more` may set state, pass, events, metric, rule, settings and vary."""
    return {"operation": operation, "target": target, "expect": expect, **more}


def cell(ref):
    sheet, name = ref.split("!")
    letters, digits = re.fullmatch(r"([A-Z]+)(\d+)", name).groups()
    column = 0
    for letter in letters:
        column = column * 26 + ord(letter) - 64
    return [sheet, int(digits) - 1, column - 1]


def put(ref, value):
    return [*cell(ref), value]


def reads(values):
    """`values` maps references to expected results. Returns the matching target and expectation parts."""
    return {"read": [cell(ref) for ref in values]}, {"values": list(values.values())}


def calculated(operation, edits, values, evaluated=None, **more):
    target, expect = reads(values)
    if edits:
        target["edits"] = [put(*e) for e in edits]
    if evaluated is not None:
        expect["evaluated"] = evaluated
    return run(operation, target, expect, **more)


def passes(name, item, key_edits=None):
    """The same action on cold caches, on warm caches, and after an index key changed."""
    out = {name: item, f"{name}.repeated": {**item, "pass": "repeated"}}
    if key_edits:
        changed = {**item["target"], "key_edits": [put(*e) for e in key_edits]}
        out[f"{name}.after_key_change"] = {**item, "pass": "after_key_change", "target": changed}
    return out


def incremental(name, edits, values, evaluated, **more):
    """Only the repeated pass starts with dependencies built, so only it fixes how many formulas are evaluated."""
    first = calculated("calculate_edit", edits, values, **more)
    return {name: first, f"{name}.repeated": {**calculated("calculate_edit", edits, values, evaluated, **more), "pass": "repeated"}}


def one_thread(item):
    return {**item, "vary": {"key": "parallelism", "candidate": None, "baseline": 1}}


def output(pages):
    return {"pdf": run("export_pdf", {}, {"pages": pages, "pdf_pages": pages}),
            "print": run("print_layout", {}, {"pages": pages})}


def book(probe, last, pages, scratch):
    """The actions every workbook runs. `scratch` is an unused cell whose edit must survive a save."""
    shown = {"cell": cell(probe["at"])}
    kept = [(probe["at"], probe["after"]), (scratch, 7)]

    def look(edits, values, **more):
        target, expect = reads(values)
        return {**shown, **target, **({"edits": [put(*e) for e in edits]} if edits else {}), **more}, expect

    before = {probe["at"]: probe["before"], scratch: None}
    after = {probe["at"]: probe["after"], scratch: 7}
    opened = look([], {probe["at"]: probe["after"]}, probe=[put(probe["at"], probe["after"])])
    ready = calculated("fully_available", [], last)
    saved = look(kept, after)[0]
    again = look(kept, {probe["at"]: PROBE_AGAIN, scratch: 7}, probe=[put(probe["at"], PROBE_AGAIN)])
    out = {
        "open.cold": run("open", *opened, state="process_cold"), "open.hot": run("open", *opened, state="hot"),
        "ready.cold": {**ready, "state": "process_cold"}, "ready.hot": {**ready, "state": "hot"},
        "input": run("type", *look(kept, after)),
        "select": run("select", {**shown, "length": 9}, {"selected": 10}),
        "undo": run("undo", *look(kept, before)), "redo": run("redo", *look(kept, after)),
        "save": run("save", saved, {"reopened_matches": True}), "save_as": run("save_as", saved, {"reopened_matches": True}),
        "reopen": run("reopen", *again), "close": run("close", shown, {"closed": True}), **output(pages),
    }
    for name in ("pdf", "print"):
        out[name]["target"] = shown
    return out
