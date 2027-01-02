"""Generate formula cases for every function in specs/functions.tsv.

A case is one formula with arguments that no other case of the same date system repeats.
Formulas are written the way a user types them. excel_book.py adds the storage prefixes.
"""
import csv
import importlib
import itertools
import random
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXCLUDED = {
    "NOW": "clock", "TODAY": "clock", "RAND": "random stream",
    "CUBEVALUE": "needs a server", "DDE": "needs another program",
    "_TRO_ALL": "stored form of an operator", "_TRO_LEADING": "stored form of an operator",
    "_TRO_TRAILING": "stored form of an operator", "TRANSLATE": "needs a server", "WEBSERVICE": "needs a server",
}
MODULES = ("excel_numeric", "excel_money", "excel_engineering", "excel_arrays", "excel_words", "excel_places", "excel_values", "excel_forecasts", "excel_web",
           "excel_calendar")
ERRORS = ("#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A")

# Input sheet D, by column from row 1. None leaves the cell empty.
COLUMNS = {
    "A": [3, -1.5, 0, 7, 7, 12.25, 0.1, -4],
    "B": [5, "5", "abc", True, None, "", "2.50", 1],
    "C": [1, "#N/A", 2, "#DIV/0!", "x", False, None, 9],
    "D": ["apple", "Apple pie", "banana", "ap?le", "a*b", "", None, "APPLE"],
    "E": [1, 2, 3, 5, 5, 8, 13, 21],
    "F": [21, 13, 8, 5, 5, 3, 2, 1],
    "G": [44197, 44228, 44256.5, 43831, 60, 59, 61, 45292],
    "H": [True, False, True, False, True, True, False, False],
    "I": [None] * 8,
    "J": ["alpha", "beta", "delta", "gamma", "omega", "pi", "rho", "sigma"],
    "K": [-1000, 200, 300, 400, 500, 0, -50, 100],
    "L": ["1", "2", "03", "-4", "1e2", "12%", "$5", "1,234"],
    "M": [1e307, 1e-307, 123456789012345, 0.30000000000000004, -0.5, 2.5, 1.005, 1e15],
    "N": ["2021-01-01", "1/2/2021", "Jan 5, 2021", "12:30", "6:00 PM", "2/29/1900", "31/12/2020", "1-Mar-21"],
    "P": [1, 2, 4, 0.5, 1, None, "k", 3],
    "Q": [2, -1, 1, 3, 2, None, 5, True],
    "R": [5, 0, 3, 1, 3, None, "", "4"],
}
DATABASE = [
    ["Name", "Dept", "Age", "Pay", "Start"],
    ["Ann", "East", 31, 1200.5, 44197],
    ["Bob", "West", 45, 900, 43831],
    ["Cid", "East", None, 1500, 44228],
    ["Dee", "north", 28, "n/a", 45292],
    ["Ann", "West", 52, 2100.25, 44000],
    ["Eve", "", 39, 0, 44197],
    ["annie", "East", 45, -300, None],
]
CRITERIA = [
    ["Name", "Dept", "Age", "Age", "Pay", "Rule"],
    ["Ann", "East", ">30", "<50", ">1000", None],
    ["=\"=Ann\"", "West", "", None, "<=0", None],
    ["A*", "<>East", 45, None, None, None],
    [None, None, None, None, None, None],
    ["?ob", "=", "<>", ">=45", "n/a", True],
]


def fixture():
    for column, values in COLUMNS.items():
        for row, value in enumerate(values, 1):
            if value is not None:
                yield f"{column}{row}", value
    for top, block in ((20, DATABASE), (30, CRITERIA)):
        for row, line in enumerate(block, top):
            for column, value in zip("ABCDEF", line):
                if value is not None:
                    yield f"{column}{row}", value


ODD = ['"abc"', '""', "TRUE", "FALSE", '"3"', '" 4 "', "D!B2", "D!B3", "D!B4", "D!B5", "D!B6", "D!C2", "#N/A",
       "1/0", "", "D!I1"]
SPREAD = ["{1,2;3,4}", "D!A1:A3", "D!B1:B6", "{1,\"2\",TRUE,#N/A}", "D!P1:R2"]
NUMBER = ["0", "1", "-1", "2", "2.5", "-2.5", "3", "10", "0.1", "-0.5", "D!A1", "D!A2", "1E+15", "1E-10", "100.25"]
SMALL = ["1", "2", "3", "0", "-1", "1.9", "4"]
RANGES = ["D!A1:A8", "D!B1:B8", "D!C1:C8", "D!E1:E8", "D!F1:F8", "D!H1:H8", "D!I1:I8", "D!L1:L8", "D!P1:R5",
          "D!K1:K8", "D!A2", "D!B2", "D!B4", "D!D1:D8", "D!M1:M8", "D!G1:G8", "D!C5:C8", "D!A:A", "D!1:1"]
LITERALS = ["1", "2.5", "-3", '"5"', '"x"', '""', "TRUE", "FALSE", "", "#N/A", "1/0", "{1,2,3}", "{1,\"2\",TRUE}",
            "{4;-5.5;0}", "\"1/2/2021\"", "\"12%\"", "D!A1:A3*2", "(D!A1:A2,D!E1:E3)", "1E+300", "{1,#REF!}"]
CRITERION = ["1", "5", '"5"', '">1"', '"<=5"', '"<>7"', '"="', '"<>"', '""', '"a*"', '"?pple"', '"a~*b"', '"ap~?le"',
             '"*"', '"<>*"', '"=*e*"', "TRUE", '"TRUE"', '"=FALSE"', '">b"', '"<=banana"', '"abc"', '"=abc"', '"ABC"',
             '"#N/A"', "#N/A", '"=#DIV/0!"', "D!B5", "D!B6", "D!A1", '">"&D!A1', '"=1E0"', '">1E1"', '"1/1/2021"',
             '">=1/1/2021"', '"50%"', '"$5"', '">-2"', '"<0"', '"> 1"', '"=5.0"', '"<>apple"', '"~~"', '"??*"',
             "{1,5}", '{">1";"<1"}', "D!B1:B3", '">=TRUE"', '"<>TRUE"', '"=="', '"<"', '">"', '"1,234"', '"-4"', "1/0",
             "", "2.5", '"2.5"', '"=2.50"', '"12%"', '"*a"', '"a"', '"ap"']


class Cases:
    def __init__(self, seed=20625):
        self.random = random.Random(seed)
        self.seen = {}
        self.group = ""

    def add(self, function, formula, span=None):
        if formula in self.seen:
            return False
        if span is None:
            wide = re.search(r"[{:#]", re.sub(r'"[^"]*"|#(N/A|REF!|DIV/0!)', "", formula)) is not None
            span = (8, 8) if wide else (1, 1)
        self.seen[formula] = (self.group, function, span)
        return True

    def call(self, function, args, span=None):
        while args and args[-1] is None:
            args = args[:-1]
        return self.add(function, f"={function}({','.join(args)})", span)

    def product(self, function, pools, limit, counts=None, span=None):
        """Every combination when they fit. Otherwise change one argument at a time, then sample."""
        counts = counts or [len(pools)]
        for count in counts:
            use = pools[:count]
            room = limit // len(counts)
            whole = [good + odd for good, odd in use]
            total = 1
            for pool in whole:
                total *= len(pool)
            if total <= room:
                for args in itertools.product(*whole):
                    self.call(function, list(args), span)
                continue
            done = 0
            for i, pool in enumerate(whole):
                for value in pool:
                    args = [good[0] for good, _ in use]
                    args[i] = value
                    done += self.call(function, args, span)
            for _ in range(room * 20):
                if done >= room:
                    break
                args = [self.random.choice(odd if odd and self.random.random() < 0.18 else good) for good, odd in use]
                done += self.call(function, args, span)

    def real(self, low=-1000, high=1000):
        digits = self.random.choice([0, 1, 2, 4, 9])
        return repr(round(self.random.uniform(low, high), digits)).removesuffix(".0")

    def reals(self, count, low=-1000, high=1000):
        return [self.real(low, high) for _ in range(count)]


def array(rows):
    return "{" + ";".join(",".join(row) for row in rows) + "}"


def operators(c):
    values = NUMBER + ["1E+308", "1E-300", "-3", '"3"', '"abc"', '""', "TRUE", "FALSE", "D!B2", "D!B3", "D!B4", "D!B5",
                       "D!B6", "D!C2", "#REF!", "123456789012345", "0.30000000000000004", '"ABC"', '"1/2/2021"',
                       '"12:30"', '"$1,234.5"', '"(5)"', '"5%"', '" 7"', '"1e3"', '"1 1/2"', '"-2-"', "{1,2;3,4}",
                       "D!A1:A3", "{1;2}", "{10,20,30}", '"é"', '"z"', '"Z"', '"a-b"', '"ab"', '"_"', '"1"', '"~"']
    for sign in ("+", "-", "*", "/", "^", "&", "=", "<>", "<", "<=", ">", ">="):
        for left, right in itertools.product(values, values):
            c.add("operator " + sign, f"={left}{sign}{right}")
    for value in values:
        for text in (f"=-{value}", f"=--{value}", f"=+{value}", f"={value}%", f"=-{value}%", f"=-{value}^2",
                     f"=({value})%%"):
            c.add("operator unary", text)
    for left, right in itertools.product(["D!A1:B3", "D!B2:C5", "D!E1", "D!A:A", "D!2:3"], repeat=2):
        for text in (f"=SUM({left} {right})", f"=COUNTA({left}:{right})", f"=ROWS({left}:{right})",
                     f"=COUNTA(({left},{right}))", f"={left} {right}"):
            c.add("operator reference", text)
    signs = ["+", "-", "*", "/", "^", "&", "=", "<"]
    for _ in range(2500):
        parts = [c.random.choice(NUMBER[:12] + c.reals(4, -20, 20)) for _ in range(4)]
        text = parts[0] + "".join(c.random.choice(signs) + part for part in parts[1:])
        c.add("operator precedence", "=" + text)
    for _ in range(3000):
        a, b = c.real(-1e6, 1e6), c.real(-10, 10)
        scale = c.random.choice(["", "/3", "*0.1", "*1E-9", "-0.1", "^2"])
        c.add("operator arithmetic", f"=({a}{c.random.choice('+-*/')}{b}){scale}")
    for a in ("0.1", "0.2", "0.3", "0.7", "1.1", "2.2", "4.35", "1E+15", "1E+16", "123456789012345678"):
        for b in ("0.1", "0.2", "0.3", "0.6", "1", "1.1", "3.3", "100"):
            for text in (f"={a}+{b}-{a}-{b}", f"=({a}+{b}-{a}-{b})", f"={a}-{b}={a}-{b}+0", f"=({a}*3-{a}-{a}-{a})",
                         f"={a}*3-{a}-{a}-{a}", f"=({a}+{b})={b}+{a}", f"={a}+{b}-({a}+{b})"):
                c.add("operator cancellation", text)
    numerals = ["1,234", "1,23", "12,34,567", "1.5e3", "1E", ".5", "5.", "-.5", "+5", "--5", "(1.5)", "(-1)", "$ 5",
                "-$5", "$-5", "5$", "5 %", "%5", "1/2", "0 1/2", "3 4/8", "1:30", "25:00", "1:30:45", "1:30:45.5",
                "13:00 PM", "1 PM", "1:5", "12/31/1899", "1/0/1900", "1/1/1900", "2/28/1900", "3/1/1900", "2/29/2020",
                "2/30/2020", "2020/2/3", "2020-02-03", "3-Feb-2020", "3 Feb 2020", "Feb 3, 2020", "February 3, 2020",
                "Feb 2020", "Feb-20", "3-Feb", "2/3", "2/3/20", "2/3/29", "2/3/30", "2/3/99", "1/1/10000",
                "12/31/9999", "2020-02-03 12:00", "2/3/2020 6:00 AM", "TRUE", "1e400", "1e-400", "0x10", "1_000",
                "１２", "1\u00a0000", "\u00a05", "5\u00a0", "1 000", "€5", "£5", "¥5", "1.2.3", "Jan", "Jan 5",
                "2020.02.03", "2020-2-3T10:00", "10:00:00 am", "0:0:0", "24:00", "9999:59", "1,2345", "1,234.5",
                ",5", "1,,000", "1e+3", "1e-3", "1.5E+03", "-1e3", "- 5", "+ 5", "5-", "((5))", "$(5)", "($5)", "50%%",
                "-5%", "$5%", "1/2/3/4", "0/1/2020", "13/1/2020", "1/32/2020", "Thursday", "5 PM", "0 PM", "12 AM"]
    for text in numerals:
        for form in ('="{}"+0', '=-"{}"', '="{}"*1', '=ROUND("{}",6)', '=IF("{}",1,2)', '="{}"=0', '=SUM("{}",1)'):
            c.add("operator text to number", form.format(text))


def math(c):
    simple = NUMBER + ODD + SPREAD
    c.product("LOG10", [(c.reals(400, 0, 1e6) + NUMBER, ODD + SPREAD + ["1E+308", "1E-307", "1000", "1E+10"])], 600)
    whole = c.reals(400) + ["1.005", "2.675", "0.5", "1.5", "-1.5", "1234.5678", "-0.05", "1E+15", "0.285", "1.115",
                            "5.015", "4.35", "1.45", "123456789.987654321", "0.000123456", "9.995", "1E-10", "99.995"]
    c.product("ROUND", [(whole + NUMBER, ODD + SPREAD), (["2", "0", "1", "-1", "-2", "3", "5", "-3", "10", "1.9", "15",
              "-1.9", "20", "-20", "309", "-309"], ODD + SPREAD)], 3500)
    c.product("MOD", [(c.reals(300) + NUMBER, ODD + SPREAD + ["1E+16", "1E+20"]),
                      (c.reals(100, -20, 20) + ["2", "3", "-3", "0.1", "1", "7", "0.3", "-0.25"], ODD + SPREAD + ["0"])],
              3000)
    c.add("PI", "=PI()")
    for scale in c.reals(40, -10, 10):
        c.add("PI", f"=PI()*{scale}")
    for name in ("SUM", "PRODUCT", "SUMSQ"):
        variadic(c, name, 1300)
    for function in range(-1, 13):
        for area in RANGES[:-2] + ["D!A1:A3*2", "{1,2}", "D!I1", "(D!A1:A3,D!E1:E3)", "#N/A"]:
            c.call("SUBTOTAL", [str(function), area], (1, 1))
    codes = [str(i) for i in range(1, 12)] + [str(i) for i in range(101, 112)]
    c.product("SUBTOTAL", [(codes, ["0", "12", "100", "112", '"9"', "9.9", "TRUE", "#N/A", '"x"', "{1,9}"]),
                           (RANGES[:-2], ["1", "", "#N/A"]), (RANGES[:-2], ["2", "D!I1"])], 1200, [2, 3], (8, 8))
    functions = [str(i) for i in range(1, 14)]
    options = [str(i) for i in range(8)]
    c.product("AGGREGATE", [(functions, ["0", "20", '"4"', "4.7", "#N/A"]), (options, ["8", "-1", "", '"6"', "5.5"]),
                            (RANGES[:-2], ["#N/A"]), (RANGES[:-2], [])], 1500, [3, 4], (1, 1))
    c.product("AGGREGATE", [([str(i) for i in range(14, 20)], []), (options, ["9"]),
                            (RANGES[:-2] + ["D!A1:A8/D!H1:H8", "{3,1,2}", "D!A1:A8*(D!A1:A8>0)"], ["#N/A", "5"]),
                            (["1", "2", "3", "0.5", "0.25", "0", "4"], ["-1", '"1"', '"x"', "9", "TRUE", "1.5", ""])],
              1300, None, (1, 1))
    pairs = [("D!A1:A8", "D!E1:E8"), ("D!A1:A8", "D!B1:B8"), ("D!C1:C8", "D!E1:E8"), ("D!A1:A8", "D!E1:E7"),
             ("D!P1:R3", "D!P1:R3"), ("D!A1:A3", "{1;2;3}"), ("D!A1:A3", "{1,2,3}"), ("D!L1:L8", "D!E1:E8")]
    changes = ["{}", "--{}", "({}>1)", "({}>1)*1", "{}^2", "({}<>\"\")", "-{}", "{}*2", "{}/3", "({}=5)", "N/A", "{}&\"\""]
    for (a, b), x, y in itertools.product(pairs, changes, changes):
        if "N/A" not in (x, y):
            c.call("SUMPRODUCT", [x.format(a), y.format(b)], (1, 1))
    variadic(c, "SUMPRODUCT", 500)


def variadic(c, name, limit):
    for value in RANGES + LITERALS + ODD:
        c.call(name, [value], (1, 1))
    for _ in range(limit):
        count = c.random.choice([1, 2, 2, 3, 3, 4])
        pool = [RANGES, RANGES[:8], LITERALS, c.reals(6)]
        c.call(name, [c.random.choice(c.random.choice(pool)) for _ in range(count)], (1, 1))
    for _ in range(limit // 4):
        size = c.random.randint(2, 7)
        c.call(name, [array([c.reals(size, -50, 50)])], (1, 1))


def statistics(c):
    for name in ("AVERAGE", "COUNT", "COUNTA", "MAX", "MIN", "MEDIAN", "STDEV", "STDEV.S"):
        variadic(c, name, 1000)
    areas = ["D!A1:A8", "D!B1:B8", "D!C1:C8", "D!D1:D8", "D!E1:E8", "D!H1:H8", "D!I1:I8", "D!L1:L8", "D!M1:M8",
             "D!G1:G8", "D!P1:R3", "D!A:A", "D!B2", "D!N1:N8"]
    for name in ("COUNTIF",):
        for area, rule in itertools.product(areas, CRITERION):
            c.call(name, [area, rule])
        for area in areas:
            for sign in ("", "=", "<>", ">", ">=", "<", "<="):
                for value in ("3", "7.0", "-1.5", "0", "apple", "Apple*", "TRUE", "#N/A", "5", "abc", "1/2/2021", "03"):
                    c.call(name, [area, f'"{sign}{value}"'])
    for name in ("SUMIF", "AVERAGEIF"):
        c.product(name, [(areas, ["#N/A"]), (CRITERION, []),
                         (["D!E1:E8", "D!A1:A8", "D!C1:C8", "D!E1", "D!B1:B8", "D!P1:R3", "D!E1:F2"], [""])], 2600, [2, 3])
    for name in ("COUNTIFS",):
        c.product(name, [(areas, ["D!A1:A3"]), (CRITERION, []), (areas, ["D!A1:A7"]), (CRITERION, [])], 2200, [2, 4])
    eight = [a for a in areas if a not in ("D!P1:R3", "D!A:A", "D!B2")]
    for name in ("SUMIFS", "AVERAGEIFS", "MAXIFS", "MINIFS"):
        c.product(name, [(["D!E1:E8", "D!A1:A8", "D!B1:B8", "D!C1:C8", "D!M1:M8"], ["D!A1:A3", "#N/A"]),
                         (eight, ["D!A1:A7"]), (CRITERION, []), (eight, []), (CRITERION, [])], 1500, [3, 5])
    c.product("LARGE", [(RANGES[:-2] + ["{3,1,2}", "{5,5,4;1,2,3}"], LITERALS[:8]),
                        (SMALL + ["5", "8", "2.1", "0.5"], ODD + SPREAD)], 1200)
    c.product("PERMUT", [(["5", "10", "7", "100", "3.9", "0", "1", "170", "1000"], ODD + SPREAD),
                         (["2", "3", "0", "1", "5", "2.9", "100", "-1"], ODD + SPREAD)], 1000)


def logic(c):
    for name in ("AND", "OR"):
        variadic(c, name, 900)
    tests = NUMBER + ODD + SPREAD + ['"TRUE"', '"false"', '"yes"', '"1"', "D!A1>2", "D!A1:A3>1", "D!H1:H8", "NOT(TRUE)"]
    for test in tests + [f"{a}>{b}" for a, b in zip(c.reals(80), c.reals(80))]:
        c.call("NOT", [test])
    results = ["1", '"x"', "D!A1", "D!B5", "", "#N/A", "1/0", "{10,20}", "D!A1:A3", "TRUE", '""', "D!E1:E8"]
    c.product("IF", [(tests, []), (results, []), (results, [])], 3200, [2, 3])
    values = tests + results + ["#REF!", "#NAME?", "#NUM!", "#NULL!", "#VALUE!", "D!C1:C8", "VLOOKUP(9,D!E1:F8,2,FALSE)",
                                "D!A1:A3/D!A1:A3", "MATCH(\"q\",D!D1:D8,0)", "{1,#N/A;#DIV/0!,4}", "D!C4"]
    for name in ("IFERROR", "IFNA"):
        c.product(name, [(values, []), (results + ['"none"', "0", "D!C2", "{1;2}"], [])], 1300)
    c.product("IFS", [(tests, []), (results, []), (["TRUE", "D!A1>2", "FALSE", "D!H1:H3"], ODD), (results, [])],
              1500, [2, 4])
    keys = ["1", "2", '"a"', '"A"', "TRUE", "D!A1", "D!B5", '""', "3", '"3"', "0", "#N/A", "{1,2,3}", "D!E1:E4", "2.5"]
    c.product("SWITCH", [(keys, []), (keys, []), (results, []), (results + keys, []), (results, []), (results, [])],
              2000, [3, 4, 5, 6])
    bodies = ["vx", "vx+1", "vx*2", "vx&\"!\"", "SUM(vx)", "IF(vx>1,vx,0)", "vx+vx", "ROWS(vx)", "-vx", "COUNT(vx)",
              "IFERROR(vx,9)", "vx^2-vx", "vx=\"\"", "ISBLANK(vx)", "INDEX(vx,1)", "ISREF(vx)"]
    values = NUMBER[:10] + ODD[:-2] + SPREAD + ["D!A1:A8", "SUM(D!E1:E8)"]
    c.product("LET", [(["vx"], []), (values, []), (bodies, [])], 700)
    c.product("LET", [(["vx"], []), (values, []), (["vy"], []), (["vx+1", "5", "vx*vx", "D!A1:A3", "vx&\"b\""], []),
                      (["vx+vy", "vx*vy", "vy", "IF(vx>vy,vx,vy)", "SUM(vx,vy)", "vx&vy", "vy/vx"], [])], 900)
    for body, value in itertools.product(bodies, values):
        if value:
            c.add("LAMBDA", f"=LAMBDA(vx,{body})({value})")
    for a, b in itertools.product(values[:24], repeat=2):
        if a and b:
            c.add("LAMBDA", f"=LAMBDA(vx,vy,vx*vy+1)({a},{b})")
    for text in ("=LAMBDA(vx,vx)", "=LAMBDA(vx,vx+1)(1,2)", "=LAMBDA(5)()", "=LAMBDA(vx,LAMBDA(vy,vx+vy))(1)(2)",
                 "=LET(vx,LAMBDA(vy,vy*2),vx(4))", "=LET(vx,1,vx,2,vx)", "=LET(vx,LAMBDA(vy,vy*2),vx)"):
        c.add("LAMBDA", text)
    c.add("TRUE", "=TRUE()")
    c.add("FALSE", "=FALSE()")
    for other in results + NUMBER:
        c.add("TRUE", f"=TRUE()+{other or 0}")
        c.add("FALSE", f"=FALSE()*{other or 0}")


def text(c):
    strings = ['"apple"', '"Apple pie"', '""', '"é"', '"日本語"', '"😀x"', '"a😀b"', '"  pad "', '"e\u0301a"', "123.456",
               "-5", "TRUE", "FALSE", "D!A1", "D!B2", "D!B4", "D!B5", "D!D2", "0.1+0.2", "1/3", "1E+20", "1E-5", "1E+21",
               "123456789012", "12345678901", "0.00001", "D!G1", "#N/A", "1/0", "", "100000000000000000000", "1E-10",
               "-0.000012345", "\"a\"\"b\"", "2/3*100", "1E+15", "1.5E+300", "D!M1", "D!M2", "D!M4"]
    numbers = [repr(c.random.uniform(-1, 1) * 10 ** c.random.randint(-12, 22)) for _ in range(400)]
    c.product("LEN", [(strings + SPREAD + numbers, [])], 600)
    c.product("LEFT", [(strings + SPREAD + numbers[:60], []),
                       (["1", "2", "3", "0", "100", "2.9", "5"], ODD + SPREAD + ["-1"])], 1600, [1, 2])
    for value in strings + SPREAD + numbers:
        c.call("CONCAT", [value], (1, 1))
    for _ in range(900):
        pool = strings + SPREAD + RANGES[:-2]
        c.call("CONCAT", [c.random.choice(pool) for _ in range(c.random.randint(2, 4))], (1, 1))
    dates = ["44197", "44256.5", "60", "59", "61", "0", "0.25", "1", "43831.999", "45292.7551", "2958465", "2958466",
             "0.999999", "44620", "1.5", "36526.0423726851"]
    values = NUMBER + dates + ["1234.567", "-1234.567", "0.5", "0.05", "1234567.891", "-0.004", "999.995", "12345678901",
                               "1.005", "0.000123", "-7", "1E+20", "0.3333333", "12.75"]
    odd = ['"abc"', '""', "TRUE", '"3"', "D!B5", "#N/A", '"1/2/2021"', "D!A1:A3", '"12:30"', ""]
    formats = ["0", "0.00", "#,##0", "#,##0.00", "0%", "0.0%", "0.00E+00", "##0.0E+0", "0.0E-0", "# ?/?", "# ??/??",
               "0/8", "?/?", "# ?/16", "General", "@", "", "$#,##0.00", "$#,##0.00;($#,##0.00)", "0;-0;zero",
               "0;-0;zero;@", "0.0;[Red]-0.0", "[>100]0;[<0]-0.0;0.00", "[=1]\\\"one\\\";0", "#", "#.#", "#.##", "?.??",
               "000", "00000.000", "0,", "0,,", "0.0,", "#,", "0.00_)", "(0)", "0* x", "\\x0", "\\\"t\\\"0", "0\\\"t\\\"",
               "0 \\\"kg\\\"", "00-00", "(000) 000-0000", "000-00-0000", "0.0.0", "yyyy-mm-dd", "m/d/yyyy", "d/m/yy",
               "dd mmm yyyy", "mmmm d, yyyy", "ddd", "dddd", "mmm", "mmmm", "mmmmm", "m", "mm", "d", "dd", "yy", "yyyy",
               "y", "yyy", "h", "hh", "h:mm", "hh:mm:ss", "h:mm AM/PM", "h:mm:ss A/P", "hh AM/PM", "mm:ss", "m:ss",
               "ss", "s", "ss.00", "ss.000", "mm:ss.0", "[h]:mm", "[hh]", "[m]", "[mm]:ss", "[s]", "[ss].00",
               "yyyy-mm-dd hh:mm", "m/d/yy h:mm", "h \\\"h\\\" m \\\"m\\\"", "e", "b", "bbbb", "gg", "[$-409]mmmm d",
               "[$€-407]#,##0.00", "[$-804]yyyy", "[Blue]0", "[Color 5]0", "0.00;;", ";;;", "0;", ";0", "0;;", "a", "x",
               "0x", "q0", "0\\\\", "yyyy\\\"-\\\"mm", "#,###.00", "0,000", "0,0", "#,#", "0.0#", "0.###", "??0", "0??",
               "0E+0", "0.E+0", "#E+0", "00.0%", "%0", "0%%", "# 0/0", "0.0 %", "AM/PM", "d-mmm", "mmm-yy", "[h]", "+0",
               "-0", "/0", "0:00", "0!", "0^0", "0&0", "~0", "{0}", "<0>", "=0", "0 0", "'0'", "m/d", "hh:mm:ss.00"]
    for form in formats:
        for value in values:
            c.call("TEXT", [value, '"' + form.replace('\\"', '""') + '"'])
        for value in odd:
            if c.random.random() < 0.4:
                c.call("TEXT", [value, '"' + form.replace('\\"', '""') + '"'])
    for form in ("0", "TRUE", "D!B5", "D!B2", "#N/A", "", "D!A1", '{"0","0.0"}'):
        for value in values + odd:
            c.call("TEXT", [value, form])


def dates(c):
    years = ["2021", "1900", "1899", "0", "99", "1904", "2000", "9999", "10000", "-1", "2020.9", "1903", "108", "1901"]
    c.product("DATE", [(years, ODD + SPREAD), (["1", "2", "12", "13", "0", "-1", "14.9", "25", "-13", "120"], ODD + SPREAD),
                       (["1", "28", "29", "30", "31", "32", "0", "-1", "366", "15.9", "-400"], ODD + SPREAD)], 3000)
    serials = ["44197", "44228", "43890", "43861", "60", "59", "61", "1", "0", "44196.9", "2958465", "D!G1", "D!G3",
               "36525", "45351", "45350", "31", "-1", "2958466"]
    words = ['"2021-01-31"', '"1/31/2021"', '"Jan 5, 2021"', '"31/12/2020"', '"12:30"', "D!N1:N8"]
    c.product("EDATE", [(serials + [str(c.random.randint(1, 60000)) for _ in range(120)], ODD + SPREAD + words),
                        (["1", "-1", "0", "12", "-12", "1.9", "-1.9", "13", "100", "-1200", "2"], ODD + SPREAD)], 2000)
    c.product("DATEDIF", [(serials + [str(c.random.randint(1, 50000)) for _ in range(60)], ODD[:12] + words),
                          (serials + [str(c.random.randint(40000, 60000)) for _ in range(60)], ODD[:12] + words),
                          (['"d"', '"m"', '"y"', '"ym"', '"md"', '"yd"'], ['"D"', '"YM"', '"x"', '""', "1", "D!B5", "#N/A"])],
              3000, None, (8, 8))


def finance(c):
    rates = ["0.05", "0.1/12", "0", "-0.05", "0.2", "1", "-1", "-0.5", "1E-9", "-2", "10", "0.0041666667"]
    c.product("PMT", [(rates + c.reals(20, 0, 0.3), ODD + SPREAD), (["12", "360", "1", "0", "-12", "24.5", "120"], ODD + SPREAD),
                      (["1000", "-250000", "0", "1E+10", "123.45"], ODD + SPREAD), (["0", "500", "-1000"], ODD),
                      (["0", "1", "2", "-1", "0.5"], ODD)], 2400, [3, 4, 5])
    flows = ["D!K1:K8", "D!K1:K5", "D!A1:A8", "D!B1:B8", "D!C1:C8", "D!I1:I8", "{-100,50,60}", "{-100;110}", "{100,-110}",
             "{-1,0,0,0,5}", "{100,200}", "{-100,-50}", "{0,0}", "{-100,230,-132}", "{-100,\"50\",60}", "{-100}",
             "{-1000,3000,-2500}", "{-5,1,1,1,1}", "{-100,100}", "{-1,1E+10}", "D!K2:K5", "(D!K1:K3,D!K4:K5)"]
    made = []
    for _ in range(700):
        size = c.random.randint(2, 9)
        made.append(array([[c.real(-5000, -100)] + c.reals(size, 1, 2500)]))
    for _ in range(150):
        made.append(array([c.reals(c.random.randint(2, 7))]))
    c.product("IRR", [(flows + made, ODD), (["0.1", "0", "-0.5", "1", "10", "-0.9", "0.5"], ODD + ["-1", "-2"])], 1700, [1, 2])
    for _ in range(1100):
        args = [c.random.choice(rates + c.reals(3, -0.5, 1) + ODD[:10])]
        args += [c.random.choice(flows + LITERALS + c.reals(20)) for _ in range(c.random.randint(1, 4))]
        c.call("NPV", args, (1, 1))
    for value in made[:300]:
        c.call("NPV", [c.real(-0.3, 0.6), value], (1, 1))
    days = ["{44197,44228,44256}", "{44197,44562,44927}", "{44197,44197,44197}", "{44256,44228,44197}",
            "{44197.9,44228.2,44256}", "{44197,44228}", "{44197,\"44228\",44256}", "{44228,44197,44300}", "{0,30,60}",
            "D!G1:G3", "D!E1:E3", "D!A1:A3", "{-5,10,20}", "D!N1:N3"]
    paid = ["{-100,50,60}", "{-100,60,70}", "{100,50,60}", "{-1000,300,900}", "D!K1:K3", "{0,0,0}", "D!B1:B3",
            "{-100,1,1}", "{100,-250,155}", "{-1,2,\"3\"}", "D!I1:I3", "{-10,500,500}", "D!C1:C3"]
    paid += [array([[c.real(-900, -50)] + c.reals(2, 1, 900)]) for _ in range(40)]
    c.product("XIRR", [(paid, ["#N/A", "5"]), (days, ["#N/A", "44197"]), (["0.1", "0", "0.5", "-0.5", "2"], ["-1", '"x"', "", "TRUE"])],
              1300, [2, 3], (1, 1))
    c.product("XNPV", [(["0.1", "0.05", "0.5", "1", "2"] + c.reals(20, 0.001, 0.9), ["0", "-0.1", "-1", '"0.1"', '"x"', "", "TRUE", "#N/A"]),
                       (paid, ["5"]), (days, ["44197"])], 1300, None, (1, 1))


def engineering(c):
    whole = c.reals(250, -1e6, 1e6)
    c.product("DELTA", [(NUMBER + whole[:40], ODD + SPREAD), (NUMBER + whole[:40], ODD + SPREAD)], 1000, [1, 2])
    c.product("GESTEP", [(NUMBER + whole[:40], ODD + SPREAD), (NUMBER + whole[40:80], ODD + SPREAD)], 1000, [1, 2])
    c.product("DEC2HEX", [(whole + NUMBER + ["549755813887", "549755813888", "-549755813888", "-549755813889", "255", "-1"],
                           ODD + SPREAD), (["8", "10", "4", "1", "2.9", "11"], ODD + ["0", "-1"])], 1300, [1, 2])
    digits = [f'"{c.random.getrandbits(c.random.choice([4, 8, 16, 32, 39, 40])):X}"' for _ in range(500)]
    digits += ['"ff"', '"FFFFFFFFFF"', '"8000000000"', '"7FFFFFFFFF"', '"10000000000"', '"G"', '"0x1F"', '" A"', '"A "',
               '"-1"', '"1.5"', "10", "1E+3", "12345678901", "2.5", '"00000000FF"', '"000000000FF"']
    c.product("HEX2DEC", [(digits + ODD + SPREAD, [])], 700)
    groups = [
        "g sg lbm u ozm grain cwt shweight uk_cwt lcwt stone ton uk_ton LTON brton kg mg ug",
        "m mi Nmi in ft yd ang ell ly parsec pc Picapt Pica pica survey_mi km cm mm um nm Pm",
        "yr day d hr mn min sec s ms us",
        "Pa p atm at mmHg psi Torr kPa hPa Mp",
        "N dyn dy lbf pond kN mN",
        "J e c cal eV ev HPh hh Wh wh flb BTU btu kJ kcal kWh MeV",
        "HP h PS W w kW MW",
        "T ga mT",
        "C cel F fah K kel Rank Reau mK",
        "tsp tspm tbs oz cup pt us_pt uk_pt qt uk_qt gal uk_gal l L lt ang3 ang^3 barrel bushel ft3 ft^3 in3 in^3 "
        "ly3 ly^3 m3 m^3 mi3 mi^3 yd3 yd^3 Nmi3 Nmi^3 Picapt3 Picapt^3 Pica3 Pica^3 GRT regton MTON ml mL dl km3 cm3 cm^3",
        "uk_acre us_acre ang2 ang^2 ar ft2 ft^2 ha in2 in^2 ly2 ly^2 m2 m^2 Morgen mi2 mi^2 Nmi2 Nmi^2 Picapt2 "
        "Pica2 Pica^2 Picapt^2 yd2 yd^2 km2 cm2 cm^2",
        "bit byte kbit kbyte kibyte Mibit Gbyte Tibyte Ybit",
        "admkn kn m/h m/hr mph m/s m/sec km/h kn/h",
    ]
    names = [g.split() for g in groups]
    for units in names:
        pairs = list(itertools.product(units, units))
        c.random.shuffle(pairs)
        for a, b in pairs[:420]:
            c.call("CONVERT", [c.random.choice(["1", "2.5", "-3", "100", "0"]), f'"{a}"', f'"{b}"'])
    every = [u for units in names for u in units]
    for _ in range(300):
        c.call("CONVERT", ["1", f'"{c.random.choice(every)}"', f'"{c.random.choice(every)}"'])
    for prefix in ("Y", "Z", "E", "P", "T", "G", "M", "k", "h", "e", "da", "d", "c", "m", "u", "n", "p", "f", "a", "z", "y",
                   "Yi", "Zi", "Ei", "Pi", "Ti", "Gi", "Mi", "ki", "K"):
        for a in ("m", "g", "s", "sec", "Pa", "N", "J", "W", "T", "K", "l", "m2", "m^3", "bit", "byte", "ft", "m/s", "eV", "cal",
                  "hr", "ang", "u", "pc", "ly", "ha", "ar", "C"):
            c.call("CONVERT", ["7", f'"{prefix}{a}"', f'"{a}"'])
    for value in NUMBER + ODD + SPREAD:
        for a, b in (("m", "ft"), ("C", "F"), ("M", "ft"), ("m", "x"), ("", "m"), ("lbm", "kg")):
            c.call("CONVERT", [value, f'"{a}"', f'"{b}"'])
        c.call("CONVERT", ["1", value, '"m"'])
        c.call("CONVERT", ["1", '"m"', value])


def information(c):
    values = NUMBER + ODD + SPREAD + RANGES[:-2] + ["D!A1+0", "INDEX(D!A1:A8,2)", "OFFSET(D!A1,1,0)", 'INDIRECT("D!A1")',
                                                   "(D!A1,D!B1)", "(D!A1)", "IF(TRUE,D!A1)", "CHOOSE(1,D!A1)", "#REF!",
                                                   "D!A1:B2 D!B1:C2", "XLOOKUP(7,D!A1:A8,D!E1:E8)", '"D!A1"', "D!I1:I8",
                                                   'INDIRECT("nope")', "D!A1:D!B2", "IFERROR(D!A1,1)", "LET(vx,D!A1,vx)",
                                                   "D!C5", "D!C7", "D!D6", "D!D7", "TAKE(D!A1:A8,2)", "SWITCH(1,1,D!A1)"]
    for value in values:
        if value:
            c.call("ISBLANK", [value])
            c.call("ISREF", [value])
    c.add("NA", "=NA()")
    for value in NUMBER:
        c.add("NA", f"=NA()+{value}")


def reference(c):
    keys = ["7", "3", "5", "0", "-4", '"5"', '"abc"', '"apple"', '"APPLE"', '"a*"', '"?pple"', '"ap~?le"', '"a~*b"', "TRUE",
            "FALSE", '""', "D!B5", "8", "4", "100", "-100", "2.5", "12.25", '"b"', '"zz"', "#N/A", "1/0", '"*"', "0.1",
            "{3,7}", "D!A1:A3", "44228", "D!E3", '"delta"', '"x"', "1", '"*pie"', '"ap*e"', ""]
    areas = ["D!A1:A8", "D!B1:B8", "D!C1:C8", "D!D1:D8", "D!E1:E8", "D!F1:F8", "D!H1:H8", "D!J1:J8", "D!G1:G8", "D!L1:L8",
             "D!I1:I8"]
    odd = ["D!A1:B8", "{1,3,5,7}", "D!A3:R3", "D!E3", "5", "#N/A", "{1;2;5;9}", "D!A:A", "D!E:E", "{\"a\",\"b\",\"c\"}"]
    c.product("MATCH", [(keys, []), (areas, odd), (["0", "1", "-1"], ["", "2", "TRUE", '"0"', "0.5", '"x"', "#N/A", "-7"])],
              2600, [2, 3])
    c.product("XMATCH", [(keys, []), (areas, odd), (["0", "1", "-1", "2"], ["", "3", '"0"', "TRUE", "#N/A", "-2"]),
                         (["1", "-1", "2", "-2"], ["", "0", "3", "TRUE", '"1"'])], 3000, [2, 3, 4])
    backs = ["D!E1:E8", "D!A1:A8", "D!D1:D8", "D!P1:R8", "D!C1:C8"]
    c.product("XLOOKUP", [(keys, []), (areas, odd[:4]), (backs, ["D!E1:E7", "5", "#N/A", "D!A1:H1"]),
                          (['"none"', "0"], ["", "#N/A", "{1,2}", "D!A1", "D!B5"]), (["0", "1", "-1", "2"], ["", "3", "TRUE"]),
                          (["1", "-1", "2", "-2"], ["", "0", '"1"'])], 4000, [3, 4, 5, 6])
    tables = ["D!A1:C8", "D!B1:E8", "D!C1:F8", "D!D1:F8", "D!E1:H8", "D!F1:H8", "D!H1:J8", "D!J1:L8", "D!E1:E8", "D!L1:N8"]
    c.product("VLOOKUP", [(keys, []), (tables, ["{1,\"a\";5,\"b\"}", "5", "#N/A", "D!E:G", "D!A20:E27"]),
                          (["1", "2", "3"], ["0", "-1", "9", "2.9", '"2"', '"x"', "TRUE", "", "#N/A", "{1,2}", "D!B5"]),
                          (["FALSE", "TRUE"], ["0", "1", "", '"FALSE"', '"x"', "2", "#N/A"])], 3600, [3, 4])
    forms = ["D!A1:C4", "D!A1:A8", "D!A3:H3", "{1,2,3;4,5,6}", "{7,8,9}", "{7;8;9}", "D!A1", "(D!A1:B2,D!E1:F3)"]
    index = ["1", "2", "3", "0", "1.9"]
    c.product("INDEX", [(forms, ["5", "#N/A", "D!A1:A8*2"]), (index, ["-1", "9", "", '"2"', '"x"', "TRUE", "#N/A", "{1,2}", "{1;2}"]),
                        (index, ["-1", "9", "", '"2"', "TRUE", "#N/A", "{1,2}"]), (["1", "2"], ["0", "3", "", '"1"', "1.9"])],
              2500, [2, 3, 4])
    values = ["1", '"x"', "D!A1", "D!A1:A3", "D!B5", "", "#N/A", "{5,6}", "D!E1:E8", "1/0"]
    c.product("CHOOSE", [(["1", "2", "3"], ["0", "4", "1.9", '"2"', '"x"', "TRUE", "FALSE", "#N/A", "", "{1,2}", "D!E1:E3", "{1;3}"]),
                         (values, []), (values, []), (values, [])], 1700, [2, 3, 4])
    where = ["D!A1", "D!B2:C4", "D!C5", "D!A1:C1", "D!XFD1048576"]
    steps = ["0", "1", "2", "-1", "1.9", "3"]
    sizes = ["1", "2", "3", "-1", "-2", "0"]
    more = ["", '"1"', '"x"', "TRUE", "#N/A", "D!B5"]
    c.product("OFFSET", [(where, ["5", "#N/A", "(D!A1,D!B1)"]), (steps, more), (steps, more), (sizes, more), (sizes, more)],
              1200, [3, 4, 5])
    for args in list(itertools.product(where, steps, steps, sizes, sizes))[::5]:
        c.add("OFFSET", f"=SUM(OFFSET({','.join(args)}))")
        c.add("OFFSET", f"=ROWS(OFFSET({','.join(args)}))+COLUMN(OFFSET({args[0]},{args[1]},{args[2]}))")
    names = ["D!A1", "D!$A$1", "D!A1:A3", "'D'!B2", "d!a2", "D!R1C1", "D!R2C3", "D!R[1]C[1]", "D!RC", "D!R1C1:R3C1", "D!A", "D!1",
             "D!A:A", "D!1:1", "D!R1", "D!C2", "D!A1048577", "D!XFE1", "Nope!A1", "", "A1 B2", "=D!A1", " D!A1", "D!A1 ", "D!A0",
             "nope", "D!A1,D!B1", "D!A1:B2 D!B1:C2", "D!A1#", "[x.xlsx]D!A1", "TRUE", "5", "D!B$3", "'D'!$A4", "D!A3:A1",
             "D!R1C1:R2", "D!r3c2", "SUM(D!A1)", "D!A1+1", "D!E3:E", "''!A1", "'D!A1", "D!R0C1", "D!R1048576C16384"]
    for name in names:
        for wrap in ('=INDIRECT("{}"{})', '=SUM(INDIRECT("{}"{}))', '=ROWS(INDIRECT("{}"{}))'):
            for mode in ("", ",TRUE", ",FALSE", ",0", ",1", ",", ',"x"', ",#N/A", ",\"TRUE\""):
                c.add("INDIRECT", wrap.format(name, mode))
    for value in NUMBER + ODD + SPREAD:
        c.call("INDIRECT", [value])
        c.call("INDIRECT", [f'"D!A"&{value}'])
        c.call("INDIRECT", [f'"D!R"&{value}&"C2"', "FALSE"])
    spots = ["D!A1", "D!B2:C4", "D!A:A", "D!3:4", "D!E7:H7", "D!C2:C5", "D!XFD1048576", "D!$C$9", "D!P1:R5", "D!B:D", "D!1:9"]
    wrap = ["{}", "OFFSET({},1,1)", "INDEX({},1,1)", "({})", "5", "#N/A", "{{1,2;3,4}}", "{}*2", "D!A1:{}", "1/0", "TRUE",
            '"D!A1"', "#REF!", "IF(TRUE,{})", "CHOOSE(2,D!A1,{})", "({},D!A1)", "INDEX({},0,1)", "TRANSPOSE({})", "IF(1,{},2)"]
    wide = ("D!A:A", "D!3:4", "D!B:D", "D!1:9")
    for name in ("ROW", "COLUMN", "ROWS", "COLUMNS"):
        for spot, form in itertools.product(spots, wrap):
            if spot in wide and form in ("{}*2", "TRANSPOSE({})"):
                continue
            inner = form.format(spot)
            for text in (f"={name}({inner})", f"=SUM({name}({inner}))", f"={name}({inner})*2", f"=MAX({name}({inner}))-1"):
                if not (spot in wide and not text.startswith(("=SUM", "=MAX"))):
                    c.add(name, text)
    for name in ("ROW", "COLUMN"):
        c.add(name, f"={name}()")
        c.add(name, f"=SUM({name}(),1)")
    links = ['"https://example.com"', '"#D!A1"', '""', "5", "D!B5", "#N/A", '"x"', "D!D1:D3"]
    c.product("HYPERLINK", [(links, []), (values + ['"text"', "TRUE", '""', "2.5"], [])], 400, [1, 2])


def arrays(c):
    sources = ["D!A1:A8", "D!B1:B8", "D!C1:C8", "D!D1:D8", "D!E1:E8", "D!A1:C8", "D!P1:R5", "{3,1,2}", "{3;1;2}",
               "{1,\"a\";TRUE,2;\"b\",#N/A}", "{\"b\",\"A\",\"a\",\"B\"}", "D!H1:H8", "D!D1:E8", "D!A3:H3", "D!I1:I8", "{1,1;1,1}",
               "D!L1:L8", "{2,\"2\",TRUE,\"TRUE\"}", "{\"apple\",\"APPLE\",\"pear\"}"]
    odd = ["5", '"x"', "D!B5", "#N/A", "1/0", ""]
    step = (["1", "-1"], ["", "0", "2", '"1"', '"x"', "TRUE", "1.5", "#N/A", "{1,-1}"])
    col = (["1", "2", "3"], ["", "0", "9", "1.9", '"1"', "#N/A", "{1,2}", "{2;1}"])
    flag = (["FALSE", "TRUE"], ["", "0", "1", '"x"', "#N/A", "D!B5"])
    c.product("SORT", [(sources, odd), col, step, flag], 2000, [1, 2, 3, 4], (8, 8))
    keys = ["D!E1:E8", "D!A1:A8", "D!B1:B8", "D!C1:C8", "D!D1:D8", "D!H1:H8", "D!F1:F8", "D!I1:I8"]
    c.product("SORTBY", [(["D!A1:A8", "D!D1:D8", "D!A1:C8", "D!B1:B8", "D!P1:R8"], ["{3,1,2}", "5", "#N/A"]),
                         (keys, ["D!E1:E7", "{3,1,2}", "D!A1:B8", "5", "#N/A"]), step, (keys, ["D!E1:E3"]), step], 1700,
              [2, 3, 4, 5], (8, 8))
    c.product("UNIQUE", [(sources, odd), flag, flag], 1200, [1, 2, 3], (8, 8))
    masks = ["D!H1:H8", "D!A1:A8>1", "D!E1:E8=5", "D!A1:A8", "D!E1:E8>100", "D!D1:D8<>\"\"", "(D!A1:A8>0)*(D!E1:E8<10)",
             "D!I1:I8", "ISBLANK(D!B1:B8)"]
    c.product("FILTER", [(["D!A1:A8", "D!D1:D8", "D!A1:C8", "D!B1:B8", "D!C1:C8", "D!P1:R8", "D!A1:H8"], ["{1,2,3}", "5", "#N/A"]),
                         (masks, ["D!B1:B8", "D!C1:C8", "TRUE", "FALSE", "D!H1:H7", "D!A1:H1>0", "{1,0,1}", "#N/A", '"x"', "1", "0"]),
                         (['"none"', "0"], ["", "#N/A", "{1,2}", "D!A1:A3", "D!B5"])], 1700, [2, 3], (8, 8))
    c.product("TAKE", [(sources, odd), (["1", "2", "-1", "-2", "3", "100", "-100"], ["0", "", "1.9", '"2"', '"x"', "TRUE", "#N/A", "{1,2}"]),
                       (["1", "2", "-1", "100", "-2"], ["0", "", '"1"', "#N/A", "1.9"])], 1500, [2, 3], (8, 8))
    c.product("SEQUENCE", [(["3", "1", "2", "4", "8"], ["0", "-1", "", "2.9", '"3"', '"x"', "TRUE", "#N/A", "{1,2}", "D!B5", "1E+7"]),
                           (["1", "2", "3"], ["0", "-1", "", "2.9", '"2"', "#N/A"]), (["1", "0", "-5", "2.5"], ["", '"x"', '"3"', "TRUE", "1E+308"]),
                           (["1", "0", "-1", "0.1"], ["", '"x"', "#N/A", "1E+308"])], 1700, [1, 2, 3, 4], (8, 8))


def matrix(c):
    fixed = ["D!P1:Q2", "D!P1:R3", "D!P3:R5", "{1,2;3,4}", "{2,0;0,2}", "{1,2;2,4}", "{5}", "5", "{1,2,3}", "{1;2;3}", "D!P1:R2",
             "D!A1:C3", "D!B1:B1", "D!I1:J2", "#N/A", "D!C1:D2", "{1,\"2\";3,4}", "{1,TRUE;3,4}", "{1,2,3;4,5,6;7,8,9}", '"x"', "D!A1:A8",
             "{1E+200,1;1,1E+200}", "{1,#N/A;2,3}", "D!P5:Q6", "D!B4", "TRUE"]
    made = []
    for _ in range(420):
        size = c.random.choice([1, 2, 2, 3, 3, 4, 5])
        make = c.random.choice([lambda: str(c.random.randint(-9, 9)), lambda: c.real(-20, 20)])
        made.append(array([[make() for _ in range(size)] for _ in range(size)]))
    for value in fixed + made:
        c.call("MDETERM", [value], (1, 1))
        c.call("MINVERSE", [value], (8, 8))
    for a, b in itertools.product(fixed, fixed):
        c.call("MMULT", [a, b], (8, 8))
    for _ in range(600):
        rows, inner, columns = (c.random.randint(1, 5) for _ in range(3))
        a = array([c.reals(inner, -30, 30) for _ in range(rows)])
        b = array([c.reals(columns, -30, 30) for _ in range(inner)])
        c.call("MMULT", [a, b], (8, 8))
    for value in SMALL + ODD + ["5", "7", "{1,2}", "D!E1:E3", "-3", "2.999", "D!A1"]:
        c.call("MUNIT", [value], (8, 8))
        c.add("MUNIT", f"=SUM(MUNIT({value})*3)", (1, 1))
    for value in fixed + made[:150] + RANGES[:-2] + LITERALS:
        c.call("TRANSPOSE", [value], (8, 8))
        c.add("TRANSPOSE", f"=SUM(TRANSPOSE({value})*{{1;2}})", (1, 1))


def database(c):
    data = (["D!A20:E27", "D!A20:E25", "D!B20:D27"], ["D!A20:E20", "D!A1:C8", "{1,2;3,4}", "#N/A", "D!A20"])
    fields = (['"Age"', '"Pay"', "3", "4", '"Name"', '"start"'], ["1", "0", "6", '"nope"', "", '"pay "', "2.9", "TRUE", "#N/A", "D!B5", '""', "D!D20"])
    rules = [f"D!{a}30:{b}{r}" for a, b in ("AA", "BB", "CC", "DD", "EE", "AB", "BC", "CD", "AE", "FF", "AF", "DE", "BE")
             for r in (31, 32, 33, 34, 35)]
    lone = ["D!A30:A30", "D!A31:A32", "5", "#N/A", "D!C32:C33", "D!I1:I2", "D!A20:A21", "D!B20:B22", "D!C20:C22", "D!E20:E21"]
    for name in ("DAVERAGE", "DCOUNT", "DCOUNTA", "DGET", "DMAX", "DMIN", "DPRODUCT", "DSTDEV", "DSTDEVP", "DSUM", "DVAR", "DVARP"):
        c.product(name, [data, fields, (rules, lone)], 1000, None, (1, 1))


def later():
    return [make for module in MODULES for make in importlib.import_module(module).GROUPS]


def build(seed=20625):
    """Every case in the order of its group."""
    c = Cases(seed)
    for make in (operators, math, statistics, logic, text, dates, finance, engineering, information, reference, arrays, matrix,
                 database):
        c.group = make.__name__
        make(c)
    # Each group of these modules draws its own random numbers, so that a new case leaves the other groups alone.
    with (ROOT / "specs/functions.tsv").open(encoding="utf-8", newline="") as src:
        names = {row["function"] for row in csv.DictReader(src, delimiter="\t", quoting=csv.QUOTE_NONE)}
    for make in later():
        own = Cases(f"{seed} {make.__name__}")
        own.group = make.__name__
        make(own)
        for formula, case in own.seen.items():
            bare = re.sub(r'"[^"]*"', "", formula)
            called = {*re.findall(r"\b([A-Z][A-Z0-9.]*)\(", bare), *re.findall(r"(?<=[,(=])([A-Z][A-Z.]+[A-Z])(?=[,)]|$)", bare)} - {"TRUE", "FALSE", "NOTAFUNCTION"}
            if case[1] in names and called <= names:
                c.seen.setdefault(formula, case)
    covered = {function for _, function, _ in c.seen.values()}
    missing = names - covered - set(EXCLUDED)
    if missing:
        raise ValueError(f"no cases for {sorted(missing)}")
    return [(group, function, formula, span) for formula, (group, function, span) in c.seen.items()]


def dated(cases):
    """Cases whose answer depends on the date system."""
    pattern = re.compile(r"\b(DATE|EDATE|DATEDIF|TEXT|XNPV|XIRR)\(|\d/\d|D!N|\d:\d|\d-\d\d")
    return [case for case in cases if case[0] in ("coupons", "bonds", "odd_periods", "discounts", "epochs", "first_days", "empty_or_text", "zero_or_negative", "free_days") or case[0] in ("dates", "operators", "text")
            and pattern.search(case[2]) and not re.search(r'"(0|#)[^"]*"\)$', case[2])]


if __name__ == "__main__":
    from collections import Counter
    made = build()
    print(len(made), "cases in the 1900 system,", len(dated(made)), "in the 1904 system")
    for name, count in Counter(group for group, *_ in made).items():
        print(f"  {name}: {count}")
    few = Counter(function for _, function, *_ in made)
    print({name: count for name, count in few.items() if count < 300})
