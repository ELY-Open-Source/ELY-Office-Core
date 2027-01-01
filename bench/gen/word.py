from gen import docx, odt, word_kernel
from gen.flow import (COLUMNS, LINE, MARGIN_Y, EDGE, PROBE, SWAPPED, Block, Unclear, Writer, compare, moved, paginate,
                      serial)
from gen.images import jpeg
from gen.kernel import run
from gen.steps import common, ladder, step
from gen.wire import Rng, Zip

FRONT = "EOC 长文档排版基准"
MAIN = ["word/document.xml"]


def _contents(out, heads):
    out.add("title", "目录")
    return [out.add("toc", serial(i + 1, 4) + " " + "".join(out.rng.pick(["范围", "依据", "方法", "结果", "附录"])
                                                               for _ in range(4)), level=1 if i % 8 == 0 else 2)
            for i in range(heads)]


def _heading(out, entry):
    out.reserve(2)
    entry.target = out.add("heading", entry.text, level=entry.level)


def _finish(out):
    for block in out.blocks:
        if block.kind == "toc":
            block.cached = out.layout.first[block.target.key]
    return out.blocks


def _images(key, count, size=(1600, 1200)):
    return [jpeg(Rng(key, "photo", i), *size, 29) for i in range(count)]


def contract(key, pages=175):
    """D1: mixed Chinese and Latin text, tables, a contents list, headers and exactly 20 photographs."""
    out = Writer(Rng(key))
    out.add("title", FRONT)
    entries = _contents(out, 104)
    out.pending_fresh = True
    first = out.layout.page + 1
    for i, entry in enumerate(entries):
        _heading(out, entry)
        goal = first + (i + 1) * (pages - first) // len(entries)
        if i % 5 == 2 and out.images < 20:
            out.picture()
        if i % 6 == 1:
            out.table(out.rng.between(6, 44))
        while out.layout.page < min(goal, pages - 1):
            out.mixed() if out.rng.below(4) == 0 else out.body()
    out.until(pages, 12)
    return _finish(out), [{"header": FRONT, "footer": True}], out


def manual(key, pages=1000, sections=25):
    """D2: 25 sections with notes, tables that cross pages, floats and tracked changes. Page 1 is body text."""
    out = Writer(Rng(key))
    heads = [None] * (sections * 8)
    props = [{"header": f"{FRONT} {serial(i + 1, 3)}", "footer": i == 0} for i in range(sections + 1)]
    out.add("title", FRONT)
    for page in range(2, 7):
        while out.layout.page < page:
            out.body()
        out.noted()
        if page == 3:
            out.picture()
        if page == 5:
            out.table(40)
    out.end_section()
    entries = _contents(out, len(heads))
    out.end_section()
    front = out.layout.page
    for i in range(sections - 1):
        base = front + i * (pages - front) // (sections - 1)
        goal = front + (i + 1) * (pages - front) // (sections - 1)
        mine = entries[i * len(entries) // (sections - 1):(i + 1) * len(entries) // (sections - 1)]
        for j, entry in enumerate(mine):
            _heading(out, entry)
            _mixture(out, base + (j + 1) * (goal - base) // len(mine) - (j + 1 == len(mine)))
        out.until(goal, 12)
        if i + 2 < sections:
            out.end_section()
    return _finish(out), props, out


def _mixture(out, page):
    kinds = ["body"] * 12 + ["mixed"] * 4 + ["noted"] * 3 + ["changed"] * 2 + ["table", "picture"]
    while out.layout.page < page:
        kind = out.rng.pick(kinds)
        if kind == "table":
            out.table(out.rng.between(20, 50))
        elif kind == "picture" and out.images > out.layout.page // 25:
            out.body()
        else:
            getattr(out, kind)()


def _at(block, offset=0, end=None):
    return {"block": block.key, "from": offset, **({"to": end} if end is not None else {})}


def _plain(blocks, lines=1):
    return [b for b in blocks if b.kind == "text" and b.lines == lines and not (b.note or b.image or b.change)
            and not b.section_end and PROBE not in b.text and not any(c.isascii() for c in b.text)]


def _swap(block, offset=6):
    old = block.text[offset:offset + 4]
    return {"at": _at(block, offset, offset + 4), "before": old, "after": "验证内容" if old != "验证内容" else "内容验证"}


def _starts(layout):
    return [[key, offset] for key, offset in layout.starts]


def _insert(blocks, index, lines, text="插入固定段落"):
    size = COLUMNS * lines
    new = Block("text", (text * (size // len(text) + 1))[:size], key=0)
    return new, [*blocks[:index], new, *blocks[index:]]


def _shift(blocks, before, indexes):
    """The first position and shortest paragraph that push a table row, a note and a float to later pages."""
    for index in indexes:
        if blocks[index - 1].kind not in ("text", "title") or blocks[index - 1].image or blocks[index].fresh:
            continue
        stop = next((i for i in range(index, len(blocks)) if blocks[i].section_end), len(blocks) - 1) + 1
        start = next(i for i in range(index, -1, -1) if blocks[i].fresh or i == 0)
        part = blocks[start:stop]
        alone = paginate(part)
        for lines in range(1, 40):
            try:
                found = moved(part, alone, paginate(_insert(part, index - start, lines)[1]))
            except Unclear:
                continue
            if found.keys() != {"row", "note", "float"}:
                continue
            new, changed = _insert(blocks, index, lines)
            after = paginate(changed)
            place = {"block": blocks[index].key, "before": True}
            expect = {**compare(before, after), "moved": moved(part, before, after), "starts": _starts(after)}
            return [step("insert_paragraph", expect, at=place, text=new.text),
                    step("undo", {"pages": before.page, "starts": "original"})], (index, lines)
    raise ValueError("no insertion moves every kind of object")


def _facts(blocks, layout, extra):
    return {
        "pages": layout.page, "lines_per_page": layout.room // LINE, "characters_per_line": COLUMNS,
        "blocks": len(blocks), "tables": sum(b.kind == "table" for b in blocks),
        "images": sum(bool(b.image) for b in blocks), "notes": sum(bool(b.note) for b in blocks),
        "revisions": 2 * sum(bool(b.change) for b in blocks), "sections": 1 + sum(b.section_end for b in blocks),
        "contents": sum(b.kind == "toc" for b in blocks), "starts": _starts(layout), **extra,
    }


def _shared(blocks, layout, out, parts):
    plain = _plain(blocks)
    last = blocks[-1]
    pasted = [b.text for b in plain[10:60]]
    paste = step("paste", {"blocks": len(blocks) + 50}, at={"block": plain[5].key, "before": True}, paragraphs=pasted)
    replace = step("replace_all", {"count": out.probes, "pages": layout.page, "starts": "original"}, find=PROBE,
                   text=SWAPPED)
    typing = step("type", {"length": 1000}, at=_at(plain[20], len(plain[20].text)), events=1000, rate_hz=0,
                  keys="连续编辑")
    view = {"first": {"page": 1}, "last": {"page": layout.page}}
    probe = _swap(plain[0])
    traces = common(probe, {"at": _at(last), "text": last.text}, layout.page, parts,
                    {"paste": [paste], "replace": [replace], "typing": [typing]}, view)
    traces["goto.last"] = [step("goto", {"page": layout.page, "text": last.text}, at=_at(last))]
    traces["replace_all"] = [replace, step("undo", {"count": out.probes})]
    return traces, plain


def _open_line(blocks, layout, page):
    """The block that ends exactly at the foot of a page, so one inserted line must turn the page."""
    for block, following in zip(blocks, blocks[1:]):
        if block.kind != "text" or block.image:
            continue
        if (following.key, 0) in layout.starts and layout.first[following.key] > page and not following.fresh:
            return following
    raise ValueError(page)


def d1(path, key, *, open_document=False, version="1.4", extended=False, pages=175, photo=(1600, 1200)):
    blocks, sections, out = contract(key, pages)
    layout = paginate(blocks)
    images = _images(key, 20, photo)
    with Zip(path) as archive:
        if open_document:
            odt.write(archive, blocks, sections, images, version, extended)
        else:
            docx.write(archive, blocks, sections, images)
    traces, plain = _shared(blocks, layout, out, ["content.xml"] if open_document else MAIN)
    noted, tracked = [b for b in plain if layout.first[b.key] >= pages * 4 // 9][:2]
    traces["comment"] = [step("comment", {"comments": 1, "text": noted.text[6:10]}, at=_at(noted, 6, 10),
                              text="请核对应付金额")]
    insert = {"revisions": 2, "pages": layout.page, "starts": "original",
              "accepted": tracked.text[:6] + "修订" + tracked.text[8:], "rejected": tracked.text}
    traces["track"] = [step("track", on=True), step("replace", insert, at=_at(tracked, 6, 8), text="修订")]
    following = _open_line(blocks, layout, pages // 2)
    new, changed = _insert(blocks, blocks.index(following), 1)
    after = paginate(changed)
    foot = [step("insert_paragraph", {**compare(layout, after), "starts": _starts(after)},
                 at={"block": following.key, "before": True}, text=new.text),
            step("undo", {"pages": layout.page, "starts": "original"})]
    traces["page_end.insert"] = foot
    entries = [b for b in blocks if b.kind == "toc"]
    fresh = [after.first[b.target.key] for b in entries]
    traces["contents.pages"] = [foot[0], step("update_contents", {
        "pages": fresh, "changed": sum(a != b.cached for a, b in zip(fresh, entries))}, scope="page_numbers")]
    kernel = word_kernel.runs(blocks, layout, plain, out.probes) | word_kernel.fields(blocks, layout)
    kernel["reflow.page_end"] = word_kernel.reflow(blocks, blocks.index(following), 1)
    return {"facts": _facts(blocks, layout, {"probes": out.probes, "contents_pages": [b.cached for b in entries]}),
            "traces": traces, "kernel": kernel}


def d2(path, key):
    blocks, sections, out = manual(key)
    layout = paginate(blocks)
    with Zip(path) as archive:
        docx.write(archive, blocks, sections, _images(key, out.images))
    traces, plain = _shared(blocks, layout, out, MAIN)
    inside = [b for b in plain if layout.first[b.key] > layout.sections[1]]
    for name, block in (("first", plain[0]), ("middle", inside[len(inside) // 2]), ("last", inside[-1])):
        spot = _swap(block)
        traces[f"edit.{name}"] = [step("goto", {"page": layout.first[block.key]}, at=_at(block)),
                                  step("replace", {"pages": layout.page, "starts": "original"}, at=spot["at"],
                                       text=spot["after"]), step("undo", {"text": spot["before"]})]
    traces["open.last"] = [step("open", process="new"),
                           step("goto", {"page": layout.page, "text": blocks[-1].text}, at=_at(blocks[-1]))]
    traces["paginate.local"] = [traces["edit.middle"][1], step("paginate", {"starts": "original"}, scope="viewport")]
    traces["paginate.full"] = [step("clear_layout"), step("paginate", {"pages": layout.page, "starts": "original"},
                                                          scope="all")]
    places = {b.key: i for i, b in enumerate(blocks)}
    kernel = word_kernel.runs(blocks, layout, plain, out.probes) | word_kernel.fields(blocks, layout)
    for name, pages in (("first", range(1, 2)), ("middle", range(480, layout.page))):
        indexes = [places[b.key] for b in plain if layout.first[b.key] in pages]
        traces[f"insert.{name}"], at = _shift(blocks, layout, indexes)
        kernel[f"reflow.{name}"] = word_kernel.reflow(blocks, *at, rule="special")
    entries = [b for b in blocks if b.kind == "toc"]
    traces["contents.rebuild"] = [step("update_contents", {"entries": [b.text for b in entries],
                                                            "pages": [b.cached for b in entries]}, scope="all")]
    copied = _copy(plain, blocks, layout, inside)
    traces["paste.pages"] = copied
    traces["scroll.ladder"] = ladder("body", {"page": 1})
    traces["font"] = [step("set_font", {"pages": layout.page, "starts": "original"}, scope="all", east_asia="SimHei")]
    return {"facts": _facts(blocks, layout, {"probes": out.probes, "contents_pages": [b.cached for b in entries],
                                             "section_ends": layout.sections}), "traces": traces,
            "kernel": kernel}


def _copy(plain, blocks, layout, inside):
    texts = [b.text for b in plain[100:160]]
    for target in inside[len(inside) // 3:]:
        index = blocks.index(target)
        fresh = [Block("text", t) for t in texts]
        try:
            after = paginate([*blocks[:index], *fresh, *blocks[index:]])
        except Unclear:
            continue
        return [step("paste", {**compare(layout, after), "starts": _starts(after)},
                     at={"block": target.key, "before": True}, paragraphs=texts),
                step("undo", {"pages": layout.page, "starts": "original"})]
    raise ValueError("no paste position is certain")


def _numbers(layout, restarts):
    """Displayed page numbers. `restarts` maps a section index to its first number."""
    out, begin = [], 1
    ends = [*layout.sections, *([layout.page] if layout.sections[-1:] != [layout.page] else [])]
    for section, end in enumerate(ends):
        first = restarts.get(section, out[-1] + 1 if out else 1)
        out += range(first, first + end - begin + 1)
        begin = end + 1
    return out


def _page_of_lines(blocks, index):
    """Consecutive body paragraphs from `index` on that fill exactly one page."""
    for start in range(index, len(blocks)):
        total = 0
        for stop in range(start, len(blocks)):
            if blocks[stop].kind != "text":
                break
            total += blocks[stop].lines
            if total == 34:
                return start, stop + 1
    raise ValueError("no run of paragraphs fills a page")


def boundary(path, key, kind, pages=99):
    """One rule per file. The edit, its position and the scope of the field update are fixed."""
    out = Writer(Rng(key))
    sections, restarts, refs = [{"header": FRONT, "footer": True}], {}, []
    own = kind == "contents"
    out.add("title", FRONT)
    count = 33 if own else 10
    entries = [out.add("toc", serial(i + 1, 4) + " 条目", level=1, section_end=own and i + 1 == count)
               for i in range(count)]
    if own:
        sections.append({})
    if kind == "references":
        refs = [out.add("ref", serial(1, 4) + "未锁定引用"), out.add("ref", serial(2, 4) + "已锁定引用", locked=True)]
    out.pending_fresh = True
    front = out.layout.page
    for i, entry in enumerate(entries):
        _heading(out, entry)
        while out.layout.page < front + 1 + (i + 1) * (pages - front - 1) // count:
            out.body()
        if kind in ("restart", "header") and i in (3, 6):
            out.end_section()
            if kind == "restart" and i == 3:
                restarts[len(sections)] = 1
            sections.append({"restart": restarts.get(len(sections))})
    out.until(pages, 12)
    blocks, layout = _finish(out), out.layout
    shown = _numbers(layout, restarts)
    for entry in entries:
        entry.cached = shown[entry.cached - 1]
    where = pages // (4 if kind == "restart" else 2)
    plain = _plain(blocks)
    target = next(b for a, b in zip(blocks, blocks[1:]) if b in plain and layout.first[b.key] >= where and a.kind == "text"
                  and not a.section_end)
    if refs:
        marked = next(b for b in plain if layout.first[b.key] > where + 2)
        marked.marked = True
        for ref in refs:
            ref.target, ref.cached = marked, layout.first[marked.key]
    with Zip(path) as archive:
        docx.write(archive, blocks, sections, [])
    index, top, scope = blocks.index(target), MARGIN_Y, "page_numbers"
    place = {"block": target.key, "before": True}
    if kind == "shrink":
        start, stop = _page_of_lines(blocks, index)
        changed = blocks[:start] + blocks[stop:]
        action = {"do": "delete", "at": {"block": blocks[start].key, "to_block": blocks[stop - 1].key}}
    elif kind == "header":
        changed, top = blocks, EDGE + 4 * LINE
        action = {"do": "set_header", "section": 0, "text": FRONT, "lines": 4}
    elif own:
        head = Block("heading", "新增 条目", level=1)
        entry = Block("toc", head.text, level=1, target=head)
        changed = [*blocks[:index], head, *blocks[index:]]
        changed.insert(changed.index(next(e for e in entries if e.target.key > target.key)), entry)
        action = {"do": "insert_heading", "at": place, "text": head.text, "level": 1}
        scope = "all"
    else:
        new, changed = _insert(blocks, index, 34)
        action = {"do": "insert_paragraph", "at": place, "text": new.text}
    after = paginate(changed, top)
    numbers = _numbers(after, restarts)
    result = {**compare(layout, after), "starts": _starts(after), "numbers": numbers}
    order = [b for b in changed if b.kind == "toc"]
    update = step("update_contents", {"entries": len(order), "pages": [
        numbers[after.first[b.target.key] - 1] for b in order]}, scope=scope)
    if own:
        # The heading alone leaves the page count unchanged. The rebuilt contents list adds the page.
        steps = [{**action, "expect": compare(layout, paginate([b for b in changed if b is not entry]))}, update]
        update["expect"].update(result)
    else:
        steps = [{**action, "expect": result}, update]
    if refs:
        steps.append(step("update_fields", {"values": [
            {"block": refs[0].key, "value": after.first[refs[0].target.key]},
            {"block": refs[1].key, "value": refs[1].cached}]}, code="PAGEREF"))
    steps.append(step("undo", {"pages": layout.page, "starts": "original"}, count=len(steps)))
    facts = _facts(blocks, layout, {"numbers": shown, "view": "print", "fonts": ["SimSun"]})
    kernel = {"open.last": run("fully_available", {"paragraph": word_kernel.place(blocks, len(blocks) - 1), "byte": 0, "search": blocks[-1].text},
                               {"page": layout.page, "pages": layout.page, "matches": 1}, state="hot")}
    if kind in ("grow", "restart", "references"):
        kernel["edit"] = word_kernel.reflow(blocks, index, 34)
    return {"facts": facts, "traces": {f"boundary.{kind}": steps}, "kernel": kernel}
