use eoc_model::{
    CalculatedValue, CellAddress, Model, Object, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    eval::{Context, evaluate},
    formula::{ErrorKind, from_excel_formula, parse, to_excel_formula},
};

fn check(input: &str, expected: &str) {
    let stored = to_excel_formula(input).unwrap();
    assert_eq!(stored, expected, "{input}");
    assert_eq!(to_excel_formula(&stored).unwrap(), stored);
}

#[test]
fn only_supported_future_functions_get_their_storage_prefixes() {
    for call in [
        "AGGREGATE(9,0,A1:A3)",
        "CONCAT(A1,A2)",
        "IFNA(A1,0)",
        "IFS(TRUE,1)",
        "MAXIFS(A1:A2,B1:B2,1)",
        "MINIFS(A1:A2,B1:B2,1)",
        "MUNIT(2)",
        "SEQUENCE(2)",
        "SORTBY(A1:A3,B1:B3)",
        "STDEV.S(A1:A3)",
        "SWITCH(A1,1,2,3)",
        "DROP(A1:A3,1)",
        "TAKE(A1:A3,2)",
        "UNIQUE(A1:A3)",
        "XLOOKUP(A1,B1:B3,C1:C3)",
        "XMATCH(1,A1:A3)",
    ] {
        check(&format!("={call}"), &format!("=_xlfn.{call}"));
    }
    check(
        "=SORT(FILTER(A1:A3,B1:B3>0),1,-1)",
        "=_xlfn._xlws.SORT(_xlfn._xlws.FILTER(A1:A3,B1:B3>0),1,-1)",
    );
    check(
        "=REDUCE(0,A1:A3,LAMBDA(vx,vy,vx+vy))+SUM(BYROW(A1:B2,SUM))+BYROW(A1:B2,Total)",
        "=_xlfn.REDUCE(0,A1:A3,_xlfn.LAMBDA(_xlpm.vx,_xlpm.vy,_xlpm.vx+_xlpm.vy))\
         +SUM(_xlfn.BYROW(A1:B2,_xleta.SUM))+_xlfn.BYROW(A1:B2,Total)",
    );
    check(
        r#"=ENCODEURL("a b")&FILTERXML(A1,"//b")"#,
        r#"=_xlfn.ENCODEURL("a b")&_xlfn.FILTERXML(A1,"//b")"#,
    );
    check(
        "=  xMatch(1,\tUnIqUe($A$1:$A$4)) \r\n",
        "=  _xlfn.xMatch(1,\t_xlfn.UnIqUe($A$1:$A$4)) \r\n",
    );
    for unchanged in [
        "=SUM(A1,A2)+IFERROR(A1/B1,-1)+STDEV(C1:C2)",
        "=IF(TRUE,INDEX(A:A,2),VLOOKUP(2,A1:B4,2,0))",
        "=_xlfn._xlws.SORT(A1:B4)+_Xt.Unknown(2)+NOSUCH(A1:A2,1)",
        "=_XLFN.FILTER(A:A,B:B)+_xlfn.XMATCH(2,A1:A3)",
        "=_xlws.SORT(A1:A3)+COM.MICROSOFT.XLOOKUP(2,A1:A3,B1:B3)",
        "=XMATCH+SORT+LET+FILTER+LAMBDA",
        "=SUM('SORT'!$A$1,'XMATCH'!A1,'[1]FILTER'!A1,TabA[SORT])",
        r#"="XLOOKUP(1,A:A,B:B)"&"LET(""x"",2,x)"&"SORT(""FILTER"")""#,
    ] {
        check(unchanged, unchanged);
    }
}

/// Excel 16.0.20625 stores and shows them so. It reads `[@Amount]` in a file as #REF!.
#[test]
fn references_to_the_own_row_have_a_long_form_in_the_file() {
    for (shown, stored) in [
        ("=[@Amount]*2", "=[[#This Row],[Amount]]*2"),
        ("=Sales[@Amount]*2", "=Sales[[#This Row],[Amount]]*2"),
        ("=Sales[@]", "=Sales[#This Row]"),
        ("=SUM(Sales[@])", "=SUM(Sales[#This Row])"),
        (
            "=SUM(Sales[@[Amount]:[Units]])",
            "=SUM(Sales[[#This Row],[Amount]:[Units]])",
        ),
        (
            "=Sales[@Amount]:Sales[@Units]",
            "=Sales[[#This Row],[Amount]]:Sales[[#This Row],[Units]]",
        ),
        ("=Sales[@[Unit price]]", "=Sales[[#This Row],[Unit price]]"),
        (
            "=Sales[@[a''b '[x']'#'@]]",
            "=Sales[[#This Row],[a''b '[x']'#'@]]",
        ),
        (
            "=XLOOKUP([@Amount],[Amount],[Units])",
            "=_xlfn.XLOOKUP([[#This Row],[Amount]],[Amount],[Units])",
        ),
        (
            "=LET(x,[@Amount],x*Sales[@Units])",
            "=_xlfn.LET(_xlpm.x,[[#This Row],[Amount]],_xlpm.x*Sales[[#This Row],[Units]])",
        ),
        ("=@Sales[Amount]", "=_xlfn.SINGLE(Sales[Amount])"),
    ] {
        check(shown, stored);
        assert_eq!(from_excel_formula(stored).unwrap(), shown, "{stored}");
        assert_eq!(from_excel_formula(shown).unwrap(), shown);
    }
    let bare = "=Sales[[#This Row],[a''b '[x']'#@]]";
    let shown = from_excel_formula(bare).unwrap();
    assert_eq!(shown, "=Sales[@[a''b '[x']'#'@]]");
    check(
        "=Sales[@ Amount]+\"[@Amount]\"&[1]Data!A1",
        "=Sales[[#This Row],[Amount]]+\"[@Amount]\"&[1]Data!A1",
    );
}

#[test]
fn local_scope_begins_after_the_initializer_and_ends_before_the_next_sibling() {
    check(
        "=LET(x,x+1,y,x+1,LET(x,y+X,x)+y)+x+y",
        "=_xlfn.LET(_xlpm.x,x+1,_xlpm.y,_xlpm.x+1,_xlfn.LET(_xlpm.x,_xlpm.y+_xlpm.X,_xlpm.x)+_xlpm.y)+x+y",
    );
    check(
        r#"=LET(初,1,SUM(初,'初'!初,[1]Data!初,TabA[初],"初"))"#,
        r#"=_xlfn.LET(_xlpm.初,1,SUM(_xlpm.初,'初'!初,[1]Data!初,TabA[初],"初"))"#,
    );
    check(
        "=LET(x,2,LAMBDA(y,x+y)(x)+y)+LAMBDA(x,x+1)(x)",
        "=_xlfn.LET(_xlpm.x,2,_xlfn.LAMBDA(_xlpm.y,_xlpm.x+_xlpm.y)(_xlpm.x)+y)+_xlfn.LAMBDA(_xlpm.x,_xlpm.x+1)(x)",
    );
    check(
        "=LET(Rate.A,1,rate.a+Data!Rate.A)",
        "=_xlfn.LET(_xlpm.Rate.A,1,_xlpm.rate.a+Data!Rate.A)",
    );
}

#[test]
fn parameters_may_be_called_r_and_c() {
    check(
        "=MAKEARRAY(2,2,LAMBDA(r,c,r*C))",
        "=_xlfn.MAKEARRAY(2,2,_xlfn.LAMBDA(_xlpm.r,_xlpm.c,_xlpm.r*_xlpm.C))",
    );
    check(
        "=LET(r1c1,5,rc,r1c1+1,rc)",
        "=_xlfn.LET(_xlpm.r1c1,5,_xlpm.rc,_xlpm.r1c1+1,_xlpm.rc)",
    );
    for refused in ["=r", "=LET(r,5,1)+r", "=LET(r,r,1)", "=S!c"] {
        assert_eq!(
            parse(refused).unwrap_err().kind,
            ErrorKind::InvalidName,
            "{refused}"
        );
    }
}

#[test]
fn a_call_reaches_the_builtin_although_a_parameter_has_its_name() {
    check(
        "=LET(SORT,LAMBDA(n,n+1),sort(2))+SORT(A1:A2)",
        "=_xlfn.LET(_xlpm.SORT,_xlfn.LAMBDA(_xlpm.n,_xlpm.n+1),_xlfn._xlws.sort(2))+_xlfn._xlws.SORT(A1:A2)",
    );
    check(
        "=LET(f,LAMBDA(x,x*2),F(3)+f(2))",
        "=_xlfn.LET(_xlpm.f,_xlfn.LAMBDA(_xlpm.x,_xlpm.x*2),_xlpm.F(3)+_xlpm.f(2))",
    );
    check(
        "=_xlfn.LET(_xlpm.x,1,_Xlfn.LAMBDA(y,_xlpm.x+y)(x))",
        "=_xlfn.LET(_xlpm.x,1,_Xlfn.LAMBDA(_xlpm.y,_xlpm.x+_xlpm.y)(_xlpm.x))",
    );
    check(
        "=_xlfn.LAMBDA(_xlpm.x,_xlop.y,_xlpm.x+_xlop.y)(1,2)",
        "=_xlfn.LAMBDA(_xlpm.x,_xlop.y,_xlpm.x+_xlop.y)(1,2)",
    );
}

#[test]
fn prefixed_formulas_reparse_and_evaluate_with_the_same_parameter_bindings() {
    let mut model = Model::default();
    let sheet = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    let table = model.insert(Object::Table(sheet)).unwrap();
    let at = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let context = Context {
        now: 45_123.75,
        seed: 57,
        cell_limit: 64,
    };
    for (formula, expected) in [
        ("=LET(x,5,f,LAMBDA(y,x+y),f(2)+x)", 12.0),
        ("=LAMBDA(x,LET(x,x+1,x))(4)", 5.0),
        ("=LET(SORT,LAMBDA(n,n+1),SORT(2))", 2.0),
        (
            "=_xlfn.LET(_xlpm.SORT,_xlfn.LAMBDA(_xlpm.n,_xlpm.n+1),_xlpm.SORT(2))",
            3.0,
        ),
        ("=LET(ABS,SQRT,ABS(16))", 16.0),
        ("=LAMBDA(SUM,SUM(3,4))(MAX)", 7.0),
        ("=LET(MAX,LAMBDA(v,v+1),SUM(MAP({1,2},MAX)))", 5.0),
        ("=SUM(MAKEARRAY(2,3,LAMBDA(r,c,r*c)))", 18.0),
        ("=LAMBDA([r],r+1)(5)", 6.0),
        ("=LAMBDA(r,LET(c,2,r*c))(5)", 10.0),
        ("=LET(r,LAMBDA(c,c+1),r(3))", 4.0),
        ("=LET(x,SEQUENCE(3),SUM(FILTER(x,x>1)))", 5.0),
        ("=XMATCH(2,SORT(UNIQUE({3;2;1;2})))", 2.0),
    ] {
        let stored = to_excel_formula(formula).unwrap();
        for source in [formula, &stored] {
            let out = evaluate(
                &parse(source).unwrap(),
                at,
                &model,
                &context,
                |_| unreachable!(),
                |_| None,
                |_| unreachable!(),
            )
            .unwrap();
            assert_eq!(out.values, [CalculatedValue::Number(expected)], "{source}");
        }
    }
}

#[test]
fn unsupported_operand_names_and_growth_past_the_storage_limit_are_reported() {
    assert_eq!(
        to_excel_formula("SORT(A1:A2)").unwrap_err().kind,
        ErrorKind::MissingPrefix
    );
    let invalid = "=LAMBDA(A1,A1+1)";
    let error = to_excel_formula(invalid).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidName);
    assert_eq!(&invalid[error.bytes], "A1");
    assert_eq!(
        to_excel_formula("=LET(x,1)").unwrap_err().kind,
        ErrorKind::Unrepresentable
    );
    let expression = format!(r#"=SORT("{}")"#, "A".repeat(8180));
    assert!(parse(&expression).is_ok());
    assert_eq!(
        to_excel_formula(&expression).unwrap_err().kind,
        ErrorKind::TooLong
    );
    let parameter = "x".repeat(250);
    let expression = format!("=LAMBDA({parameter},1)");
    assert_eq!(
        to_excel_formula(&expression).unwrap_err().kind,
        ErrorKind::InvalidName
    );
}

#[test]
fn optional_parameters_and_functions_passed_by_name_are_stored_as_excel_stores_them() {
    check(
        "=LAMBDA(x,[y],IF(ISOMITTED(y),x,y))(1)",
        "=_xlfn.LAMBDA(_xlpm.x,_xlop.y,IF(_xlfn.ISOMITTED(_xlpm.y),_xlpm.x,_xlpm.y))(1)",
    );
    check("=MAP({1,2},ABS)", "=_xlfn.MAP({1,2},_xleta.ABS)");
    check(
        "=BYROW(A1:B2,STDEV.S)",
        "=_xlfn.BYROW(A1:B2,_xleta.STDEV.S)",
    );
    check(
        "=GROUPBY(A1:A3,B1:B3,HSTACK(SUM,LAMBDA(x,MAX(x))))",
        "=_xlfn.GROUPBY(A1:A3,B1:B3,_xlfn.HSTACK(_xleta.SUM,_xlfn.LAMBDA(_xlpm.x,MAX(_xlpm.x))))",
    );
    check(
        "=PIVOTBY(A1:A3,B1:B3,C1:C3,PERCENTOF)",
        "=_xlfn.PIVOTBY(A1:A3,B1:B3,C1:C3,_xleta.PERCENTOF)",
    );
    // A name in any other place may be one that the workbook defines.
    check("=Rate*5+SUM(Count)", "=Rate*5+SUM(Count)");
    check(
        "=LET(max,LAMBDA(v,v+1),MAP(A1:A3,max))",
        "=_xlfn.LET(_xlpm.max,_xlfn.LAMBDA(_xlpm.v,_xlpm.v+1),_xlfn.MAP(A1:A3,_xlpm.max))",
    );
}
