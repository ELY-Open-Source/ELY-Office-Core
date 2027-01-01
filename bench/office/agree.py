"""agree.py excel|word|powerpoint answers|own|reopen|table [--only GLOB]: does EOC agree with Microsoft Office, file by file?

The <application>_make.ps1 scripts write the files below bench/out/agree. `answers` asks Office about them, `own` asks EOC, `reopen`
asks Office about the files EOC saved, and `table` compares. Every step leaves out what an earlier run finished.
EOC_AGREE names another folder below bench/out, for example for files made with -Font.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from datetime import datetime
from collections import Counter, defaultdict
from fnmatch import fnmatch
from hashlib import sha256
from pathlib import Path

import agree_show
import agree_word
from excel_files import same, table as cells

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
LOCK = HERE.parents[3] / "office.py"
BASE = ROOT / "bench/out" / os.environ.get("EOC_AGREE", "agree")
EOC = ROOT / "target/debug/examples"
ENDS = {"excel": "xlsx", "word": "docx", "powerpoint": "pptx"}
LIMITS = tomllib.loads((ROOT / "specs/layout-thresholds.toml").read_text("utf-8"))
# The facts both sides state in full, and how many fields of each line EOC's model holds.
OPENED = {"sheet": 4, "freeze": 4, "hidden": 3, "outline": 3, "merge": 3, "spill": 4, "array": 4, "table": 7, "total": 4, "filter": 7,
          "validation": 14, "condition": 12, "scale": 5, "pivot": 4, "sparkline": 3, "note": 5, "name": 4, "link": 2, "drawing": 4,
          "series": 9, "title": 4, "slicer": 3, "timeline": 3, "control": 3, "checkbox": 3}
KEYS = {"sheet": 2, "table": 3, "total": 3, "drawing": 3, "series": 4, "title": 3, "pivot": 3, "slicer": 3, "timeline": 3, "control": 3,
        "checkbox": 3, "name": 2, "link": 2, "freeze": 2, "filter": 4, "validation": 3, "spill": 3, "note": 3, "sparkline": 3, "condition": 3, "scale": 3, "array": 3}
OWNERS = {"series": "n33", "title": "n33", "seriesmore": "n33", "chartmore": "n33", "axis": "n33", "chartgroup": "n33", "condition": "n31", "scale": "n31",
          "bar": "n31", "top": "n31", "icons": "n31", "unique": "n31", "text": "n31", "period": "n31", "average": "n31", "sparkline": "n31", "look": "n31",
          "width": "n31", "height": "n31", "print": "n31", "banner": "n31", "pages": "n31", "picture": "n31", "bold": "n31", "wrap": "n31", "format": "o2",
          "shown": "o2", "calculation": "o2", "view": "n31", "value": "o2", "formula": "o2", "link": "o2", "pivot": "o6", "pivotmore": "o6", "slicer": "o8", "timeline": "o8", "control": "o8",
          "checkbox": "o8", "drawing": "n19", "frame": "n19"}
# The kinds of facts behind each part of the two inventory scripts.
PARTS = {"cells": ("merge", "spill", "array"), "checkboxes": ("checkbox",)}
PREFIX = re.compile(r"_xlfn\.(?:_xlws\.)?|_xlpm\.|_xleta\.")
DATE = re.compile(r"\d{1,2}/\d{1,2}/\d{4}")
HELPERS = re.compile(r"(?:^|!)_xl(?:nm\._FilterDatabase|nm\.Print_(?:Area|Titles)|chart\.|pm\.|eta\.|fn\.)")
# Excel gives markers, smooth or connected points and pulled out slices a kind of their own, EOC keeps them as the look of a series.
# They are compared in the saved file and in the picture.
PLAIN = {f"type={a}": f"type={b}" for a, b in ((65, 4), (66, 63), (67, 64), (69, 5), (80, -4120), (72, -4169), (73, -4169), (74, -4169), (75, -4169))}
CATEGORIES = {"math": "n29", "statistical": "n29", "compatibility": "n29", "financial": "n21", "engineering": "n21", "database": "n21"}


def owner(name, kind):
    part = name.split("/")[1]
    if part.startswith("functions-") and kind in ("value", "formula", "shown", "calculation"):
        return CATEGORIES.get(part[10:], "o2")
    if part.startswith("chartx-"):
        return "n19" if kind not in ("value", "shown") else OWNERS.get(kind, "n17")
    if kind in ("pages", "picture", "drawing", "frame", "print"):
        for start, who in (("chart", "n33"), ("pivotchart", "o6"), ("pivot", "o6"), ("slicer", "o8"), ("timeline", "o8"), ("control", "o8"), ("cell-checkbox", "o8"),
                           ("shapes", "n19"), ("functions", "o2")):
            if part.startswith(start):
                return who
    if kind in ("open", "save", "repair"):
        return "n17"
    if kind == "view" and part.startswith("cond-"):
        return "n31"
    return OWNERS.get(kind, "o6")


def names(app, only):
    folder = BASE / app
    found = sorted(path.relative_to(folder).with_suffix("").as_posix() for path in folder.glob(f"L*/*.{ENDS[app]}"))
    return [name for name in found if fnmatch(name, only)]


def flat(name):
    return name.replace("/", "_")


def ask(files, out, limit, **more):
    """Lets Excel read files in sessions of one job list. Files that hang a session are named by the missing answer."""
    out.mkdir(parents=True, exist_ok=True)
    jobs = [{"path": str(path), "out": str(out / name), "formulas": True, "probe": True, "detail": True, "shown": True, **more} for name, path in files]
    listing = out / "jobs.lst"
    listing.write_text(json.dumps(jobs), encoding="utf-8")
    command = [sys.executable, str(LOCK), "excel", str(limit), "pwsh", "-NoProfile", "-File", str(HERE / "excel_read.ps1"), "-Jobs", str(listing),
               "-Skip", "-Seconds", str(limit - 120)]
    return subprocess.run(command).returncode


def answers(chosen, limit):
    return ask([(flat(n), BASE / "excel" / f"{n}.xlsx") for n in chosen], BASE / "answers", limit, pdf=True)


def own(chosen):
    out = BASE / "own"
    out.mkdir(parents=True, exist_ok=True)
    for name in chosen:
        answer, copy = BASE / "answers" / f"{flat(name)}.json", out / f"{flat(name)}.json"
        if not answer.is_file() or copy.is_file():
            continue
        known = json.loads(answer.read_text("utf-8"))
        # Excel gives the moment in days since 1900, a workbook of 1904 counts its own days.
        now = known.get("now", 46_387.5) - 1462 * bool(known.get("date1904"))
        source = BASE / "own-in" / f"{flat(name)}.xlsx"
        source.parent.mkdir(exist_ok=True)
        source.write_bytes((BASE / "excel" / f"{name}.xlsx").read_bytes())
        try:
            run = subprocess.run([str(EOC / "eoc-sheet.exe"), str(out), str(now), str(source)], capture_output=True, text=True, encoding="utf-8", timeout=120)
            if run.returncode:
                copy.write_text(json.dumps({"error": f"exit {run.returncode}: {run.stderr[-200:]}"}), encoding="utf-8")
        except subprocess.TimeoutExpired:
            copy.write_text(json.dumps({"error": "no answer in 120 s"}), encoding="utf-8")


def program(name, out, *args):
    """Runs one of EOC's dump programs on one file. What it could not do stays in its error output."""
    out.mkdir(parents=True, exist_ok=True)
    try:
        run = subprocess.run([str(EOC / f"{name}.exe"), *args], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180)
        return None if run.returncode == 0 else f"exit {run.returncode}: {run.stderr[-300:]}"
    except subprocess.TimeoutExpired:
        return "no answer in 180 s"


def own_pages(app, chosen):
    end = ENDS[app]
    for name in chosen:
        source, out = BASE / app / f"{name}.{end}", BASE / f"own-{app}"
        record = out / f"{source.name}.json"
        if record.is_file():
            continue
        error = program("eoc-resave", out, str(out), str(source))
        if error:
            record.write_text(json.dumps({"error": error}), encoding="utf-8")
        folder = BASE / ("own-word-lines" if app == "word" else "own-powerpoint-slides")
        error = program("eoc-word", folder, "layout", str(folder), str(source)) if app == "word" else program("eoc-slides", folder, str(folder), str(source))
        if error:
            (folder / f"{source.stem}.error").write_text(error, encoding="utf-8")


def reopen(chosen, limit):
    files = [(flat(n), BASE / "own" / f"{flat(n)}.xlsx") for n in chosen if (BASE / "own" / f"{flat(n)}.xlsx").is_file()]
    return ask(files, BASE / "reopened", limit, pdf=False)


def lines(record):
    """Facts as {(kind, key...): [line, ...]}, with the fields that only one side can state taken away."""
    found = defaultdict(list)
    for line in [*record.get("content", []), *record.get("detail", [])]:
        fields = line.split("\t")
        if fields[0] == "note" and len(fields) > 5:
            del fields[3]
        if fields[0] == "seriesmore":
            fields[-1] = "values=" + ",".join(f"{float(v):.10g}" if re.fullmatch(r"-?[\d.]+(?:E[-+]?\d+)?", v) else v for v in fields[-1].removeprefix("values=").split(","))
        if fields[0] == "drawing":
            fields[3] = fields[3].split("=")[0].split(" ")[0]
            fields[3] = {"shapes": "shape"}.get(fields[3], fields[3])
        if fields[0] == "series":
            fields[4] = PLAIN.get(fields[4], fields[4])
        if fields[0] in ("name", "array", "condition", "validation"):
            fields[2:] = [PREFIX.sub("", field) for field in fields[2:]]
        if fields[0] == "name":
            # Excel keeps these for itself, and a slicer's name has no value of its own.
            if HELPERS.search(fields[1]):
                continue
            if fields[1].startswith(("Slicer_", "NativeTimeline_")):
                fields[2] = ""
        # A hidden window states no frozen rows and columns.
        if fields[0] == "freeze" and fields[2:] == ["0", "0"]:
            fields = ["unread", fields[1], "freeze", "large sheet"]
        # One cell is no spill. Excel counts the edges of a data table to its array, the file does not.
        if fields[0] == "spill" and fields[2] == fields[3] or fields[0] == "array" and fields[3].startswith("=TABLE("):
            continue
        if fields[0] == "validation":
            fields[8:10] = [field.removeprefix("=").strip('"') for field in fields[8:10]]
            # Excel states a date as people write it, the file as its number.
            fields[8:10] = [str((datetime.strptime(field, "%m/%d/%Y") - datetime(1899, 12, 30)).days) if DATE.fullmatch(field) else field for field in fields[8:10]]
        if fields[0] == "filter" and fields[4] in ("2", "7", "values"):
            items = [item for item in "|".join(fields[5:7]).split("|") if item]
            if all(item.startswith("=") for item in items):
                fields[4:] = ["values", "|".join(sorted(items)), ""]
        found[fields[0]].append(fields)
    return found


def facts(theirs, ours, kinds):
    for kind, size in kinds.items():
        key = KEYS.get(kind, size)
        wanted, found = Counter(), defaultdict(list)
        for fields in theirs.get(kind, []):
            wanted[tuple(fields[:size])] += 1
        for fields in ours.get(kind, []):
            found[tuple(fields[:key])].append(tuple(fields[:size]))
        for line in wanted.elements():
            rest = found.get(line[:key], [])
            if line in rest:
                rest.remove(line)
            elif kind == "title" and (*line[:key], "automatic") in rest:
                # What EOC draws for it shows in the picture.
                rest.remove((*line[:key], "automatic"))
            elif rest:
                yield kind, "differs", "\t".join(line), "\t".join(rest.pop(0))
            else:
                yield kind, "missing", "\t".join(line), ""
        for rest in found.values():
            for line in rest:
                yield kind, "extra", "", "\t".join(line)


def plain(formula):
    """One way to write a formula. Files hold F1# as ANCHORARRAY(F1), [@A] as T[[#This Row],[A]] and a whole table as T[]."""
    text = re.sub(r"ANCHORARRAY\(([^()]*)\)", r"\1#", PREFIX.sub("", formula))
    text = re.sub(r"[^\W\d][\w.]*\[\[#This Row\],\[([^\[\]]*)\]\]", r"[@\1]", text)
    return text.replace("[]", "")


def fits(shown, full):
    """Excel rounds a number without a format to its column, EOC's text is independent of the width."""
    try:
        wide = float(full[2:])
        return f"{wide:.{len(shown.partition('.')[2])}f}" == shown[2:] or float(f"{wide:.{max(1, sum(map(str.isdigit, shown)) - 1)}g}") == float(shown[2:])
    except ValueError:
        return False


def grids(kind, a, b, skip=()):
    left, right = (cells(path) if path.is_file() else {} for path in (a, b))
    if kind == "formula":
        left, right = ({place: plain(text) for place, text in side.items() if not text.startswith("=TABLE(")} for side in (left, right))
    for place in sorted(left.keys() | right.keys(), key=lambda p: (p[0], int(p[1]), int(p[2]))):
        x, y = left.get(place, "-"), right.get(place, "-")
        if place[:2] in skip or same(x, y) or x == "t:" and y == "-" or x == "-" and y == "t:":
            continue
        if kind == "shown" and fits(x, y):
            continue
        # A column too narrow for its number shows signs instead, which depends on the font.
        if kind == "shown" and x.startswith("t:#") and not x.startswith(("t:#N", "t:#D", "t:#V", "t:#R", "t:#S", "t:#C")):
            continue
        yield kind, "differs", f"{' '.join(place)} {x}", y


def pictures(a, b):
    """Pages as Excel and EOC print them. A page passes from the PRD's structural similarity on."""
    import numpy as np
    import pymupdf
    from skimage.metrics import structural_similarity
    if not a.is_file() or not b.is_file():
        return
    left, right = pymupdf.open(a), pymupdf.open(b)
    if len(left) != len(right):
        yield "pages", "differs", f"{len(left)} pages", f"{len(right)} pages"
    for number, (one, two) in enumerate(zip(left, right), 1):
        x, y = (np.frombuffer((p := page.get_pixmap(dpi=LIMITS["picture"]["dpi"], alpha=False)).samples, np.uint8).reshape(p.height, p.width, 3) for page in (one, two))
        if abs(x.shape[0] - y.shape[0]) > 2 or abs(x.shape[1] - y.shape[1]) > 2:
            yield "pages", "differs", f"page {number} {x.shape[1]}x{x.shape[0]}", f"{y.shape[1]}x{y.shape[0]}"
            continue
        height, width = min(x.shape[0], y.shape[0]), min(x.shape[1], y.shape[1])
        score = structural_similarity(x[:height, :width], y[:height, :width], channel_axis=2)
        if score < LIMITS["picture"]["review_below_ssim"]:
            yield "picture", "differs", f"page {number}", f"similarity {score:.4f}"


def compare(name):
    """Differences by the points of compat.md, or the reason why a point was not compared."""
    flatname, found, skipped = flat(name), defaultdict(list), {}
    folders = [BASE / part for part in ("answers", "own", "reopened")]
    records = [json.loads(p.read_text("utf-8")) if (p := folder / f"{flatname}.json").is_file() else None for folder in folders]
    theirs, ours, again = records
    if not theirs or theirs.get("error"):
        return None, {"all": f"Excel: {(theirs or {}).get('error', 'no answer')}"}
    if not ours:
        return None, {"all": "EOC was not asked"}
    if ours.get("error"):
        found["open"].append(("open", "refused", "opens", ours["error"]))
        return found, {point: "EOC did not open the file" for point in ("look", "values", "save")}
    wanted = lines(theirs)
    for _, sheet, part, *why in [*wanted.get("unread", []), *lines(again or {}).get("unread", [])]:
        if why != ["large sheet"]:
            skipped["save"] = f"Excel did not state {part} of {sheet}: {why}"
    # What Excel was not asked about on a sheet, or could not state, says nothing about EOC.
    silent = {(sheet, kind) for _, sheet, part, *_ in wanted["unread"] for kind in PARTS.get(part, (part,))}
    mine = {kind: [fields for fields in rows if (fields[1], kind) not in silent] for kind, rows in lines(ours).items()}
    found["open"] += facts(wanted, mine, OPENED)
    found["open"] += grids("formula", folders[0] / f"{flatname}.formulas.tsv", folders[1] / f"{flatname}.formulas.tsv")
    found["values"] += grids("value", folders[0] / f"{flatname}.after.tsv", folders[1] / f"{flatname}.after.tsv")
    if ours["not_shown"]:
        # The refusal is listed once below, not again for every cell.
        skipped["displayed text"] = "EOC does not show the sheet"
    else:
        # A view has no text for hidden rows, which Excel still states.
        hidden = {(sheet, str(row)) for _, sheet, rows, *_ in wanted.get("hidden", []) for first, last in [rows.split(":")] for row in range(int(first), int(last) + 1)}
        found["values"] += grids("shown", folders[0] / f"{flatname}.shown.tsv", folders[1] / f"{flatname}.shown.tsv", hidden)
    for error in ours["not_shown"]:
        found["look"].append(("view", "refused", "shows the sheet", error))
    for place in ours["print"].get("omitted", []):
        found["look"].append(("print", "missing", "printed", place))
    for failure in ours["calculation_failures"]:
        found["values"].append(("calculation", "refused", "calculates", failure))
    if ours["print"].get("error"):
        found["look"].append(("pages", "refused", "prints", ours["print"]["error"]))
    elif theirs.get("pdf_error"):
        skipped["look"] = f"Excel: {theirs['pdf_error']}"
    else:
        found["look"] += pictures(folders[0] / f"{flatname}.pdf", folders[1] / f"{flatname}.pdf")
    if ours["save"].get("error"):
        found["save"].append(("save", "refused", "saves", ours["save"]["error"]))
    elif not again:
        skipped["save"] = "not reopened"
    elif again.get("error"):
        found["save"].append(("repair", "refused", "opens again", again["error"]))
    else:
        row = str(ours["edited_row"])
        kept = lines(again)
        # A letter typed right below a table or filter makes it one row longer, in Excel as well.
        longer = re.compile(rf"(:[A-Z]+){row}$")
        for fields in (*kept["table"], *kept["filter"]):
            fields[2:4] = [longer.sub(rf"\g<1>{int(row) - 1}", field) for field in fields[2:4]]
        # The text beside a format was stored on the day of saving. The recalculated text is compared below instead.
        for fields in (*wanted["format"], *kept["format"]):
            del fields[4:]
        # Cells of a column that was empty before belong to the used range only because of that letter.
        known = {re.sub(r"\d", "", fields[2]) for fields in wanted["look"]}
        kept["look"] = [fields for fields in kept["look"] if re.sub(r"\d", "", fields[2]) in known]
        here = re.compile(rf"^[A-Z]+{row}$")
        sizes = {kind: 99 for kind in wanted.keys() | kept.keys() if kind not in ("unread", "print")}
        for entry in facts(wanted, kept, sizes):
            if not any(here.match(field) for field in (entry[2] or entry[3]).split("\t")[2:3]):
                found["save"].append(entry)
        first = {(wanted["sheet"][0][1], row)}
        found["save"] += grids("value", folders[0] / f"{flatname}.after.tsv", folders[2] / f"{flatname}.after.tsv", first)
        found["save"] += grids("shown", folders[0] / f"{flatname}.shown.tsv", folders[2] / f"{flatname}.shown.tsv", first)
        found["save"] += grids("formula", folders[0] / f"{flatname}.formulas.tsv", folders[2] / f"{flatname}.formulas.tsv", first)
    return found, skipped


def twins(chosen):
    """Files that Excel describes in the same words. Then one of them does not hold what its name says."""
    seen = defaultdict(list)
    for name in chosen:
        path = BASE / "answers" / f"{flat(name)}.json"
        if path.is_file():
            record = json.loads(path.read_text("utf-8"))
            tables = [p.read_bytes() for end in ("after", "formulas") if (p := path.with_name(f"{path.stem}.{end}.tsv")).is_file()]
            seen[json.dumps([record.get("content"), record.get("detail")]), *tables].append(name)
    return [group for group in seen.values() if len(group) > 1]


def difference(app, name):
    if app == "excel":
        return compare(name)
    return agree_word.compare(BASE, name, pictures) if app == "word" else agree_show.compare(BASE, name, LIMITS)


def table(app, chosen):
    # Only workbooks have values. Nothing compares behaviour yet, which is the fifth point of compat.md.
    points = ("open", "look", "values", "save") if app == "excel" else ("open", "look", "save")
    for group in twins(chosen) if app == "excel" else ():
        print("the same content under several names:", ", ".join(group))
    rows, everything, kinds = defaultdict(Counter), [], defaultdict(set)
    for name in chosen:
        found, skipped = difference(app, name)
        level = name.split("/")[0]
        rows[level]["files"] += 1
        if found is None:
            rows[level]["not compared"] += 1
            everything.append({"file": name, "point": "all", "kind": "not compared", "excel": skipped["all"]})
            continue
        for point in points:
            good = not found[point] and point not in skipped
            rows[level][point] += good
            rows[level][f"{point} skipped"] += point in skipped
            for kind, state, a, b in found[point]:
                who = {"excel": owner, "word": agree_word.owner, "powerpoint": agree_show.owner}[app](name, kind)
                everything.append({"file": name, "point": point, "kind": kind, "state": state, "excel": a[:400], "eoc": b[:400], "owner": who})
                kinds[who, point, kind, state].add(name)
        rows[level]["agree"] += not any(found.values()) and not skipped
    lists = BASE / "lists"
    lists.mkdir(exist_ok=True)
    for who in {row["owner"] for row in everything if "owner" in row}:
        shown, text = Counter(), [f"# {app}: differences for {who}\n\nOffice first, EOC second. At most three of a kind per file.\n"]
        for row in sorted((row for row in everything if row.get("owner") == who), key=lambda row: (row["point"], row["kind"], row["file"])):
            key = row["point"], row["kind"], row["state"], row["file"]
            shown[key] += 1
            if shown[key] <= 3:
                text.append(f"- {row['point']} / {row['kind']} {row['state']} / {row['file']}\n    {row['excel'] or '-'}\n    {row['eoc'] or '-'}".replace("\t", " | "))
        (lists / f"{app}-{who}.md").write_text("\n".join(text) + "\n", encoding="utf-8")
    out = BASE / f"{app}-differences.jsonl"
    out.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in everything), encoding="utf-8")
    print(f"| level | files | agree on all of these | {' | '.join(points)} | not compared |\n|---|---|---|{'---|' * len(points)}---|")
    for level, row in sorted(rows.items()):
        part = lambda p: f"{row[p]}" + (f" ({row[p + ' skipped']} not compared)" if row[p + " skipped"] else "")
        print(f"| {level} | {row['files']} | {row['agree']} | {' | '.join(map(part, points))} | {row['not compared']} |")
    print("\n| owner | point | kind | state | files | for example |\n|---|---|---|---|---|---|")
    for (who, point, kind, state), files in sorted(kinds.items(), key=lambda item: (item[0][0], -len(item[1]))):
        print(f"| {who} | {point} | {kind} | {state} | {len(files)} | {sorted(files)[0]} |")


def manifest(app, chosen):
    """The files cannot be made byte for byte again, so the digests name the ones that were compared."""
    folder, end = BASE / app, ENDS[app]
    rows = [{"path": f"{name}.{end}", "sha256": sha256((folder / f"{name}.{end}").read_bytes()).hexdigest()} for name in chosen]
    (BASE / f"{app}-files.json").write_text(json.dumps({"build": (folder / "build.txt").read_text("utf-8"), "files": rows}, indent=1), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("app", choices=list(ENDS))
    parser.add_argument("step", choices=["answers", "own", "reopen", "table"])
    parser.add_argument("--only", default="*")
    parser.add_argument("--seconds", type=int, default=900)
    args = parser.parse_args()
    app, chosen = args.app, names(args.app, args.only)
    if not chosen:
        parser.error("no such file")
    sys.stdout.reconfigure(encoding="utf-8")
    if args.step == "table":
        return table(app, chosen)
    if args.step == "answers":
        manifest(app, names(app, "*"))
    if app == "excel":
        return own(chosen) if args.step == "own" else {"answers": answers, "reopen": reopen}[args.step](chosen, args.seconds)
    if args.step == "own":
        return own_pages(app, chosen)
    module, end = agree_word if app == "word" else agree_show, ENDS[app]
    if args.step == "answers":
        return module.ask([BASE / app / f"{name}.{end}" for name in chosen], BASE / f"{app}-answers", args.seconds, pdf=True)
    saved = [path for name in chosen if (path := BASE / f"own-{app}" / f"{name.split('/')[1]}.{end}").is_file()]
    return module.ask(saved, BASE / f"reopened-{app}", args.seconds)


if __name__ == "__main__":
    sys.exit(main())
