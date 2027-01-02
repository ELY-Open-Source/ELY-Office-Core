"""Cases for the newest array functions, the LAMBDA helpers and the regular expressions. excel_cases.py adds them to its own."""
import itertools

SHAPES = ["{1,2,3;4,5,6}", "D!A1:C3", "D!B1:B8", "{1;2;3}", '{"a","b"}', "5", "D!E1:F9", "D!I1:J3", "D!C1:D4"]
ODD = ['"abc"', "TRUE", "#N/A", "D!I1", "(D!A1:A2,D!A4)", "1/0", ""]
COUNTS = ["1", "2", "-1", "3", "-2", "0", "-4", "4", "1.9", "-0.5", "1E+10", '"2"', '"x"', "TRUE", "#N/A", "", "{1,2}", "{1;-1}", "D!I1"]
WIDE = (8, 8)


def each(c, name, *pools):
    for args in itertools.product(*pools):
        c.call(name, list(args), WIDE)


def shapes(c):
    """Functions that join, cut and fold arrays."""
    for name in ("VSTACK", "HSTACK"):
        each(c, name, SHAPES + ODD)
        each(c, name, SHAPES, SHAPES[:6] + ODD)
        each(c, name, SHAPES[:3], ODD, SHAPES[2:5])
    for name in ("TOCOL", "TOROW"):
        each(c, name, SHAPES + ODD)
        each(c, name, SHAPES, ["0", "1", "2", "3", "4", "-1", "1.9", '"1"', '"x"', "TRUE", "", "#N/A", "{1,3}"])
        each(c, name, SHAPES, ["0", "1", "3", ""], ["TRUE", "FALSE", "0", "2", '"TRUE"', '"x"', "", "#N/A", "{TRUE,FALSE}"])
    for name in ("WRAPROWS", "WRAPCOLS"):
        each(c, name, ["{1,2,3,4,5}", "{1;2;3;4}", "D!A1:A7", "D!B1:B8", "D!I1:I5", "7", "{1,2;3,4}", "D!A1:B3", *ODD], ["2", "3"])
        each(c, name, ["{1,2,3,4,5}", "D!B1:B8"], COUNTS)
        each(c, name, ["{1,2,3,4,5}", "D!B1:B8"], ["2", "3"], ['"-"', "0", "", "D!I1", "#N/A", "{7,8}", "D!A1:A2", "TRUE"])
    each(c, "DROP", SHAPES + ODD, ["1", "-1"])
    each(c, "DROP", SHAPES[:5], COUNTS)
    each(c, "DROP", SHAPES[:3], COUNTS[:9] + ["", '"x"'], COUNTS)
    each(c, "TAKE", SHAPES[:3], COUNTS[:6], COUNTS)
    for name in ("CHOOSECOLS", "CHOOSEROWS"):
        each(c, name, SHAPES + ODD, ["1", "-1", "2"])
        each(c, name, SHAPES[:3], COUNTS)
        each(c, name, SHAPES[:3], ["1", "3", "{2,1}", "{1;3}", "D!C1", "{1,2;3,1}"], COUNTS)
        each(c, name, SHAPES[1:2], ["2,{1,2;3,1}", "{1,2},{1;3}", "{1;3},{1;2},2", "D!E1:F2", "1,D!E1:F2"])
    for name in ("TOCOL", "TOROW"):
        each(c, name, ["(D!A1:B2,D!E1:F2)", "(D!A1:B2,D!E1)", "(D!I1:I2,D!E1)"], ["0", "1"], ["TRUE", "FALSE"])
    each(c, "TRIMRANGE", ["D!I1:I4", "D!I1"], ["0", "1", ""], ["0", "3"])
    each(c, "EXPAND", SHAPES + ODD, ["3", "4"])
    each(c, "EXPAND", SHAPES[:5], COUNTS)
    each(c, "EXPAND", SHAPES[:3] + ["5"], ["3", "4", "", "1"], COUNTS)
    each(c, "EXPAND", ["{1,2}", "D!A1:B2", "D!B3:C6"], ["3", "4", ""], ["3", "4", ""], ['"-"', "0", "", "D!I1", "#N/A", "{7,8}", "TRUE"])
    for area in ("D!A1:I12", "D!I1:I8", "D!H6:J12", "D!B4:C9", "D!A1:A8", "D!I1", "D!C1:I8", "{1,2;3,4}", '{"",1}', "5", "(D!A1:A2,D!A4)", *ODD):
        c.call("TRIMRANGE", [area], WIDE)
        each(c, "TRIMRANGE", [area], ["0", "1", "2", "3", "4", "-1", "1.9", '"1"', '"x"', "", "#N/A"])
        each(c, "TRIMRANGE", [area], ["0", "3", ""], ["0", "1", "2", "3", "4", "", "TRUE"])


def splits(c):
    """TEXTSPLIT and the texts around a delimiter."""
    texts = ['"a,b,,c"', '"a,b;c,d;e"', '"one two  three"', '"aXbxc"', '"abc"', '""', "1234", "TRUE", "D!D1:D3", '{"a,b","c,d,e"}', '",a,"', "D!I1", "#N/A"]
    marks = ['","', '"x"', '" "', '""', '{",",";"}', '{"b","bc"}', '"ab"', "2", "", "D!I1", "#N/A", '{",";" "}', '"R"']
    each(c, "TEXTSPLIT", texts, marks)
    each(c, "TEXTSPLIT", texts[:9], ['","', "", '" "', '{",","x"}'], ['";"', '""', '"x"', "", '{";","b"}', "#N/A"])
    each(c, "TEXTSPLIT", ['"a,b,,c"', '"a,,;,d;;e"', '"aXbxc"'], ['","', '"x"'], ['";"', ""], ["TRUE", "FALSE", "0", "1", '"x"', "", "#N/A", "2"])
    each(c, "TEXTSPLIT", ['"a,b;c;d,e,f"', '"aXbxc"'], ['","', '"x"'], ['";"', ""], ["TRUE", ""], ["0", "1", "2", "-1", "TRUE", '"x"', ""])
    each(c, "TEXTSPLIT", ['"a,b;c;d,e,f"'], ['","'], ['";"'], ["FALSE", ""], ["0", ""], ['"-"', "0", "", "#N/A", "TRUE", "{1,2}", "D!I1"])


def patterns(c):
    """Regular expressions."""
    texts = ['"abc123def456"', '"The cat sat on the mat"', '"a.b*c"', '""', '"AbcABC"', '"2021-03-04 and 2022-05-06"', '"line1\\nline2"', "12345", "TRUE",
             "D!D1:D8", "D!I1", "#N/A", '"ÄÖÜ äöü 中文"', '"aaa"', '"x"&CHAR(10)&"y"']
    rules = ['"[0-9]+"', '"cat"', '"^a"', '"$"', '"c$"', '"(\\d{4})-(\\d{2})"', '"(?i)ABC"', '"\\w+"', '"."', '"a*"', '"(a)|(b)"', '"[[:alpha:]]+"', '"\\bthe\\b"',
             '"(?<=c)\\d"', '"\\p{L}+"', '"("', '"[a"', '"(?<y>\\d+)"', '"\\s"', '"a{2}"', '"(.)\\1"', '"\\d+?"', '"x.y"', '"^y"', '""', "1", "TRUE", "D!I1", "#N/A",
             '{"a","b"}', '"\\x41"', '"[^a-z]"', '"(?=b)"', '"a++"', '"(?>a+)b"', '"\\Kb"', '"(?m)^y"', '"(?s)x.y"', '"\\Qa.b\\E"', '"\\R"', '"(?R)?a"']
    each(c, "REGEXTEST", texts, rules)
    each(c, "REGEXTEST", texts[:5], rules[:7], ["0", "1", "2", "-1", "0.9", "TRUE", '"1"', '"x"', "", "#N/A"])
    each(c, "REGEXEXTRACT", texts, rules)
    each(c, "REGEXEXTRACT", texts[:7], rules[:15], ["0", "1", "2"])
    each(c, "REGEXEXTRACT", texts[:2], rules[:3], ["3", "-1", "0.9", "TRUE", '"1"', '"x"', "", "#N/A"], ["0", "1", ""])
    each(c, "REGEXEXTRACT", texts[:5], rules[:8], ["0", "1", ""], ["0", "1", "2", "-1", "TRUE", '"x"', "", "#N/A"])
    each(c, "REGEXREPLACE", texts, rules, ['"#"'])
    news = ['""', '"[$0]"', '"$1-$2"', '"$2"', '"$9"', '"$$"', '"\\1"', '"${1}x"', '"$&"', '"\\$"', '"${y}"', '"$"', "7", "TRUE", "", "#N/A", '"\\n"', '"\\U$0"', '"$1x"', '"$10"']
    each(c, "REGEXREPLACE", texts[:6], ['"[0-9]+"', '"(\\d{4})-(\\d{2})"', '"(a)|(b)"', '"a*"', '"(?<y>\\d+)"', '"$"'], news)
    each(c, "REGEXREPLACE", texts[:6], rules[:8], ['"#"'], ["0", "1", "2", "-1", "-2", "9", "1.9", "TRUE", '"x"', "", "#N/A"])
    each(c, "REGEXREPLACE", ['"abcabc"'], ['"b"'], ['"a"', '"$9"'], ["1", "2", "5", "-5"])
    each(c, "REGEXREPLACE", texts[:5], ['"ABC"', '"THE"', '"A"'], ['"#"'], ["0", "1", ""], ["0", "1", "2", "", '"x"'])


def helpers(c):
    """Functions that call a LAMBDA for each part of an array."""
    one = ["LAMBDA(vx,vx+1)", "LAMBDA(vx,vx)", 'LAMBDA(vx,IF(vx>2,"big",vx))', "LAMBDA(vx,{1,2})", "LAMBDA(vx,SUM(vx))", "LAMBDA(vx,ISBLANK(vx))", "ABS", "SUM", "LAMBDA(1)",
           "LAMBDA(vx,vy,vx+vy)", "5", '"x"', "#N/A", "", "LAMBDA(vx,LAMBDA(vy,vx))", "LAMBDA(vx,1/0)", "LAMBDA(vx,ROWS(vx)*10+COLUMNS(vx))", "LAMBDA(vx,ISREF(vx))",
           "LAMBDA(vx,COUNTA(vx))", "LAMBDA(vx,MAX(vx)-MIN(vx))", "LAMBDA(vx,vx*{1,2})", "LAMBDA(vx,INDEX(vx,1))", "LEN", "NOTAFUNCTION"]
    arrays = SHAPES + ODD
    for name in ("MAP", "BYROW", "BYCOL"):
        each(c, name, arrays, one)
    each(c, "MAP", SHAPES[:5], SHAPES[:5] + ["#N/A", ""], ["LAMBDA(vx,vy,vx+vy)", "LAMBDA(vx,vy,vx&vy)", "LAMBDA(vx,vx)", "LAMBDA(vx,vy,vz,1)", "SUM", "ATAN2"])
    each(c, "MAP", ["{1,2,3}", "{1;2}"], ["{4,5,6}", "D!A1:C1"], ["{7,8,9}", "2"], ["LAMBDA(vx,vy,vz,vx+vy*vz)", "MAX"])
    singles = ["2", '"abc"', "TRUE", "D!A1", "D!I1", "{2}", "1+1", "#N/A"]
    each(c, "MAP", ["{1,2,3}", "D!A1:A3", "5"], singles, ["LAMBDA(vx,vy,vx&vy)"])
    each(c, "MAP", singles, ["{1,2,3}"], ["LAMBDA(vx,vy,vx&vy)"])
    each(c, "MAP", ["{1,2,3}", "D!A1:B3"], ["{1;2}", "{1,2}", "D!A1:A2"], ["LAMBDA(vx,vy,7)", 'LAMBDA(vx,vy,IFERROR(vx&vy,"e"))', "LAMBDA(vx,vy,{1,2})"])
    two = ["LAMBDA(vx,vy,vx+vy)", "LAMBDA(vx,vy,vx&vy)", "LAMBDA(vx,vy,vy)", "LAMBDA(vx,vy,VSTACK(vx,vy))", "LAMBDA(vx,vy,{1,2})", "SUM", "LAMBDA(vx,vx)", "LAMBDA(vx,vy,1/0)",
           "LAMBDA(vx,vy,IF(ISERROR(vy),vx,vx+1))", "LAMBDA(vx,vy,LAMBDA(vz,1))", "5", "#N/A", "", "MAX"]
    for name in ("REDUCE", "SCAN"):
        each(c, name, ["0", "", '"s"', "{1,2}", "D!I1", "#N/A", "D!A1:A2"], arrays, two[:6])
        each(c, name, ["0", ""], SHAPES[:5], two)
    each(c, "MAKEARRAY", ["2", "3", "1", "0", "-1", "1.9", '"2"', '"x"', "TRUE", "", "#N/A", "{1,2}", "D!I1"], ["2", "3", "0", "", '"x"', "#N/A"],
         ["LAMBDA(vx,vy,vx*10+vy)", "LAMBDA(vx,vy,{1,2})", "LAMBDA(vx,vx)", "SUM", "5"])
    each(c, "MAKEARRAY", ["2", "{1;2}", "{1,2,3}", "{1,-1}", "D!A1:A3"], ["2", "1.9", "1.0000000001", "D!A6", "{1,2}", "{1,0}", "D!A1:A3"],
         ["LAMBDA(vx,vy,vx*10+vy)", "LAMBDA(vx,vy,{1,2})"])
    each(c, "SCAN", [""], ["D!I1:J1", "D!I1:I3"], ["LAMBDA(vx,vy,VSTACK(vx,vy))", "LAMBDA(vx,vy,HSTACK(vx,vy))", "LAMBDA(vx,vy,{1,2})"])
    for body in ("ISOMITTED(vy)", "IF(ISOMITTED(vy),9,vy)", "ISOMITTED(vx)", "ISBLANK(vy)", "vx+vy", "ISOMITTED(1)"):
        for args in ("1", "1,2", "1,", ",", ",2", "D!I1,D!I1", "1,#N/A", "1,2,3"):
            c.add("ISOMITTED", f"=LAMBDA(vx,[vy],{body})({args})", WIDE)
    for formula in ("=ISOMITTED(1)", "=ISOMITTED()", "=ISOMITTED(D!A1)", "=LET(vx,1,ISOMITTED(vx))", "=LAMBDA([vx],ISOMITTED(vx))()", "=LAMBDA([vx],vy,ISOMITTED(vx))(1,2)",
                    "=MAP({1,2},LAMBDA(vx,[vy],ISOMITTED(vy)))", "=LET(vx,LAMBDA(vy,[vz],ISOMITTED(vz)),MAP({1,2},vx))"):
        c.add("ISOMITTED", formula, WIDE)


def groups(c):
    """GROUPBY and PIVOTBY."""
    one = ['{"b";"a";"b";"c"}', "{2;1;2;1}", "D!D1:D4", "D!B1:B4", "D!I1:I4", '{"b",1;"a",2;"b",2;"c",1}', '{"x";"b";"a";"b"}', '{"A";"a";1;"1"}', "{TRUE;1;FALSE;0}"]
    values = ["{1;2;3;4}", "D!A1:A4", "D!B1:B4", "D!C1:C4", "{1,10;2,20;3,30;4,40}", '{"v";1;2;3}', "D!I1:I4", "{1;2;3}", "5", "#N/A", ""]
    functions = ["SUM", "COUNTA", "MAX", "LAMBDA(vx,SUM(vx))", "LAMBDA(vx,ROWS(vx))", "LAMBDA(vx,vy,SUM(vx)/SUM(vy))", "LAMBDA(vx,{1,2})", "HSTACK(SUM,MAX)", "VSTACK(SUM,MAX)",
                 "PERCENTOF", "ARRAYTOTEXT", "LAMBDA(vx,1/0)", "5", "#N/A", ""]
    each(c, "GROUPBY", one, values[:7], functions[:4])
    each(c, "GROUPBY", one[:3], values, functions)
    marks = ["", "0", "1", "2", "3", "4", "-1", "TRUE", '"x"', "#N/A"]
    each(c, "GROUPBY", one[:1] + one[5:7], [values[0], values[4], values[5]], ["SUM"], marks)
    each(c, "GROUPBY", one[:1] + one[5:6], [values[0], values[4]], ["SUM"], ["", "3"], ["", "0", "1", "2", "3", "-1", "-2", "-3", '"x"', "1.9"])
    each(c, "GROUPBY", one[:1] + one[5:6], [values[0], values[4]], ["SUM"], ["0"], ["", "0", "2", "-1"], ["", "0", "1", "-1", "2", "-2", "3", "-3", "4", "9", "{1,-2}", "{-2;1}", '"x"', "1.9"])
    each(c, "GROUPBY", one[:1] + one[5:7], [values[0]], ["SUM"], ["0", "3"], ["0", "1"], [""],
         ["{TRUE;FALSE;TRUE;TRUE}", "{1;0;0;0}", "{0;0;0;0}", "{1;1;1}", "{1,1,1,1}", "TRUE", '"x"', "{1;0;#N/A;1}", ""])
    each(c, "GROUPBY", one[5:6], [values[0], values[4]], ["SUM", "PERCENTOF"], ["0"], ["1", "2"], ["", "1", "-3", "3"], [""], ["0", "1", "2", ""])
    across = ['{"q";"p";"p";"q"}', "{1;1;2;2}", "D!H1:H4", '{"q",1;"p",1;"p",2;"q",2}', "D!I1:I4", "{1;2}"]
    each(c, "PIVOTBY", one[:3] + one[5:6], across, [values[0], values[4], "D!A1:A4"], ["SUM", "LAMBDA(vx,ROWS(vx))"])
    each(c, "PIVOTBY", one[:2], across[:2], [values[0]], functions)
    each(c, "PIVOTBY", one[:1] + one[6:7], across[:1], [values[0], values[4], values[5]], ["SUM"], marks)
    each(c, "PIVOTBY", one[:1] + one[5:6], across[:1], [values[0]], ["SUM"], ["0"], ["", "0", "1", "2", "-1", "-2"], ["", "1", "-1", "2", "-2", "3"])
    each(c, "PIVOTBY", one[:1], across[:1] + across[3:4], [values[0]], ["SUM"], ["0"], [""], [""], ["", "0", "1", "2", "-1", "-2", "3"], ["", "1", "-1", "2", "-2", "3"])
    each(c, "PIVOTBY", one[:1], across[:1], [values[0]], ["SUM", "PERCENTOF"], ["0"], [""], [""], [""], [""], ["{TRUE;FALSE;TRUE;TRUE}", "{0;0;0;0}", "{1;1}", ""])
    each(c, "PIVOTBY", one[:1] + one[5:6], across[:1], [values[0]], ["PERCENTOF"], ["0"], [""], [""], [""], [""], [""], ["0", "1", "2", "3", "4", "5", "", '"x"'])


def tables(c):
    """Less common shapes of GROUPBY and PIVOTBY."""
    one, two, x = '{"b";"a";"b";"c"}', '{"b",1;"a",2;"b",2;"a",1}', '{"x";"b";"a";"b"}'
    v1, v2, v3, h1, h2 = "{1;2;3;4}", "{1,10;2,20;3,30;4,40}", "{1,10,5;2,20,6;3,30,7;4,40,8}", '{"v";1;2;3}', '{"v","w";1,5;2,6;3,7}'
    hs, vs = "HSTACK(SUM,MAX)", "VSTACK(SUM,MAX)"
    each(c, "GROUPBY", [one, two], [v1, v2, v3, h1, h2], [hs, vs, "HSTACK(SUM,MAX,COUNTA)", "HSTACK(SUM,LAMBDA(vx,ROWS(vx)))", "VSTACK(SUM,LAMBDA(vx,ROWS(vx)))", "HSTACK(SUM,SUM)", "HSTACK(SUM)"], ["", "0", "1", "2", "3"])
    each(c, "GROUPBY", [one, two], [v1, v2], [hs, vs], ["0"], ["", "2", "-1"], ["3", "-3", "-2"])
    each(c, "GROUPBY", [two], [v1, v2], ["SUM", "PERCENTOF"], ["0"], ["1", "2", "-2"], ["-4", "4", "{-1;-2}", "{2,-1}", "{1;1}", "{3;1}", "-3"], [""], ["", "1"])
    for k in ('{"b";#N/A;"b";"c"}', "D!C1:C4", "D!B3:B6", '{"b";"";"b";"c"}', "D!B5:B8", '{1;"1";1;TRUE}', '{"ä";"a";"z";"Ä"}', '{"a-b";"ab";"a b";"a_b"}', "{3;-1;2.5;3.0000000000000001}"):
        each(c, "GROUPBY", [k], [v1], ["SUM"], ["", "3"], ["", "0"], ["", "-1"])
        each(c, "PIVOTBY", [one], [k], [v1], ["SUM"])
    for a in ("TRUE", "{TRUE}", "1", "FALSE", '{"x";1;0;1}', "{TRUE;TRUE;TRUE;TRUE;TRUE}", "{1;1;1}", "{2;0;-1;0.5}"):
        each(c, "GROUPBY", [one, x], [v1, v2, h1], ["SUM"], ["0", "1", "3", ""], ["0"], [""], [a])
        each(c, "PIVOTBY", [one], ['{"q";"p";"p";"q"}'], [v1, h1], ["SUM"], ["0", "1"], ["0"], [""], ["0"], [""], [a])
    q, qq, q1 = '{"q";"p";"p";"q"}', '{"q",1;"q",2;"q",1;"q",2}', '{"q";"q";"q";"q"}'
    ab = '{"b";"a";"b";"a"}'
    each(c, "PIVOTBY", [ab], [q, q1], [v1, v2, v3], ["SUM"], ["0", "2"], [""], ["", "-2", "2"], ["", "0", "-1"], ["", "-2", "-1"])
    each(c, "PIVOTBY", [ab], [qq], [v1, v2], ["SUM"], ["0", "2", "3"], ["0", "1"], [""], ["", "0", "1", "2", "-1", "-2"])
    each(c, "PIVOTBY", [one, two], [q, q1], [v1, v2, h1, h2], [hs, vs, "HSTACK(SUM,SUM)"], ["", "0", "2", "3"], ["0"], [""], ["0", ""])
    each(c, "PIVOTBY", [ab, two], [q1, qq, '{"q",1;"p",1;"p",1;"q",1}'], [v1], ["PERCENTOF"], ["0"], ["0", "1", "2"], [""], ["0", "1", "2"], [""], [""], ["0", "1", "2", "3", "4"])
    each(c, "PIVOTBY", [one], [q], [v1, ""], ["SUM", ""], ["0", ""])
    each(c, "PIVOTBY", ["", one], ["", q], ["", v1], ["SUM"])
    each(c, "GROUPBY", ["", "5", "D!A1", "#N/A"], ["", "5", "D!A2"], ["SUM", ""])


def parts(c):
    """Pivots that are wider than a block, seen in parts, and tables without row or column fields."""
    one, q, qq = '{"b";"a";"b";"c"}', '{"q";"p";"p";"q"}', '{"q",1;"q",2;"q",1;"q",2}'
    v1, v2, v3, h1 = "{1;2;3;4}", "{1,10;2,20;3,30;4,40}", "{1,10,5;2,20,6;3,30,7;4,40,8}", '{"v";1;2;3}'
    forms = []
    for v in (v1, v2, h1):
        for h in ("", "0", "2", "3"):
            for d in ("0", "", "2"):
                forms.append(f'PIVOTBY({one},{q if d != "2" else qq},{v},VSTACK(SUM,MAX),{h},0,,{d})')
    for v in (v2, v3):
        for cd in ("", "-1", "2", "-2"):
            for h in ("0", "2"): forms.append(f'PIVOTBY({one},{qq},{v},SUM,{h},0,,{cd})'); forms.append(f'PIVOTBY({one},{qq},{v},HSTACK(SUM,MAX),{h},0,,{cd})')
    forms.append(f'PIVOTBY({one},{q},{v3},SUM,0,0)'); forms.append(f'PIVOTBY({one},{q},{v3},SUM,0,0,,-1)')
    for v in (v2, v3):
        for o in ("3", "-3", "-2", "2"): forms += [f'PIVOTBY({{"b";"a";"b";"a"}},{q},{v},SUM,0,0,{o})', f'PIVOTBY({{"b";"a";"b";"a"}},{q},{v},SUM,0,0,,,{o})', f'PIVOTBY({{"b";"a";"b";"a"}},{q},{v},SUM,0,0,,0,{o})']
    for f in forms:
        for g in (f"ROWS({f})*100+COLUMNS({f})", f"TAKE({f},8,8)", f"TAKE(DROP({f},,8),8)", f"DROP({f},8)"): c.add("PIVOTBY", "=" + g, (8, 8))
    for f in (f"GROUPBY(,{v1},SUM)", f"GROUPBY(,{v1},SUM,2)", f"GROUPBY(,{h1},SUM)", f"GROUPBY(,{h1},SUM,3)", f"GROUPBY(,{v2},SUM,,0)", f"GROUPBY(,{v2},HSTACK(SUM,MAX))", f"GROUPBY(,{v2},VSTACK(SUM,MAX))", "GROUPBY(,,SUM)", f"GROUPBY(,{v1},SUM,,,1)",
              f"GROUPBY(,{v1},SUM,,1)", f"PIVOTBY(,{q},{v1},SUM,2)", f"PIVOTBY({one},,{v1},SUM,2)", f"PIVOTBY({one},,{v2},SUM,,,-2)", f"PIVOTBY(,{q},{v2},SUM)", f"PIVOTBY({one},,{h1},SUM,3)", f"PIVOTBY(,{q},{v1},SUM,,0)", f"PIVOTBY({one},,{v1},PERCENTOF,,,,,,,1)", f"PIVOTBY(,{q},{v1},PERCENTOF)"):
        c.add("GROUPBY", "=" + f, (8, 8))


GROUPS = (shapes, splits, patterns, helpers, groups, tables, parts)
