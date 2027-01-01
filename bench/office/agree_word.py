"""Word's part of agree.py: answers of word_read.ps1 against EOC's eoc-word and eoc-resave programs."""
import json
import subprocess
import sys
from collections import Counter
from pathlib import Path

import word_compare

HERE = Path(__file__).resolve().parent
# What a file is about decides who owns a difference in it.
OWNERS = (("table", "n32"), ("invoice", "n32"), ("headers", "o5"), ("page-numbers", "o5"), ("columns", "o5"), ("textbox", "o5"), ("shapes", "o5"), ("picture", "o5"),
          ("contents", "o5"), ("bookmarks", "o5"), ("footnotes", "o5"), ("endnotes", "o5"), ("captions", "o5"), ("index", "o5"), ("fields", "o5"),
          ("tracked", "o5"), ("comments", "o5"), ("content-controls", "o5"), ("newsletter", "o5"), ("thesis", "o5"), ("contract", "o5"))
# Word states these for the whole document, item by item.
PARTS = ("tables", "footnotes", "endnotes", "comments", "revisions", "bookmarks", "fields", "sections", "inline", "shapes")


def owner(name, kind):
    if kind in ("open", "save", "repair"):
        return "n17"
    part = name.split("/")[1]
    return next((who for start, who in OWNERS if part.startswith(start)), "o1")


def read(path):
    return json.loads(path.read_text("utf-8-sig")) if path.is_file() else None


def ask(files, out, limit, **more):
    out.mkdir(parents=True, exist_ok=True)
    listing = out / "files.lst"
    listing.write_text("\n".join(str(path) for path in files), encoding="utf-8")
    options = ["-Lines", "-Boxes", "-Pdf"] if more.get("pdf") else ["-Lines"]
    return subprocess.run([sys.executable, str(HERE / "word_sessions.py"), str(HERE.parents[3] / "office.py"), str(listing), str(out), *options]).returncode


def near(a, b):
    if isinstance(a, float | int) and isinstance(b, float | int) and not isinstance(a, bool):
        return abs(a - b) <= 0.5
    if isinstance(a, list) and isinstance(b, list):
        return len(a) == len(b) and all(map(near, a, b))
    if isinstance(a, dict) and isinstance(b, dict):
        return a.keys() == b.keys() and all(near(a[k], b[k]) for k in a)
    return a == b


def records(wanted, kept):
    """The saved file as Word shows it. EOC typed a "1" at the end of its last paragraph with text."""
    short = lambda value: json.dumps(value, ensure_ascii=False)[:380]
    for part in PARTS:
        one, two = wanted.get(part) or [], kept.get(part) or []
        if len(one) != len(two):
            yield part, "differs", f"{len(one)} items", f"{len(two)} items"
        for number, (a, b) in enumerate(zip(one, two), 1):
            if not near(a, b):
                if isinstance(a, dict):
                    a, b = ({k: v[k] for k in a if not near(a[k], b.get(k))} for v in (a, b))
                yield part, "differs", f"{number}: {short(a)}", short(b)
    left, right = (Counter((s["kind"], s["text"]) for s in r.get("stories") or [] if s["kind"] != 1) for r in (wanted, kept))
    for kind, text in (left - right).elements():
        yield "text", "missing", f"story {kind}: {text[:200]}", ""
    main = [next((s["text"] for s in r.get("stories") or [] if s["kind"] == 1), "") for r in (wanted, kept)]
    at = next((i for i, (a, b) in enumerate(zip(*main)) if a != b), min(map(len, main)))
    # After a "1" the typed one may be the second of two, which reads the same.
    if main[1][:at] + main[1][at + 1:] != main[0] or main[1][at:at + 1] != "1" and main[1][at - 1:at] != "1":
        yield "text", "differs", f"at {at}: {main[0][max(0, at - 20):at + 60]!r}", repr(main[1][max(0, at - 20):at + 60])


def compare(base, name, pictures):
    stem = name.split("/")[1]
    found, skipped = {"open": [], "look": [], "save": []}, {}
    theirs = read(base / "word-answers" / f"{stem}.docx.json")
    if not theirs or theirs.get("error"):
        return None, {"all": f"Word: {(theirs or {}).get('error', 'no answer')}"}
    lines, ours = read(base / "own-word-lines" / f"{stem}.docx.json"), read(base / "own-word" / f"{stem}.docx.json")
    if not ours:
        return None, {"all": "EOC was not asked"}
    if ours.get("error"):
        found["open"].append(("open", "refused", "opens", ours["error"]))
        return found, {point: "EOC did not open the file" for point in ("look", "save")}
    for kind, level, where in ours["diagnostics"]:
        # At level Editable EOC only informs. Anything else it keeps without understanding it.
        if level != "Editable":
            found["open"].append(("report", kind, "nothing to report", f"{level} {where}"))
    if ours["insert_refused"]:
        found["open"].append(("edit", "refused", "takes a new paragraph", ours["insert_refused"]))
    if not lines:
        found["look"].append(("pages", "refused", f"{theirs['layout']['pages']} pages", "no layout"))
    else:
        result = word_compare.compare(theirs, lines)
        if "texts" in result:
            found["open"].append(("text", "differs", f"{result['texts'][0]} paragraphs, {result['word']}", f"{result['texts'][1]} paragraphs, {result['eoc']}"))
            skipped["look"] = "the paragraphs do not match"
        else:
            if result["pages"][0] != result["pages"][1]:
                found["look"].append(("pages", "differs", f"{result['pages'][0]} pages", f"{result['pages'][1]} pages"))
            if result["same_page"] != result["paragraphs"] or result["page_starts"] != result["pages"][0]:
                found["look"].append(("page breaks", "differs", f"{result['paragraphs']} paragraphs", f"{result['same_page']} on the same page, first {result.get('first')}"))
            if result["breaks"] != (result["same_breaks"],) * 2:
                found["look"].append(("line breaks", "differs", f"{result['breaks'][0]} breaks", f"{result['breaks'][1]} breaks, {result['same_breaks']} the same"))
    for place in ours["print"].get("unread", []):
        found["look"].append(("print", "missing", "printed", place))
    if ours["print"].get("error"):
        found["look"].append(("print", "refused", "prints", ours["print"]["error"]))
    else:
        found["look"] += pictures(base / "word-answers" / f"{stem}.docx.pdf", base / "own-word" / f"{stem}.docx.pdf")
    again = read(base / "reopened-word" / f"{stem}.docx.json")
    if ours["save"].get("error") == "no paragraph with text":
        skipped["save"] = "the edit needs a paragraph outside tables"
    elif ours["save"].get("error"):
        found["save"].append(("save", "refused", "saves", ours["save"]["error"]))
    elif not again:
        skipped["save"] = "not reopened"
    elif again.get("error"):
        found["save"].append(("repair", "refused", "opens again", again["error"]))
    else:
        found["save"] += records(theirs, again)
    return found, skipped
