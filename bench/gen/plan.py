"""Turns the generated files' facts into the scenario list of manifest.json."""
from gen import catalog
from gen.catalog import COUNT, SPARE, group
from gen.steps import step
from gen.wire import Rng

SEED = 20261230
KERNEL_AGAINST = ("B", "C")
DESKTOP_AGAINST = ("B", "C1", "C2", "M365", "M24")
GIB = 1 << 30
ENDPOINTS = {
    "open": ("the request to start, open or create is issued",
             "the viewport is complete, a hit lands and a probe edit is shown, whichever is later"),
    "whole_document": ("a separate copy is asked to open", "the last item is reached and a search of the whole file returns"),
    "edit": ("the input event is injected", "the change, caret or object state is shown correctly for the first time"),
    "local_reflow": ("an edit that moves no later page boundary is committed", "the viewport, caret and hits are correct"),
    "full_reflow": ("the planned edit or the repaginate command is issued", "the last page, anchors, notes and page count are stable"),
    "fields": ("the field command is issued", "the entries, results and affected pages are stable and locked fields unchanged"),
    "calculate": ("the input is committed or the calculate command is issued", "the last dependent results are correct and editable"),
    "organize": ("the range, criterion or refresh is committed", "the order, visible count, spill or totals are correct"),
    "start_show": ("the show command is issued", "the first audience picture is complete and the next action works, whichever is later"),
    "turn": ("the page command is injected", "the target page and its build state are correct and the old page is gone"),
    "transition_turn": ("the page command is injected or its time arrives", "the first visible change of the transition"),
    "animate": ("the click or the planned time", "the first correct change, then the key points and the end"),
    "media": ("the media command is issued", "both the picture and the sound of the target time are out, whichever is later"),
    "save": ("the save command after the same real edit", "an independent reader can read the complete new file"),
    "output": ("the output command is issued", "every page is readable or the queue holds the complete job"),
    "reopen": ("the previous output is asked to open", "the last change is visible and editing can continue"),
    "close_or_batch": ("the close command or the first job is issued", "the file lock is released or every file is readable"),
}
OPERATIONS = {
    "open": "new open", "whole_document": "fully_available", "edit": "type select paste drag undo redo",
    "local_reflow": "local_reflow", "full_reflow": "edit_reflow command_reflow replace_all", "fields": "page_numbers rebuild_contents update_field",
    "calculate": "calculate_edit calculate_pending calculate_full calculate_rebuild calculate_unchanged cancel_calculation",
    "organize": "sort filter array_formula pivot_refresh split_text scan_text", "start_show": "start_show", "turn": "turn_page jump_page",
    "transition_turn": "transition_turn", "animate": "animate", "media": "play_media seek_media", "save": "save save_as",
    "output": "export_pdf export_image print_layout", "reopen": "reopen", "close_or_batch": "close batch_save",
}
ENDPOINT = {operation: end for end, names in OPERATIONS.items() for operation in names.split()}
# The longest matching prefix decides.
TRACES = {
    "new": "open", "open": "open", "open.ready": "whole_document", "open.last": "whole_document", "open.parameter": "calculate",
    "open.recalculate": "calculate", "open.no_chain": "calculate", "app": "open", "idle": "open", "table.ready": "whole_document",
    "whole": "close_or_batch", "input": "edit", "undo": "edit", "scroll": "edit", "zoom": "edit", "batch": "edit", "goto": "edit",
    "comment": "edit", "track": "edit", "edit": "local_reflow", "paginate.local": "local_reflow", "paginate.full": "full_reflow",
    "insert": "full_reflow", "page_end": "full_reflow", "paste": "full_reflow", "font": "full_reflow", "replace_all": "full_reflow",
    "boundary": "full_reflow", "contents": "fields", "save": "save", "save_as": "save", "reopen": "reopen", "pdf": "output",
    "print": "output", "print_preview": "output", "handout": "output", "close": "close_or_batch", "convert": "save", "calculate": "calculate", "fill": "edit",
    "chart": "edit", "master": "edit", "objects": "edit", "object": "edit", "sort": "organize", "sort_filter": "organize", "filter": "organize",
    "lookup": "calculate", "lookup.reorder": "organize", "chain": "calculate", "chains": "calculate", "references": "calculate",
    "loop": "calculate", "scan": "calculate", "array": "organize", "pivot": "organize", "pivot.reopen": "reopen",
    "show": "transition_turn", "show.first": "start_show", "show.again": "start_show", "show.two_screens": "start_show",
    "show.click": "animate", "show.motion": "animate", "show.back": "turn", "show.jump": "turn", "show.far": "turn",
    "show.neighbours": "turn", "show.random": "turn", "trigger": "animate", "motion": "animate", "media": "media", "device": "media",
}
KERNEL_BUDGET = {
    **{(f"E0-{form}", "new"): 150 for form in catalog.BLANK},
    **{(f"E0-{form}", "idle.memory"): 50 << 20 for form in catalog.BLANK},
    ("D1", "open.hot"): 300, ("T1", "open.hot"): 200, ("S1", "open.hot"): 250,
    ("D1", "ready.hot"): 2000, ("T1", "ready.hot"): 1500, ("S1", "ready.hot"): 1500,
    ("D2", "reflow.local"): 50, ("D2", "reflow.all"): 5000,
    # These limits are for a workbook whose dependencies are built. The first pass is reported without one.
    ("T1", "calculate.edit.repeated"): 20, ("T2", "calculate.edit.repeated"): 100, ("T2", "calculate.parameter.repeated"): 1500,
    ("T2", "calculate.all"): 3000,
    ("T2", "calculate.rebuild"): 6000, ("T2", "calculate.cancel"): 100, ("S1", "show.first"): 150, ("S2", "show.first"): 300,
    ("S2", "show.motion"): 4, ("D1", "input"): 8, ("T1", "input"): 8, ("S1", "input"): 8, ("D1", "input.stream"): 8, ("S1", "input.stream"): 8,
}
DESKTOP_BUDGET = {
    ("E0-DOCX", "app.start"): 3000, ("E0-XLSX", "app.start"): 3000, ("E0-PPTX", "app.start"): 3000,
    ("PERF-03", "open.cold"): 5000, ("D1", "open.cold"): 1200, ("T1", "open.cold"): 900, ("S1", "open.cold"): 1000,
    ("D1", "open.hot"): 1200, ("T1", "open.hot"): 900, ("S1", "open.hot"): 1000,
    ("D1", "save"): 800, ("T1", "save"): 700, ("S1", "save"): 900, ("D2", "goto.last"): 100, ("T2", "scroll"): 100,
    ("D2", "open.last"): 8000, ("T2", "open.cold"): 3000, ("T2", "table.ready"): 12_000, ("T2", "goto.first"): 500,
    ("T2", "calculate.edit"): 200, ("T2", "save.edit"): 10_000, ("T2", "save.parameter"): 10_000, ("T2", "whole"): 6 * GIB,
    ("S1", "show.first"): 500, ("S2", "show.first"): 1000, ("S1", "show.two_screens"): 800, ("S2", "show.two_screens"): 1500,
    ("S2", "show.neighbours"): 100, ("S2", "show.far"): 250, ("S1", "show.click"): 50, ("S1", "show.turn"): 50,
    ("S2", "media.first"): 500, ("S2", "media.seek"): 500, ("S2", "media.pause"): 200, ("S2", "whole"): 3 * GIB,
}
SPECIAL = {
    "D2": ("open.last", "insert.first", "insert.middle", "contents.rebuild"),
    "T2": ("table.ready", "calculate.edit", "calculate.parameter", "calculate.all", "calculate.rebuild", "sort", "save.edit",
           "save.parameter", "whole"),
    "T3": ("lookup.first", "lookup.key", "lookup.value", "chain.head", "scan.first", "array.grow", "array.shrink", "pivot.refresh"),
    "S1": ("show.first",), "S2": ("show.two_screens", "show.far", "media.first", "media.seek", "motion.ladder"),
}
MEMORY = {"D1": ("open.hot", "input", "save"), "D2": ("open.hot", "reflow.middle", "save"), "T1": ("open.hot", "calculate.edit", "save"),
          "T2": ("open.hot", "calculate.all", "sort", "save.edit"), "S1": ("open.hot", "show.first", "save"),
          "S2": ("open.hot", "show.first", "save")}
# PRD 12.7: one build against itself with one setting changed. An empty value selects the default.
VARY = {
    "threads": ("parallelism", None, 1), "two_threads": ("parallelism", 2, 1), "small_blocks": ("block_size", None, 64),
    "large_blocks": ("block_size", None, 65536), "vectors": ("simd", None, "portable"), "assembly": ("simd", "assembly", None),
    "reuse": ("layout_cache", True, False),
}
SINGLE = {
    ("T2", "calculate.all"): ("threads", "two_threads", "small_blocks", "large_blocks", "vectors"),
    ("T2", "calculate.rebuild"): ("threads", "two_threads"),
    ("T3-parallel", "chains.all"): ("threads", "two_threads", "small_blocks", "large_blocks"),
    ("T3-scan_cells", "scan.first"): ("threads", "two_threads", "vectors"),
    ("T3-scan_columns", "scan.first"): ("threads", "two_threads"),
    ("T1", "ready.hot"): ("vectors",), ("D1", "ready.hot"): ("vectors",), ("S2", "image"): ("vectors",),
    ("T1", "split.long"): ("assembly", "vectors"), ("T1", "split.short"): ("assembly", "vectors"),
    ("T1", "split.long.scan"): ("assembly", "vectors"), ("T1", "split.short.scan"): ("assembly", "vectors"),
    ("D2", "reflow.local"): ("reuse",),
}
# A chain has one ready formula at a time, so the thread count changes nothing that could be compared.
FIXED_THREADS = {("T3-serial", "chain.all"): (1, 2)}
TIMEOUT = {"E0": 10_000, "D1": 60_000, "D2": 120_000, "T1": 60_000, "T2": 600_000, "T3": 600_000, "S1": 60_000, "S2": 120_000,
           "O1": 60_000, "R1": 60_000}
LONG = {"scroll.ladder": 7_200_000, "motion.ladder": 14_400_000, "media.sync": 2_100_000, "show.whole": 1_800_000, "app.idle": 900_000,
        "idle.memory": 120_000, "whole": 1_200_000}
DEVICES = ("single_1080p60", "dual_1080p60", "audience_4k60_presenter_1080p60", "mixed_scale_and_refresh", "integrated_gpu_8gb",
           "software_backend")
REPRESENTATIVES, FIRST_ROUNDS = 3, 10


def _shared(rows):
    """Splits equal keys of every row from the ones that differ between files."""
    common = {k: v for k, v in rows[0].items() if all(k in r and r[k] == v for r in rows[1:])}
    return common, [{k: v for k, v in r.items() if k not in common} for r in rows]


def _format(items):
    """A group that mixes ODF versions is named by its format alone. Each file row has its own version."""
    names = {i.format for i in items}
    return names.pop() if len(names) == 1 else items[0].format.partition("-")[0]


def _input(paths, name, family, files, target=None, expect=None):
    out = {"name": name, "family": family, "path": [f"out/{p}" for p in paths], "sha256": [files[p]["sha256"] for p in paths]}
    return {**out, **({"target": target} if target else {}), **({"expect": expect} if expect else {})}


def _kernel(name, load, items, action, files):
    runs = [files[i.path]["kernel"][action] for i in items]
    head = runs[0]
    target, targets = _shared([r["target"] for r in runs])
    expect, expects = _shared([r["expect"] for r in runs])
    operation = head["operation"]
    extra = {k: v for k, v in head.items() if k not in ("operation", "target", "expect", "state", "pass", "metric", "rule")}
    limit = KERNEL_BUDGET.get((name, action))
    inputs = [] if operation == "new" else [
        _input([i.path], i.path, load, files, t, e) for i, t, e in zip(items, targets, expects)]
    out = {
        "id": f"kernel/{name}/{action}", "layer": "kernel", "app": items[0].app, "format": _format(items), "load": load,
        "operation": operation, "endpoint": ENDPOINT[operation], "state": head.get("state", "prepared"), "pass": head.get("pass", "first"),
        "metric": head.get("metric", "time"), "rule": head.get("rule", "general"), "against": KERNEL_AGAINST,
        "timeout_ms": TIMEOUT[load], "tolerance": 0, "target": target, "expect": expect,
        "inputs": inputs or [{"name": items[0].path, "family": load}], **extra,
    }
    if out["metric"] == "memory":
        out["interval_ms"] = 20
    if limit:
        out["budget"] = limit
    if action.startswith("open."):
        out["first_screen"] = True
    copy = {k: v for k, v in out.items() if k not in ("budget", "first_screen")}
    # The byte search alone is no action of a user, so it only exists as a comparison.
    if operation != "scan_text":
        yield out
    if action in MEMORY.get(name, ()):
        yield {**copy, "id": out["id"] + ".memory", "metric": "memory", "interval_ms": 20}
    for label in SINGLE.get((name, action), ()):
        key, candidate, baseline = VARY[label]
        task = {"accelerates": f"kernel/{name}/{action.removesuffix('.scan')}.{label}"} if operation == "scan_text" else {}
        yield {**copy, "id": f"{out['id']}.{label}", "target": {**target, **task},
               "vary": {"key": key, "candidate": candidate, "baseline": baseline}}
    for count in FIXED_THREADS.get((name, action), ()):
        yield {**copy, "id": f"{out['id']}.parallelism_{count}", "settings": {"parallelism": count}}


def endpoint(trace):
    names = trace.split(".")
    for size in range(len(names), 0, -1):
        found = TRACES.get(".".join(names[:size]))
        if found:
            return found
    raise KeyError(trace)


def _state(trace, load):
    if load == "R1" and trace == "convert":
        return "prepared"
    return {"open.cold": "process_cold", "open.hot": "hot", "open.ready": "hot", "open.last": "process_cold", "new": "process_cold",
            "app.start": "process_cold", "table.ready": "process_cold", "open.parameter.save": "process_cold"}.get(trace, "prepared")


def _desktop(name, load, items, trace):
    metric = "throughput" if trace.endswith("ladder") else "memory" if trace in ("whole", "idle.memory") else "cpu" if trace == "app.idle" else "time"
    out = {
        "id": f"desktop/{name}/{trace}", "layer": "desktop", "app": items[0].app, "format": _format(items), "load": load,
        "trace": trace, "endpoint": endpoint(trace), "state": _state(trace, load), "metric": metric,
        "rule": "special" if trace in SPECIAL.get(load, ()) else "general", "against": DESKTOP_AGAINST,
        "timeout_ms": LONG.get(trace, TIMEOUT[load]), "tolerance": 0, "groups": sorted({i.group for i in items}),
    }
    limit = DESKTOP_BUDGET.get((name, trace))
    if limit:
        out["budget"] = limit
    if trace.startswith(("show.", "media.", "device.")) and load in ("S1", "S2"):
        out["devices"] = DEVICES
    yield out
    if trace == "open.cold" and load != "R1":
        yield {**{k: v for k, v in out.items() if k != "budget"}, "id": f"desktop/{name}/open.prelaunched", "state": "prelaunched"}
    if trace == "open.hot" and name in ("D1", "T1", "S1"):
        chosen = sorted(Rng(SEED, "first-open", name).shuffle([i.path for i in items])[:REPRESENTATIVES])
        for state, reset in (("after_install", "restore_image"), ("after_restart", "restart_and_sign_in")):
            yield {**{k: v for k, v in out.items() if k not in ("budget", "groups")}, "id": f"desktop/{name}/open.{state}", "state": state,
                   "files": chosen, "rounds_per_file": FIRST_ROUNDS, "reset_each_round": reset}


def _sections():
    """Name, load and files of every set that is judged on its own."""
    names = list(dict.fromkeys(i.group for i in catalog.ITEMS.values() if not i.group.endswith("-spare")))
    for name in names:
        items = group(name)
        yield name, items[0].load, items
    yield "T3", "T3", [i for i in catalog.ITEMS.values() if i.load == "T3"]


def scenarios(files):
    general = set.intersection(*(set(files[i.path]["kernel"]) for i in catalog.ITEMS.values() if i.load == "T3"))
    plain = set.intersection(*(set(files[i.path]["traces"]) for i in catalog.ITEMS.values() if i.load == "T3"))
    for name, load, items in _sections():
        part = load == "T3" and name != "T3"
        for key, skip, build in (("kernel", general, lambda a: _kernel(name, load, items, a, files)),
                                 ("traces", plain, lambda a: _desktop(name, load, items, a))):
            actions = [a for a in files[items[0].path][key] if all(a in files[i.path][key] for i in items)]
            for action in actions:
                if not part or action not in skip:
                    yield from build(action)
    yield from _batches(files)


def _form(name):
    return {"D": "docx", "T": "xlsx", "S": "pptx"}[name[0]]


def _twenty(load, big):
    return [f"{big}/01.{_form(big)}", *(f"{load}/{n:02d}.{_form(load)}" for n in range(1, COUNT + SPARE + 1))]


def sets():
    """X1: distinct files with a fixed opening order, foreground rotation, edit rate, batch order and deadline."""
    twenty = {app: _twenty(load, big) for app, load, big in (("doc", "D1", "D2"), ("table", "T1", "T2"), ("show", "S1", "S2"))}
    plans = {f"{app}-20": paths for app, paths in twenty.items()}
    for app, form in (("doc", "DOCX"), ("table", "XLSX"), ("show", "PPTX")):
        plans[f"{app}-100"] = twenty[app] + [i.path for i in group(f"R1-stand-in-{form}")]
    plans["mixed-60"] = [p for paths in twenty.values() for p in paths]
    out = {}
    for name, paths in plans.items():
        rng = Rng(SEED, "X1", name)
        order = rng.shuffle(list(paths))
        front = rng.shuffle(list(paths))[:10]
        deadline = 600_000 if len(paths) == 20 else 1_800_000
        out[name] = {
            "files": order, "front": front, "batch": rng.shuffle(list(paths)), "timeout_ms": deadline,
            "trace": [step("open_all", {"open": len(paths)}, order="files"),
                      step("switch_and_edit", {"lost_edits": 0}, order="front", keys="1", every_ms=500, dwell_ms=5000, rounds=3),
                      step("save_all", {"saved": len(paths)}, order="batch", background=True),
                      step("export_all", {"exported": len(paths)}, order="batch", format="pdf", background=True),
                      step("close_all", {"locked": 0})],
        }
    return out


def _batches(files):
    for name, plan in sets().items():
        app, _, size = name.partition("-")
        head = {"id": f"X1/{name}/batch", "app": app, "load": "X1", "endpoint": "close_or_batch", "state": "prepared", "rule": "general",
                "timeout_ms": plan["timeout_ms"], "tolerance": 0}
        yield {**head, "id": f"desktop/X1/{name}", "layer": "desktop", "format": "ooxml", "metric": "time", "against": DESKTOP_AGAINST,
               "set": name, "parts": ["switch", "edit", "save", "pdf", "all"]}
        if app == "mixed":
            continue
        kernel = {**head, "layer": "kernel", "format": {"doc": "docx", "table": "xlsx", "show": "pptx"}[app], "operation": "batch_save", "pass": "first",
                  "against": KERNEL_AGAINST, "expect": {"completed": int(size), "readable": int(size)},
                  "inputs": [_input(plan["batch"], name, "X1", files)]}
        for metric in ("time", "memory", "throughput"):
            yield {**kernel, "id": f"kernel/X1/{name}/{metric}", "metric": metric, **({"interval_ms": 20} if metric == "memory" else {})}
