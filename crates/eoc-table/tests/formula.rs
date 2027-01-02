use eoc_table::formula::{
    Binary, ErrorKind, ExpressionKind as Expr, Formula, Item, Target, Unary, parse, quote_sheet,
    shift, valid_name, valid_sheet_name,
};

fn binary(f: &Formula, id: usize, expected: Binary) -> (usize, usize) {
    let Expr::Binary {
        operator,
        left,
        right,
    } = f.nodes()[id].kind
    else {
        panic!()
    };
    assert_eq!(operator, expected);
    assert!(left < id && right < id);
    (left, right)
}

#[test]
fn arena_preserves_precedence_associativity_and_source_precision() {
    let f = parse("=-2^3^2+1.2300E-7*4&\"A\"\"1\"<>FALSE").unwrap();
    let (concat, flag) = binary(&f, f.root(), Binary::NotEqual);
    assert_eq!(f.nodes()[flag].kind, Expr::Boolean(false));
    let (sum, text) = binary(&f, concat, Binary::Concat);
    assert_eq!(f.nodes()[text].kind, Expr::Text("A\"1".into()));
    let (power, product) = binary(&f, sum, Binary::Add);
    let (initial, _) = binary(&f, power, Binary::Power);
    let (negative, _) = binary(&f, initial, Binary::Power);
    assert!(matches!(
        f.nodes()[negative].kind,
        Expr::Unary {
            operator: Unary::Minus,
            ..
        }
    ));
    let (number, _) = binary(&f, product, Binary::Multiply);
    assert_eq!(&f.source()[f.nodes()[number].bytes.clone()], "1.2300E-7");
    let f = parse("=1+2/-3%").unwrap();
    let (_, quotient) = binary(&f, f.root(), Binary::Add);
    let (_, right) = binary(&f, quotient, Binary::Divide);
    assert!(matches!(
        f.nodes()[right].kind,
        Expr::Unary {
            operator: Unary::Percent,
            ..
        }
    ));
}

#[test]
fn identifiers_and_qualifiers_preserve_original_byte_offsets() {
    let source =
        r#"=SUM('初''版'!$A1:B$9,Sheet1!Rate,Rate,'[Book.xlsx]S'!XFD1048576,[2]!Rate,"S!A1")"#;
    let f = parse(source).unwrap();
    let refs = f.references();
    assert_eq!(refs.len(), 5);
    assert_eq!(&source[refs[0].bytes.clone()], "'初''版'!$A1:B$9");
    assert_eq!(&source[refs[0].qualifier.clone().unwrap()], "'初''版'");
    assert_eq!(&source[refs[0].target_bytes()], "$A1:B$9");
    assert_eq!(refs[0].sheet.as_deref(), Some("初'版"));
    let Target::Cells {
        first,
        last: Some(last),
    } = refs[0].target
    else {
        panic!()
    };
    assert_eq!((first.row, first.column), (Some(0), Some(0)));
    assert!(first.absolute_column && !first.absolute_row);
    assert_eq!((last.row, last.column), (Some(8), Some(1)));
    assert!(last.absolute_row && !last.absolute_column);
    assert_eq!(refs[1].sheet.as_deref(), Some("Sheet1"));
    assert_eq!(refs[1].target, Target::Name("Rate".into()));
    assert_eq!(refs[2].sheet, None);
    assert_eq!(refs[2].target, refs[1].target);
    assert_eq!(refs[3].workbook.as_deref(), Some("Book.xlsx"));
    assert_eq!(refs[3].sheet.as_deref(), Some("S"));
    let Target::Cells { first, last: None } = refs[3].target else {
        panic!()
    };
    assert_eq!((first.row, first.column), (Some(1_048_575), Some(16_383)));
    assert_eq!(refs[4].workbook.as_deref(), Some("2"));
    assert_eq!(refs[4].sheet, None);
    let f = parse("=[1]S1:S3!A1").unwrap();
    assert_eq!(f.references()[0].workbook.as_deref(), Some("1"));
    assert_eq!(f.references()[0].sheet.as_deref(), Some("S1"));
    assert_eq!(f.references()[0].end_sheet.as_deref(), Some("S3"));
}

#[test]
fn fill_handles_both_axes_whole_columns_and_rows_without_touching_literals() {
    let f = parse(r#"=A1 + $B2+C$3+$D$4+SUM(Z:AA,$1:2,'S'!Y2:AB4,TabA[A1],"A1",Name_1)"#).unwrap();
    assert_eq!(
        f.shifted(2, 1).unwrap(),
        r#"=B3 + $B4+D$3+$D$4+SUM(AA:AB,$1:4,'S'!Z4:AC6,TabA[A1],"A1",Name_1)"#
    );
    assert_eq!(f.shifted(0, 0).unwrap(), f.source());
    assert_eq!(shift("XFD1048576+$A$1", 1, 1).unwrap(), "#REF!+$A$1");
    assert_eq!(shift("=A1:B2+$C3", -1, 0).unwrap(), "=#REF!+$C2");
    assert_eq!(
        shift("=$A:$B*$1:$2", i64::MIN, i64::MAX).unwrap(),
        "=$A:$B*$1:$2"
    );
    assert_eq!(shift("=A2", i64::MAX, i64::MIN).unwrap(), "=#REF!");
    // Excel keeps the name of the sheet.
    assert_eq!(
        shift("='My S'!A1:B2+S!$A1", -1, 0).unwrap(),
        "='My S'!#REF!+S!#REF!"
    );
    assert_eq!(
        shift("=S!A1+S!#REF!+#N/A", 1, 2).unwrap(),
        "=S!C2+S!#REF!+#N/A"
    );
}

#[test]
fn structured_references_keep_selectors_escaped_headers_and_column_ranges() {
    let f =
        parse("=SUM(TabA[[#Headers],[#Data],[K]:[N]],[@K],TabA[@[A]:[B]],['#A],TabA[A']B],TabA[])")
            .unwrap();
    let item = |index: usize| {
        let Target::Structured(data) = &f.references()[index].target else {
            panic!()
        };
        data
    };
    assert_eq!(item(0).table.as_deref(), Some("TabA"));
    assert_eq!(item(0).items, [Item::Headers, Item::Data]);
    assert_eq!(item(0).first_column.as_deref(), Some("K"));
    assert_eq!(item(0).last_column.as_deref(), Some("N"));
    assert_eq!(item(1).table, None);
    assert_eq!(item(1).items, [Item::ThisRow]);
    assert_eq!(item(2).items, [Item::ThisRow]);
    assert_eq!(item(2).last_column.as_deref(), Some("B"));
    assert_eq!(item(3).first_column.as_deref(), Some("#A"));
    assert_eq!(item(4).first_column.as_deref(), Some("A]B"));
    assert_eq!(item(5).first_column, None);
    // Excel 16.0.20625 takes this as the whole own row and stores it as TabA[#This Row].
    let row = parse("=TabA[@]").unwrap();
    let Target::Structured(place) = &row.references()[0].target else {
        panic!()
    };
    assert_eq!(place.items, [Item::ThisRow]);
    assert_eq!(place.first_column, None);
    for broken in [
        "=TabA[[#All],[#Data]]",
        "=TabA[[K],[N]]",
        "=TabA[#K]",
        "=TabA[[K]:]",
        "=TabA[",
        "=TabA[A'B]",
    ] {
        assert_eq!(
            parse(broken).unwrap_err().kind,
            ErrorKind::InvalidStructure,
            "{broken}"
        );
    }
}

#[test]
fn reference_operators_arrays_missing_arguments_and_callable_results_are_distinct() {
    let f = parse("=A1:INDEX(A:A,3) B2:C4,D5").unwrap();
    let (intersect, _) = binary(&f, f.root(), Binary::Union);
    let (range, _) = binary(&f, intersect, Binary::Intersection);
    binary(&f, range, Binary::Range);
    let f = parse(r#"{=_xlfn.FILTER({-1,TRUE;"A",#N/A},@A1#,,)}"#).unwrap();
    assert!(f.legacy_array());
    let Expr::Call { name, arguments } = &f.nodes()[f.root()].kind else {
        panic!()
    };
    assert_eq!(name, "_xlfn.FILTER");
    assert_eq!(arguments.len(), 4);
    let Expr::Array {
        rows,
        columns,
        items,
    } = &f.nodes()[arguments[0]].kind
    else {
        panic!()
    };
    assert_eq!((*rows, *columns, items.len()), (2, 2, 4));
    assert_eq!(f.nodes()[items[3]].kind, Expr::Error("#N/A".into()));
    let Expr::Unary {
        operator: Unary::ImplicitIntersection,
        operand,
    } = f.nodes()[arguments[1]].kind
    else {
        panic!()
    };
    assert!(matches!(
        f.nodes()[operand].kind,
        Expr::Unary {
            operator: Unary::Spill,
            ..
        }
    ));
    for &arg in &arguments[2..] {
        assert_eq!(f.nodes()[arg].kind, Expr::Missing);
    }
    let f = parse("=_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2)(A1)").unwrap();
    assert!(matches!(f.nodes()[f.root()].kind, Expr::Invoke { .. }));
    for invalid in ["={1;2,3}", "={{1}}", "={A1}", "={1,,3}", "={}", "={1+1}"] {
        assert_eq!(parse(invalid).unwrap_err().kind, ErrorKind::InvalidArray);
    }
}

#[test]
fn syntax_failures_select_existing_utf8_or_an_empty_end_position() {
    for (input, kind, fragment) in [
        ("='初'!A1+*2", ErrorKind::ExpectedExpression, "*"),
        ("=SUM('初'!A1,2", ErrorKind::UnclosedGroup, ""),
        ("=1E-", ErrorKind::InvalidNumber, "1E-"),
        ("=\"初", ErrorKind::UnclosedString, "\"初"),
        ("=A1+。", ErrorKind::InvalidToken, "。"),
        ("=1 2", ErrorKind::ExpectedOperator, "2"),
        ("=1:Rate", ErrorKind::InvalidReference, ":"),
        ("=$XFE$1", ErrorKind::InvalidReference, "$XFE$1"),
        ("=$A$1048577", ErrorKind::InvalidReference, "$A$1048577"),
        ("=A1+", ErrorKind::ExpectedExpression, ""),
        ("=1#", ErrorKind::InvalidReference, "#"),
        ("=A1%,B1", ErrorKind::InvalidReference, ","),
        ("=A1%:B1", ErrorKind::InvalidReference, ":"),
        ("=#N/A A1", ErrorKind::ExpectedOperator, "A1"),
        ("=A1)", ErrorKind::UnexpectedToken, ")"),
    ] {
        let e = parse(input).unwrap_err();
        assert_eq!(e.kind, kind, "{input}");
        assert_eq!(&input[e.bytes.clone()], fragment, "{input}");
        if fragment.is_empty() {
            assert_eq!(e.bytes.start, input.len());
        }
    }
}

#[test]
fn input_limits_bound_nesting_and_keep_flat_chains_iterative() {
    let sum = |n| format!("={}1{}", "SUM(".repeat(n), ")".repeat(n));
    assert!(parse(&sum(64)).is_ok());
    assert_eq!(
        parse(&sum(65)).unwrap_err().kind,
        ErrorKind::TooManyFunctions
    );
    let arguments = |n| format!("=SUM({})", vec!["1"; n].join(","));
    assert!(parse(&arguments(255)).is_ok());
    assert_eq!(
        parse(&arguments(256)).unwrap_err().kind,
        ErrorKind::TooManyArguments
    );
    assert_eq!(
        parse(&format!("={}1", "1+".repeat(4095)))
            .unwrap()
            .nodes()
            .len(),
        8191
    );
    assert_eq!(
        parse(&format!("={}1{}", "(".repeat(4095), ")".repeat(4095)))
            .unwrap()
            .nodes()
            .len(),
        4096
    );
    let e = parse(&format!("={}1", "+".repeat(8191))).unwrap_err();
    assert_eq!(e.kind, ErrorKind::TooLong);
    assert_eq!(e.bytes, 8192..8193);
}

#[test]
fn defined_names_and_sheet_names_have_different_restrictions() {
    for name in ["_Rate", "初", "Name_1", "A.B", "\\A", "XFE1"] {
        assert!(valid_name(name), "{name}");
    }
    for name in [
        "A1",
        "XFD1048576",
        "TRUE",
        "False",
        "R1C1",
        "RC",
        "r",
        "c",
        "A B",
        "3D",
        "",
    ] {
        assert!(!valid_name(name), "{name}");
    }
    assert!(valid_name(&"A".repeat(255)));
    assert!(!valid_name(&"A".repeat(256)));
    assert!(valid_sheet_name("A1"));
    assert!(valid_sheet_name("初'版"));
    assert_eq!(quote_sheet("初'版"), "'初''版'");
    assert!(valid_sheet_name(&"A".repeat(31)));
    assert!(!valid_sheet_name(&"A".repeat(32)));
    for name in [
        "", "HISTORY", "'A", "A'", "A:B", "A[B]", "A\nB", "A/B", "A\\B", "A?", "A*",
    ] {
        assert!(!valid_sheet_name(name), "{name}");
    }
}
