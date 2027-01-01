"""Cases for the text, date, information and logical functions that EOC gained after the first ones."""
from excel_cases import LITERALS, NUMBER, ODD, RANGES, SMALL, SPREAD

STRINGS = ['"apple"', '"Apple pie"', '""', '"é"', '"日本語"', '"😀x"', '"a😀b"', '"  pad  in "', '"e\u0301a"', '"STRASSE ß"',
           '"o\'neil mc-donald 3rd"', '"ＡＢＣ１２"', '"ｱｲｳ"', '"a\u00a0b"', '"ǆ ﬀ ŉ"', '"ΑΒΓ σς"', '"İı"', "123.456", "-5", "TRUE",
           "1E+20", "0.1+0.2", "D!A1", "D!B2", "D!D2", "D!G1"]
FEW = ['"abc"', '"3"', "TRUE", "D!B4", "D!B5", "D!B6", "#N/A", "1/0", "", "{1,2;3,4}", "D!A1:A3"]
COUNTS = (["1", "2", "3", "0", "5", "100", "2.9"], ODD + SPREAD + ["-1", "1E+10"])
FLAG = (["TRUE", "FALSE"], ["1", "0", '"TRUE"', '"x"', "2", "-1", "D!B5", "#N/A", ""])


def letters(c):
    for name in ("UPPER", "LOWER", "PROPER", "TRIM", "CLEAN", "CODE", "UNICODE", "T", "LENB", "VALUE"):
        c.product(name, [([text for text in STRINGS if name != "CODE" or text.isascii()] + NUMBER, ODD + SPREAD + LITERALS + RANGES[:4])], 200)
    for value in ('"ab"&CHAR(7)&"c"', 'CHAR(9)&"x"&CHAR(10)', '"x"&UNICHAR(127)&UNICHAR(129)&UNICHAR(160)', '"a"&UNICHAR(8203)&"b"'):
        for name in ("CLEAN", "TRIM", "UPPER", "CODE", "LEN"):
            c.call(name, [value])
    for value in ('"2021-01-31"', '"$1,234.50"', '"12%"', '"(5)"', '"1e3"', '"12:30"', '"1 1/2"', '"  7 "', '"1,2,3"', '"Jan 5, 2021"', '"."', '"+"'):
        c.call("VALUE", [value])
    # Codes from 128 on depend on the code page of Windows, which is UTF-8 on the PC that asks.
    for name, last in (("CHAR", 128), ("UNICHAR", 258)):
        c.product(name, [([str(n) for n in range(last)] + NUMBER + ["8364", "55296", "57343", "65534", "65535", "65536", "128512",
                                                                     "1114111", "1114112", "65.9", "0.9"], ODD + SPREAD)], 400)


def positions(c):
    for name in ("MID", "MIDB"):
        c.product(name, [(STRINGS, ODD + SPREAD), COUNTS, COUNTS], 700 if name == "MID" else 250)
    for name in ("RIGHT", "RIGHTB", "LEFTB"):
        c.product(name, [(STRINGS + NUMBER, ODD + SPREAD), COUNTS], 500 if name == "RIGHT" else 200, [1, 2])
    for name in ("REPLACE", "REPLACEB"):
        c.product(name, [(STRINGS, ODD + SPREAD), COUNTS, COUNTS, (['"-"', '""', '"😀"', "7"], FEW)], 600 if name == "REPLACE" else 200)
    c.product("REPT", [(STRINGS, FEW), (["2", "0", "3", "1.9", "10", "32767", "32768", "16384", "10923"], ODD + SPREAD + ["-1"])], 400)
    needles = (['"a"', '"b"', '"p"', '""', '"pie"', '"A"', '"😀"', '"é"', '"日"', '"本"', '"?"', '"*"', '"~?"', '"~*"', '"?p"', '"a*e"',
                '"*e"', '"p*"', '"~"', '"~~"', '" "', '"zz"', "3", "TRUE", '"??"', '"*~?"', '"a~"', '"ss"', '"ß"'], FEW)
    texts = (STRINGS + ['"a*b?c~d"', '"banana"', '"aXbXc"', '"ap?le"'], FEW)
    for name in ("FIND", "SEARCH", "FINDB", "SEARCHB"):
        c.product(name, [needles, texts, (["1", "2", "3", "5", "1.9", "6"], FEW + ["0", "-1", "100"])], 900 if len(name) < 7 and name[-1] != "B" else 250, [2, 3])
    c.product("SUBSTITUTE", [(STRINGS + ['"banana"', '"aaa"', '"a*b*c"'], FEW), (['"a"', '"an"', '"aa"', '""', '"A"', '"*"', '"p"', '"zz"', "1"], FEW),
                             (['"-"', '""', '"aa"', '"😀"', "5"], FEW), (["1", "2", "3", "1.9", "10"], FEW + ["0", "-1"])], 900, [3, 4])
    c.product("EXACT", [(STRINGS + NUMBER, FEW), (STRINGS + NUMBER, FEW)], 400)


def shown(c):
    values = NUMBER + c.reals(60) + ["1234567.891", "-1234.567", "0.005", "-0.001", "1.005", "1E+20", "123456789012345678", "-0.5", "1E+300"]
    places = (["2", "0", "1", "3", "-1", "-2", "-3", "10", "1.9", "127", "30"], FEW + ["128", "-400", "1E+10"])
    c.product("FIXED", [(values, ODD + SPREAD), places, FLAG], 700, [1, 2, 3])
    c.product("DOLLAR", [(values, ODD + SPREAD), places], 500, [1, 2])
    baht = ["0", "1", "10", "11", "20", "21", "100", "101", "111", "121", "1000001", "1000000", "11000000", "1234567.89", "0.5", "0.01", "0.21", "0.11",
            "-5", "-0.25", "1E+6", "1E+12", "1E+13", "1E+15", "1000011", "21.21", "0.005", "0.004", "1.999", "100000", "123456789012"]
    c.product("BAHTTEXT", [(baht + c.reals(60, -1e7, 1e7), ODD + SPREAD)], 200)
    texts = ['"1,234.5"', '"1.234,5"', '"1 234,5"', '"12%"', '"12%%"', '"1,2.3,4"', '"1.2.3"', '"-5"', '"(5)"', '"$5"', '"1e3"', '""', '" "', '"%"', '"+7"', '"5-"', '".5"', '"5."', '","', '"1,,2"']
    c.product("NUMBERVALUE", [(texts, FEW), (['"."', '","', '".x"', '" "', '"x"'], FEW), (['","', '"."', '" "', '",."', '"x"'], FEW)], 500, [1, 2, 3])
    c.product("VALUETOTEXT", [(STRINGS + NUMBER + ['"q""q"', "1/3", "1E-7"], ODD + SPREAD), (["0", "1"], FEW + ["2", "-1", "1.9"])], 400, [1, 2])
    c.product("ARRAYTOTEXT", [(SPREAD + RANGES[:12] + LITERALS + STRINGS, []), (["0", "1"], FEW + ["2", "-1", "1.9"])], 400, [1, 2], (1, 1))


def joined(c):
    pool = STRINGS + SPREAD + RANGES[:-2]
    for _ in range(300):
        c.call("CONCATENATE", [c.random.choice(STRINGS + ODD + SPREAD) for _ in range(c.random.randint(1, 4))], (8, 8))
    for _ in range(600):
        head = [c.random.choice(['","', '", "', '""', '{",",";"}', "D!D1:D3", "1", "", "#N/A", "D!B5"]), c.random.choice(["TRUE", "FALSE", "1", "0", '"x"', "", "D!B5", "#N/A"])]
        c.call("TEXTJOIN", head + [c.random.choice(pool) for _ in range(c.random.randint(1, 3))], (1, 1))
    texts = (['"a-b-c"', '"a--b"', '"-a-"', '"aXbxc"', '"abc"', '""', '"a-b;c-d"', "12.5", '"日-本"', '"a, b and c"'], FEW)
    marks = (['"-"', '"x"', '"b"', '""', '"--"', '{"-",";"}', '", "', '{"b","bx"}', "D!B5"], FEW)
    for name in ("TEXTBEFORE", "TEXTAFTER"):
        c.product(name, [texts, marks, (["1", "2", "-1", "-2", "3", "1.9"], FEW + ["0", "10", "-10"]), FLAG, FLAG, (['"none"', "0"], FEW)], 900, [2, 3, 4, 5, 6])
    c.product("TEXTSPLIT", [texts, (marks[0] + [""], FEW), (['";"', '"-"', '""', ""], FEW), FLAG, FLAG, (['"none"', "0", '""'], FEW)], 900, [2, 3, 4, 5, 6], (8, 8))


def moments(c):
    serials = ["44197", "44228", "43890", "60", "59", "61", "1", "0", "44196.9", "2958465", "0.999999", "0.9999999", "0.5", "44197.75", "36526.0423726851", "0.0000058",
               "D!G1", "D!G3", "45351", "366", "367", "2", "7", "8"]
    wide = (serials + [str(c.random.randint(1, 60000)) for _ in range(90)] + [repr(round(c.random.uniform(0, 3), 9)) for _ in range(60)],
            ODD + SPREAD + ["-1", "-0.1", "2958466", '"2021-01-31"', '"12:30"', '"Jan 5, 2021"', '"31/12/2020"', "D!N1:N8"])
    for name in ("YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "SECOND", "ISOWEEKNUM"):
        c.product(name, [wide], 250)
    c.product("TIME", [(["12", "0", "23", "24", "-1", "100", "32767", "1.9"], FEW + ["32768"]), (["30", "0", "-30", "90", "1.9", "32767"], FEW + ["32768"]),
                       (["15", "0", "-15", "86400", "32767", "0.5"], FEW + ["32768"])], 500)
    words = ['"2021-01-31"', '"1/31/2021"', '"Jan 5, 2021"', '"5-Jan"', '"Jan 2021"', '"31/12/2020"', '"12:30"', '"12:30:45.678"', '"6:00 PM"', '"25:00"', '"1/2/2021 6:00"',
             '"44197"', '"1.5"', '"2/29/1900"', '"12/31/1899"', '"1/1/10000"', '"24:00"', '"100:00"', '"$5"', '"1 1/2"', '"12"', '"5 PM"', '"January"', '"1900-01-01"', '"5%"']
    for name in ("DATEVALUE", "TIMEVALUE"):
        c.product(name, [(words, ODD + SPREAD + NUMBER + ["D!N1:N8", "D!N1", "D!L1:L8"])], 200)
    some = (serials[:12] + [str(c.random.randint(1, 60000)) for _ in range(60)], FEW + ["-1", "2958466", '"2021-01-31"', "D!N1:N8"])
    c.product("DAYS", [some, some], 300)
    ends = ["43890", "43889", "43861", "44255", "44286", "44316", "44227", "60", "59", "31", "45350", "45351", "44561", "44560"]
    edges = (ends + some[0], some[1])
    c.product("DAYS360", [edges, edges, FLAG], 700, [2, 3])
    c.product("YEARFRAC", [edges, edges, (["0", "1", "2", "3", "4"], FEW + ["5", "-1", "1.9"])], 1100, [2, 3, 3])
    c.product("EOMONTH", [edges, (["0", "1", "-1", "12", "-12", "1.9", "-1.9", "100", "-1200"], ODD + SPREAD)], 500)
    for name in ("WEEKDAY", "WEEKNUM"):
        c.product(name, [some, (["1", "2", "3", "11", "12", "13", "14", "15", "16", "17", "21"], FEW + ["0", "4", "10", "18", "2.9", "-1"])], 600, [1, 2])
    free = (["", "D!G1:G8", "{44197,44200}", "44200", "D!I1:I8"], ["D!B1:B8", "#N/A", '"2021-01-04"', '"x"', "TRUE", "D!C1:C8", "{44200;44200;44201}"])
    ends_of_week = (["1", "2", "7", "11", "17", '"0000011"', '"1111110"', '"0000000"'], FEW + ["0", "8", "10", "18", '"1111111"', '"000001"', '"0000012"', "1.9"])
    steps = (["1", "5", "-1", "-5", "0", "10", "100", "1.9", "-1.9", "260"], FEW + ["1E+7", "-50000"])
    c.product("WORKDAY", [some, steps, free], 500, [2, 3])
    c.product("WORKDAY.INTL", [some, steps, ends_of_week, free], 600, [2, 3, 4])
    c.product("NETWORKDAYS", [some, some, free], 500, [2, 3])
    c.product("NETWORKDAYS.INTL", [some, some, ends_of_week, free], 600, [2, 3, 4])


def kinds(c):
    values = NUMBER[:8] + STRINGS[:6] + ODD + SPREAD + LITERALS + RANGES[:-2] + ["#NULL!", "#REF!", "#NAME?", "#NUM!", "SQRT(-1)", '"#N/A"', "D!G1", "(1,2)", "D!C4"]
    for name in ("ISERR", "ISERROR", "ISNA", "ISTEXT", "ISNONTEXT", "ISNUMBER", "ISLOGICAL", "ISEVEN", "ISODD", "ERROR.TYPE", "N", "TYPE", "ISFORMULA", "FORMULATEXT", "SHEET", "SHEETS"):
        c.product(name, [(values, [])], 200)
    for value in ('"D"', '"S"', '"nope"', "D!A1", "D!A1:B2"):
        c.call("SHEET", [value])
    c.add("SHEETS", "=SHEETS()")
    for _ in range(500):
        c.call("XOR", [c.random.choice(LITERALS + RANGES[:-2] + ["TRUE", "FALSE", "1", "0", "D!H1:H8", '"TRUE"']) for _ in range(c.random.randint(1, 4))], (1, 1))


GROUPS = (letters, positions, shown, joined, moments, kinds)
