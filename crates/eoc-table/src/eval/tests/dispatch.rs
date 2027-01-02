use super::*;

#[test]
fn let_uses_lexical_names_and_keeps_the_type_of_a_reference() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(2.0)),
            (1, 0, CellValue::Number(5.0)),
        ],
    );
    name(&mut model, None, "x", "=42");
    name(&mut model, Some(at.table), "outside", "=x+2");
    for (input, expected) in [
        ("=LET(x,A1,SUM(x,1))", Number(3.0)),
        ("=LET(x,5,IFERROR(SUM(x,1),6))+1", Number(7.0)),
        ("=LET(a,A1:A2,ISREF(a))", Boolean(true)),
        ("=LET(xs,A1:A2,SUM(xs))", Number(7.0)),
        ("=LET(x,3,y,x*2,LET(X,y,X+1)+x)+x", Number(52.0)),
        ("=_xlfn.LET(_xlpm.x,5,_xlpm.x*2)", Number(10.0)),
        ("=LET(x,3,outside)", Number(44.0)),
        ("=LET(x,1,X,2,x)", Error("#VALUE!".into())),
        ("=LET(A1,2,A1)", Error("#VALUE!".into())),
        ("=LET(z,RAND(),z-z)", Number(0.0)),
        ("=LET(a,1)", Error("#VALUE!".into())),
    ] {
        assert_eq!(
            run(&model, at, input).unwrap().values,
            [expected],
            "{input}"
        );
    }
}

#[test]
fn lambdas_keep_their_definition_scope_and_support_typed_arguments() {
    let (mut model, at) = book();
    name(&mut model, None, "scale_by", "=LAMBDA(x,factor,x*factor)");
    name(&mut model, None, "tick", "=LAMBDA(n,NOW()+n)");
    name(&mut model, None, "fac", "=LAMBDA(n,IF(n<=1,1,n*fac(n-1)))");
    name(&mut model, None, "looping", "=LAMBDA(n,looping(n+1))");
    name(&mut model, None, "calc_local", "=LAMBDA(n,n+1)");
    name(&mut model, Some(at.table), "calc_local", "=LAMBDA(n,n-1)");
    for (source, expected) in [
        ("=LAMBDA(23)()", Number(23.0)),
        ("=_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)(4)", Number(8.0)),
        ("=LAMBDA(q,ISREF(q))(B2)", Boolean(true)),
        ("=LET(x,5,f,LAMBDA(y,x+y),LET(x,1,f(2)))", Number(7.0)),
        (
            "=LET(f,LAMBDA(x,x+1),g,LAMBDA(x,f(f(x))),g(4))",
            Number(6.0),
        ),
        ("=LET(f,LAMBDA(x,LAMBDA(y,x*y)),g,f(3),g(4))", Number(12.0)),
        ("=LAMBDA(f,x,f(x))(LAMBDA(q,q*q),6)", Number(36.0)),
        ("=scale_by(10,2)", Number(20.0)),
        ("=calc_local(9)", Number(8.0)),
        ("=fac(6)", Number(720.0)),
        ("=looping(1)", Error("#NUM!".into())),
        ("=LAMBDA(q,q+1)", Error("#CALC!".into())),
        ("=LAMBDA(name.part,7)(4)", Error("#VALUE!".into())),
        ("=LAMBDA(q,q,1)(1,2)", Error("#VALUE!".into())),
        ("=LAMBDA(x,x+1)(1,2)", Error("#VALUE!".into())),
        ("=LET(x,1,x(2))", Error("#VALUE!".into())),
    ] {
        assert_eq!(
            run(&model, at, source).unwrap().values,
            [expected],
            "{source}"
        );
    }
    assert!(volatile(&parse("=tick(3)").unwrap(), at, &model));
    assert!(!volatile(&parse("=fac(2)").unwrap(), at, &model));
    assert_eq!(
        run(&model, at, "=scale_by({1,3;2,4},5)").unwrap().values,
        [Number(5.0), Number(15.0), Number(10.0), Number(20.0)]
    );
}

#[test]
fn branch_selection_is_lazy_and_only_ifna_catches_na_alone() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(5.0)),
            (0, 1, CellValue::Formula("=1".into())),
        ],
    );
    for f in [
        "=IFS(FALSE,B1,A1=5,7,B1,0)",
        "=SWITCH(A1,4,B1,5,7,B1,0)",
        "=IFNA(A1+2,B1)",
        "=CHOOSE(A1-3,B1,7)",
        "=XLOOKUP(5,A1,7,B1)",
        "=FILTER(A1,A1>4,B1)+2",
        "=XLOOKUP(0,A1,A1,A1+2)",
        "=IFNA(NA(),A1+2)",
    ] {
        let out = run(&model, at, f).unwrap();
        assert_eq!(out.values, [Number(7.0)], "{f}");
        assert_eq!(out.dependencies, [single(cell(at.table, 0, 0))], "{f}");
    }
    for (source, expected) in [
        ("=IFNA(1/0,B1)", "#DIV/0!"),
        ("=SWITCH(0,1,B1)", "#N/A"),
        ("=IFS(FALSE,B1)", "#N/A"),
        ("=IFS(#REF!,B1,TRUE,1)", "#REF!"),
        ("=CHOOSE(0,B1)", "#VALUE!"),
        ("=XLOOKUP(1,{1,2},{#N/A,7},B1)", "#N/A"),
    ] {
        assert_eq!(
            run(&model, at, source).unwrap().values,
            [Error(expected.into())],
            "{source}"
        );
    }
    assert_eq!(
        run(&model, at, "=IFNA(NA(),B1)"),
        Err(EvalError::Pending(cell(at.table, 0, 1)))
    );
}

#[test]
fn array_branches_compare_per_position_and_do_not_discard_unmatched_errors() {
    let (model, at) = book();
    for (source, expected) in [
        (
            "=IFNA({#N/A,2;#REF!,4},{8,7})",
            vec![Number(8.0), Number(2.0), Error("#REF!".into()), Number(4.0)],
        ),
        (
            "=IFS({TRUE,FALSE},2,{FALSE;TRUE},3)",
            vec![Number(2.0), Error("#N/A".into()), Number(2.0), Number(3.0)],
        ),
        (
            "=SWITCH({1,2;3,4},1,3,2,5,3,8,13)",
            vec![Number(3.0), Number(5.0), Number(8.0), Number(13.0)],
        ),
        (
            "=CHOOSE({2,1;0,1},1,{3;4})",
            vec![
                Number(3.0),
                Number(1.0),
                Error("#VALUE!".into()),
                Number(1.0),
            ],
        ),
        (
            "=IF({1,0;1,0},4,5)",
            vec![Number(4.0), Number(5.0), Number(4.0), Number(5.0)],
        ),
    ] {
        let out = run(&model, at, source).unwrap();
        assert_eq!((out.rows, out.columns), (2, 2));
        assert_eq!(out.values, expected, "{source}");
    }
}

#[test]
fn rounding_and_text_use_decimal_ties_and_preserve_characters() {
    let (model, at) = book();
    for (source, expected) in [
        ("=ROUND(2.15,1)", Number(2.2)),
        ("=ROUND(1.005,2)", Number(1.01)),
        ("=ROUND(-1.475,2)", Number(-1.48)),
        ("=ROUND(-1250,-2)", Number(-1300.0)),
        ("=ROUND(2,1E+30)", Number(2.0)),
        ("=ROUND(-1,-1E+30)", Number(0.0)),
        ("=ROUND(1.79E+308,-308)", Error("#NUM!".into())),
        ("=MOD(3,-2)", Number(-1.0)),
        ("=MOD(-3,2)", Number(1.0)),
        ("=MOD(0,0)", Error("#DIV/0!".into())),
        ("=MOD(#REF!,#N/A)", Error("#REF!".into())),
        ("=LOG10(100)", Number(2.0)),
        ("=LOG10(-1)", Error("#NUM!".into())),
        ("=ISBLANK(A1)", Boolean(true)),
        ("=ISBLANK(NA())", Boolean(false)),
        (r#"=ISBLANK("")"#, Boolean(false)),
        (r#"=LEFT("𠮷🌟甲",2)"#, Text("𠮷🌟".into())),
        (r#"=LEFT("abc",-1)"#, Error("#VALUE!".into())),
        (r#"=LEN("𠮷A ")"#, Number(4.0)),
        (r#"=TEXT(0.25,"0%")"#, Text("25%".into())),
        (r#"=TEXT(2,"0000")"#, Text("0002".into())),
        (r#"=TEXT(1,"")"#, Text(String::new())),
        (r#"=HYPERLINK("https://example.invalid",7)"#, Number(7.0)),
        (
            r#"=HYPERLINK("https://example.invalid",NA())"#,
            Error("#N/A".into()),
        ),
    ] {
        assert_eq!(
            run(&model, at, source).unwrap().values,
            [expected],
            "{source}"
        );
    }
    assert_eq!(
        run(&model, at, "=ROUND({2.15;-2.15},{0,1})")
            .unwrap()
            .values,
        [Number(2.0), Number(2.2), Number(-2.0), Number(-2.2)]
    );
    assert_eq!(
        run(&model, at, "=LEFT({\"abc\",\"def\"},{1;2})")
            .unwrap()
            .values,
        ["a", "d", "ab", "de"].map(|s| Text(s.into()))
    );
}

#[test]
fn concat_visits_the_sparse_sheet_in_order_and_counts_utf16_units() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 1, CellValue::Number(7.0)),
            (2, 0, CellValue::Text("A".into())),
            (WORKSHEET_ROWS - 1, 1, CellValue::Boolean(true)),
            (0, 2, CellValue::Text("🌟".repeat(16383))),
        ],
    );
    let result = run(&model, at, r#"=CONCAT(A:B,{"X",2})"#).unwrap();
    assert_eq!(result.values, [Text("7ATRUEX2".into())]);
    assert_eq!(
        result.dependencies,
        [range(cell(at.table, 0, 0), WORKSHEET_ROWS, 2)]
    );
    assert_eq!(
        run(&model, at, r#"=LEN(CONCAT(C1,"x"))"#).unwrap().values,
        [Number(32767.0)]
    );
    assert_eq!(
        run(&model, at, r#"=CONCAT(C1,"xx")"#).unwrap().values,
        [Error("#VALUE!".into())]
    );
}

#[test]
fn non_local_functions_are_not_calculated_from_cached_data_or_an_external_service() {
    let (model, at) = book();
    for function in ["CUBEVALUE", "DDE", "TRANSLATE", "WEBSERVICE"] {
        assert_eq!(
            run(&model, at, &format!("={function}(A1)")),
            Err(EvalError::Unsupported(function.to_owned()))
        );
    }
}

#[test]
fn array_xlookup_skips_the_fourth_argument_for_hits_and_input_errors() {
    let (mut model, at) = book();
    let a1 = cell(at.table, 0, 0);
    let b1 = cell(at.table, 0, 1);
    let b2 = cell(at.table, 1, 1);
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(1.)),
            (1, 0, CellValue::Number(2.)),
            (0, 1, CellValue::Error("#N/A".into())),
            (1, 1, CellValue::Number(20.)),
            (0, 3, CellValue::Formula("=42".into())),
        ],
    );
    for source in [
        "=XLOOKUP({1;2},A1:A2,B1:B2,WEBSERVICE(D1))",
        "=XLOOKUP({1;2},A1:A2,B1:B2,D1+1)",
        "=_xlfn.XLOOKUP({1;2},A1:A2,B1:B2,SEQUENCE(1024),0,-1)",
    ] {
        let out = run(&model, at, source).unwrap();
        assert_eq!(out.values, [Error("#N/A".into()), Number(20.)], "{source}");
        assert_eq!(
            out.dependencies,
            [range(a1, 2, 1), single(b1), single(b2)],
            "{source}"
        );
    }
    let input = run(
        &model,
        at,
        "=XLOOKUP({#REF!;2;#N/A},A1:A2,B1:B2,WEBSERVICE(D1))",
    )
    .unwrap();
    assert_eq!(
        input.values,
        [Error("#REF!".into()), Number(20.), Error("#N/A".into())]
    );
    assert_eq!(input.dependencies, [range(a1, 2, 1), single(b2)]);
    for (source, expected) in [
        (
            "=XLOOKUP({1;2},{1;2},{#DIV/0!;20},WEBSERVICE(D1))",
            vec![Error("#DIV/0!".into()), Number(20.)],
        ),
        (
            "=XLOOKUP({1;2},{1;2},{10,20},D1+1)",
            vec![Error("#VALUE!".into()); 2],
        ),
        (
            "=XLOOKUP({1;2},{1;2},{10;20},D1+1,9)",
            vec![Error("#VALUE!".into()); 2],
        ),
    ] {
        let out = run(&model, at, source).unwrap();
        assert_eq!(out.values, expected, "{source}");
        assert!(out.dependencies.is_empty(), "{source}");
    }
}

#[test]
fn array_xlookup_gives_value_errors_for_true_misses_with_a_fallback_reference() {
    let (mut model, at) = book();
    let d1 = cell(at.table, 0, 3);
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(1.)),
            (1, 0, CellValue::Number(2.)),
            (0, 1, CellValue::Error("#N/A".into())),
            (1, 1, CellValue::Number(20.)),
            (0, 3, CellValue::Formula("=42".into())),
            (1, 3, CellValue::Number(5.)),
            (2, 3, CellValue::Formula("=1".into())),
            (3, 3, CellValue::Formula("=2".into())),
        ],
    );
    let out = run(&model, at, "=XLOOKUP({1;9;#REF!;2},A1:A2,B1:B2,D2:D4)").unwrap();
    assert_eq!(
        out.values,
        [
            Error("#N/A".into()),
            Error("#VALUE!".into()),
            Error("#REF!".into()),
            Number(20.)
        ]
    );
    assert_eq!(
        out.dependencies,
        [
            range(cell(at.table, 0, 0), 2, 1),
            single(cell(at.table, 0, 1)),
            single(cell(at.table, 1, 1)),
        ]
    );
    assert_eq!(
        run(&model, at, "=XLOOKUP({1;9},A1:A2,B1:B2,D1+1)"),
        Err(EvalError::Pending(d1))
    );
    assert_eq!(
        run(&model, at, "=XLOOKUP({1;9},A1:A2,B1:B2,WEBSERVICE(D1))"),
        Err(EvalError::Unsupported("WEBSERVICE".into())),
    );
}

#[test]
fn array_xlookup_takes_the_first_fallback_value_without_replacing_matched_na() {
    let (model, at) = book();
    for (source, rows, cols, expected) in [
        (
            "=LET(x,11,XLOOKUP({1;3;9},{1;2},{10;20},SEQUENCE(3,1,x,2)))",
            3,
            1,
            vec![10., 11., 11.],
        ),
        (
            "=XLOOKUP({2;9;1},{1;2},{10,11;20,21},SEQUENCE(3,2,101))",
            3,
            1,
            vec![20., 101., 10.],
        ),
        (
            "=XLOOKUP({9,2},{1,2},{10,20;11,21},{7;8})",
            1,
            2,
            vec![7., 20.],
        ),
        (
            "=XLOOKUP({9;2;8},{1;2},{10;20},XLOOKUP({1;9;2},{1;2},{7;8},0))",
            3,
            1,
            vec![7., 20., 7.],
        ),
    ] {
        let out = run(&model, at, source).unwrap();
        assert_eq!((out.rows, out.columns), (rows, cols), "{source}");
        assert_eq!(
            out.values,
            expected.into_iter().map(Number).collect::<Vec<_>>(),
            "{source}"
        );
    }
    for source in [
        "=XLOOKUP({1,9},{1,2},{10,20})",
        "=XLOOKUP({1,9},{1,2},{10,20},)",
        "=XLOOKUP({1,9},{1,1},{20,10},,0,-1)",
    ] {
        assert_eq!(
            run(&model, at, source).unwrap().values,
            [Number(10.), Error("#N/A".into())],
            "{source}"
        );
    }
    assert_eq!(
        run(&model, at, "=XLOOKUP({2,9},{1,2},{10,#N/A},1/0)")
            .unwrap()
            .values,
        [Error("#N/A".into()), Error("#DIV/0!".into())],
    );
}

#[test]
fn array_xlookup_searches_once_and_charges_the_selected_fallback_once() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(1.)),
            (1, 0, CellValue::Number(2.)),
            (0, 1, CellValue::Number(10.)),
            (1, 1, CellValue::Number(20.)),
            (0, 3, CellValue::Number(6.)),
        ],
    );
    let formula = parse("=XLOOKUP({1;9;2;8},A1:A2,B1:B2,D1+1)").unwrap();
    let calculate = |cell_limit, reads: &mut Vec<CellAddress>| {
        evaluate(
            &formula,
            at,
            &model,
            &Context {
                cell_limit,
                ..CLOCK
            },
            |address| {
                reads.push(address);
                read(&model, address)
            },
            |_| None,
            |_| Ok(Vec::new()),
        )
    };
    let mut reads = Vec::new();
    let result = calculate(5, &mut reads).unwrap();
    assert_eq!(
        result.values,
        [Number(10.), Number(7.), Number(20.), Number(7.)]
    );
    assert_eq!(
        reads,
        [
            cell(at.table, 0, 0),
            cell(at.table, 1, 0),
            cell(at.table, 0, 1),
            cell(at.table, 1, 1),
            cell(at.table, 0, 3),
        ]
    );
    assert_eq!(calculate(4, &mut Vec::new()), Err(EvalError::Limit));
}

// Measured in Excel 16.0.20625.
#[test]
fn text_after_reports_the_first_argument_that_it_cannot_read() {
    let (model, at) = book();
    for (source, expected) in [
        (r#"=TEXTAFTER("日-本",,2,"x",#N/A)"#, "#VALUE!"),
        (r#"=TEXTBEFORE("",1/0,2,"x",1,0)"#, "#DIV/0!"),
        (r#"=TEXTBEFORE("日-本",#N/A,3,-1,FALSE,0)"#, "#N/A"),
    ] {
        assert_eq!(
            run(&model, at, source).unwrap().values,
            [Error(expected.into())],
            "{source}"
        );
    }
}

#[test]
fn clean_removes_the_control_characters_that_excel_removes() {
    let (model, at) = book();
    for (code, length) in [
        (1, 2.0),
        (31, 2.0),
        (32, 3.0),
        (127, 3.0),
        (128, 2.0),
        (159, 2.0),
        (160, 3.0),
        (8203, 3.0),
    ] {
        let formula = format!("=LEN(CLEAN(\"x\"&UNICHAR({code})&\"y\"))");
        let result = run(&model, at, &formula).unwrap();
        assert_eq!(result.values, [Number(length)], "{code}");
    }
}

#[test]
fn a_lone_holiday_ignores_the_chosen_weekend_as_in_excel() {
    let (mut model, at) = book();
    put(&mut model, at.table, [(0, 0, CellValue::Number(44_228.0))]);
    // Sunday and Monday are free, and the 1st of February 2021 was a Monday.
    for (holidays, days) in [
        ("44228", 41.0),
        ("DATE(2021,2,1)", 41.0),
        ("A1", 42.0),
        ("{44228,44228}", 42.0),
        ("44233", 42.0),
        ("{44233,50000}", 41.0),
    ] {
        let formula = format!("=NETWORKDAYS.INTL(44227,44286,2,{holidays})");
        let result = run(&model, at, &formula).unwrap();
        assert_eq!(result.values, [Number(days)], "{holidays}");
    }
}

#[test]
fn a_search_for_an_odd_yield_that_never_settles_gives_its_last_value_as_in_excel() {
    let (model, at) = book();
    for (formula, expected) in [
        (
            "=ODDFYIELD(44000,45291,43900,44196,0.05,98,44227,2,1)",
            2.892_573_931_253_022_8,
        ),
        (
            "=ODDFYIELD(44000,45291,43300,44196,0.05,98,44227,4,1)",
            2.241_328_070_738_213_3,
        ),
        (
            "=ODDFYIELD(44000,45291,43900,44196,0.05,98,44227,4,0)",
            2.261_580_997_336_414,
        ),
    ] {
        let result = run(&model, at, formula).unwrap();
        let [Number(found)] = result.values[..] else {
            panic!("{formula} {:?}", result.values);
        };
        assert!((found - expected).abs() < 1e-11, "{formula} {found}");
    }
    let refused = run(
        &model,
        at,
        "=ODDFYIELD(44000,45291,43900,44196,10,98,100,2,1)",
    );
    assert_eq!(refused.unwrap().values, [Error("#NUM!".into())]);
}
