"""Shared trace steps. A step is {"do": verb, ...arguments, "expect": {...}}. docs/bench.md lists the verbs."""


def step(verb, expect=None, **arguments):
    return {"do": verb, **arguments, **({"expect": expect} if expect else {})}


def edit(probe):
    return step("replace", {"text": probe["after"]}, at=probe["at"], text=probe["after"])


def ladder(target, anchor):
    """Scrolling at 1 viewport per second, doubled until a level fails, then refined in steps of 1."""
    return [step("scroll_ladder", {"max_dropped_permille": 10, "blank": False, "misplaced": False}, start=1, refine=1, limit=64,
                 hold_ms=60_000, rounds=3, target=target, viewport=[1920, 1080], zoom=100, anchor=anchor, route=["down", "up"])]


def common(probe, last, pages, parts, batch, view, area=None):
    """Traces every D, T, S and O file runs. `batch` holds the fixed paste, replace and typing workloads. `area` limits output
    to a range whose page count is fixed by row heights and paper size."""
    changed = {**({"parts": parts} if parts else {}), "at": probe["at"], "before": probe["before"], "after": probe["after"]}
    scope = {"range": last["range"], "whole_cell": True} if "range" in last else {}
    find = step("find", {"count": last.get("count", 1), "last": last["at"]}, text=last["text"], **scope)
    saved = step("save", {"changed": changed})
    where = {"range": area} if area else {}
    return {
        "open.cold": [step("open", process="new"), edit(probe)],
        "open.hot": [step("open", process="idle"), edit(probe)],
        "open.ready": [step("open", process="idle"), step("read", {"text": last["text"]}, at=last["at"]), find],
        "input.single": [edit(probe), step("read", {"text": probe["after"]}, at=probe["at"])],
        "input.stream": [step("type", {"events": 1000, "length": 1000}, at=probe["at"], events=1000, rate_hz=15,
                              keys="0123456789")],
        "undo": [edit(probe), step("undo", {"text": probe["before"]}), step("redo", {"text": probe["after"]})],
        "scroll": [step("goto", at=view["first"]), step("scroll", {"at": view["first"]}, to=view["last"], back=True)],
        "zoom": [step("zoom", percent=p, expect={"at": view["first"]}) for p in (100, 200, 50, 100)],
        "save": [edit(probe), saved],
        "save_as": [edit(probe), step("save_as", {"changed": changed, "source": "unchanged"})],
        "reopen": [edit(probe), saved, step("close"), step("open", process="idle"),
                   step("read", {"text": probe["after"]}, at=probe["at"])],
        "pdf": [step("export", {"pages": pages}, format="pdf", **where)],
        "print_preview": [step("preview", {"pages": pages}, **where)],
        "print": [step("print", {"pages": pages, "jobs": 1}, **where)],
        "close": [step("open", process="idle"), step("close", {"locked": False})],
        "batch.paste": batch["paste"],
        "batch.replace": batch["replace"],
        "batch.typing": batch["typing"],
    }
