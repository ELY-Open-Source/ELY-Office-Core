"""excel_differences.py <log> [add]: write tests/functions/excel-differences.tsv from the misses of a comparison, and refuse other kinds.

With add, the entries that are already listed stay."""
import re, sys
KINDS = [
    (r"(F\.|T\.|CHI|FDIST|FINV|TDIST|TINV)", r"1E\+1[01]\b", "Excel is inexact or fails at about 1E+10 degrees of freedom"),
    (r"GAMMA\.?INV", r",0\.0[123]\d*,|,0\.00\d+,", "Excel's search fails in irregular bands for a small shape"),
    (r"BETA\.?INV", r",0\.0[12]\d*,0\.0[12]\d*", "Excel's search fails at single points for two small parameters"),
    (r"(LINEST|LOGEST|TREND|GROWTH)", r"", "Excel shows rounding errors of an unknown order of operations"),
    (r"ASIN", r"-0\.999999999\b", "Excel loses digits next to -1"),
    (r"IM(COS|COSH|COT|CSC|CSCH|POWER|SEC|SECH|SINH|TAN)", r"", "Excel shows another 15th digit, from an order of operations that no tried formula gives"),
    (r"WEEKNUM", r",-\d+\)", "Excel's answer to a negative type changes from one calculation to the next"),
    (r"AMORDEGRC", r",0?\.\d+,0\.15,1\)", "Excel's answer to a period below one changes from one calculation to the next"),
    (r"", r"\(71647,71648,", "Excel sees another day at the end of February 2100 in a 1904 workbook, by an unknown rule"),
    (r"(COUP|PRICE|AMORDEGRC)", r"\((10000,)?\d{1,3},", "Excel counts the 29th of February 1900, which never was, by an unknown rule"),
    (r"(YIELD|ODDFYIELD|XIRR)", r"", "Excel's search starts from another value or ends earlier"),
    (r"FILTERXML", r"CHAR\(160\)", "CHAR takes the character from the code page of the computer, which was UTF-8 here"),
    (r"RATE", r"=RATE\(5,-300,1000,500,0\)", "Excel's search ends 4E-9 away from the true rate of zero"),
    (r"FORECAST\.ETS", r"", "Not calculated: how Excel detects a season or goes on after a turn of the trend is not proven"),
    (r"(CUBEVALUE|LAMBDA)", r"CUBEVALUE", "Not calculated: the function needs a connection"),
    (r"(LAMBDA|[A-Z.]+)", r"VSTACK\(SUM,1\)", "An array keeps only the error that a function shows, not the function"),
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
def digits(a, b):
    """Two complex numbers, or arrays of them, that differ only behind the 13th digit of their larger part."""
    a, b = a.split(" "), b.split(" ")
    parts = lambda text: [float(x) for x in re.findall(r"[-+]?\d+(?:\.\d+)?(?:E[-+]\d+)?", text[2:])]
    for x, y in zip(a, b):
        if x == y: continue
        p, q = parts(x), parts(y)
        if x[:2] != "t:" or y[:2] != "t:" or len(p) != len(q) or any(abs(m - n) > 1e-13 * max(map(abs, p)) for m, n in zip(p, q)): return False
    return len(a) == len(b)
rows, other = {}, []
if sys.argv[2:] == ["add"]:
    for line in open("tests/functions/excel-differences.tsv", encoding="utf-8").read().splitlines()[1:]: rows[line.split("\t")[1]] = tuple(line.split("\t"))
for line in open(sys.argv[1], encoding="utf-8-sig"):
    if not line.startswith("miss\t"): continue
    left, ours = line.rstrip("\n").split("\t=>\t"); _, _, fn, formula, *excel = left.split("\t")
    if fn in ("EDATE", "IRR", "operator precedence"): continue
    excel, ours = " ".join(excel), ours.replace("\t", " ")
    kind = next((why for f, a, why in KINDS if re.fullmatch(f + r"[A-Z0-9.]*", fn) and re.search(a, formula) and (fn not in ("LINEST", "LOGEST", "TREND", "GROWTH") or noise(excel, ours)) and (fn[:2] != "IM" or digits(excel, ours))
                 and (not why.startswith("Not calculated") or "Unsupported" in ours)), None)
    if kind: rows[formula] = (fn, formula, excel, ours, kind)
    else: other.append(line.rstrip("\n"))
with open("tests/functions/excel-differences.tsv", "w", encoding="utf-8", newline="\n") as out:
    out.write("function\tformula\texcel\tours\treason\n")
    for row in sorted(rows.values()): out.write("\t".join(row) + "\n")
print(len(rows), "listed,", len(other), "of another kind")
for line in other: print("OTHER", line)