use eoc_table::formula::{ErrorKind, from_open_formula, parse, to_open_formula};

#[test]
fn open_formula_rewrites_tokens_without_touching_strings_or_gaps() {
    for (a1, open) in [
        ("=SUM(A1,$B$2)", "of:=SUM([.A1];[.$B$2])"),
        ("=A1#", "of:=COM.MICROSOFT.ANCHORARRAY([.A1])"),
        ("=SUM(A1#)", "of:=SUM(COM.MICROSOFT.ANCHORARRAY([.A1]))"),
        ("=@A1", "of:=COM.MICROSOFT.SINGLE([.A1])"),
        ("=@A1:A5", "of:=COM.MICROSOFT.SINGLE([.A1:.A5])"),
        ("=SUM(A:A,$2:4)", "of:=SUM([.A:.A];[.$2:.4])"),
        ("=SUM('初''版'!$A2:B$3)", "of:=SUM([$'初''版'.$A2:.B$3])"),
        ("=SUM('S1:S3'!A1:B4)", "of:=SUM([$'S1'.A1:$'S3'.B4])"),
        ("=S!Rate + Rate + A.B", "of:=$'S'.Rate + Rate + $$'A.B'"),
        ("=IF(A1<=1,TRUE,FALSE)", "of:=IF([.A1]<=1;TRUE();FALSE())"),
        ("=IF(A1,,#REF!)", "of:=IF([.A1];;[#REF!])"),
        (
            r#"=SUM({1,-2;3,4},"A1;[]""x",{TRUE,#N/A})"#,
            r#"of:=SUM({1;-2|3;4};"A1;[]""x";{TRUE();#N/A})"#,
        ),
        (
            "=SUM((A1,B2),C1:C3 A1:D1)",
            "of:=SUM(([.A1]~[.B2]);[.C1:.C3]![.A1:.D1])",
        ),
        ("='[../Book.ods]S'!$A$1", "of:=['../Book.ods'#$'S'.$A$1]"),
    ] {
        assert_eq!(to_open_formula(a1).unwrap(), open, "{a1}");
        assert_eq!(from_open_formula(open).unwrap(), a1, "{open}");
    }
}

#[test]
fn direct_import_normalizes_only_the_required_syntax() {
    // In A1, `x:S!A1` is the cell A1 of the sheets x to S.
    for source in ["x:[S.A1]", "of:=SUM(x:['S'.A1])"] {
        assert_eq!(
            from_open_formula(source).unwrap_err().kind,
            ErrorKind::Unrepresentable,
            "{source}"
        );
    }
    assert_eq!(from_open_formula("[S.A1]:[S.B2]").unwrap(), "=S!A1:S!B2");
    assert_eq!(
        from_open_formula("SUM([.A1];[.B1])").unwrap(),
        "=SUM(A1,B1)"
    );
    assert_eq!(from_open_formula("=[S.$A1:.B$2]").unwrap(), "=S!$A1:B$2");
    assert_eq!(to_open_formula("a1+.5+1.").unwrap(), "of:=[.A1]+0.5+1.0");
    let a1 = from_open_formula("of:=SUM([.A1]~[.B2]~[.C3];42)").unwrap();
    assert_eq!(a1, "=SUM((A1,B2,C3),42)");
    assert_eq!(parse(&a1).unwrap().references().len(), 3);
    assert_eq!(
        from_open_formula("of:=SUM([S.A1:T.A2])").unwrap(),
        "=SUM('S:T'!A1:A2)"
    );
}

#[test]
fn nonportable_constructs_and_bad_offsets_are_reported() {
    for source in [
        "=TabA[K]",
        "=[1]S!A1",
        "{=SUM(A1)}",
        "=_xlfn.UNKNOWN(A:A,B:B)",
    ] {
        assert_eq!(
            to_open_formula(source).unwrap_err().kind,
            ErrorKind::Unrepresentable,
            "{source}"
        );
    }
    for source in [
        "of:=[.A1:.2]",
        "of:=SUM([.A1]",
        "of:=[.$XFE1]",
        "of:=[S.A1",
        "of:=A1",
        "of:={1;2|3}",
    ] {
        let e = from_open_formula(source).unwrap_err();
        assert!(source.get(e.bytes).is_some(), "{source}");
    }
    let source = "of:=SUM([$'初'.$A$0])";
    let e = from_open_formula(source).unwrap_err();
    assert_eq!(e.kind, ErrorKind::InvalidReference);
    assert_eq!(&source[e.bytes], "$A$0");
}

#[test]
fn extension_prefixes_and_bound_parameters_only_affect_their_tokens() {
    for (excel, open, plain) in [
        (
            "=_xlfn.FILTER(A:A,B:B)",
            "of:=COM.MICROSOFT.FILTER([.A:.A];[.B:.B])",
            "=FILTER(A:A,B:B)",
        ),
        (
            "=_xlfn._xlws.SORT(A1:B4)",
            "of:=COM.MICROSOFT.SORT([.A1:.B4])",
            "=SORT(A1:B4)",
        ),
        (
            "=_xlfn.LET(_xlpm.x,2,_xlpm.y,_xlpm.x+1,_xlpm.y)",
            "of:=COM.MICROSOFT.LET(_xlpm.x;2;_xlpm.y;_xlpm.x+1;_xlpm.y)",
            "=LET(x,2,y,x+1,y)",
        ),
        (
            r#"=_xlfn.IFNA(_xlfn.STDEV.S(A:A),"COM.MICROSOFT.LET(")"#,
            r#"of:=IFNA(STDEV([.A:.A]);"COM.MICROSOFT.LET(")"#,
            r#"=IFNA(STDEV(A:A),"COM.MICROSOFT.LET(")"#,
        ),
        ("=_xlfn.MUNIT(2)", "of:=MUNIT(2)", "=MUNIT(2)"),
        (
            "=_xlfn.MAP({1,2},_xlfn.LAMBDA(_xlpm.vx,_xlpm.vx+1))",
            "of:=COM.MICROSOFT.MAP({1;2};COM.MICROSOFT.LAMBDA(_xlpm.vx;_xlpm.vx+1))",
            "=MAP({1,2},LAMBDA(vx,vx+1))",
        ),
        (
            "=_xlfn.BYCOL({1,2;3,4},_xleta.SUM)",
            "of:=COM.MICROSOFT.BYCOL({1;2|3;4};_xleta.SUM)",
            "=BYCOL({1,2;3,4},SUM)",
        ),
        (
            "=COM.MICROSOFT.X_UNKNOWN(1)",
            "of:=COM.MICROSOFT.X_UNKNOWN(1)",
            "=COM.MICROSOFT.X_UNKNOWN(1)",
        ),
    ] {
        assert_eq!(to_open_formula(excel).unwrap(), open);
        assert_eq!(from_open_formula(open).unwrap(), plain);
    }
    // Excel 16.0.20625 writes the prefix for LET too. Of a file without it, it keeps the value and loses the formula.
    assert_eq!(
        to_open_formula("=_xlfn.LET(_xlpm.x,1,_xlpm.x)+_xlpm.x").unwrap(),
        "of:=COM.MICROSOFT.LET(_xlpm.x;1;_xlpm.x)+$$'_xlpm.x'"
    );
}
