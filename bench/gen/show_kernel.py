from gen.kernel import output, run

KEPT = {"reopened_matches": True}


def place(slides, number, name):
    """A shape's zero-based position when shapes are counted page by page from back to front."""
    before = sum(len(s.shapes) for s in slides[:number - 1])
    return before + next(i for i, s in enumerate(slides[number - 1].shapes) if s.name == name)


def runs(slides):
    count = len(slides)
    text = next(s for s in slides[0].shapes if s.name == "正文")
    size = len(text.text.encode())
    point = {"slide": 0, "object": place(slides, 1, text.name), "byte": size, "text": "首"}
    frame = {"width": 1920, "height": 1080}
    ready = {**frame, "slides": count, "matches": 1}
    whole = {"search": slides[-1].shapes[0].text}
    return {
        "open.cold": run("open", point, frame, state="process_cold"), "open.hot": run("open", point, frame, state="hot"),
        "ready.cold": run("fully_available", whole, ready, state="process_cold"),
        "ready.hot": run("fully_available", whole, ready, state="hot"),
        "input": run("type", point, frame), "input.stream": run("type", {**point, "text": "i"}, frame, events=1000),
        "undo": run("undo", point, frame), "redo": run("redo", point, frame),
        "drag": run("drag", {"slide": 0, "object": point["object"], "move_emu": 360_000}, frame),
        "save": run("save", point, KEPT), "save_as": run("save_as", point, KEPT),
        "reopen": run("reopen", {**point, "text": "重"}, frame), "close": run("close", {}, {"closed": True}),
        "pdf": output(count)["pdf"], "image": run("export_image", {"slide": count - 1}, {"pages": 1}),
    }


def state(slide, index, hidden=0, moving=False):
    """The driver counts a layer for every shape an effect moves or shows, and none for the still ones."""
    total = len({e.name for e in slide.effects})
    return {"slide": index, "layers": total, "visible_layers": total - hidden, "in_transition": moving}
