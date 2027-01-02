"""Functions as values, what functions read where they are given one, and the order of pivot tables."""
import csv
import re

from excel_cases import ROOT


def values(c):
    """Functions and LAMBDAs as values."""
    W = (8, 8)
    def a(f): c.add("LAMBDA", "=" + f, W)
    for v in ("LAMBDA(1)", "LAMBDA(vx,vx)", "SUM"):
        for f in ("TYPE", "ISERROR", "ISERR", "ISNA", "ISNUMBER", "ISTEXT", "ISNONTEXT", "ISLOGICAL", "ISBLANK", "ISREF", "ISFORMULA", "ERROR.TYPE",
            "N", "T", "SUM", "COUNT", "COUNTA", "MAX", "AND", "NOT", "LEN", "ABS", "ROWS", "COLUMNS",
                  "CONCAT", "ARRAYTOTEXT", "VALUETOTEXT", "TRANSPOSE", "TOCOL", "UNIQUE", "ISOMITTED", "SINGLE"): a(f"{f}({v})")
        for f in ("{v}+1", "1+{v}", "-{v}", "+{v}", "{v}%", "{v}&\"a\"", "{v}=1", "{v}={v}", "{v}>1", "IF({v},1,2)", "IF(TRUE,{v},1)",
            "IF(FALSE,{v},1)", "IFERROR({v},5)", "IFNA({v},5)", "IFERROR(1/0,{v})", "IFS(TRUE,{v})", "SWITCH(1,1,{v})",
                  "SWITCH({v},1,2)", "CHOOSE(1,{v})", "SUM({v},1)", "VSTACK({v},1)", "HSTACK(1,{v})", "INDEX({v},1)", "LET(vy,{v},1)",
                      "LET(vy,{v},vy)", "LET(vy,{v},TYPE(vy))", "LET(vy,{v},vy(3))", "IF(TRUE,{v},1)(4)", "CHOOSE(2,1,{v})(4)", "({v})(4)",
                  "MAP({{1,2}},LAMBDA(vy,{v}))", "REDUCE({v},{{1,2}},LAMBDA(vx,vy,vx))", "REDUCE({v},{{1,2}},LAMBDA(vx,vy,vy))",
                      "REDUCE({v},{{1,2}},LAMBDA(vx,vy,TYPE(vx)))", "REDUCE(0,{{1,2}},LAMBDA(vx,vy,{v}))", "REDUCE(0,{{1,2}},LAMBDA(vx,vy,{v}))(4)",
                  "SCAN({v},{{1,2}},LAMBDA(vx,vy,vy))", "SCAN({v},{{1,2}},LAMBDA(vx,vy,TYPE(vx)))", "SCAN(0,{{1,2}},LAMBDA(vx,vy,{v}))",
                      "BYROW({v},SUM)", "MAP({v},LAMBDA(vx,TYPE(vx)))", "FILTER({{1,2}},{v})", "XLOOKUP(5,{{1,2}},{{3,4}},{v})", "TAKE({v},1)",
                          "ISREF(({v}))"): a(f.format(v=v))
    for f in ("IF", "IFERROR", "MAP", "REDUCE", "INDIRECT", "XLOOKUP", "FILTER", "CHOOSE", "ABS", "PI", "TRUE", "ROW", "COLUMN",
        "NOTAFUNCTION", "VSTACK", "GROUPBY", "ISOMITTED", "OFFSET", "INDEX"):
        a(f); a(f"TYPE({f})"); a(f"LET(vf,{f},vf(1,2,3))"); a(f"LET(vf,{f},vf(1,2))"); a(f"LET(vf,{f},vf(1))"); a(f"LET(vf,{f},vf())")
    for f in ("LAMBDA(vf,vf(3,4))(SUM)", "LAMBDA(vf,vf(D!A1:A3))(ROWS)", "LET(vf,SUM,vf(D!A1:A3,1))", "LET(vf,ABS,vf({-1,2}))",
        "LET(vf,ABS,vf(-1,2))", "LET(vf,ROW,vf(D!A5))", "LET(vf,INDEX,ISREF(vf(D!A1:A3,2)))", "LET(vf,OFFSET,SUM(vf(D!A1,1,0,2)))",
            "LET(vf,CONCAT,MAP({1,2},LAMBDA(vx,vf(vx,\"a\"))))",
              "LET(vf,LAMBDA(vg,vx,vg(vx)),vf(ABS,-3))", "LET(vf,LAMBDA(vg,vx,vg(vx)),vf(LAMBDA(vy,vy*2),-3))", "LET(vs,SUM,MAP({1,2},vs))",
                  "LET(vs,SUM,BYROW({1,2;3,4},vs))", "LET(vs,SUM,GROUPBY({1;2;1},{1;2;3},vs))",
              "LET(vs,HSTACK(SUM,MAX),GROUPBY({1;2;1},{1;2;3},vs))", "GROUPBY({1;2;1},{1;2;3},IF(TRUE,SUM,MAX))", "MAP({1,2},IF(TRUE,ABS,1))",
                  "REDUCE(LAMBDA(vx,vx),{1,2},LAMBDA(vx,vy,LAMBDA(vz,vx(vz)+vy)))(10)",
                      "LET(vc,LAMBDA(vf,vg,LAMBDA(vx,vg(vf(vx)))),vc(ABS,SQRT)(-16))", "SUM(SUM,1)", "{1,2}&SUM"): a(f)


def invoked(c):
    """Brackets after anything, and functions that are handed on."""
    for f in ("5", '"a"', "TRUE", "D!B5", "D!A1", "{1,2}", "D!A1:A3", "#N/A", "", "1/0"):
        for g in ("vf(1)", "vf()", "vf(1/0)"): c.add("LAMBDA", f"=LET(vf,{f or 'D!Z99'},{g})", (8, 8))
    for f in ("TYPE(+SUM)", "TYPE(-SUM)", "TYPE((SUM))", "TYPE(IF(TRUE,SUM))", "TYPE(IF({TRUE,FALSE},SUM,1))", "IF({TRUE,FALSE},SUM,1)",
        "TYPE(CHOOSE({1,2},SUM,1))", "TYPE(VSTACK(SUM,1))", "TYPE(INDEX(VSTACK(SUM,1),1))", "INDEX(VSTACK(SUM,1),1)(3)",
              "SWITCH(SUM,1,2,3)", "SWITCH(1,SUM,2,3)", "SWITCH(SUM,SUM,2,3)", "SWITCH(2,1,5,SUM)(4)", "IFS(SUM,1)", "IFS(FALSE,1,SUM,2)",
                  "IFS(FALSE,SUM,TRUE,2)", "CHOOSE(SUM,1)", "IFERROR(#N/A,SUM)(1,2)", "IFERROR(SUM,1)(1,2)", "IFNA(#N/A,SUM)(1,2)",
                      "XLOOKUP(9,{1,2},{3,4},SUM)(1,2)",
              "FILTER({1,2},{0,0},SUM)(1,2)", "FILTER({1,2},{0,0},SUM)", "1/0+SUM", "SUM+1/0", "#N/A+SUM", "SUM&#N/A", "{1,2}+SUM",
                  "MAP({1,0},{3,4},{5,6},IF)", "MAP({1,2},{5,6},IFERROR)", "MAP({1,2},{5,6},CHOOSE)", "MAP({2,1},{5,6},{7,8},CHOOSE)",
                      "MAP({1,2},MAP)", "BYROW({1,2;3,4},FILTER)", "MAP({1,2},ISOMITTED)",
              'MAP({"D!A1","D!A2"},INDIRECT)', "BYROW({1,2;3,4},MAP)", "MAP({1,2},LET)", "MAP({1,2},LAMBDA)", "REDUCE(,{1,2},IF)",
                  "REDUCE(0,{1,2},IFERROR)", "REDUCE(0,{1,2},XLOOKUP)", "MAP({1,2},PI)", "MAKEARRAY(2,2,SUM)", "MAKEARRAY(2,2,IF)", "MAP({1,2},TRUE)",
              "LET(vf,MAP,vf({1,2},LAMBDA(vx,vx+1)))", "LET(vf,REDUCE,vf(0,{1,2},SUM))", "LET(vf,GROUPBY,vf({1;2;1},{1;2;3},SUM))",
                  "LET(vf,XLOOKUP,vf(5,{1,2},{3,4},9))", "LET(vf,XLOOKUP,vf(1,{1,2},{3,4}))",
                      'LET(vf,INDIRECT,vf("D!A1"))', "LET(vf,IF,vf(TRUE,SUM,1)(7))", "LET(vf,IF,vf(1,,3))", "LET(vf,IF,vf(0,5))",
                          "LET(vf,IFS,vf(0,5,1,6))", "LET(vf,SWITCH,vf(2,1,5,2,6))",
              "LET(vf,ISOMITTED,vf(,))", "LAMBDA([vx],LET(vf,ISOMITTED,vf(vx)))()", "LET(vf,SUM,vf(,))", "LET(vf,SUM,vf(1,,2))",
                  "LET(vf,COUNTA,vf(1,,2))", "LET(vf,SUMIF,vf(D!A1:A3,1))", "LET(vf,SUMIF,vf({1,2},1))", "LET(vf,COUNTIF,vf(D!A1:A3,1))",
                      "TYPE(HYPERLINK)", "LET(vf,LAMBDA(vx,vx),vf(1,2))", "LET(vf,LAMBDA(vx,vx),vf())",
              "TYPE(LAMBDA(vx,SUM)(1))", "LAMBDA(vx,SUM)(1)(2,3)", "LAMBDA(vx,MAX)(1)(2,3)", "ROWS(VSTACK(SUM,MAX))", "COUNTA(VSTACK(SUM,MAX))",
                  "ISERROR(VSTACK(SUM,1))", "IFERROR(VSTACK(SUM,1),9)", "SUM(VSTACK(SUM,1))", "VSTACK(SUM,1)+1", "ARRAYTOTEXT(VSTACK(SUM,1))",
                      "ERROR.TYPE(VSTACK(SUM,1))", "MAP(VSTACK(SUM,MAX),LAMBDA(vx,vx(1,2)))", "MAP(VSTACK(SUM,MAX),LAMBDA(vx,TYPE(vx)))",
              "REDUCE(1,VSTACK(SUM,MAX),LAMBDA(vx,vy,vy(vx,5)))", "@SUM", "TYPE(@SUM)", "SUM:SUM", "TEXTJOIN(\",\",TRUE,SUM)", "VALUETOTEXT(SUM,1)",
                  "ARRAYTOTEXT(SUM,1)", "VALUETOTEXT(LAMBDA(vx,vx+1),1)", "VALUETOTEXT(LET(vf,SUM,vf))", "VALUETOTEXT(XLOOKUP)",
                      "VALUETOTEXT(STDEV.S)", "VALUETOTEXT(LAMBDA(vx,SUM)(1))", "VALUETOTEXT(VSTACK(SUM,1))",
              "SCAN(SUM,{1,2},LAMBDA(vx,vy,vx))", "REDUCE(SUM,{1,2},LAMBDA(vx,vy,vx))(3,4)", "REDUCE(SUM,{1,2},SUM)", "REDUCE(SUM,{1,2},TYPE)",
                  "REDUCE(SUM,{1,2},IFERROR)", "MAP(SUM,TYPE)", "MAP(SUM,LAMBDA(vx,vx(3)))", "MAP({1,2},SUM,LAMBDA(vx,vy,vy(vx)))",
                      "BYROW(SUM,LAMBDA(vx,TYPE(vx)))", "BYCOL(SUM,LAMBDA(vx,TYPE(vx)))", "MAKEARRAY(SUM,1,LAMBDA(vx,vy,1))", "GROUPBY(SUM,{1},SUM)",
                          "GROUPBY({1;2},SUM,SUM)", "GROUPBY({1;2},{1;2},SUM,SUM)",
              "IF(SUM,1)", "IF(FALSE,1,SUM)(2)", "AND(SUM,FALSE)", "OR(TRUE,SUM)", "SUMPRODUCT(SUM)", "AVERAGE(SUM,1)", "SORT(SUM)",
                  "SORT(VSTACK(3,SUM,1))", "UNIQUE(VSTACK(SUM,SUM))", "TAKE({1,2},,SUM)", "DROP(SUM,1)", "ISREF(SUM)", "AREAS(SUM)",
                      "FORMULATEXT(SUM)", "SHEET(SUM)", "N(VSTACK(SUM,1))", "LET(vx,SUM,vx)+1", "LET(vx,SUM,vy,vx,vy(1,2))", "SUM()",
                          "LET(vx,1,vx(2))"): c.add("LAMBDA", "=" + f, (8, 8))


def samples():
    """One call of each function that always gives the same answer."""
    with (ROOT / "bench/office/excel_functions.tsv").open(encoding="utf-8", newline="") as src:
        for _, name, formula in csv.reader(src, delimiter="\t", quoting=csv.QUOTE_NONE):
            match = re.fullmatch(r"=([A-Z0-9.]+)\((.+)\)", formula)
            if match and match[1] == name and "LAMBDA" not in formula and name not in ("LET", "RANDBETWEEN", "RANDARRAY"):
                yield name, arguments(match[2])


def arguments(text):
    parts, depth, quoted, last = [], 0, False, 0
    for i, char in enumerate(text):
        quoted ^= char == '"'
        if not quoted:
            depth += (char in "({") - (char in ")}")
            if char == "," and not depth:
                parts.append(text[last:i])
                last = i + 1
    return [*parts, text[last:]]


def given(c):
    """A function in place of each argument of every function."""
    for name, args in samples():
        for i in range(len(args)):
            c.add(name, f"={name}({','.join([*args[:i], 'ABS', *args[i + 1:]])})", (8, 8))


def counted(c):
    """Every function called by another name with up to five arguments."""
    # Alone, LOG10 is a cell. The other three lose their prefix in a file.
    for name in sorted({name for name, _ in samples()} - {"LOG10", "NOW", "TODAY", "SHEET", "ISO.CEILING", "NETWORKDAYS.INTL", "WORKDAY.INTL"}):
        for count in range(6):
            c.add(name, f"=LET(vf,{name},vf({','.join(['1'] * count)}))", (8, 8))


def ordered(c):
    """Pivot tables that follow their totals, and the first error among the arguments."""
    R, Q = '{"b";"a";"c";"a";"b"}', '{"q";"p";"r";"p";"q"}'
    for v in ("{9;1;2;1;9}", "{9,5;1,6;2,4;1,6;9,5}"):
        for r, k in (("0", "0"), ("0", "1"), ("1", "0"), ("1", "1"), ("-1", "0"), ("0", "-1"), ("-1", "-1"), ("", "")):
            for o in ("2", "-2", "3", "-3", "1", "-1"):
                c.call("PIVOTBY", [R, Q, v, "SUM", "0", r, o, k], (8, 8)); c.call("PIVOTBY", [R, Q, v, "SUM", "0", r, "", k, o], (8, 8))
    two = '{"q",1;"p",1;"r",2;"p",2;"q",1}'
    for k in ("0", "1", "2", "-2", ""):
        for r in ("0", "1"):
            for o in ("3", "-3", "{-1;2}", "-2"):
                c.call("PIVOTBY", [R, two, "{9;1;2;1;9}", "SUM", "0", r, "", k, o], (8, 8)); c.call("PIVOTBY", [two, Q, "{9;1;2;1;9}", "SUM", "0",
                    k, o, r], (8, 8))
    for rel in ("0", "1", "2", "3", "4"):
        for o in ("2", "-2"):
            for k in ("0", "1"):
                c.call("PIVOTBY", [R, Q, "{9;1;2;1;8}", "PERCENTOF", "0", "1", o, k, "", "", rel], (8, 8)); c.call("PIVOTBY", [R, Q, "{9;1;2;1;8}",
                    "PERCENTOF", "0", "1", "", k, o, "", rel], (8, 8))
            c.call("PIVOTBY", [two, Q, "{9;1;2;1;8}", "PERCENTOF", "0", "1", "3" if o == "2" else "-3", "1", "", "", rel], (8, 8)); c.call("PIVOTBY",
                [R, two, "{9;1;2;1;8}", "PERCENTOF", "0", "1", "", "1", "3" if o == "2" else "-3", "", rel], (8, 8))
    for f in ("ABS", "LAMBDA(vx,ABS(vx))", "LAMBDA(vx,vx)", "LAMBDA(vx,vx*2)", "LAMBDA(vx,INDEX(vx,1))", "LAMBDA(vx,{5})", "LAMBDA(vx,-vx)",
        "LAMBDA(vx,TAKE(vx,1))", "LAMBDA(vx,UNIQUE(vx))", "LAMBDA(vx,IF(TRUE,vx))", "LAMBDA(vx,LEN(vx))", "LAMBDA(vx,vx&\"a\")", "LEN", "TRANSPOSE",
              "UNIQUE", "ROWS", "ISNUMBER", "N", "T", "ARRAYTOTEXT", "TOCOL", "TAKE", "AND", "TYPE", "ROW", "LARGE", "MODE.SNGL", "STDEV.S",
                  "ISBLANK", "SQRT", "TEXTJOIN", "INDEX", "EFFECT", "PI", "RAND", "FACT", "MEDIAN", "NOT", "ISERROR", "CONCAT",
                      "LAMBDA(vx,LAMBDA(vy,1))", "LAMBDA(vx,SUM)"):
        c.call("GROUPBY", ["{1;2;1;3;2}", "D!E1:E5", f], (8, 8)); c.call("BYROW", ["{1;2;3}", f], (8, 8)); c.call("BYCOL", ["{1,-2,3}", f], (8, 8))
    bad = ["4", "5", '"x"', "#N/A", "1/0"]
    for x in bad:
        for y in bad:
            c.call("GROUPBY", ["{1;2;1}", "{1;2;3}", "SUM", x, y], (8, 8)); c.call("GROUPBY", ["{1;2;1}", "{1;2;3}", x, "0",
                y], (8, 8)); c.call("GROUPBY", ["{1;2;1}", "{1;2}", "SUM", "0", "0", x if x[0] in "#1" else "1", y], (8, 8)); c.call("GROUPBY",
                    [x, "{1;2;3}", y], (8, 8))
            c.call("PIVOTBY", ["{1;2;1}", "{1;2;1}", "{1;2;3}", "SUM", "0", x, "", y], (8, 8)); c.call("PIVOTBY", ["{1;2;1}", x, "{1;2;3}", "SUM",
                "0", "0", "0", "0", "0", "", y], (8, 8))
    R = '{"b";"a";"c";"a";"b";"c";"a";"b"}'
    for two in ('{"q",1;"p",1;"r",2;"p",2;"q",3;"r",1;"p",3;"q",2}', '{1,"y";2,"x";1,"x";2,"y";3,"x";3,"y";1,"y";2,"x"}'):
        for v in ("{9;1;2;4;3;7;5;6}", "{1;8;2;4;3;7;5;6}"):
            for k in ("0", "1", "-1"):
                for r in ("0", "1"):
                    for o in ("3", "-3", "{-1;2}", "{-1;-2}", "2", "-2", "1", "-1"):
                        c.call("PIVOTBY", [R, two, v, "SUM", "0", r, "", k, o], (8, 8)) if k == "0" else c.call("DROP",
                            [f"PIVOTBY({R},{two},{v},SUM,0,{r},,{k},{o})", "0", "-3"], (8, 8))
                        c.call("PIVOTBY", [two, R, v, "SUM", "0", k, o, r], (8, 8)) if k == "0" else c.call("DROP",
                            [f"PIVOTBY({two},{R},{v},SUM,0,{k},{o},{r})", "-3"], (8, 8))
    for v in ("{9,1;1,2;2,9;4,1;3,3;7,2;5,0;6,8}",):
        for o in ("2", "-2", "3", "-3"):
            for r in ("0", "1"):
                c.call("PIVOTBY", [R, '{"q";"p";"r";"p";"q";"r";"p";"q"}', v, "SUM", "0", r, "", "0", o], (8, 8)); c.call("PIVOTBY",
                    ['{"q";"p";"r";"p";"q";"r";"p";"q"}', R, v, "SUM", "0", r, o, "0"], (8, 8))


def single(c):
    """Arrays of one cell, which GROUPBY refuses and TYPE tells from values."""
    for f in ("LAMBDA(vx,TAKE(vx,1))", "LAMBDA(vx,TAKE(vx,1,1)+0)", "LAMBDA(vx,INDEX(vx,1)+0)", "LAMBDA(vx,INDEX(vx,1,1))",
        "LAMBDA(vx,UNIQUE({1;1}))", "LAMBDA(vx,{5}+1)", "LAMBDA(vx,SUM({5}))", "LAMBDA(vx,MAX(vx)*{2})", "LAMBDA(vx,SEQUENCE(1))",
            "LAMBDA(vx,FILTER(vx,{1;0}))", "LAMBDA(vx,XLOOKUP(1,{1},{7}))", "LAMBDA(vx,XLOOKUP({1},{1},{7}))",
              "LAMBDA(vx,VLOOKUP(1,{1,2},2))", "LAMBDA(vx,IF({TRUE},1,2))", "LAMBDA(vx,IF(TRUE,{1},2))", "LAMBDA(vx,IFERROR({1},2))",
                  "LAMBDA(vx,CHOOSE({1},1))", "LAMBDA(vx,SWITCH({1},1,2))", "LAMBDA(vx,LET(vy,{1},vy))", "LAMBDA(vx,D!A1)", "LAMBDA(vx,D!A1+0)",
                      "LAMBDA(vx,D!A1:A1)", "LAMBDA(vx,OFFSET(D!A1,{0},0))", "LAMBDA(vx,OFFSET(D!A1,0,0))", "LAMBDA(vx,MMULT({1},{1}))",
                          "LAMBDA(vx,MUNIT(1))", "LAMBDA(vx,REDUCE(0,vx,SUM))", "LAMBDA(vx,MAP({1},ABS))", "LAMBDA(vx,BYROW({1},SUM))",
                              "LAMBDA(vx,MAKEARRAY(1,1,SUM))",
              "LAMBDA(vx,TEXTSPLIT(\"a\",\",\"))", "LAMBDA(vx,REGEXEXTRACT(\"a\",\"a\"))", "LAMBDA(vx,REGEXEXTRACT(\"a\",\"a\",1))",
                  "LAMBDA(vx,MODE.MULT({1;1;2}))", "LAMBDA(vx,FREQUENCY({1},{}))", "LAMBDA(vx,SORT({1}))", "LAMBDA(vx,TRANSPOSE({1}))",
                      "LAMBDA(vx,LINEST({1;2},,FALSE))", "LAMBDA(vx,CONCAT(vx)&\"\")", "LAMBDA(vx,TEXT({1},\"0\"))", "LAMBDA(vx,ROUND({1.2},0))",
                          "LAMBDA(vx,@{5})", "LAMBDA(vx,SUM(vx)%)", "LAMBDA(vx,ROWS({1}))", "LAMBDA(vx,ISNUMBER({1}))", "LAMBDA(vx,N({1}))",
                              "LAMBDA(vx,T({1}))"):
        c.call("GROUPBY", ["{1;2;1}", "{1;2;3}", f, "0", "0"], (8, 8))
    for f in ("{5}", "{5}+1", "ABS({5})", "TAKE({1,2},1,1)", "SEQUENCE(1)", "UNIQUE({1;1})", "INDEX({5},1)", "{5}", "LEN({5})", "SORT({5})",
        "TEXT({1},\"0\")", "D!A1", "D!A1+1", "MAP({1},ABS)", "FILTER({1,2},{1,0})", "XLOOKUP({1},{1},{7})", "IF({TRUE},1,2)", "ROUND({5},1)",
            "ISNUMBER({1})", "VLOOKUP({1},{1,2},2)", "MMULT({1},{1})", "-{5}", "BYROW({1,2},SUM)"):
        c.add("TYPE", f"=TYPE({f})", (1, 1)); c.add("SUM", f"=COUNT(({f})&\"\")", (1, 1))


GROUPS = (values, invoked, given, counted, ordered, single)
