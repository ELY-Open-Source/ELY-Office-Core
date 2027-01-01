"""Check in Microsoft Excel that workbooks written by EOC open unrepaired with every feature.

cargo test -p eoc --test excel_files with EOC_EXCEL_FILES=<directory> writes the workbooks, their expected
facts and their values. Then: python bench/office/excel_files.py <directory>
"""
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOCK = HERE.parents[3] / "office.py"
TOLERANCE = 1e-12


def same(expected, actual):
    if expected[:2] == actual[:2] == "n:":
        a, b = float(expected[2:]), float(actual[2:])
        return abs(a - b) <= max(TOLERANCE, abs(a) * TOLERANCE)
    return expected == actual


def table(path):
    lines = path.read_text("utf-8").split("\n")
    return {tuple(line.split("\t")[:3]): line.split("\t", 3)[3] for line in lines if line}


def compare(directory, name):
    facts = json.loads((directory / f"{name}.json").read_text("utf-8"))
    if "error" in facts:
        return [f"error {facts['error']}"]
    found = []
    wanted = table(directory / f"{name}.values")
    for stage in ("before", "after"):
        actual = table(directory / f"{name}.{stage}.tsv")
        for place in sorted(wanted.keys() | actual.keys()):
            # Excel lists a formula that gives empty text, too.
            a, b = wanted.get(place, "-"), actual.get(place, "-")
            if not same(a, b):
                found.append(f"{stage} {' '.join(place)}: wrote {a}, Excel shows {b}")
    listed = [line for line in (directory / f"{name}.facts").read_text("utf-8").split("\n") if line]
    if listed:
        shown = [line for line in facts["content"] if not line.startswith("print\t") or line.split("\t")[1] in
                 {fact.split("\t")[1] for fact in listed if fact.startswith("print\t")}]
        found += [f"missing {line}" for line in listed if line not in shown]
        found += [f"extra   {line}" for line in shown if line not in listed]
    return found


def main():
    directory = Path(sys.argv[1]).resolve()
    names = sorted(path.stem for path in directory.glob("*.xlsx"))
    jobs = [{"path": str(directory / f"{name}.xlsx"), "out": str(directory / name), "formulas": True, "probe": True}
            for name in names]
    (directory / "jobs.json").write_text(json.dumps(jobs), encoding="utf-8")
    subprocess.run([sys.executable, str(LOCK), "excel", "900", "pwsh", "-NoProfile", "-File",
                    str(HERE / "excel_read.ps1"), "-Jobs", str(directory / "jobs.json")], check=True)
    wrong = 0
    for name in names:
        found = compare(directory, name)
        wrong += bool(found)
        print(f"{name}: {'agrees' if not found else f'{len(found)} differences'}")
        for line in found:
            print("   ", line)
    sys.exit(f"{wrong} of {len(names)} workbooks differ" if wrong else 0)


if __name__ == "__main__":
    main()
