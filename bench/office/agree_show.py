"""PowerPoint's part of agree.py: answers of powerpoint_read.ps1 against EOC's eoc-slides and eoc-resave programs."""
import json
import subprocess
import sys
from pathlib import Path

import powerpoint_compare
from agree_word import near, read

HERE = Path(__file__).resolve().parent
OWNERS = (("text-", "o3"), ("text-autofit", "o7"), ("layouts", "o7"), ("master", "o7"), ("two-masters", "o7"), ("theme", "o7"), ("footers", "o7"), ("size", "o7"), ("backgrounds", "o7"),
          ("tables", "o7"), ("table-styles", "o7"), ("animation", "o10"), ("transitions", "o10"), ("actions", "o10"), ("quiz", "o10"), ("shape", "n19"),
          ("rotate", "n19"), ("connectors", "n19"), ("freeform", "o7"), ("pictures", "n19"), ("process", "n19"))


def owner(name, kind):
    if kind in ("open", "save", "repair"):
        return "n17"
    if kind in ("main", "interactive", "transition", "show", "customShows"):
        return "o10"
    part = name.split("/")[1]
    # The longest start names the file most exactly.
    fitting = [(len(start), who) for start, who in OWNERS if part.startswith(start)]
    return max(fitting)[1] if fitting else "o3"


def ask(files, out, limit, **more):
    out.mkdir(parents=True, exist_ok=True)
    todo = [str(path) for path in files if not (out / f"{path.stem}.json").is_file()]
    if not todo:
        return 0
    script = out / "read.ps1"
    quoted = lambda text: "'" + str(text).replace("'", "''") + "'"
    images = " -Images" if more.get("pdf") else ""
    script.write_text(f"& {quoted(HERE / 'powerpoint_read.ps1')} -Out {quoted(out)} -Decks @({', '.join(map(quoted, todo))}){images}\nexit $LASTEXITCODE\n", encoding="utf-8-sig")
    return subprocess.run([sys.executable, str(HERE.parents[3] / "office.py"), "powerpoint", str(limit), "pwsh", "-NoProfile", "-File", str(script)]).returncode


def paths(a, b, at=""):
    """The places where two records differ, without the numbers PowerPoint gives anew."""
    if isinstance(a, dict) and isinstance(b, dict):
        for key in a.keys() | b.keys():
            if key not in ("SlideID", "Id", "sha256", "file", "application", "system", "opened"):
                yield from paths(a.get(key), b.get(key), f"{at}.{key}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            yield f"{at} count", len(a), len(b)
        for number, (x, y) in enumerate(zip(a, b), 1):
            yield from paths(x, y, f"{at}[{number}]")
    elif not near(a, b):
        yield at, a, b


def compare(base, name, limits):
    stem = name.split("/")[1]
    found, skipped = {"open": [], "look": [], "save": []}, {}
    theirs = read(base / "powerpoint-answers" / f"{stem}.json")
    if not theirs or theirs.get("error"):
        return None, {"all": f"PowerPoint: {(theirs or {}).get('error', 'no answer')}"}
    slides, ours = read(base / "own-powerpoint-slides" / f"{stem}.json"), read(base / "own-powerpoint" / f"{stem}.pptx.json")
    if not ours:
        return None, {"all": "EOC was not asked"}
    if ours.get("error"):
        found["open"].append(("open", "refused", "opens", ours["error"]))
        return found, {point: "EOC did not open the file" for point in ("look", "save")}
    for kind, level, where in ours["diagnostics"]:
        # At level Editable EOC only informs. Anything else it keeps without understanding it.
        if level != "Editable":
            found["open"].append(("report", kind, "nothing to report", f"{level} {where}"))
    if not slides:
        found["look"].append(("picture", "refused", f"{len(theirs['slides'])} slides", "not drawn"))
    elif len(slides["slides"]) != len(theirs["slides"]):
        found["open"].append(("slides", "differs", f"{len(theirs['slides'])} slides", f"{len(slides['slides'])} slides"))
        skipped["look"] = "the slides do not match"
    else:
        if slides["export_refused"]:
            found["look"].append(("export", "refused", "prints", slides["export_refused"]))
        for number, error in slides["not_drawn"]:
            found["look"].append(("picture", "refused", f"slide {number}", error))
        for number, slide in enumerate(slides["slides"], 1):
            for shape in slide["shapes"]:
                if (shape["text"] or {}).get("error"):
                    found["look"].append(("text layout", "refused", f"slide {number} {shape['name']}", shape["text"]["error"]))
                    shape["text"] = None
        result = powerpoint_compare.texts(theirs, slides)
        for number, shape in result["missing"]:
            found["open"].append(("shape", "missing", f"slide {number} {shape}", ""))
        same, wanted, got = result["line_breaks"]
        if (same, same) != (wanted, got):
            found["look"].append(("line breaks", "differs", f"{wanted} breaks", f"{got} breaks, {same} the same"))
        for key in ("shapes", "left", "top", "width", "height"):
            spread = result[key]
            if spread and spread["max"] > limits["geometry"]["within_pt"]:
                found["look"].append((f"position {key}", "differs", f"within {limits['geometry']['within_pt']} pt", f"{spread['max']} pt at most, {spread['within_half_point']:.0%} within"))
        folders = base / "powerpoint-answers" / stem, base / "own-powerpoint-slides" / stem
        if folders[0].is_dir() and folders[1].is_dir():
            drawn = {f"{number:03}" for number, _ in slides["not_drawn"]}
            found["look"] += pages(*folders, limits["picture"]["review_below_ssim"], drawn)
        else:
            skipped["look"] = "no pictures"
    again = read(base / "reopened-powerpoint" / f"{stem}.json")
    if ours["save"].get("error"):
        found["save"].append(("save", "refused", "saves", ours["save"]["error"]))
    elif not again:
        skipped["save"] = "not reopened"
    elif again.get("error"):
        found["save"].append(("repair", "refused", "opens again", again["error"]))
    else:
        # EOC added one empty slide at the end.
        again["slides"] = again["slides"][:-1]
        if again.get("sections"):
            again["sections"][-1]["count"] -= 1
        for place, a, b in paths(theirs, again):
            kind = place.split(".")[2].split("[")[0].split(" ")[0] if place.startswith(".slides[") else place.split(".")[1].split("[")[0].split(" ")[0]
            found["save"].append((kind, "differs", f"{place}: {json.dumps(a, ensure_ascii=False)[:200]}", json.dumps(b, ensure_ascii=False)[:200]))
    return found, skipped


def pages(theirs, ours, limit, known):
    import numpy as np
    from PIL import Image
    from skimage.metrics import structural_similarity
    for path in sorted(theirs.glob("*.png")):
        if path.stem in known:
            continue
        if not (ours / path.name).is_file():
            yield "picture", "missing", f"slide {path.stem}", ""
            continue
        a, b = (Image.open(p).convert("RGB") for p in (path, ours / path.name))
        if abs(a.width - b.width) > 2 or abs(a.height - b.height) > 2:
            yield "picture", "differs", f"slide {path.stem} {a.size}", f"{b.size}"
            continue
        size = min(a.width, b.width), min(a.height, b.height)
        x, y = (np.asarray(image.crop((0, 0, *size))) for image in (a, b))
        score = structural_similarity(x, y, channel_axis=2)
        if score < limit:
            yield "picture", "differs", f"slide {path.stem}", f"similarity {score:.4f}"
