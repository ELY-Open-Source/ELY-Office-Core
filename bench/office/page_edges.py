"""page_edges.py <folder>: compare what EOC wrote (edges.jsonl) with what Word saw (seen.jsonl) and saved again (seen/*.docx)."""
import json, re, sys, zipfile
import xml.etree.ElementTree as ET
from pathlib import Path

W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
SIDES = ("top", "left", "bottom", "right")
OTHER = {"Emboss": "threeDEmboss", "Engrave": "threeDEngrave", "None": "none"}
PAGES = {"All": "allPages", "First": "firstPage", "NotFirst": "notFirstPage"}
RESTART = {"Page": ("newPage", 2), "Section": ("newSection", 1), "Never": ("continuous", 0)}


def on(value):
    return value in ("1", "true", "on")


def saved(path):
    """The settings of each section in Word's own copy, with the defaults of the format filled in."""
    with zipfile.ZipFile(path) as package:
        root = ET.fromstring(package.read("word/document.xml"))
    found = []
    for section in root.iter(f"{W}sectPr"):
        block, count = section.find(f"{W}pgBorders"), section.find(f"{W}lnNumType")
        sides = []
        for name in SIDES:
            line = None if block is None else block.find(W + name)
            get = (lambda key, line=line: line.get(W + key))
            sides.append(None if line is None or get("val") in ("nil", "none") else {
                "style": get("val"), "width": int(get("sz") or 0), "space": int(get("space") or 0),
                "color": get("color") or "auto", "shadow": on(get("shadow")), "frame": on(get("frame"))})
        get = lambda node, key, default: default if node is None else node.get(W + key) or default
        found.append({
            "sides": sides, "from_text": get(block, "offsetFrom", "text") == "text", "pages": get(block, "display", "allPages"),
            "behind": get(block, "zOrder", "front") == "back",
            "numbers": None if count is None or int(get(count, "countBy", "0")) == 0 else {
                "every": int(get(count, "countBy", "0")), "start": int(get(count, "start", "0")),
                "distance": int(get(count, "distance", "0")), "restart": get(count, "restart", "newPage")}})
    return found


def wanted(section):
    borders, numbers = section["borders"], section["numbers"]
    sides = []
    for line in borders["sides"] if borders else [None] * 4:
        sides.append(None if line is None or line["style"] == "None" else {
            "style": OTHER.get(line["style"], line["style"][0].lower() + line["style"][1:]), "width": line["width"], "space": line["space"],
            "color": "%02X%02X%02X" % tuple(line["color"]) if line["color"] else "auto", "shadow": line["shadow"], "frame": borders["mirrored"]})
    shown = any(sides)
    return {"sides": sides, "from_text": borders["from_text"] if shown else None, "pages": PAGES[borders["pages"]] if shown else None,
            "behind": borders["behind"] if shown else None,
            "numbers": numbers and {"every": numbers["every"], "start": numbers["start"], "distance": numbers["distance"] or 0, "restart": RESTART[numbers["restart"]][0]}}


def reported(want, com):
    """What Word's own object model says about the same section."""
    faults = []
    numbers = want["numbers"]
    if bool(com["active"]) != bool(numbers):
        faults.append(f"numbers active {com['active']}")
    elif numbers and numbers["start"] < 32_767 and numbers["every"] <= 32_767:
        # The object model counts in signed 16 bits. Word's pages show larger numbers, and its files keep them.
        seen = (com["every"], com["start"] - 1, round(com["distance"] * 20), com["restart"])
        mode = next(number for name, number in RESTART.values() if name == numbers["restart"])
        if seen != (numbers["every"], numbers["start"], numbers["distance"], mode):
            faults.append(f"numbers reported {seen}")
    for name, line, seen in zip(SIDES, want["sides"], com["sides"]):
        if bool(line) != (seen[0] != 0):
            faults.append(f"{name} reported style {seen[0]}")
    if any(want["sides"]):
        pages = {"allPages": (True, True), "firstPage": (True, False), "notFirstPage": (False, True)}[want["pages"]]
        for name, seen, value in (("from", com["from"], 0 if want["from_text"] else 1), ("first, other", (bool(com["first"]), bool(com["other"])), pages),
                                  ("front", bool(com["front"]), not want["behind"])):
            if seen != value:
                faults.append(f"{name} reported {seen}, not {value}")
    return faults


def main():
    folder = Path(sys.argv[1])
    read = lambda name: [json.loads(line) for line in (folder / name).read_text("utf-8-sig").splitlines()]
    seen = {line["file"]: line for line in read("seen.jsonl")}
    states, wrong = {}, 0
    for line in read("edges.jsonl"):
        name, found = line["file"], seen.get(line["file"], {"state": "NOT OPENED"})
        states[found["state"]] = states.get(found["state"], 0) + 1
        faults = []
        if found["state"] != "GOOD":
            faults.append(f"{found['state']} {re.sub(r'\s+', ' ', found.get('error', ''))[:120]}")
        else:
            copy, com = saved(folder / "seen" / name), found["sections"]
            if not len(line["sections"]) == len(copy) == len(com):
                faults.append(f"{len(line['sections'])} sections written, {len(com)} seen, {len(copy)} saved")
            if line["silent"] != found["silent"]:
                faults.append(f"{line['silent']} silent paragraphs written, {found['silent']} seen")
            for index, (section, own, model) in enumerate(zip(line["sections"], copy, com), 1):
                want = wanted(section)
                for key, value in want.items():
                    pairs = zip(SIDES, value, own[key]) if key == "sides" else [(key, value, own[key])]
                    faults += [f"section {index} {part}: wrote {a}, Word has {b}" for part, a, b in pairs if a != b and not (a is None and part not in (*SIDES, "numbers"))]
                faults += [f"section {index}: {fault}" for fault in reported(want, model)]
        if faults:
            wrong += 1
            print(name, *faults, sep="\n    ")
    print(f"{sum(states.values())} files {states}, {wrong} with a difference")
    return bool(wrong)


if __name__ == "__main__":
    sys.exit(main())
