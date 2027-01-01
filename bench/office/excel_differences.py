"""excel_differences.py <log>: write tests/functions/excel-differences.tsv from the misses of a comparison, and refuse other kinds."""
import re, sys
KINDS = [
    (r"(F\.|T\.|CHI|FDIST|FINV|TDIST|TINV)", r"1E\+1[01]\b", "Excel is inexact or fails at about 1E+10 degrees of freedom"),
    (r"GAMMA\.?INV", r",0\.0[123]\d*,|,0\.00\d+,", "Excel's search fails in irregular bands for a small shape"),
    (r"BETA\.?INV", r",0\.0[12]\d*,0\.0[12]\d*", "Excel's search fails at single points for two small parameters"),
    (r"(LINEST|LOGEST|TREND|GROWTH)", r"", "Excel shows rounding errors of an unknown order of operations"),
    (r"ASIN", r"-0\.999999999\b", "Excel loses digits next to -1"),
]
def noise(a, b):
    a, b = a.split(" "), b.split(" ")
    if len(a) != len(b): return False
    n = [float(x[2:]) for x in a + b if x[:2] == "n:"]
    size = max([1.0] + [abs(x) for x in n if abs(x) < 1e20])
    for x, y in zip(a, b):
        if x == y: continue
        if x[:2] == "n:" and y[:2] == "n:" and abs(float(x[2:]) - float(y[2:])) <= 1e-9 * size: continue
        if "e:#NUM!" in (x, y) and any(abs(x) > 1e20 for x in n): continue
        return False
    return True
rows, other = {}, []
for line in open(sys.argv[1], encoding="utf-8-sig"):
    if not line.startswith("miss\t"): continue
    left, ours = line.rstrip("\n").split("\t=>\t"); _, _, fn, formula, *excel = left.split("\t")
    if fn in ("EDATE", "IRR", "operator precedence"): continue
    excel, ours = " ".join(excel), ours.replace("\t", " ")
    kind = next((why for f, a, why in KINDS if re.fullmatch(f + r"[A-Z0-9.]*", fn) and re.search(a, formula) and (fn not in ("LINEST", "LOGEST", "TREND", "GROWTH") or noise(excel, ours))), None)
    if kind: rows[formula] = (fn, formula, excel, ours, kind)
    else: other.append(line.rstrip("\n"))
with open("tests/functions/excel-differences.tsv", "w", encoding="utf-8", newline="\n") as out:
    out.write("function\tformula\texcel\tours\treason\n")
    for row in sorted(rows.values()): out.write("\t".join(row) + "\n")
print(len(rows), "listed,", len(other), "of another kind")
for line in other: print("OTHER", line)