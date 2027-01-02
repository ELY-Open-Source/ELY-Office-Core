"""Cases for the engineering functions. excel_cases.py adds them to its own."""
import random

from excel_cases import array
from excel_numeric import FEW

PLACES = (["8", "10", "4"], ["1", "0", "-1", "11", "2.9", "", *FEW])
REAL = ["0", "1", "-1", "0.5", "2", "-3.25", "10", "1E-3", "0.1", "3.141592653589793"]
COMPLEX = ['"3+4i"', '"-2.5-1.5i"', '"1"', '"i"', '"-i"', '"2i"', '"0"', '"1E-3+2E+2i"', "5", '"0.1+0.2i"']
WRONG = ['"3+4k"', '"j"', '"1-2j"', '"+i"', '"3 + 4i"', '" 3+4i"', '"3+4i "', '"i3"', '"3+4"', '"3i+4"', '"4I"', '"4J"', '""', '"abc"', '"1+i"',
         '"1,000+i"', '"--1"', '"1e3i"', '".5+.5i"', '"5.i"', '"1+2i+3"', '"+3+4i"', '"$1"', '"50%"', '"1/2"', '"1E+400"', '"2+1E400i"', *FEW]


def digits(c, base, most):
    """Numbers of a base as text, most of them in range."""
    texts = []
    for _ in range(300):
        count = c.random.choice([1, 2, 3, 5, 8, most - 1, most, most])
        texts.append('"' + "".join(c.random.choice("0123456789ABCDEF"[:base]) for _ in range(count)) + '"')
    return texts


def bases(c):
    """Conversions between number bases, and operations on bits."""
    whole = [str(c.random.randint(-600, 600)) for _ in range(150)] + [str(c.random.randint(-2**31, 2**31)) for _ in range(150)]
    edges = ["511", "512", "-512", "-513", "536870911", "536870912", "-536870912", "-536870913", "2.9", "-2.9", "0.5", '"12"', '"abc"']
    for name in ("DEC2BIN", "DEC2OCT"):
        c.product(name, [(whole + REAL, edges + FEW), PLACES], 900, [1, 2])
    for source, base, limits in (("BIN", 2, ['"1000000000"', '"0111111111"']), ("OCT", 8, ['"4000000000"', '"3777777777"', '"7777777000"', '"777"']),
                                 ("HEX", 16, ['"1FF"', '"200"', '"FFFFFFFE00"', '"FFFFFFFDFF"', '"1FFFFFFF"', '"20000000"', '"FFE0000000"', '"FFDFFFFFFF"'])):
        odd = ['"2"', '"8"', '"G"', '"1a"', '" 1"', '"1 "', '"-1"', '"1.0"', '"12345678901"', '"00000000001"', '""', "101", "10.5", "1E+3", "-1", *FEW]
        for target in ("BIN", "OCT", "DEC", "HEX"):
            if target != source and (source, target) != ("HEX", "DEC"):
                pools = [(digits(c, base, 10) + limits, odd)] + ([] if target == "DEC" else [PLACES])
                c.product(f"{source}2{target}", pools, 700, [1] if target == "DEC" else [1, 2])
                c.call(f"{source}2{target}", ['"1101"'] if target == "DEC" else ['"11"', "6"])
    for name in ("DEC2BIN", "DEC2OCT"):
        c.call(name, ["100", "8"])
    for name, args in (("BITAND", ["13", "25"]), ("BITOR", ["23", "10"]), ("BITXOR", ["5", "3"]), ("BITLSHIFT", ["13", "2"]), ("BITRSHIFT", ["13", "2"])):
        c.call(name, args)
    numbers = [str(c.random.getrandbits(c.random.choice([4, 8, 20, 33, 47, 48]))) for _ in range(120)]
    most = ["0", "281474976710655", "281474976710656", "-1", "1.5", "2^48-1", "2^47", *FEW]
    for name in ("BITAND", "BITOR", "BITXOR"):
        c.product(name, [(numbers, most), (numbers, most)], 500)
    shift = (["1", "2", "5", "13", "0", "-3", "-10"], ["47", "48", "53", "54", "-53", "-54", "1.5", "-1.5", "100", *FEW])
    for name in ("BITLSHIFT", "BITRSHIFT"):
        c.product(name, [(numbers, most), shift], 600)


def curves(c):
    """Bessel functions and the error function."""
    points = [str(x / 8) for x in range(1, 200, 3)] + c.reals(150, 0, 60) + ["1E-8", "1E-3", "0.01", "100", "500", "700", "1000", "1E+5"]
    order = (["0", "1", "2", "3", "5", "10"], ["0.9", "1.9", "-1", "20", "50", "100", "1000", *FEW])
    signs = [f"-{x}" for x in points[::9]]
    for name in ("BESSELI", "BESSELJ", "BESSELK", "BESSELY"):
        c.product(name, [(points, ["0", *signs, *FEW]), order], 1200)
    spread = [str(x / 16) for x in range(-110, 112, 2)] + c.reals(150, -6, 6) + ["1E-10", "1E-300", "-1E-5", "26", "27", "28", "-30", "1E+300"]
    for name in ("ERF.PRECISE", "ERFC", "ERFC.PRECISE"):
        c.product(name, [(spread, ["0", *FEW])], 500)
    c.call("ERF", ["0.745"])
    for name in ("BESSELI", "BESSELJ", "BESSELK", "BESSELY"):
        c.call(name, ["2.5", "2"])
    c.product("ERF", [(spread, ["0", *FEW]), (spread, ["0", "", *FEW])], 900, [1, 2])


def complexes(c):
    """Complex numbers as text."""
    def drawn(low, high, places):
        real, part = (round(c.random.uniform(low, high), c.random.choice(places)) for _ in range(2))
        return f'"{real:g}{part:+g}i"'
    few = [drawn(-5, 5, (0, 1, 2, 4)) for _ in range(150)] + [drawn(-400, 400, (0, 1)) for _ in range(30)]
    pools = (COMPLEX + few, WRONG)
    c.product("COMPLEX", [(REAL + c.reals(60), FEW), (REAL + c.reals(60), FEW), (['"i"', '"j"'], ['"I"', '"k"', '""', '"ij"', "", *FEW])], 900, [2, 3])
    for name in ("IMABS", "IMAGINARY", "IMARGUMENT", "IMCONJUGATE", "IMCOS", "IMCOSH", "IMCOT", "IMCSC", "IMCSCH", "IMEXP", "IMLN", "IMLOG10",
                 "IMLOG2", "IMREAL", "IMSEC", "IMSECH", "IMSIN", "IMSINH", "IMSQRT", "IMTAN"):
        c.product(name, [pools], 300)
    for name in ("IMDIV", "IMSUB"):
        c.product(name, [pools, pools], 500)
    c.product("IMPOWER", [pools, (["2", "3", "0.5", "-1", "-2.5", "10"], ["0", "1", '"2"', '"i"', *FEW])], 600)
    several = ["D!A1:A6", "D!B1:B3", "D!E1:F9", array([['"1+i"', '"2i"', "3"]]), array([['"1+i"', "TRUE"]]), "D!B6", "(D!A1:A2,D!A4)"]
    for formula in ('=IMDIV("-238+240i","10+24i")', '=IMPOWER("2+3i",3)', '=COMPLEX(3,4,"j")', '=IMSUB("-238+240i","10+24i")', '=IMPRODUCT(D!E1:E8)',
                    '=IMPRODUCT(D!I1:I3)', '=IMSUM(D!B4:B5)', '=IMSIN("1E+9+i")', '=IMCOS("i134217728")', '=IMEXP("1+134217728i")', '=IMSQRT("-4")'):
        c.add(formula[1:formula.index("(")], formula, (1, 1))
    for name in ("IMPRODUCT", "IMSUM"):
        c.call(name, ['"3+4i"', '"5-3i"'])
        c.product(name, [pools, pools, (few[:40], WRONG + several)], 700, [1, 2, 3])
        for value in several:
            c.call(name, [value])


def hyperbolas(c):
    """Where the order of operations, the series of a small sine and large powers decide the last digit."""
    rnd = random.Random(7)
    near = ("1E-05", "0.0001", "0.0005", "0.0009", "0.001", "0.0015", "0.003", "0.005", "0.007", "0.009", "0.00999", "0.01", "0.0101", "0.012",
            "0.015", "0.02", "0.05", "0.07", "0.1", "0.2", "0.5")
    values = [(sign + part, "1") for part in near for sign in ("", "-")]
    values += [(f"{rnd.uniform(-9, 9):.{places}f}", f"{rnd.uniform(-4, 4):.{places}f}") for places in (1, 2, 3, 4) for _ in range(12)]
    values += [(str(size), f"{rnd.uniform(-300, 300):.1f}") for size in (5, 10, 18, 20, 22, 25, 40, 80, 100, 180, 200, 260, 280, 340, 354, 355, 360, 500, 700, 709, 710)]
    # Beyond the largest power, where the sign of the angle's functions matters.
    beyond = ("709.79", "-709.9", "-710", "710.3", "710.6", "-710.6", "710.8", "711", "745")
    values += [(size, angle) for size in beyond for angle in ("0.785", "239.7", "1", "3.54", "-0.275", "2.5")]
    for hyperbolic, angle in values:
        across, up = (f'"{a}{"" if b.startswith("-") else "+"}{b}i"' for a, b in ((hyperbolic, angle), (angle, hyperbolic)))
        for name in ("IMSINH", "IMCOSH", "IMCSCH", "IMSECH"):
            c.call(name, [across], (1, 1))
        for name in ("IMSIN", "IMCOS", "IMCSC", "IMSEC", "IMTAN", "IMCOT"):
            c.call(name, [up], (1, 1))


GROUPS = (bases, curves, complexes, hyperbolas)
