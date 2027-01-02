"""excel_answers.py screen|make|ask|join|freeze|all [group...]: compare formula cases with Excel. screen and ask need Excel.

screen finds the formulas Excel refuses to accept, make writes the others as workbooks, ask lets Excel answer them, join
writes one answer file for each workbook, freeze keeps one case for each behaviour in tests/excel. Named groups are
handled alone. The Rust test
crates/eoc/tests/excel_answers.rs reads both.
"""
import itertools
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

from excel_book import ACROSS, BLOCK, column, place, write
import excel_calendar
from excel_cases import NUMBER, ROOT, SMALL, dated, fixture, later
from excel_cases import build as every

OUT = ROOT / "bench/out/excel"
FROZEN = ROOT / "tests/excel"
OFFICE = ROOT.parents[1] / "office.py"


SELECTED = set(sys.argv[2:])
CURATED = {*NUMBER, *SMALL}
MOST = 1450
MOST_LATER = 200
# Each of these groups asks every function of dates and bonds.
MOST_CALENDAR = 12


def build():
    made = every()
    if SELECTED - {case[0] for case in made}:
        raise ValueError(f"unknown groups {sorted(SELECTED - {case[0] for case in made})}")
    return [case for case in made if not SELECTED or case[0] in SELECTED]


def script(name, limit, *args):
    subprocess.run([sys.executable, OFFICE, "excel", str(limit), "pwsh", "-NoProfile", "-File",
                    Path(__file__).with_name(name), *args], check=True)


def screen():
    OUT.mkdir(parents=True, exist_ok=True)
    groups = defaultdict(list)
    for case in build():
        groups[case[0]].append(case[2])
    (OUT / "enter.txt").write_text("".join(f + "\n" for g in groups.values() for f in g), encoding="utf-8", newline="\n")
    script("excel_enter.ps1", 1100, "-In", OUT / "enter.txt", "-Out", OUT / "refused.txt")
    wrong = refused(OUT / "refused.txt")
    for group, formulas in groups.items():
        (OUT / f"{group}.refused.txt").write_text("".join(f"-\t{f}\n" for f in formulas if f in wrong), encoding="utf-8", newline="\n")


def refused(path):
    return {line.split("\t", 1)[1] for line in path.read_text("utf-8").splitlines()}


def books():
    made = build()
    wrong = set().union(*(refused(OUT / f"{group}.refused.txt") for group in {case[0] for case in made}))
    cases = [case for case in made if case[2] not in wrong]
    groups = defaultdict(list)
    for case in cases:
        groups[case[0], False].append(case)
    for case in dated(cases):
        groups[case[0], True].append(case)
    for (group, old), part in groups.items():
        yield f"{group}-{1904 if old else 1900}", old, list(place(part))


def make():
    for name, old, placed in books():
        write(OUT / f"{name}.xlsx", placed, old)
        print(name, len(placed), flush=True)


def run(jobs, name="jobs", limit=1100):
    path = OUT / f"{name}.json"
    path.write_text(json.dumps(jobs), encoding="utf-8")
    script("excel_read.ps1", limit, "-Jobs", path)


def ask():
    paths = sorted(OUT / f"{name}.xlsx" for name, _, _ in books())
    run([{"path": str(path), "out": str(path.with_suffix("")), "formulas": True} for path in paths])


def cells(path):
    found = defaultdict(dict)
    with path.open(encoding="utf-8", newline="\n") as src:
        for line in src:
            sheet, row, col, value = line.rstrip("\n").split("\t", 3)
            found[sheet][int(row), int(col)] = value
    return found


def show(value):
    if isinstance(value, bool):
        return "b:TRUE" if value else "b:FALSE"
    if isinstance(value, (int, float)):
        return f"n:{value!r}"
    if value.startswith("#"):
        return "e:" + value
    return ("f:=" + '""' if value == "" else "f:" + value) if value == "" or value.startswith('="') else "t:" + value


def answer(sheet, row, col, found):
    if sheet == "S":
        return [found[sheet].get((row, col), "-")]
    block = {(r, c): found[sheet][row + r, col + c] for r in range(BLOCK) for c in range(BLOCK)
             if (row + r, col + c) in found[sheet]}
    rows, columns = (max(place[i] for place in block) + 1 for i in (0, 1))
    return [f"{rows}x{columns}"] + [block.get((r, c), "-") for r in range(rows) for c in range(columns)]


def entries(name, placed):
    """Each case as sheet, function, formula and answer, in the order that gives the cell of a case again."""
    found = cells(OUT / f"{name}.after.tsv")
    return [(sheet, function, formula, answer(sheet, row, col, found)) for sheet, row, col, function, formula in placed]


def text(name, old, cases):
    """book, input and function lines, then one line for each case: sheet, formula, answer."""
    facts = json.loads((OUT / f"{name}.json").read_text("utf-8"))
    if "error" in facts:
        raise ValueError((name, facts["error"]))
    lines = [f"book\t{name}\t{1904 if old else 1900}\t{facts['version']}.{facts['build']}"]
    lines += [f"input\t{ref}\t{show(value)}" for ref, value in fixture()]
    last = None
    for sheet, function, formula, values in cases:
        if function != last:
            lines.append(f"function\t{function}")
            last = function
        lines.append("\t".join([sheet, formula, *values]))
    return "\n".join(lines) + "\n"


def join():
    for name, old, placed in books():
        (OUT / f"{name}.tsv").write_text(text(name, old, entries(name, placed)), encoding="utf-8", newline="\n")
        print(name, len(placed))


def split(call):
    """The arguments of a call, or the whole formula."""
    match = re.fullmatch(r"=[A-Z][A-Z0-9.]*\((.*)\)", call)
    parts, depth, quoted, last = [], 0, False, 0
    for i, char in enumerate(match[1] if match else ""):
        quoted ^= char == '"'
        if not quoted:
            depth += (char in "({") - (char in ")}")
            if depth < 0:
                return [call]
            if char == "," and not depth:
                parts.append(match[1][last:i])
                last = i + 1
    return [*parts, match[1][last:]] if match else [call]


def behaviours(case):
    """What a case tests: every pair of its arguments with the kind of answer.

    Random numbers count only by sign, fraction and size, answers by type and shape."""
    sheet, function, formula, values = case

    def number(match):
        if match[0] in CURATED:
            return match[0]
        value = float(match[0])
        return ("-" if value < 0 else "+") + ("i" if value == int(value) else "f") + str(len(str(int(abs(value)))) > 3)
    outside = "".join(part if part.startswith('"') else re.sub(r"(?<![A-Z!:\d.])-?\d+(?:\.\d+)?(?:E[+-]?\d+)?", number, part)
                      for part in re.split(r'("(?:[^"]|"")*")', formula))
    kinds = tuple(value if value[:2] in ("e:", "b:") or "x" in value[:3] else value[:2] for value in values)
    args = list(enumerate(split(outside)))
    pairs = itertools.combinations(args, 2) if len(args) > 2 else [tuple(args)]
    return [(function, len(args), pair, kinds) for pair in pairs]


def freeze():
    FROZEN.mkdir(parents=True, exist_ok=True)
    seen, kept, total = set(), 0, 0
    limits = {make.__name__: MOST_LATER for make in later()} | {make.__name__: MOST_CALENDAR for make in excel_calendar.GROUPS}
    for name, old, placed in books():
        asked = [line.split("\t", 2)[1] for line in (OUT / f"{name}.tsv").read_text("utf-8").splitlines() if line[:2] in ("S\t", "A\t")]
        if asked != [case[4] for case in placed]:
            raise ValueError(f"{name}: the cases have changed since Excel answered them, ask again")
        cases = []
        found = cells(OUT / f"{name}.after.tsv")
        # A result beside the last column may have spilled there, and has no room in the frozen workbook.
        edge = {formula for sheet, row, col, _, formula in placed
                if sheet == "S" and col == ACROSS["S"] and (row, col + 1) in found["S"]}
        # The same for a block at the right or lower edge.
        blocks = {(row, col) for sheet, row, col, _, _ in placed if sheet == "A"}
        for sheet, row, col, _, formula in placed:
            beyond = [(row + BLOCK, col), (row, col + BLOCK)]
            if sheet == "A" and any(at not in blocks and at in found["A"] for at in beyond):
                edge.add(formula)
        for case in entries(name, placed):
            total += 1
            if case[2] in edge:
                continue
            # These answers depend on the place of the cell, which is another one in the frozen workbook.
            if re.search(r"\b(ROW|COLUMN)(\(\)|,vf\(\))", case[2]) or "e:#SPILL!" in case[3]:
                continue
            new = {(key, old) for key in behaviours(case)} - seen
            if new:
                seen |= new
                cases.append(case)
        groups = defaultdict(list)
        for case in cases:
            groups[case[1]].append(case)
        # Large families are thinned evenly. The generator still makes them in full.
        cases = [group[i * len(group) // count] for function, group in groups.items()
                 for count in [len(group) if function == "TEXT" else min(len(group), limits.get(name.rsplit("-", 1)[0], MOST))] for i in range(count)]
        kept += len(cases)
        (FROZEN / f"{name}.tsv").write_text(text(name, old, cases), encoding="utf-8", newline="\n")
    size = sum(path.stat().st_size for path in FROZEN.glob("*.tsv"))
    print(f"{kept} of {total} cases, {size} bytes")


if __name__ == "__main__":
    for step in ("screen", "make", "ask", "join", "freeze") if sys.argv[1] == "all" else (sys.argv[1],):
        globals()[step]()
