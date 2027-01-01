// Input and result fixtures: ElyOffice b5ba82aa, client/tests/formula.rs:189–214, 524–634.
use eoc_model::{
    CalculatedValue::{self as V, Boolean, Error, Number, Text},
    CellAddress, CellValue, Document, ObjectId, Snapshot,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::{self, Context},
    format::{Locale, number_text},
    formula::{ExpressionKind, parse},
    workbook::{new_workbook, rename_sheet, table},
};

#[test]
fn errors_blanks_and_references_reach_their_callers_before_coercion() {
    let (doc, at, mut calc) = expression_inputs();
    let e1 = cell(at.table, 0, 4);
    let grid = recalculate(
        &doc,
        &mut calc,
        [
            (e1, CellValue::Formula("=NA()".into())),
            (cell(at.table, 1, 4), CellValue::Text("abc".into())),
            (
                at,
                CellValue::Formula("=IFERROR(SUMPRODUCT(LEN(E1:E2)),7)".into()),
            ),
        ],
    );
    assert_eq!(grid.confirmed_result(e1), Some(&Error("#N/A".into())));
    assert_eq!(grid.confirmed_result(at), Some(&Number(7.0)));
    check_at(
        &doc,
        &mut calc,
        at,
        "=SUMPRODUCT(LEN(E1:E2))",
        Error("#N/A".into()),
    );
    recalculate(
        &doc,
        &mut calc,
        [
            (cell(at.table, 1, 0), CellValue::Number(7.0)),
            (cell(at.table, 2, 0), CellValue::Number(7.0)),
        ],
    );
    for formula in ["=IF(ISBLANK(C1),A2,A3)", "=IF(ISREF(A1),A2,A3)"] {
        check_at(&doc, &mut calc, at, formula, Number(7.0));
    }
    for formula in ["=ISBLANK(C1)", "=ISREF(A1)", "=ISREF(IF(1,A1,0))"] {
        check_at(&doc, &mut calc, at, formula, Boolean(true));
    }
    check_at(&doc, &mut calc, at, "=ISBLANK(0)", Boolean(false));
}

#[test]
fn volatile_result_matches_the_current_cell_under_the_same_seed() {
    let (doc, at, mut calculator) = expression_inputs();
    let source = "=RAND()+A1";
    let result = recalculate(
        &doc,
        &mut calculator,
        [(at, CellValue::Formula(source.into()))],
    );
    let formula = parse(source).unwrap();
    assert!(eval::volatile(&formula, at, result.model()));
    let output = eval::evaluate(
        &formula,
        at,
        result.model(),
        &CLOCK,
        |address| {
            assert_eq!(address, cell(at.table, 0, 0));
            Ok(Number(2.0))
        },
        |_| None,
        |_| Ok(Vec::new()),
    )
    .unwrap();
    let [Number(value)] = output.values.as_slice() else {
        panic!("{output:?}")
    };
    assert!((2.0..3.0).contains(value));
    assert_eq!(result.confirmed_result(at), output.values.first());
    let shown = number_text(*value, Locale::EnUs)
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!((shown - value).abs() < 1e-12);
}

#[test]
fn argument_spans_distinguish_references_parentheses_text_and_array_separators() {
    for (source, spans) in [
        ("=LOG10(A1)", &["A1"][..]),
        ("=LOG10(A1*50)", &["A1*50"]),
        ("=SUM((A1),1)", &["(A1)", "1"]),
        ("=SUM(A1*2,B1)", &["A1*2", "B1"]),
        (r#"=ROUND(A1/B1,LEN("ab"))"#, &["A1/B1", r#"LEN("ab")"#]),
        ("=LET(x,A1,SUM(x,1))", &["x", "A1", "SUM(x,1)"]),
        (
            "=COUNTIF(A1:A3,MAX({1,2;1,2}))",
            &["A1:A3", "MAX({1,2;1,2})"],
        ),
        (
            "=IFERROR(SUMPRODUCT(LEN(E1:E2)),7)",
            &["SUMPRODUCT(LEN(E1:E2))", "7"],
        ),
    ] {
        let formula = parse(source).unwrap();
        let nodes = formula.nodes();
        let ExpressionKind::Call { arguments, .. } = &nodes[formula.root()].kind else {
            panic!("{source}");
        };
        let actual: Vec<_> = arguments
            .iter()
            .map(|&i| &source[nodes[i].bytes.clone()])
            .collect();
        assert_eq!(actual, spans, "{source}");
    }
    let source = r#"=A1&"A3""#;
    let formula = parse(source).unwrap();
    let [reference] = formula.references() else {
        panic!("{source}")
    };
    assert_eq!(reference.bytes, 1..3);
    assert_eq!(&source[reference.bytes.clone()], "A1");
    let source = "=COUNTIF(A1:A3,MAX({1,2;1,2}))";
    let formula = parse(source).unwrap();
    let array = formula
        .nodes()
        .iter()
        .find(|node| {
            matches!(
                node.kind,
                ExpressionKind::Array {
                    rows: 2,
                    columns: 2,
                    ..
                }
            )
        })
        .unwrap();
    assert_eq!(&source[array.bytes.clone()], "{1,2;1,2}");
}
const CLOCK: Context = Context {
    now: 45_123.75,
    seed: 7,
    cell_limit: 4096,
};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn workbook() -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    doc.edit(base.version(), |tx| rename_sheet(tx, id, "S"))
        .unwrap();
    (doc, id)
}

fn recalculate(
    doc: &Document,
    calculator: &mut Calculator,
    changes: impl IntoIterator<Item = (CellAddress, CellValue)>,
) -> Snapshot {
    let base = doc.snapshot().unwrap();
    let edited = doc
        .edit(base.version(), |tx| {
            for (address, data) in changes {
                set_value(tx, address, data)?;
            }
            Ok(())
        })
        .unwrap();
    calculator
        .calculate(doc, edited.version(), Command::Edit, CLOCK)
        .unwrap()
        .snapshot
}

#[test]
fn all_eight_function_families_are_confirmed_in_one_workbook_edit() {
    let (doc, sheet) = workbook();
    let rows = [
        ("=F1^2+F2*4-F3/2", Number(12.0)),
        (r#"=IF(AND(F1>2,NOT(F2=2)),"yes","no")"#, Text("yes".into())),
        (
            r#"=COUNTIF(F1:F4,3)+SUMIFS(F1:F4,F1:F4,">1")"#,
            Number(10.0),
        ),
        (
            r#"=CONCAT(LEFT("Ely Office",3),"-",TEXT(0.25,"0%"))"#,
            Text("Ely-25%".into()),
        ),
        (
            r#"=DATEDIF(DATE(2026,1,31),EDATE(DATE(2026,1,31),1),"d")"#,
            Number(28.0),
        ),
        (
            "=XLOOKUP(2,F2:F4,F2:F4*10)+INDEX(F1:F4,MATCH(1,F1:F4,0))",
            Number(21.0),
        ),
        ("=SUM(SORT(UNIQUE(F1:F4),1,-1))", Number(6.0)),
        (
            "=ROWS(FILTER(F1:F4,F1:F4>1))*SUM(SEQUENCE(3))",
            Number(18.0),
        ),
    ];
    let data = [3.0, 1.0, 2.0, 3.0]
        .into_iter()
        .enumerate()
        .map(|(i, n)| (cell(sheet, i as u32, 5), CellValue::Number(n)));
    let formulas = rows
        .iter()
        .enumerate()
        .map(|(i, &(formula, _))| (cell(sheet, i as u32, 6), CellValue::Formula(formula.into())));
    let mut calculator = Calculator::default();
    let result = recalculate(&doc, &mut calculator, data.chain(formulas));
    let full = calculator
        .calculate(&doc, result.version(), Command::Full, CLOCK)
        .unwrap();
    for (i, (formula, expected)) in rows.into_iter().enumerate() {
        let address = cell(sheet, i as u32, 6);
        assert_eq!(
            result.confirmed_result(address),
            Some(&expected),
            "{formula}"
        );
        assert_eq!(
            full.snapshot.confirmed_result(address),
            Some(&expected),
            "{formula}"
        );
    }
}

fn expression_inputs() -> (Document, CellAddress, Calculator) {
    let (doc, id) = workbook();
    let mut calc = Calculator::default();
    recalculate(
        &doc,
        &mut calc,
        [
            (cell(id, 0, 0), CellValue::Number(2.0)),
            (cell(id, 0, 1), CellValue::Number(3.0)),
            (cell(id, 2, 0), CellValue::Number(4.0)),
        ],
    );
    (doc, cell(id, 0, 3), calc)
}

fn check_at(doc: &Document, calc: &mut Calculator, at: CellAddress, source: &str, expected: V) {
    let input = CellValue::Formula(source.into());
    let snapshot = recalculate(doc, calc, [(at, input.clone())]);
    let grid = table(snapshot.model(), at.table).unwrap();
    assert_eq!(grid.value(at.row, at.column), input);
    assert_eq!(snapshot.confirmed_result(at), Some(&expected), "{source}");
    assert_eq!(snapshot.spill(at), None, "{source}");
}

#[test]
fn expression_samples_produce_typed_final_values_in_the_same_cell() {
    let (doc, at, mut calculator) = expression_inputs();
    for (source, expected) in [
        ("=SUM(A1,B1)+1", Number(6.0)),
        ("=SUM(A1*2,B1)", Number(7.0)),
        ("=SUM((A1),1)", Number(3.0)),
        ("=LOG10(A1*50)", Number(2.0)),
        (r#"=ROUND(A1/B1,LEN("ab"))"#, Number(0.67)),
        ("=ROW(A1)+A1", Number(3.0)),
        (r#"=COUNTIF(A1:A3,">1")*2"#, Number(4.0)),
        ("=SUM(OFFSET(A1,0,0,3,1))", Number(6.0)),
        ("=AVERAGE(A1:A3)", Number(3.0)),
        (r#"=A2&"x""#, Text("x".into())),
        ("=LET(x,A1,SUM(x,1))", Number(3.0)),
        ("=LET(x,5,IFERROR(SUM(x,1),6))+1", Number(7.0)),
        ("=IF(ISREF(IF(1,A1,0)),7,7)", Number(7.0)),
        ("=MAX(IFERROR(INDEX(B1:B2,0),0))", Number(3.0)),
        ("=MAX(IFNA(INDEX(B1:B2,0),0))", Number(3.0)),
        ("=MAX(IFS(1,INDEX(B1:B2,0)))", Number(3.0)),
        ("=MAX(SWITCH(1,1,INDEX(B1:B2,0)))", Number(3.0)),
        ("=MAX(XLOOKUP(9,A1:A3,A1:A3,INDEX(B1:B2,0)))", Number(3.0)),
        ("=MAX(FILTER(B1:B2,B1:B2<0,INDEX(B1:B2,0)))", Number(3.0)),
        ("=MAX(SORT(A1:B1))", Number(3.0)),
        ("=MAX(SORTBY(A1:B1,C1))", Number(3.0)),
        ("=SUM(LET(x,B1:B2,x))", Number(3.0)),
        ("=IFERROR(A1,0)+1", Number(3.0)),
        ("=A1+PERMUT(3,A1)", Number(8.0)),
        ("=IFERROR(A1/B1,0)", Number(2.0 / 3.0)),
        ("=SUMPRODUCT(LEN(B1:B3))", Number(1.0)),
        ("=SUMPRODUCT((A1:A3>1)*LEN(B1))", Number(2.0)),
        ("=COUNTIF(A1:A3,MAX({1,2;1,2}))", Number(1.0)),
        (r#"=A1&"A3""#, Text("2A3".into())),
        ("=A1/0", Error("#DIV/0!".into())),
    ] {
        check_at(&doc, &mut calculator, at, source, expected);
        if source == "=IFERROR(A1/B1,0)" {
            let snapshot = doc.snapshot().unwrap();
            let Some(Number(n)) = snapshot.confirmed_result(at) else {
                panic!("{source}")
            };
            assert_eq!(number_text(*n, Locale::EnUs).unwrap(), "0.666666666666667");
        }
    }
}
