"""Expected show states from integer milliseconds. Progress is in thousandths of an effect or transition."""


def schedule(effects):
    """Start and end of each effect after its click. `with` joins the previous start, `after` its end."""
    rows, begin, finish = [], 0, 0
    for effect in effects:
        if effect.start == "after":
            begin = finish
        at = begin + effect.delay
        rows.append({"object": effect.name, "effect": effect.kind, "from": at, "to": at + effect.duration})
        finish = max(finish, at + effect.duration)
    return rows


def _state(rows, now):
    out = {}
    for item in rows:
        span = item["to"] - item["from"]
        done = 1000 if now >= item["to"] else 0 if now <= item["from"] else (now - item["from"]) * 1000 // span
        out[item["object"]] = {"progress": done, "visible": item["effect"] != "fade" or now > item["from"]}
    return out


def show(page, effects, wait, transition, advance=None, until=4000, extra=()):
    """One click at 0, then an automatic turn `wait` ms after the last effect unless `advance` comes first."""
    rows = schedule(effects)
    automatic = max(item["to"] for item in rows) + wait
    turn = automatic if advance is None else min(advance, automatic)
    marks = {0, turn, turn + transition // 4, turn + transition // 2, turn + transition * 3 // 4, turn + transition,
             automatic, automatic + transition, until, *extra}
    for item in rows:
        marks |= {item["from"] + (item["to"] - item["from"]) * n // 4 for n in range(5)}
    samples = []
    for now in sorted(marks):
        moving = turn <= now < turn + transition
        row = {"at": now, "page": page if now < turn else page + 1, "objects": _state(rows, now) if now < turn else {}}
        if moving:
            row["transition"] = (now - turn) * 1000 // transition
        samples.append(row)
    return {"effects": rows, "turn_starts": turn, "turn_ends": turn + transition, "turns": 1, "samples": samples}
