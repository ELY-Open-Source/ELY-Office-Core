use eoc_model::{CalculatedValue::Number, CellAddress, CellValue};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    formula::{
        ErrorKind, ExpressionKind as Expr, Unary, from_excel_formula, from_open_formula, parse,
        shift, to_excel_formula, to_open_formula,
    },
    workbook::new_workbook,
};

#[test]
fn explicit_symbols_use_storage_calls_without_rewriting_syntax_inside_other_tokens() {
    for (a1, stored) in [
        ("=SUM(A1#)", "=SUM(_xlfn.ANCHORARRAY(A1))"),
        ("=@A1:A5", "=_xlfn.SINGLE(A1:A5)"),
        ("=A1:A10+@A1:A10", "=A1:A10+_xlfn.SINGLE(A1:A10)"),
        ("=@A1#", "=_xlfn.SINGLE(_xlfn.ANCHORARRAY(A1))"),
        (
            "=@@A1##",
            "=_xlfn.SINGLE(_xlfn.SINGLE(_xlfn.ANCHORARRAY(_xlfn.ANCHORARRAY(A1))))",
        ),
        ("=@A1,B1", "=_xlfn.SINGLE((A1,B1))"),
        (
            "=SUM(A1# B1#)",
            "=SUM(_xlfn.ANCHORARRAY(A1) _xlfn.ANCHORARRAY(B1))",
        ),
        (
            "= @ SEQUENCE(2) + 1 ",
            "= _xlfn.SINGLE( _xlfn.SEQUENCE(2)) + 1 ",
        ),
        (
            "=LET(x,A1,SUM(x#))",
            "=_xlfn.LET(_xlpm.x,A1,SUM(_xlfn.ANCHORARRAY(_xlpm.x)))",
        ),
        (
            "=LET(x,A1,@x)",
            "=_xlfn.LET(_xlpm.x,A1,_xlfn.SINGLE(_xlpm.x))",
        ),
        (
            "=SUM(SORT(A1:A2)#)",
            "=SUM(_xlfn.ANCHORARRAY(_xlfn._xlws.SORT(A1:A2)))",
        ),
        // Excel 16.0.20625 reads TabA[@K] in a file as #REF! and stores the long form.
        (
            "=SUM(TabA[@K],TabA[[#Headers],[K]],A1#)",
            "=SUM(TabA[[#This Row],[K]],TabA[[#Headers],[K]],_xlfn.ANCHORARRAY(A1))",
        ),
        (
            r##"=IF(@B:B,"@A1#",#REF!)"##,
            r##"=IF(_xlfn.SINGLE(B:B),"@A1#",#REF!)"##,
        ),
        (
            "=SUM('初#@'!$B$2#,#N/A)",
            "=SUM(_xlfn.ANCHORARRAY('初#@'!$B$2),#N/A)",
        ),
        (
            "=@_XLFN.AnchorArray(A1)",
            "=_xlfn.SINGLE(_XLFN.AnchorArray(A1))",
        ),
    ] {
        assert_eq!(to_excel_formula(a1).unwrap(), stored, "{a1}");
        assert_eq!(to_excel_formula(stored).unwrap(), stored);
        // Excel groups a union and shows the symbol of a storage call typed by hand.
        let shown = a1
            .replace("_XLFN.AnchorArray(A1)", "A1#")
            .replace("@A1,B1", "@(A1,B1)");
        assert_eq!(from_excel_formula(stored).unwrap(), shown);
        assert_eq!(from_excel_formula(&shown).unwrap(), shown);
    }
    for (stored, shown) in [
        (
            "=_xlfn.STDEV.S(A1:A3)+_xlfn.NOVEL(1)",
            "=STDEV.S(A1:A3)+_xlfn.NOVEL(1)",
        ),
        (
            "{=SUM(_xlfn.NORM.S.DIST(A1:A3,TRUE))}",
            "{=SUM(NORM.S.DIST(A1:A3,TRUE))}",
        ),
        (
            r#"=_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)(4)&"_xlfn.STDEV.S(""#,
            r#"=LAMBDA(x,x*2)(4)&"_xlfn.STDEV.S(""#,
        ),
        ("=_xlfn.SINGLE(A1+1)*_xlfn.SINGLE(A1%)", "=@(A1+1)*@(A1%)"),
        (
            "=_xlfn.LAMBDA(_xlpm.x,_xlop.y,IF(_xlfn.ISOMITTED(_xlpm.y),_xlpm.x,_xlpm.y))(1)",
            "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(1)",
        ),
        (
            "=_xlfn.GROUPBY(A1:A3,B1:B3,_xlfn.HSTACK(_xleta.SUM,_xleta.STDEV.S))",
            "=GROUPBY(A1:A3,B1:B3,HSTACK(SUM,STDEV.S))",
        ),
    ] {
        assert_eq!(from_excel_formula(stored).unwrap(), shown);
    }
}

#[test]
fn original_offsets_and_shifts_survive_both_storage_syntaxes() {
    let source = "=@'初''版'!$A1:A$5+SUM(B2#)";
    let stored = "=_xlfn.SINGLE('初''版'!$A1:A$5)+SUM(_xlfn.ANCHORARRAY(B2))";
    let open =
        "of:=COM.MICROSOFT.SINGLE([$'初''版'.$A1:.A$5])+SUM(COM.MICROSOFT.ANCHORARRAY([.B2]))";
    let moved = "=@'初''版'!$A3:B$5+SUM(C4#)";
    for a1 in [source, stored] {
        let parsed = parse(a1).unwrap();
        assert_eq!(parsed.source(), a1);
        let refs = parsed.references();
        assert_eq!(refs.len(), 2);
        assert_eq!(&a1[refs[0].bytes.clone()], "'初''版'!$A1:A$5");
        assert_eq!(&a1[refs[0].target_bytes()], "$A1:A$5");
        assert_eq!(&a1[refs[1].bytes.clone()], "B2");
        assert_eq!(to_excel_formula(a1).unwrap(), stored);
        assert_eq!(to_open_formula(a1).unwrap(), open);
        assert_eq!(
            to_excel_formula(&parsed.shifted(2, 1).unwrap()).unwrap(),
            to_excel_formula(moved).unwrap()
        );
    }
    assert_eq!(from_open_formula(open).unwrap(), source);
    assert_eq!(
        shift(&from_open_formula(open).unwrap(), 2, 1).unwrap(),
        moved
    );
    let broken = shift("=_xlfn.ANCHORARRAY(A1)", -1, 0).unwrap();
    assert_eq!(broken, "=_xlfn.ANCHORARRAY(#REF!)");
    assert_eq!(
        from_open_formula(&to_open_formula(&broken).unwrap()).unwrap(),
        "=#REF!#"
    );
}

#[test]
fn open_extensions_recover_grouping_whitespace_and_bound_names() {
    for (a1, open) in [
        (
            "=@A1#",
            "of:=COM.MICROSOFT.SINGLE(COM.MICROSOFT.ANCHORARRAY([.A1]))",
        ),
        (
            "=SUM(A1# B1#)",
            "of:=SUM(COM.MICROSOFT.ANCHORARRAY([.A1])!COM.MICROSOFT.ANCHORARRAY([.B1]))",
        ),
        (
            "= SUM( @ A1 # + 1, \"@A1#\" )",
            "of:= SUM( COM.MICROSOFT.SINGLE( COM.MICROSOFT.ANCHORARRAY([.A1] )) + 1; \"@A1#\" )",
        ),
        (
            "=LET(x,A1,@x#)",
            "of:=COM.MICROSOFT.LET(_xlpm.x;[.A1];COM.MICROSOFT.SINGLE(COM.MICROSOFT.ANCHORARRAY(_xlpm.x)))",
        ),
        (
            "=@SEQUENCE(2)",
            "of:=COM.MICROSOFT.SINGLE(COM.MICROSOFT.SEQUENCE(2))",
        ),
        (
            "=SINGLE(A1)+ANCHORARRAY(B1)",
            "of:=SINGLE([.A1])+ANCHORARRAY([.B1])",
        ),
    ] {
        assert_eq!(to_open_formula(a1).unwrap(), open, "{a1}");
        assert_eq!(
            to_open_formula(&to_excel_formula(a1).unwrap()).unwrap(),
            open
        );
        assert_eq!(from_open_formula(open).unwrap(), a1);
    }
    for (open, a1) in [
        ("of:=com.microsoft.Single([.A1]+[.B1])*2", "=@(A1+B1)*2"),
        ("of:=COM.MICROSOFT.SINGLE([.A1]%)", "=@(A1%)"),
        (
            "of:=COM.MICROSOFT.ANCHORARRAY([.A1]![.A1:.A5])",
            "=(A1 A1:A5)#",
        ),
        ("of:=COM.MICROSOFT.SINGLE([.A1]~[.B1])", "=@(A1,B1)"),
    ] {
        assert_eq!(from_open_formula(open).unwrap(), a1);
        assert_eq!(
            from_open_formula(&to_open_formula(a1).unwrap()).unwrap(),
            a1
        );
    }
}

#[test]
fn only_reserved_names_lower_to_unary_nodes() {
    for (stored, kind) in [
        ("=_XlFn.SiNgLe(A1:A3)", Unary::ImplicitIntersection),
        ("=_xlfn.ANCHORARRAY(A1)", Unary::Spill),
    ] {
        let parsed = parse(stored).unwrap();
        let node = &parsed.nodes()[parsed.root()];
        assert_eq!(&stored[node.bytes.clone()], &stored[1..]);
        assert!(matches!(node.kind,Expr::Unary{operator,..} if operator==kind));
    }
    for original in [
        "=SINGLE(A1,B1)",
        "=ANCHORARRAY()",
        "=EOC.SINGLE(A1)",
        "=_xlfn.SINGLE1(A1)",
        "=_xlfn._xlws.ANCHORARRAY(A1)",
        "=COM.MICROSOFT.SINGLE(A1)",
    ] {
        let parsed = parse(original).unwrap();
        assert!(matches!(
            parsed.nodes()[parsed.root()].kind,
            Expr::Call { .. }
        ));
        assert_eq!(to_excel_formula(original).unwrap(), original);
    }
    assert_eq!(
        to_open_formula("=COM.MICROSOFT.SINGLE(A1)")
            .unwrap_err()
            .kind,
        ErrorKind::Unrepresentable
    );
    for source in [
        "=_xlfn.SINGLE()",
        "=_xlfn.SINGLE(,)",
        "=_xlfn.ANCHORARRAY(A1,B1)",
    ] {
        assert!(parse(source).is_err());
    }
    assert_eq!(
        parse("=_xlfn.ANCHORARRAY(1)").unwrap_err().kind,
        ErrorKind::InvalidReference
    );
    assert!(from_open_formula("of:=COM.MICROSOFT.SINGLE([.A1];[.B1])").is_err());
    assert!(from_open_formula("of:=COM.MICROSOFT.ANCHORARRAY(1)").is_err());
}

#[test]
fn operator_expansion_enforces_storage_size_and_nesting_limits() {
    let deep = format!("={}A1", "@".repeat(65));
    assert!(parse(&deep).is_ok());
    assert_eq!(
        to_excel_formula(&deep).unwrap_err().kind,
        ErrorKind::TooManyFunctions
    );
    assert_eq!(
        to_open_formula(&deep).unwrap_err().kind,
        ErrorKind::TooManyFunctions
    );
    let long = format!("=@A1&\"{}\"", "1".repeat(8180));
    assert!(parse(&long).is_ok());
    assert_eq!(
        to_excel_formula(&long).unwrap_err().kind,
        ErrorKind::TooLong
    );
    assert_eq!(to_open_formula(&long).unwrap_err().kind, ErrorKind::TooLong);
}

#[test]
fn stored_operators_use_the_real_spill_and_the_formula_cell_position_after_a_shift() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let table = base.model().order()[0];
    let at = |row, column| CellAddress { table, row, column };
    let moved = shift("=SUM(A1#)+@A1:A5", 0, 1).unwrap();
    let excel = to_excel_formula(&moved).unwrap();
    let open = to_open_formula(&excel).unwrap();
    let recovered = from_open_formula(&open).unwrap();
    let edited = doc
        .edit(base.version(), |tx| {
            for (cell, formula) in [
                (at(0, 1), "=SEQUENCE(4)"),
                (at(2, 2), moved.as_str()),
                (at(2, 3), excel.as_str()),
                (at(2, 4), recovered.as_str()),
                (at(1, 5), "=_xlfn.SINGLE(_xlfn.ANCHORARRAY(B1))"),
                (at(0, 6), "=_xlfn.SINGLE(_xlfn.SEQUENCE(2,2,7))"),
                (at(0, 7), "=_xlfn.ANCHORARRAY(B1)"),
            ] {
                set_value(tx, cell, CellValue::Formula(formula.into()))?;
            }
            Ok(())
        })
        .unwrap();
    let report = Calculator::default()
        .calculate(
            &doc,
            edited.version(),
            Command::Full,
            Context {
                now: 45_123.,
                seed: 57,
                cell_limit: 256,
            },
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let result = &report.snapshot;
    for column in 2..=4 {
        assert_eq!(result.confirmed_result(at(2, column)), Some(&Number(13.)));
        assert!(result.spill(at(2, column)).is_none());
    }
    assert_eq!(result.confirmed_result(at(1, 5)), Some(&Number(2.)));
    assert_eq!(result.confirmed_result(at(0, 6)), Some(&Number(7.)));
    assert_eq!(result.spill(at(0, 7)).unwrap().row_count, 4);
    assert_eq!(result.confirmed_result(at(3, 7)), Some(&Number(4.)));
}
