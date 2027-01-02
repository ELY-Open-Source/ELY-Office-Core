"""Cases for the lookup and array functions that EOC gained after the first ones."""
from excel_cases import LITERALS, NUMBER, RANGES, SMALL, SPREAD

FEW = ['"abc"', '"3"', "TRUE", "D!B4", "D!B5", "D!B6", "#N/A", "", "{1,2;3,4}", "D!A1:A3"]
BLOCKS = ["D!A1:C3", "D!P1:R5", "{1,2,3;4,5,6}", "D!A1:A8", "D!A1:F1", "{1,2,3}", "{1;2;3}", "D!B1:C8"]
OTHER = ["5", '"x"', "#N/A", "D!A2", "D!I1:J3", "{1,#N/A;\"a\",TRUE}", "", "(D!A1:A2,D!E1:E2)", "D!B5"]


def addresses(c):
    c.product("ADDRESS", [(["1", "5", "1048576", "2.9", "D!A1"], FEW + ["0", "-1", "1048577"]), (["1", "26", "27", "702", "703", "16384"], FEW + ["0", "-1", "16385"]),
                          (["1", "2", "3", "4"], FEW + ["0", "5", "1.9"]), (["TRUE", "FALSE", "1", "0"], FEW), (['"Sheet1"', '"My Sheet"', '"it\'s"', '""', '"[a.xlsx]S"', '"2024"', '"A1"', '"R1C1"', '"日本"'], FEW)], 900, [2, 3, 4, 5])
    for value in BLOCKS + OTHER + LITERALS + ["(D!A1:A2,D!E1:E2,D!B5)", "D!A1:B2 D!B1:C2", "(D!A1)"]:
        c.call("AREAS", [value])


def picking(c):
    for name in ("CHOOSECOLS", "CHOOSEROWS"):
        c.product(name, [(BLOCKS, OTHER), (["1", "2", "-1", "3", "1.9", "{1,3}", "{2;1}", "{1,1}"], FEW + ["0", "9", "-9"]), (["1", "-2", "2"], FEW + ["0"])], 500, [2, 3])
    sizes = (["1", "-1", "2", "0", "-2", "1.9"], FEW + ["100", "-100"])
    c.product("DROP", [(BLOCKS, OTHER), sizes, sizes], 600, [2, 3])
    larger = (["3", "5", "8", "4.9"], FEW + ["1", "0", "-1"])
    c.product("EXPAND", [(BLOCKS, OTHER), larger, larger, (['"-"', "0"], FEW + ["1/0"])], 700, [2, 3, 4])
    c.product("TRIMRANGE", [(["D!A1:C12", "D!A10:B18", "D!I1:K9", "D!B1:B12", "D!A19:G28", "D!I1:I8", "D!P5:S9"], OTHER + BLOCKS), (["3", "0", "1", "2"], FEW + ["4", "-1"]), (["3", "0", "1", "2"], FEW + ["4"])], 400, [1, 2, 3])


def shaping(c):
    for name in ("HSTACK", "VSTACK"):
        for _ in range(450):
            c.call(name, [c.random.choice(BLOCKS[:3] + BLOCKS[4:7] + OTHER + ["D!A1:B2", "D!C1:C4", "TRUE"]) for _ in range(c.random.randint(1, 3))], (8, 8))
    small = ["D!A1:C2", "{1,2;3,4}", "D!B3:C6", "{1,\"a\",#N/A,TRUE}", "D!B5:B7", "{1;2;3;4;5}"]
    for name in ("TOCOL", "TOROW"):
        c.product(name, [(small, OTHER), (["0", "1", "2", "3"], FEW + ["4", "-1", "1.9"]), (["TRUE", "FALSE"], FEW + ["2"])], 400, [1, 2, 3])
    for name in ("WRAPCOLS", "WRAPROWS"):
        c.product(name, [(["D!A1:A8", "{1,2,3,4,5}", "D!B1:B7", "D!A1:F1", "{1;2;3}"], OTHER + ["D!A1:B2"]), (["2", "3", "1", "5", "8", "2.9"], FEW + ["0", "-1", "100"]), (['"-"', "0"], FEW + ["1/0"])], 450, [2, 3])


def searching(c):
    keys = (["7", "3", "5", "0", "-4", '"5"', '"abc"', '"apple"', '"b"', "TRUE", "FALSE", "8", "100", "-100", "2.5", '"zz"', "44228", '"delta"', "{3,7}", "D!A1:A3"], ['""', "D!B5", "#N/A", "1/0", ""])
    vectors = (["D!E1:E8", "D!A1:A8", "D!F1:F8", "D!B1:B8", "D!D1:D8", "D!H1:H8", "D!J1:J8", "D!G1:G8", "D!C1:C8", "D!A3:R3", "{1,3,5,7}", "{1;2;5;9}", '{"a","b","c"}'],
               ["D!A1:B8", "D!E1:H8", "D!A1:H3", "5", "#N/A", "D!I1:I8", "D!A:A", "{1,2,3;4,5,6}", "{1,2;3,4;5,6}", "D!E3"])
    backs = (["D!A1:A8", "D!D1:D8", "D!A1:H1", "{10,20,30,40}"], ["D!E1:E3", "5", "#N/A", "D!P1:R8", "D!C1:C8", "D!E1:E12", ""])
    c.product("LOOKUP", [keys, vectors, backs], 1400, [2, 3])
    tables = (["D!A1:H8", "D!A3:R5", "D!P1:R5", "{1,3,5;10,30,50}", '{"a","b";1,2}', "D!E1:H4"], ["5", "#N/A", "D!1:3", "D!A1:A8", "D!I1:J8"])
    c.product("HLOOKUP", [keys, tables, (["1", "2", "3", "1.9", "{1,2}"], ["0", "-1", "9", '"2"', '"x"', "TRUE", "#N/A", "", "D!A1"]), (["TRUE", "FALSE", "0", "1"], ["", '"x"', "#N/A", "2"])], 1400, [3, 4])


def asked(c):
    kinds = ["address", "col", "contents", "format", "parentheses", "color", "prefix", "protect", "row", "type", "width"]
    cells = ["D!A1", "D!B3", "D!B5", "D!B6", "D!C4", "D!D2:F9", "D!C6", "D!I1", "INDEX(D!A1:B9,3,2)", "(D!A1,D!E1)"]
    for kind in kinds:
        for place in cells:
            if kind != "address":
                c.call("CELL", [f'"{kind}"', place], (8, 8))
    for args in (['"bogus"', "D!A1"], ['""', "D!A1"], ["1", "D!A1"], ['"ROW"', "D!A5"], ['{"row","col"}', "D!F7"], ["1/0", "D!A1"], ['"row "', "D!A1"]):
        c.call("CELL", args, (8, 8))
    # numfile and recalc depend on the workbook that asks.
    for kind in ('"memavail"', '"bogus"', '""', "1", "1/0", '{"memused","totmem"}'):
        c.call("INFO", [kind], (8, 8))
    for name in ("ASC", "DBCS"):
        for value in ('"ＡＢＣ　１２ア"', '"ABC 12ｱ"', "12", "TRUE", "1/0", "D!B5", "D!A1:A3", "", '""'):
            c.call(name, [value], (8, 8))
    for place in ("D!A1", "D!D1:D3", "D!B5", "(D!A1,D!B1)"):
        c.call("PHONETIC", [place], (1, 1))
    for args in (['"x"', "D!A1"], ['"x"', "D!A1", '"y"', "1"], ["1/0", "D!A1"], ['"x"', "#N/A"], ['"x"', "(D!A1,D!B1)"]):
        c.call("GETPIVOTDATA", args, (1, 1))


GROUPS = (addresses, picking, shaping, searching, asked)
