from dataclasses import replace

from gen.flow import COLUMNS, PROBE, SWAPPED, Unclear, paginate
from gen.kernel import output, run

FILL = "连续编辑"


def size(text):
    return len(text.encode())


def place(blocks, index):
    """A block's position among model objects, where each picture follows its paragraph as one more object."""
    return index + sum(bool(b.image) for b in blocks[:index])


def page_of(blocks, layout, block, offset):
    """The page of a caret. At the end of a paragraph it stays on the last line instead of opening a new one."""
    order = {b.key: i for i, b in enumerate(blocks)}
    at = order[block.key], offset - (offset == len(block.text) and offset > 0)
    return sum((order[key], start) <= at for key, start in layout.starts)


def grown(blocks, index, count, fill=FILL):
    """Appends characters to one paragraph. Returns the text, the new pages and the caret's page and byte."""
    block = blocks[index]
    text = (fill * (count // len(fill) + 1))[:count]
    longer = replace(block, text=block.text + text)
    changed = [*blocks[:index], longer, *blocks[index + 1:]]
    layout = paginate(changed)
    return text, layout, page_of(changed, layout, longer, len(longer.text)), size(longer.text)


def typed(operation, blocks, index, count, *, total=False, events=1, **more):
    text, layout, page, byte = grown(blocks, index, count * events)
    expect = {"page": page, "byte": byte, **({"pages": layout.page} if total else {})}
    target = {"paragraph": place(blocks, index), "byte": size(blocks[index].text), "text": text[:count]}
    return run(operation, target, expect, **({"events": events} if events > 1 else {}), **more)


def first_clear(blocks, indexes, build):
    """The first position whose result does not depend on a rule outside the page arithmetic."""
    for index in indexes:
        try:
            return build(index)
        except Unclear:
            continue
    raise ValueError("no clear position")


def runs(blocks, layout, plain, probes):
    places = {b.key: i for i, b in enumerate(blocks)}
    middle = plain[len(plain) // 2:]
    roomy = [places[b.key] for b in middle if 10 <= len(b.text) <= COLUMNS - 6]
    index, other = roomy[0], roomy[7]
    block, last = blocks[index], blocks[-1]
    end = len(blocks) - 1
    at = place(blocks, index)
    opened, seen = {"paragraph": 0, "byte": 0, "text": "首"}, {"page": 1, "byte": 3}
    whole = {"paragraph": place(blocks, end), "byte": 0, "search": last.text}
    ready = {"page": layout.page, "pages": layout.page, "matches": 1}
    one = typed("type", blocks, index, 1)
    page = page_of(blocks, layout, block, len(block.text))
    kept = {"reopened_matches": True}
    return {
        "open.cold": run("open", opened, seen, state="process_cold"), "open.hot": run("open", opened, seen, state="hot"),
        "ready.cold": run("fully_available", whole, ready, state="process_cold"),
        "ready.hot": run("fully_available", whole, ready, state="hot"),
        "input": one, "undo": {**one, "operation": "undo", "expect": {"page": page}},
        "redo": {**one, "operation": "redo", "expect": {"page": page}},
        "input.stream": first_clear(blocks, roomy, lambda i: typed("type", blocks, i, 1, events=1000)),
        "select": run("select", {"paragraph": at, "byte": 18, "length": 12}, {"page": page, "selected": 12}),
        "drag": run("drag", {"paragraph": at, "byte": 18, "length": 6, "to_paragraph": place(blocks, other), "to_byte": 18},
                    {"page": page_of(blocks, layout, blocks[other], 6)}),
        "paste": first_clear(blocks, roomy, lambda i: typed("paste", blocks, i, 2000)),
        "reflow.local": {**one, "operation": "local_reflow"},
        "reflow.all": run("command_reflow", {}, {"pages": layout.page}),
        "replace.all": run("replace_all", {"search": PROBE, "text": SWAPPED}, {"count": probes, "pages": layout.page}),
        "save": run("save", one["target"], kept), "save_as": run("save_as", one["target"], kept),
        "reopen": run("reopen", {**opened, "text": "重"}, seen),
        "close": run("close", {}, {"closed": True}), **output(layout.page),
    }


def fields(blocks, layout):
    index, entry = next((i, b) for i, b in enumerate(blocks) if b.kind == "toc")
    target = {"field_paragraph": place(blocks, index), "field_index": 0}
    expect = {"pages": layout.page, "field_text": f"{entry.text}\t{entry.cached}"}
    return {"contents.pages": run("page_numbers", target, expect),
            "contents.rebuild": run("rebuild_contents", target, expect, rule="special")}


def reflow(blocks, index, lines, **more):
    """Lengthens the paragraph before `index` by whole lines, which moves what follows like a new paragraph does."""
    return typed("edit_reflow", blocks, index - 1, COLUMNS * lines, total=True, **more)
