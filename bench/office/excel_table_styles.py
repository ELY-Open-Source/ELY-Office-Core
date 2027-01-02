"""excel_table_styles.py ask|draw|pack|freeze|all: built-in table styles of Excel as data for eoc-model. ask and draw need Excel.

ask lists the definition of every style, draw lists the resolved look of each cell in 19 styled tables and 14 pivot tables, pack writes the
definitions to styles.tsv and pivot_styles.tsv in crates/eoc-model/src/table, freeze keeps the drawn tables in tests/excel/look.
"""
import subprocess
import sys
from pathlib import Path

import excel_freeze

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "bench/out/excel-tables"
OFFICE = ROOT.parents[1] / "office.py"
LINES = {("1", "2"): "thin", ("1", "-4138"): "medium", ("1", "4"): "thick", ("-4119", "4"): "double"}


def script(name, *args):
    OUT.mkdir(parents=True, exist_ok=True)
    subprocess.run([sys.executable, OFFICE, "excel", "900", "pwsh", "-NoProfile", "-File", Path(__file__).with_name(name), *args], check=True)


def ask():
    script("excel_table_styles.ps1", "-Out", OUT / "styles.tsv")


def draw():
    script("excel_table_draw.ps1", "-Folder", OUT)
    script("excel_pivot_looks.ps1", "-Out", OUT)


def tone(theme, tint):
    # Excel counts theme colors from one, cells count them from zero.
    return "-" if theme == "-" else f"{int(theme) - 1}:{float(tint):.16g}"


def cleared(name, element):
    """Headings and grand totals of these styles take the upright lines of the whole table away, which Excel lists like no line."""
    return name in {f"PivotStyleMedium{number}" for number in range(15, 22)} and element in ("1", "2")


def pack():
    pack_styles("TableStyle", "styles.tsv")
    pack_styles("PivotStyle", "pivot_styles.tsv")


def pack_styles(family, target):
    rows = ["# name, element, bold, font, fill, then the lines left, top, bottom, right, between columns, between rows"]
    for line in (OUT / "styles.tsv").read_text("utf-8").splitlines()[1:]:
        name, element, _, font, fill, *edges = line.split("\t")
        if not name.startswith(family):
            continue
        bold, _, *color = font.removeprefix("font=").split(" ")
        pattern, *paint = fill.removeprefix("fill=").split(" ")
        drawn = dict(edge.removeprefix("edge").split("=", 1) for edge in edges)
        lines = []
        for key in ("7", "8", "9", "10", "11", "12"):
            kind, weight, *ink = drawn.get(key, "- - - - -").split(" ")
            none = "none" if key in ("7", "10", "11") and cleared(name, element) else "-"
            lines.append(none if kind == "-" else f"{LINES[kind, weight]}:{tone(*ink[:2])}")
        rows.append("\t".join([name, element, str(int(bold == "True")), tone(*color[:2]), "-" if pattern == "-" else tone(*paint[:2]), *lines]))
    (ROOT / "crates/eoc-model/src/table" / target).write_text("\n".join(rows) + "\n", encoding="utf-8", newline="\n")


def freeze():
    excel_freeze.freeze(OUT / "tables.xlsx")
    excel_freeze.freeze(OUT / "tables.tsv")
    excel_freeze.freeze(OUT / "pivot_looks.xlsx")
    # Cells without any look are left out.
    plain = "\t-\t0\t000000\t-\t-\t-\t-"
    lines = (OUT / "pivot_looks.tsv").read_text("utf-8").splitlines()
    kept = [line for line in lines if not line.endswith(plain)]
    (excel_freeze.KEPT / "pivot_looks.tsv").write_text("\n".join(kept) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    steps = {"ask": [ask], "draw": [draw], "pack": [pack], "freeze": [freeze], "all": [ask, draw, pack, freeze]}
    for step in steps[sys.argv[1]]:
        step()
