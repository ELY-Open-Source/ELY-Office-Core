"""excel_answers.py screen|make|ask|join|all: compare formula cases with Excel. screen and ask need Excel.

screen finds the formulas Excel refuses to accept, make writes the others as workbooks, ask lets Excel answer them, join
writes one answer file for each workbook. The Rust test crates/eoc/tests/excel_answers.rs reads those files.
"""
import json
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

from excel_book import BLOCK, column, place, write
from excel_cases import ROOT, build, dated, fixture

OUT = ROOT / "bench/out/excel"
OFFICE = ROOT.parents[1] / "office.py"


def script(name, limit, *args):
    subprocess.run([sys.executable, OFFICE, "excel", str(limit), "pwsh", "-NoProfile", "-File",
                    Path(__file__).with_name(name), *args], check=True)


def screen():
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "enter.txt").write_text("".join(case[2] + "\n" for case in build()), encoding="utf-8", newline="\n")
    script("excel_enter.ps1", 600, "-In", OUT / "enter.txt", "-Out", OUT / "refused.txt")


def refused():
    lines = (OUT / "refused.txt").read_text("utf-8").splitlines()
    return {line.split("\t", 1)[1] for line in lines}


def books():
    wrong = refused()
    cases = [case for case in build() if case[2] not in wrong]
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
    run([{"path": str(path), "out": str(path.with_suffix("")), "formulas": True} for path in sorted(OUT.glob("*-19??.xlsx"))])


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


def join():
    for name, old, placed in books():
        facts = json.loads((OUT / f"{name}.json").read_text("utf-8"))
        if "error" in facts:
            raise ValueError((name, facts["error"]))
        found = cells(OUT / f"{name}.after.tsv")
        lines = [f"book\t{name}\t{1904 if old else 1900}\t{facts['version']}.{facts['build']}"]
        lines += [f"input\tD\t{ref}\t{show(value)}" for ref, value in fixture()]
        for sheet, row, col, function, formula in placed:
            lines.append("\t".join(["case", sheet, f"{column(col)}{row}", function, formula, *answer(sheet, row, col, found)]))
        (OUT / f"{name}.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
        print(name, len(placed), facts["seconds"])


if __name__ == "__main__":
    for step in ("screen", "make", "ask", "join") if sys.argv[1] == "all" else (sys.argv[1],):
        globals()[step]()
