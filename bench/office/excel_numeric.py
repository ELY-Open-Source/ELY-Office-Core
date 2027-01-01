"""Cases for the mathematical, statistical and compatibility functions. excel_cases.py adds them to its own."""
import itertools

from excel_cases import LITERALS, NUMBER, ODD, RANGES, SMALL, SPREAD, array, variadic

FEW = ['"abc"', '"3"', "TRUE", "D!B4", "D!B5", "D!B6", "#N/A", "", "{1,2;3,4}", "D!A1:A3"]
AREAS = RANGES[:-2]
CHANCE = ["0.05", "0.5", "0.95", "0.01", "0.999", "0.25", "0.123456", "0.000001", "0.9999999"]
WRONG_CHANCE = ["0", "1", "-0.1", "1.1", *FEW]
FREEDOM = ["1", "2", "3", "5", "10", "30", "100", "2.9", "1000", "7"]
WRONG_FREEDOM = ["0", "-1", "0.9", "1E+10", "1E+11", *FEW]
SCALE = ["1", "2", "0.5", "10", "1.5", "0.01", "100", "3.25"]
WRONG_SCALE = ["0", "-1", *FEW]
FLAG = (["TRUE", "FALSE"], ["1", "0", '"TRUE"', '"x"', "2", "D!B5", "#N/A", ""])


def single(c, names, pool, odd=(), limit=330):
    for name in names:
        c.product(name, [(pool(c) + NUMBER, ODD + SPREAD + list(odd))], limit)


def trigonometry(c):
    single(c, ("SIN", "COS", "TAN", "COT", "CSC", "SEC"), lambda c: c.reals(160, -20, 20) + c.reals(40, -1e6, 1e6),
           ["PI()", "PI()/2", "PI()/4", "134217727", "134217728", "-134217728", "1E+9", "1E-200"])
    single(c, ("SINH", "COSH", "TANH", "COTH", "CSCH", "SECH", "ASINH", "EXP"), lambda c: c.reals(200, -30, 30),
           ["709", "710", "711", "-745", "-746", "1E-9", "1E-200", "1E+300", "0.0001"])
    single(c, ("ASIN", "ACOS", "ATANH"), lambda c: c.reals(200, -1.2, 1.2), ["0.999999999", "-0.999999999", "1E-9"])
    single(c, ("ACOSH", "ACOTH", "ATAN", "ACOT", "LN"), lambda c: c.reals(200, -5, 100) + c.reals(40, 0, 1e9),
           ["1.0000001", "1E+300", "1E-300", "1E-9"])
    single(c, ("DEGREES", "RADIANS"), lambda c: c.reals(200, -720, 720), ["PI()", "1E+308", "1E-300"])
    single(c, ("ABS", "SIGN", "SQRT", "SQRTPI"), lambda c: c.reals(200, -1000, 100000), ["1E+308", "1E-300", "-1E-300"])
    c.product("ATAN2", [(c.reals(60, -10, 10) + NUMBER, ODD + SPREAD), (c.reals(60, -10, 10) + NUMBER, ODD + SPREAD)], 700)
    c.product("LOG", [(c.reals(120, 0, 1e5) + NUMBER, ODD + SPREAD),
                      (["2", "10", "0.5", "2.718281828", "3"], ODD + SPREAD + ["1", "0", "-2"])], 800, [1, 2])
    c.product("POWER", [(c.reals(60, -50, 50) + NUMBER + ["-8", "-27"], ODD + SPREAD),
                        (["2", "3", "-1", "0.5", "1/3", "-2.5", "0", "10", "200", "-200", "0.2", "1E+10"], ODD + SPREAD)], 1100)


def rounding(c):
    values = c.reals(200) + ["1.005", "2.675", "0.5", "1.5", "-1.5", "1234.5678", "-0.05", "0.285", "4.35", "9.995",
                             "123456789.987654321", "0.000123456", "0.1+0.2", "1.1*3", "-0.3", "2.9999999999999996",
                             "1E+15", "1E+16", "1E+300", "-1E+300", "4.000000000000001", "1E-300"]
    places = (["2", "0", "1", "-1", "-2", "3", "5", "-3", "10", "1.9", "15", "-1.9", "20", "-20", "309", "-309"], ODD + SPREAD)
    for name in ("ROUNDUP", "ROUNDDOWN"):
        c.product(name, [(values + NUMBER, ODD + SPREAD), places], 1500)
    c.product("TRUNC", [(values + NUMBER, ODD + SPREAD), places], 1500, [1, 2])
    for name in ("INT", "EVEN", "ODD"):
        c.product(name, [(values + NUMBER, ODD + SPREAD)], 400)
    steps = (["1", "2", "0.1", "0.25", "5", "-1", "-2", "0.05", "10", "3", "-0.1", "7.5", "0.3"], ODD + SPREAD + ["0", "1E-10", "1E+10"])
    numbers = (values[:140] + values[200:] + NUMBER, ODD + SPREAD)
    for name in ("CEILING", "FLOOR", "MROUND"):
        c.product(name, [numbers, steps], 1300)
    # Values a few binary steps beside an integer, a tie or a multiple.
    beside = [f"({n}{sign}{k}*2^-{b})" for n, b in (("3", 51), ("2.5", 51), ("100", 46), ("1234", 42), ("0.3", 54), ("-7", 50))
              for sign in "+-" for k in (1, 2, 3, 5, 9, 20)]
    beside += ["(4.35*100)", "(1.15*100)", "(0.57*100)", "(0.29*100)", "(1.1*1.1*100)", "(8.2-0.2)", "(1-0.9)", "(4.1-4)", "(0.1*3)", "(1/3*3)"]
    for value in beside:
        for name in ("INT", "EVEN", "ODD", "TRUNC", "CEILING.PRECISE", "FLOOR.PRECISE", "CEILING.MATH", "FLOOR.MATH"):
            c.call(name, [value])
        for name in ("ROUND", "ROUNDUP", "ROUNDDOWN", "TRUNC"):
            for digits in ("0", "1", "2", "-1", "14"):
                c.call(name, [value, digits])
        for name in ("CEILING", "FLOOR", "MROUND", "CEILING.MATH", "FLOOR.MATH"):
            for step in ("1", "0.1", "0.5", "-1"):
                c.call(name, [value, step])
        c.call("QUOTIENT", [value, "1"])
        c.call("QUOTIENT", [value, "0.1"])
    for name in ("CEILING.PRECISE", "FLOOR.PRECISE", "ISO.CEILING"):
        c.product(name, [numbers, steps], 900, [1, 2])
    for name in ("CEILING.MATH", "FLOOR.MATH"):
        c.product(name, [numbers, steps, (["0", "1", "-1"], ODD)], 1500, [1, 2, 3])


def combinatorics(c):
    single(c, ("FACT", "FACTDOUBLE"), lambda c: [str(n) for n in range(0, 40)] + ["170", "171", "300", "301", "100", "5.9", "-0.5"])
    counts = (["5", "10", "7", "100", "3.9", "0", "1", "170", "1000", "52", "1030", "2147483647", "2147483648"], ODD + SPREAD)
    chosen = (["2", "3", "0", "1", "5", "2.9", "50", "-1", "500", "100"], ODD + SPREAD)
    for name in ("COMBIN", "COMBINA", "PERMUTATIONA"):
        c.product(name, [counts, chosen], 1000)
    whole = [str(c.random.randint(0, 10 ** c.random.randint(1, 12))) for _ in range(200)] + ["9007199254740991", "9007199254740992", "1E+300"]
    for name in ("GCD", "LCM", "MULTINOMIAL"):
        small = whole if name != "MULTINOMIAL" else [str(n) for n in range(40)]
        for value in small + NUMBER + LITERALS + ODD + AREAS:
            c.call(name, [value], (1, 1))
        for _ in range(600):
            pool = [small, small, small[:60], LITERALS, SMALL, AREAS]
            c.call(name, [c.random.choice(c.random.choice(pool)) for _ in range(c.random.choice([2, 2, 3, 4]))], (1, 1))
    c.product("QUOTIENT", [(c.reals(120) + NUMBER, ODD + SPREAD), (c.reals(40, -20, 20) + ["3", "-2", "0.1"], ODD + SPREAD + ["0"])], 900)
    roman = [str(n) for n in range(0, 60)] + [str(c.random.randint(1, 3999)) for _ in range(250)] + ["499", "999", "1999", "3999", "4000", "3999.9", "-1"]
    c.product("ROMAN", [(roman, ODD + SPREAD), (["0", "1", "2", "3", "4"], ODD + SPREAD + ["5", "-1", "1.9"])], 1700, [1, 2])
    text = ["MCMXII", "mcmxii", "", " X ", "-X", "IIII", "VV", "IC", "LM", "XX X", "ABC", "MMMM", "IVX", "CDXCIX", "LDVLIV", "-", "X-", "MIM", "VX", "IIV"]
    made = ["".join(c.random.choice("IVXLCDM") for _ in range(c.random.randint(1, 8))) for _ in range(260)]
    c.product("ARABIC", [([f'"{t}"' for t in text + made], ODD + SPREAD + ['"%s"' % ("M" * 255), '"%s"&"M"' % ("M" * 255), "5"])], 320)
    numbers = [str(c.random.randint(0, 10 ** c.random.randint(1, 15))) for _ in range(150)] + ["9007199254740991", "9007199254740992", "1.9"]
    c.product("BASE", [(numbers, ODD + SPREAD), (["2", "16", "36", "8", "3", "10.9"], ODD + SPREAD + ["1", "37"]),
                       (["0", "10", "4", "255"], ODD + ["256", "-1", "1.9"])], 1300, [2, 3])
    digits = ['"%s"' % "".join(c.random.choice("0123456789abcdefXYZ") for _ in range(c.random.randint(1, 12))) for _ in range(160)]
    digits += ['"FF"', '"0xFF"', '"FFh"', '"101"', '"101b"', '" 11"', '"1 1"', '"1.1"', '"-1"', '"zap"', "111", "12.5", '"0x"', '"h"']
    c.product("DECIMAL", [(digits, ODD + SPREAD), (["16", "2", "36", "10", "8", "20.9"], ODD + SPREAD + ["1", "37"])], 1200)
    for low, high in itertools.product(["7", "3.2", "-5", "0", "1E+15", '"3"', "TRUE", "D!B5", "D!B4", "#N/A", "", '"x"', "D!A1:A3"], repeat=2):
        if low == high or "N/A" in low + high or '"x"' in (low, high) or "D!B4" in (low, high):
            c.call("RANDBETWEEN", [low, high])
    c.call("RANDBETWEEN", ["5", "1"])
    for rows, columns in itertools.product(["1", "2", "3", "2.9", '"2"', "", "0", "-1", '"x"', "#N/A", "TRUE"], repeat=2):
        c.call("RANDARRAY", [rows, columns, "4", "4", "TRUE"], (8, 8))
        c.call("RANDARRAY", [rows, columns, "2.5", "2.5"], (8, 8))
    for low, high, whole in itertools.product(["5", "1.5", "#N/A", '"x"', "TRUE"], ["5", "1.5", "1", '"x"'], ["TRUE", "FALSE", '"x"', "1", "#N/A"]):
        if (low, high) in (("5", "5"), ("1.5", "1.5"), ("5", "1"), ("5", "1.5")) or '"x"' in (low, high) or "N/A" in low:
            c.call("RANDARRAY", ["2", "1", low, high, whole], (8, 8))
    for value in ("(100,71)", "(100,70)", "(170)", "(171)", "(200,300)", "(1000)", "(500,2)", "(1029,1)", "(1030,1)", "(5000,1)", "(9999)", "(10000)", "(44198)", "(85,86)", "(600,500)"):
        c.add("MULTINOMIAL", f"=MULTINOMIAL{value}")
    for row, name in itertools.product(range(1, 9), ("GCD", "LCM", "MULTINOMIAL", "FACTDOUBLE", "SQRTPI")):
        c.call(name, [f"D!L{row}"])
    for row in range(1, 9):
        c.call("SERIESSUM", ["2", "1", "1", f"D!L{row}"])
        c.call("SERIESSUM", ["2", "1", "1", f"D!L1:L{row}"])
        c.call("GCD", [f"D!L{row}:L8"])
    c.product("SERIESSUM", [(c.reals(30, -4, 4) + ["2", "0"], ODD), (["0", "1", "2", "-1", "0.5"], ODD), (["1", "2", "0", "-1"], ODD),
                            (["{1,2,3}", "{1;-0.5;0.25}", "D!E1:E8", "D!A1:A3", "5"], AREAS + LITERALS)], 1100, None, (1, 1))


def pairs(c):
    left = ["D!A1:A8", "D!E1:E8", "D!F1:F8", "D!K1:K8", "D!B1:B8", "D!P1:P8", "D!Q1:Q8", "D!R1:R8", "D!H1:H8", "D!I1:I8", "D!L1:L8",
            "D!G1:G8", "D!P1:R3", "D!C1:C8", "D!E1:E7", "D!A3:H3", "{1,2,3}", "{1;2;3}", "5", '"5"', "TRUE", "#N/A", '"x"', "D!A1",
            "{2,4,8}", "{1,\"2\",TRUE}", "{3,3,3}", "D!E1:E8*2", "D!A1:A8+0", "D!E1:F4", "{1;2;3;4;5;6;7;8}"]
    made = [(array([c.reals(n, -50, 50)]), array([c.reals(n, -50, 50)])) for n in [c.random.randint(2, 9) for _ in range(160)]]
    two = ("SUMX2MY2", "SUMX2PY2", "SUMXMY2", "CORREL", "PEARSON", "RSQ", "SLOPE", "INTERCEPT", "STEYX", "COVAR", "COVARIANCE.P",
           "COVARIANCE.S", "FTEST", "F.TEST", "CHITEST", "CHISQ.TEST")
    for name in two:
        for a, b in itertools.product(left, left):
            if c.random.random() < 0.75:
                c.call(name, [a, b], (1, 1))
        for a, b in made:
            c.call(name, [a, b], (1, 1))
    for name in ("FORECAST", "FORECAST.LINEAR"):
        c.product(name, [(c.reals(30, -50, 50) + ["5"], ODD + SPREAD), (left[:17], left[17:]), (left[:17], left[17:])], 900, None, (8, 8))
        for a, b in made:
            c.call(name, [c.real(-50, 50), a, b], (1, 1))
    positive = [(array([c.reals(n, 1, 50)]), array([c.reals(n, 1, 50)])) for n in [c.random.randint(2, 9) for _ in range(120)]]
    for name in ("CHITEST", "CHISQ.TEST"):
        for a, b in positive:
            c.call(name, [a, b], (1, 1))
    for name in ("TTEST", "T.TEST"):
        c.product(name, [(left[:17], left[17:]), (left[:17], left[17:]), (["1", "2"], ["0", "3", "1.9", *FEW]),
                         (["1", "2", "3"], ["0", "4", "2.9", *FEW])], 1300, None, (1, 1))
        for a, b in made:
            c.call(name, [a, b, c.random.choice("12"), c.random.choice("123")], (1, 1))
        for a, b in zip(positive, positive[1:]):
            c.call(name, [a[0], b[1], c.random.choice("12"), c.random.choice("23")], (1, 1))
    for a, b in itertools.product(left, left):
        c.call("PERCENTOF", [a, b], (8, 8))


def samples(c):
    for name in ("VAR", "VAR.S", "VARP", "VAR.P", "STDEVP", "STDEV.P", "VARA", "VARPA", "STDEVA", "STDEVPA", "AVERAGEA", "MAXA", "MINA",
                 "AVEDEV", "DEVSQ", "GEOMEAN", "HARMEAN", "KURT", "SKEW", "SKEW.P", "MODE", "MODE.SNGL"):
        variadic(c, name, 550)
        for _ in range(150):
            c.call(name, [array([c.reals(c.random.randint(1, 9), 0.1, 40)])], (1, 1))
    repeated = [array([[str(c.random.randint(1, 5)) for _ in range(c.random.randint(1, 9))]]) for _ in range(160)]
    for name in ("MODE", "MODE.SNGL", "MODE.MULT"):
        for value in repeated:
            c.call(name, [value], (8, 8) if name == "MODE.MULT" else (1, 1))
    for _ in range(300):
        c.call("MODE.MULT", [c.random.choice(c.random.choice([AREAS, LITERALS, repeated])) for _ in range(c.random.randint(1, 3))], (8, 8))
    for value in RANGES + ["D!A1:R8", "D!I1:I3", "(D!A1:A3,D!B1:B3)", "5", "{1,2}", "#N/A", "D!A1:A3*2", '""', "D!A20:E27", "D!B5", "D!B6"]:
        c.call("COUNTBLANK", [value], (1, 1))
    for first, last in itertools.product(range(1, 7), range(2, 9)):
        for column in "ABCDIPQR":
            c.call("COUNTBLANK", [f"D!{column}{min(first, last)}:{column}{max(first, last)}"], (1, 1))
    sets = AREAS + ["{3,1,2}", "{5,5,4;1,2,3}", "{1}", "{1,2}", "(D!A1:A3,D!E1:E3)"]
    made = [array([c.reals(c.random.randint(1, 9), -40, 40)]) for _ in range(160)]
    c.product("SMALL", [(sets, LITERALS[:8]), (SMALL + ["5", "8", "2.1", "0.5"], ODD + SPREAD)], 1100)
    part = (["0.5", "0.25", "0.1", "0.9", "0", "1", "0.333", "0.99"], ODD + SPREAD + ["-0.1", "1.1"])
    for name in ("PERCENTILE", "PERCENTILE.INC", "PERCENTILE.EXC"):
        c.product(name, [(sets + made, LITERALS[:8]), part], 1000)
    for name in ("QUARTILE", "QUARTILE.INC", "QUARTILE.EXC"):
        c.product(name, [(sets + made, LITERALS[:8]), (["1", "2", "3", "0", "4", "1.9"], ODD + SPREAD + ["-1", "5"])], 900)
    points = ["1", "2", "5", "7", "0", "2.5", "-1.5", "12.25", "100", "4.999", "3"]
    for name in ("PERCENTRANK", "PERCENTRANK.INC", "PERCENTRANK.EXC"):
        c.product(name, [(sets + made, LITERALS[:8]), (points, ODD + SPREAD), (["3", "1", "5", "10"], ODD + ["0", "-1", "2.9", "15", "16"])],
                  1200, [2, 3])
    for name in ("RANK", "RANK.EQ", "RANK.AVG"):
        c.product(name, [(points + ["D!A1", "D!A4"], ODD + SPREAD), (AREAS + ["(D!A1:A3,D!E1:E3)"], ["{1,2,3}", "5", "#N/A", "D!A1:A3*2"]),
                         (["0", "1"], ODD + ["2", "-1", "0.5"])], 1200, [2, 3])
    c.product("TRIMMEAN", [(sets + made, LITERALS[:8]), (["0.2", "0", "0.5", "0.9", "0.1", "0.333"], ODD + SPREAD + ["1", "-0.1"])], 900)
    for name in ("ZTEST", "Z.TEST"):
        c.product(name, [(sets + made, LITERALS[:8]), (c.reals(20, -10, 10) + ["2"], ODD), (["1", "2.5", "10"], ODD + ["0", "-1"])], 1000, [2, 3], (1, 1))
    short = ["D!A1:A5", "D!E1:E6", "D!K1:K7", "D!P1:Q3", "D!C1:C4", "{4,2,2,9}", "{-5;0;5}", "{1,\"2\",TRUE}", "(D!A1:A2,D!E1:E3)"]
    for data, bins in itertools.product(sets + made[:30] + LITERALS, short):
        c.call("FREQUENCY", [data, bins], (8, 8))
    c.product("FREQUENCY", [(sets + made[:60], LITERALS), (sets + ["{1,5,10}", "{10;5;1}", "{2;2;5}", "5"], LITERALS[:8])], 1100, None, (8, 8))
    c.product("PROB", [(["{1,2,3,4}", "{0;1;2;3}", "D!E1:E4", "D!A1:A4"], [*AREAS[:5], "5", "{1,2}", "#N/A", '{1,"2",3,4}']),
                       (["{0.1,0.2,0.3,0.4}", "{0.25;0.25;0.25;0.25}"], ["{0.1,0.2,0.3,0.3}", "{0,0.2,0.4,0.4}", "{-0.1,0.3,0.4,0.4}", "1", "{0.5,0.5}", "#N/A"]),
                       (["1", "2", "0", "3.5"], ODD), (["3", "1", "4", "0"], ODD)], 900, [3, 4], (1, 1))


def distributions(c):
    near = lambda low, high: (c.reals(60, low, high) + ["0", "1", "0.5", "2"], ODD + SPREAD + ["-1", "1E+10", "1E-10"])
    flag = FLAG
    place = (["0", "40", "-3.5", "1", "3.5"], FEW)
    scale = (SCALE, WRONG_SCALE)
    chance = (CHANCE + [repr(round(c.random.random(), 6)) for _ in range(60)], WRONG_CHANCE)
    freedom = (FREEDOM, WRONG_FREEDOM)
    trials = (["10", "6", "60", "100", "1", "10.9", "1000", "0"], ["-1", "1E+10", *FEW])
    whole = ([str(n) for n in range(0, 24)] + ["6.9", "45", "50"], ["-1", *FEW])
    single(c, ("NORMSDIST", "PHI", "GAUSS"), lambda c: c.reals(200, -9, 9), ["-37", "-38", "-39", "40", "1E+10"])
    single(c, ("NORMSINV", "NORM.S.INV"), lambda c: chance[0] + [repr(c.random.random()) for _ in range(120)], ["1", "1E-300", "1.1", "1-1E-15"])
    single(c, ("FISHER",), lambda c: c.reals(200, -1.1, 1.1), ["0.99999999"])
    single(c, ("FISHERINV",), lambda c: c.reals(200, -20, 20), ["400"])
    single(c, ("GAMMALN", "GAMMALN.PRECISE"), lambda c: c.reals(200, -1, 200), ["1E-10", "1E+10", "1E+300", "1E+306", "1.0000001"])
    single(c, ("GAMMA",), lambda c: c.reals(200, -20, 30), ["170", "171", "171.6", "172", "-170.5", "-200.5", "1E-10", "1E-308"])
    for name in ("NORMDIST", "NORM.DIST"):
        c.product(name, [near(-10, 90), place, scale, flag], 1000)
    c.product("NORM.S.DIST", [near(-9, 9), flag], 500)
    for name in ("NORMINV", "NORM.INV", "LOGINV", "LOGNORM.INV"):
        c.product(name, [chance, place, scale], 700)
    c.product("LOGNORMDIST", [near(-1, 200), place, scale], 700)
    c.product("LOGNORM.DIST", [near(-1, 200), place, scale, flag], 900)
    c.product("STANDARDIZE", [near(-50, 50), place, scale], 500)
    for name in ("CONFIDENCE", "CONFIDENCE.NORM", "CONFIDENCE.T"):
        c.product(name, [chance, scale, (["50", "2", "10", "1000", "1", "7.9"], ["0", "-1", *FEW])], 700)
    for name in ("BINOMDIST", "BINOM.DIST"):
        c.product(name, [whole, trials, chance, flag], 1000)
    c.product("BINOM.DIST.RANGE", [trials, chance, whole, whole], 1000, [3, 4])
    for name in ("CRITBINOM", "BINOM.INV"):
        c.product(name, [trials, chance, chance], 800)
    for name in ("NEGBINOMDIST",):
        c.product(name, [whole, trials, chance], 700)
    c.product("NEGBINOM.DIST", [whole, trials, chance, flag], 900)
    for name in ("POISSON", "POISSON.DIST"):
        c.product(name, [whole, (c.reals(30, 0, 60) + ["5", "0", "0.1", "500"], ["-1", *FEW]), flag], 900)
    for name in ("EXPONDIST", "EXPON.DIST"):
        c.product(name, [near(-1, 20), scale, flag], 700)
    for name in ("WEIBULL", "WEIBULL.DIST"):
        c.product(name, [near(-1, 120), scale, scale, flag], 900)
    for name in ("GAMMADIST", "GAMMA.DIST"):
        c.product(name, [near(-1, 60), scale, scale, flag], 1000)
    for name in ("GAMMAINV", "GAMMA.INV"):
        c.product(name, [chance, scale, scale], 800)
    low = (["0", "-1", "1"], FEW)
    high = (["1", "3", "10"], FEW)
    c.product("BETADIST", [near(-1, 3), scale, scale, low, high], 1000, [3, 4, 5])
    c.product("BETA.DIST", [near(-1, 3), scale, scale, flag, low, high], 1200, [4, 5, 6])
    for name in ("BETAINV", "BETA.INV"):
        c.product(name, [chance, scale, scale, low, high], 900, [3, 4, 5])
    for name in ("CHIDIST", "CHISQ.DIST.RT"):
        c.product(name, [near(-1, 60), freedom], 700)
    c.product("CHISQ.DIST", [near(-1, 60), freedom, flag], 900)
    for name in ("CHIINV", "CHISQ.INV.RT", "CHISQ.INV"):
        c.product(name, [chance, freedom], 700)
    for name in ("FDIST", "F.DIST.RT"):
        c.product(name, [near(-1, 20), freedom, freedom], 800)
    c.product("F.DIST", [near(-1, 20), freedom, freedom, flag], 1000)
    for name in ("FINV", "F.INV.RT", "F.INV"):
        c.product(name, [chance, freedom, freedom], 800)
    c.product("TDIST", [near(-1, 12), freedom, (["1", "2"], ["0", "3", "1.9", *FEW])], 800)
    c.product("T.DIST", [near(-12, 12), freedom, flag], 900)
    for name in ("T.DIST.2T", "T.DIST.RT"):
        c.product(name, [near(-3, 12), freedom], 600)
    for name in ("TINV", "T.INV", "T.INV.2T"):
        c.product(name, [chance, freedom], 700)
    population = (["20", "50", "100", "8", "20.9"], ["0", "-1", *FEW])
    success = (["8", "5", "20", "3", "1"], ["0", "-1", "30", *FEW])
    drawn = (["4", "10", "1", "8", "4.9"], ["0", "-1", "60", *FEW])
    c.product("HYPGEOMDIST", [whole, drawn, success, population], 900)
    c.product("HYPGEOM.DIST", [whole, drawn, success, population, flag], 1100)


def regression(c):
    def grid(rows, columns, low=-20, high=20):
        return array([c.reals(columns, low, high) for _ in range(rows)])
    known = ["D!E1:E8", "D!F1:F8", "D!A1:A8", "D!K1:K8", "D!G1:G8", "{1,2,3}", "{2;4;9}", "{5,7,11,13}"]
    odd = ["D!B1:B8", "D!C1:C8", "D!I1:I8", "5", '"x"', "#N/A", "{1,2;3,4}", "D!E1:E7", "{1,0,3}", "{1,-2,3}", "{3,3,3}", ""]
    flags = (["TRUE", "FALSE"], ["", "1", "0", '"x"', "#N/A", "D!B5"])
    for name in ("LINEST", "LOGEST"):
        c.product(name, [(known, odd), (known, odd), flags, flags], 800, [1, 2, 3, 4], (8, 8))
    for name in ("TREND", "GROWTH"):
        c.product(name, [(known, odd), (known, odd), (["{9;10}", "9", "{1,2,3}", "D!E1:E8"], odd), flags], 800, [1, 2, 3, 4], (8, 8))
    for _ in range(260):
        rows, columns = c.random.randint(3, 8), c.random.randint(1, 3)
        x, constant, stats = grid(rows, columns), c.random.choice(["TRUE", "FALSE"]), c.random.choice(["TRUE", "FALSE"])
        wide = grid(c.random.randint(1, 4), columns)
        for name, low in (("LINEST", -20), ("LOGEST", 0.5)):
            c.call(name, [grid(rows, 1, low), x, constant, stats], (8, 8))
        for name, low in (("TREND", -20), ("GROWTH", 0.5)):
            c.call(name, [grid(rows, 1, low), x, wide, constant], (8, 8))


def smoothing(c):
    """Exponential smoothing over evenly spaced, gapped and repeated points in time."""
    def series(count, season):
        base, slope = c.random.uniform(20, 200), c.random.uniform(-2, 4)
        wave = [c.random.uniform(-15, 15) for _ in range(season)]
        return [round(base + slope * i + wave[i % season] + c.random.uniform(-3, 3), 2) for i in range(count)]
    def column(values):
        return array([[repr(v)] for v in values])
    for _ in range(150):
        season = c.random.choice([1, 1, 2, 3, 4, 6])
        count = c.random.randint(max(4, 2 * season), 18)
        values, times = column(series(count, season)), column(range(1, count + 1))
        target = str(count + c.random.choice([1, 1, 2, 5]))
        chosen = c.random.choice(["", "1", str(season)])
        c.call("FORECAST.ETS", [target, values, times, chosen], (1, 1))
        c.call("FORECAST.ETS.CONFINT", [target, values, times, c.random.choice(["0.95", "0.8", ""]), chosen], (1, 1))
        c.call("FORECAST.ETS.SEASONALITY", [values, times], (1, 1))
        for kind in c.random.sample("12345678", 3):
            c.call("FORECAST.ETS.STAT", [values, times, kind, chosen], (1, 1))
    values, times = (["D!E1:E8", "D!A1:A8", "{1;5;1;5;1;5;1;5}"], ["D!B1:B8", "5", "#N/A", "D!C1:C8", "D!E1:E7"]), \
                    (["{1;2;3;4;5;6;7;8}", "{1;2;3;5;6;7;8;9}", "{1;1;2;3;4;5;6;7}", "{3;1;2;4;5;6;8;7}"], ["D!E1:E8", "D!G1:G8", "{1;2;4;8;16;32;64;128}", "#N/A", '"x"'])
    target = (["9", "10", "12.5", "20"], ["1", "0", *FEW])
    season = (["1", "2", "0"], ["-1", "1.5", "9000", *FEW])
    fill = (["1", "0"], ["2", *FEW])
    merge = (["1", "2", "3", "4", "5", "6", "7"], ["0", "8", *FEW])
    c.product("FORECAST.ETS", [target, values, times, season, fill, merge], 700, [3, 4, 5, 6], (1, 1))
    c.product("FORECAST.ETS.CONFINT", [target, values, times, (["0.95", "0.5"], ["0", "1", *FEW]), season, fill, merge], 700, [3, 4, 5, 6, 7], (1, 1))
    c.product("FORECAST.ETS.SEASONALITY", [values, times, fill, merge], 400, [2, 3, 4], (1, 1))
    c.product("FORECAST.ETS.STAT", [values, times, (list("12345678"), ["0", "9", *FEW]), season, fill, merge], 700, [3, 4, 5, 6], (1, 1))


GROUPS = (trigonometry, rounding, combinatorics, pairs, samples, distributions, regression, smoothing)
