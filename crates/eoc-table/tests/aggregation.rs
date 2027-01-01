#[path = "aggregation/database.rs"]
mod database;
#[path = "aggregation/host.rs"]
mod host;
#[path = "aggregation/subtotal.rs"]
mod subtotal;

use Value::{Boolean, Error, Number};
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue as V, Model, Object,
    SheetProtection, SheetVisibility, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS, Worksheet,
};
use eoc_table::{
    eval::{self, Context, EvalError, Output},
    formula::parse,
    workbook::table,
};

const CLOCK: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 16_384,
};

fn book(entries: impl IntoIterator<Item = (u32, u32, V)>) -> Model {
    let mut data = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for (row, column, value) in entries {
        data.set_value(row, column, value).unwrap();
    }
    let mut model = Model::default();
    let id = model.insert(Object::Table(data)).unwrap();
    model
        .set_sheet(
            id,
            Worksheet {
                name: "Data".into(),
                visibility: SheetVisibility::Visible,
                protection: SheetProtection::None,
            },
        )
        .unwrap();
    model
}

fn run(model: &Model, source: &str, cell_limit: usize) -> Result<Output, EvalError> {
    let id = model.order()[0];
    let data = table(model, id).unwrap();
    let at = CellAddress {
        table: id,
        row: 0,
        column: 20,
    };
    eval::evaluate(
        &parse(source).unwrap(),
        at,
        model,
        &Context {
            cell_limit,
            ..CLOCK
        },
        |at| {
            Ok(match data.value(at.row, at.column) {
                V::Blank => Value::Blank,
                V::Number(n) => Number(n),
                V::Boolean(b) => Boolean(b),
                V::Text(s) => Value::Text(s),
                V::Error(code) => Error(code),
                V::Formula(_) => return Err(EvalError::Pending(at)),
            })
        },
        |_| None,
        |area| {
            let mut keys: Vec<_> = data
                .occupied(
                    area.first_row..area.first_row + area.row_count,
                    area.first_column..area.first_column + area.column_count,
                )
                .map(|(row, column)| CellAddress {
                    table: id,
                    row,
                    column,
                })
                .collect();
            keys.reverse();
            Ok(keys)
        },
    )
}

fn check(model: &Model, source: &str, expected: Value) {
    let result = run(model, source, CLOCK.cell_limit).unwrap();
    assert_eq!((result.rows, result.columns), (1, 1), "{source}");
    match (&result.values[0], &expected) {
        (Number(n), Number(want)) => {
            assert!(
                (n - want).abs() <= 1e-12 * want.abs().max(1.0),
                "{source} {n} {want}"
            );
        }
        _ => assert_eq!(result.values, [expected], "{source}"),
    }
}

fn numbers(model: &Model, cases: &[(&str, f64)]) {
    for &(source, expected) in cases {
        check(model, source, Number(expected));
    }
}

fn errors(model: &Model, cases: &[(&str, &str)]) {
    for &(source, code) in cases {
        check(model, source, Error(code.into()));
    }
}

fn text(s: &str) -> V {
    V::Text(s.into())
}

#[test]
fn locked_host_aggregation_examples_keep_references_and_array_arithmetic() {
    let model = book([
        (0, 0, V::Number(2.)),
        (2, 0, V::Number(4.)),
        (0, 1, V::Number(3.)),
        (0, 5, V::Number(3.)),
        (1, 5, V::Number(1.)),
        (2, 5, V::Number(2.)),
        (3, 5, V::Number(3.)),
    ]);
    numbers(
        &model,
        &[
            (r#"=COUNTIF(F1:F4,3)+SUMIFS(F1:F4,F1:F4,">1")"#, 10.),
            (r#"=COUNTIF(A1:A3,">1")*2"#, 4.),
            ("=AVERAGE(A1:A3)", 3.),
            ("=A1+PERMUT(3,A1)", 8.),
            ("=SUMPRODUCT((A1:A3>1)*LEN(B1))", 2.),
            ("=COUNTIF(A1:A3,MAX({1,2;1,2}))", 1.),
            ("=SUMPRODUCT(LEN(B1:B3))", 1.),
            ("=SUM(OFFSET(A1,0,0,3,1))", 6.),
        ],
    );
    check(&model, "=AND(F1>2,NOT(F2=2))", Boolean(true));
}

#[test]
fn locked_host_data_workbook_uses_real_signed_amounts_and_multiple_conditions() {
    let mut entries = Vec::new();
    for r in 1..=100 {
        let mut sum = 0;
        for col in 0..5 {
            let n = (r * 7 + col * 13) % 100;
            entries.push((r - 1, col, V::Number(f64::from(n))));
            sum += n;
        }
        let amount = if r % 2 == 0 {
            f64::from(sum)
        } else {
            -f64::from(sum)
        };
        entries.push((r - 1, 5, V::Number(amount)));
        entries.push((r - 1, 6, V::Text(format!("cat{}", r % 7))));
    }
    let model = book(entries);
    numbers(
        &model,
        &[
            (
                r#"=SUMIFS(Data!$F$1:$F$100,Data!$G$1:$G$100,"cat3",Data!$A$1:$A$100,">50")"#,
                1_950.,
            ),
            (r#"=COUNTIFS(G1:G100,"cat1",B1:B100,"<40")"#, 8.),
            (r#"=AVERAGEIFS(C1:C100,D1:D100,"<30")"#, 44.833333333333336),
            ("=SUMPRODUCT((A1:A100>10)*(B1:B100<90)*F1:F100)", -230.),
            ("=ROUND(STDEV(C1:C100),3)", 29.011),
            ("=MEDIAN(D1:D100)", 49.5),
            ("=LARGE(E1:E100,5)", 95.),
            ("=SUMPRODUCT(A1:A100,B1:B100)", 271_800.),
        ],
    );
}

#[test]
fn scalar_coercion_is_distinct_from_values_in_arrays_and_ranges() {
    let model = book([
        (0, 0, V::Number(6.)),
        (1, 0, V::Boolean(true)),
        (2, 0, text("7")),
        (3, 0, text("")),
        (5, 0, V::Error("#N/A".into())),
        (6, 0, V::Error("#REF!".into())),
    ]);
    numbers(
        &model,
        &[
            (r#"=SUM(A1:A5,TRUE,"7")"#, 14.),
            (r#"=MIN(A1:A5,"2")"#, 2.),
            (r#"=MAX({2,TRUE,"7"})"#, 2.),
            (r#"=COUNT(A:A,"7",TRUE,#REF!)"#, 3.),
            (r#"=COUNTA(A:A,"",#VALUE!)"#, 8.),
            (r#"=PRODUCT(A1:A5,TRUE,"2")"#, 12.),
            ("=PRODUCT(B:B)", 0.),
            (r#"=SUMSQ(A1:A5,TRUE,"2")"#, 41.),
            (r#"=SUMPRODUCT({2,3,"7",TRUE},{3,2,4,8})"#, 12.),
            ("=SUM(1E15,0.01,-1E15)", 0.01),
        ],
    );
    check(&model, "=AND(A1:A5)", Boolean(true));
    check(&model, "=OR(A3:A5,0)", Boolean(false));
    errors(
        &model,
        &[
            ("=AND(A3:A5)", "#VALUE!"),
            ("=OR(TRUE,#N/A)", "#N/A"),
            ("=AND(FALSE,#REF!)", "#REF!"),
            ("=SUM(A:A,#REF!)", "#REF!"),
            ("=SUM(A:A,1E308,1E308)", "#N/A"),
            ("=PRODUCT(A6:A7)", "#N/A"),
            ("=SUMPRODUCT(A1:A3,B1:B2)", "#VALUE!"),
            ("=SUMPRODUCT(B6:B7,A6:A7)", "#N/A"),
            ("=SUMSQ(1E200)", "#NUM!"),
            ("=PRODUCT(1E200,1E200)", "#NUM!"),
        ],
    );
}

#[test]
fn rank_statistics_avoid_overflow_and_expand_the_requested_order() {
    let model = book([]);
    numbers(
        &model,
        &[
            (
                "=STDEV(100000000000001,100000000000002,100000000000003)",
                1.,
            ),
            ("=_xlfn.STDEV.S({1,3,5})", 2.),
            ("=STDEV.S(-1E150,1E150)", 2.0_f64.sqrt() * 1e150),
            ("=MEDIAN(1E308,1E308)", 1e308),
            ("=MEDIAN({2,1,2,5,8})", 2.),
            ("=PERMUT(5.9,2.9)", 20.),
            ("=PERMUT(9,0)", 1.),
            ("=PERMUT(0,0)", 1.),
        ],
    );
    errors(
        &model,
        &[
            ("=STDEV(2)", "#DIV/0!"),
            ("=STDEV.S(A1:A2)", "#DIV/0!"),
            ("=MEDIAN(A1:A2)", "#NUM!"),
            ("=LARGE({1,2},3)", "#NUM!"),
            ("=LARGE({1,2},0)", "#NUM!"),
            ("=PERMUT(1,2)", "#NUM!"),
            ("=PERMUT(200,171)", "#NUM!"),
            ("=PERMUT(0,1)", "#NUM!"),
            ("=STDEV.S(-1E200,1E200)", "#NUM!"),
            (r#"=PERMUT("A",2)"#, "#VALUE!"),
        ],
    );
    let rank = run(&model, "=LARGE({1,9,7,7},{1,2,3,5})", 16).unwrap();
    assert_eq!((rank.rows, rank.columns), (1, 4));
    assert_eq!(
        rank.values,
        [Number(9.), Number(7.), Number(7.), Error("#NUM!".into())]
    );
    let p = run(&model, "=PERMUT({3;5},{1,2})", 8).unwrap();
    assert_eq!((p.rows, p.columns), (2, 2));
    assert_eq!(p.values, [Number(3.), Number(6.), Number(5.), Number(20.)]);
}

#[test]
fn conditional_aggregates_pair_rows_by_offset_and_ignore_unmatched_errors() {
    let model = book([
        (0, 0, text("A")),
        (0, 1, V::Number(2.)),
        (0, 2, V::Number(1.)),
        (1, 0, text("a")),
        (1, 1, V::Number(-4.)),
        (1, 2, V::Number(2.)),
        (2, 0, text("B")),
        (2, 1, V::Error("#N/A".into())),
        (2, 2, V::Number(3.)),
        (3, 0, text("A?")),
        (3, 1, V::Number(6.)),
        (3, 2, V::Number(2.)),
        (4, 0, text("A*")),
        (4, 1, V::Number(8.)),
        (4, 2, V::Number(4.)),
        (5, 0, text("A~")),
        (5, 1, V::Number(10.)),
        (5, 2, V::Number(4.)),
        (6, 0, V::Number(9.)),
        (6, 1, V::Number(1.)),
        (6, 2, V::Number(0.)),
        (7, 0, text("9")),
        (7, 1, V::Number(5.)),
        (7, 2, V::Boolean(true)),
        (8, 0, text("")),
        (8, 1, text("3")),
        (9, 1, V::Number(10.)),
    ]);
    numbers(
        &model,
        &[
            (r#"=SUMIF(A1:A10,"a",B1)"#, -2.),
            (r#"=AVERAGEIF(A1:A10,"a",B1:B2)"#, -1.),
            (r#"=SUMIF(A1:A10,"A~?",B1)"#, 6.),
            (r#"=SUMIF(A1:A10,"A~*",B1)"#, 8.),
            (r#"=SUMIF(A1:A10,"A~~",B1)"#, 10.),
            (
                r#"=SUMIFS(B1:B10,A1:A10,"a*",C1:C10,">=2",C1:C10,"<4")"#,
                2.,
            ),
            (r#"=MAXIFS(B1:B10,A1:A10,"a*",C1:C10,"<=2")"#, 6.),
            (r#"=MINIFS(B1:B10,A1:A10,"a*",C1:C10,"<=2")"#, -4.),
            (r#"=MAXIFS(B1:B10,A1:A10,"Z")"#, 0.),
            (r#"=MINIFS(B1:B10,A1:A10,"Z")"#, 0.),
            (r#"=COUNTIF(A1:A10,"A?")"#, 3.),
            (r#"=COUNTIF(A1:A10,"<>")"#, 9.),
            (r#"=COUNTIF(A1:A10,"")"#, 2.),
            (r##"=COUNTIF(B1:B10,"#N/A")"##, 1.),
            ("=COUNTIF(A1:A10,9)", 2.),
            ("=COUNTIF(C1:C10,D1)", 1.),
            ("=COUNTIF(C1:C10,TRUE)", 1.),
            ("=AVERAGEIFS(B1:B10,C1:C10,0)", 1.),
            ("=MAXIFS(B1:B10,C1:C10,#REF!)", 0.),
            ("=SUMIFS(C1:C10,A1:A10,9)", 0.),
            (r#"=COUNTIFS(A1:A10,"A*",C1:C10,">1")"#, 4.),
            (r#"=SUMIF(C1:C10,">1")"#, 15.),
            (r#"=AVERAGEIF(C1:C10,">1")"#, 3.),
        ],
    );
    errors(
        &model,
        &[
            (r#"=SUMIF(A1:A10,"B",B1)"#, "#N/A"),
            (r#"=AVERAGEIF(A1:A10,"Z",B1)"#, "#DIV/0!"),
            (r#"=AVERAGEIFS(B1:B10,A1:A10,"Z")"#, "#DIV/0!"),
            (r#"=SUMIFS(B1:B9,A1:A10,"A")"#, "#VALUE!"),
            (r#"=COUNTIFS(A1:A10,"A",B1:B2,0)"#, "#VALUE!"),
            ("=COUNTIF(#REF!,#N/A)", "#REF!"),
            ("=SUMIF(A1:A10,1,XFD1048576)", "#REF!"),
        ],
    );
    let matrix = run(&model, r#"=COUNTIFS(A1:A10,{"A","A?"},C1:C10,{1;2;4})"#, 32).unwrap();
    assert_eq!((matrix.rows, matrix.columns), (3, 2));
    assert_eq!(
        matrix.values,
        [
            Number(1.),
            Number(0.),
            Number(1.),
            Number(1.),
            Number(0.),
            Number(2.)
        ]
    );
    let sums = run(&model, r#"=SUMIF(A1:A10,{"A","B","A?"},B1)"#, 32).unwrap();
    assert_eq!(
        sums.values,
        [Number(-2.), Error("#N/A".into()), Number(24.)]
    );
}

#[test]
fn sparse_union_retains_blank_offsets_disjoint_cells_and_full_dependencies_under_a_small_limit() {
    let model = book([
        (0, 0, V::Number(1.)),
        (WORKSHEET_ROWS - 1, 0, V::Number(2.)),
        (1, 1, V::Number(3.)),
        (WORKSHEET_ROWS - 1, 1, V::Number(4.)),
        (WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1, V::Number(3.)),
    ]);
    for (source, result) in [
        (r#"=COUNTIF(A:A,"")"#, 1_048_574.),
        (r#"=COUNTIFS(A:A,"",B:B,"")"#, 1_048_573.),
        (r#"=COUNTIFS(A:A,"",B:B,"<>")"#, 1.),
        (r#"=SUMIF(A:A,"",B1)"#, 3.),
        ("=SUMPRODUCT(A:A,B:B)", 8.),
        (r#"=SUMIFS(B:B,A:A,">1")"#, 4.),
        (r#"=COUNTIF(A:XFD,"")"#, 17_179_869_179.),
        ("=SUM(A:XFD)", 13.),
    ] {
        assert_eq!(
            run(&model, source, 6).unwrap().values,
            [Number(result)],
            "{source}"
        );
    }
    let result = run(&model, "=COUNTIFS(A:A,2,B:B,4)", 4).unwrap();
    assert_eq!(result.values, [Number(1.)]);
    assert_eq!(result.dependencies.len(), 2);
    for col in 0..2 {
        assert!(result.dependencies.contains(&CellRange {
            table: model.order()[0],
            first_row: 0,
            first_column: col,
            row_count: WORKSHEET_ROWS,
            column_count: 1,
        }));
    }
    assert_eq!(
        run(&model, "=SUMPRODUCT(A:A,B:B)", 3),
        Err(EvalError::Limit)
    );
    assert_eq!(
        run(&model, "=COUNTIFS(A:A,2,B:B,4)", 1),
        Err(EvalError::Limit)
    );
}

#[test]
fn formula_conditions_and_implicit_spill_members_recalculate_after_a_blank_row_changes() {
    use eoc_table::{
        calculation::{Calculator, Command},
        edit::set_value,
        workbook::new_workbook,
    };

    let doc = new_workbook().unwrap();
    let first = doc.snapshot().unwrap();
    let id = first.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let model = doc
        .edit(first.version(), |tx| {
            set_value(tx, at(0, 0), V::Formula("=SEQUENCE(4,1,1,1)".into()))?;
            set_value(tx, at(0, 1), V::Number(2.))?;
            set_value(tx, at(3, 1), V::Number(3.))?;
            set_value(tx, at(0, 2), V::Formula(r#"=SUMIFS(B:B,A:A,">1")"#.into()))?;
            set_value(tx, at(1, 2), V::Formula("=SUMPRODUCT(A:A,B:B)".into()))?;
            set_value(
                tx,
                at(2, 2),
                V::Formula(r#"=COUNTIFS(A:A,"<>",B:B,"")"#.into()),
            )
        })
        .unwrap();
    let mut calc = Calculator::default();
    let old = calc
        .calculate(&doc, model.version(), Command::Full, CLOCK)
        .unwrap();
    assert!(old.failures.is_empty(), "{:?}", old.failures);
    assert_eq!(old.snapshot.confirmed_result(at(0, 2)), Some(&Number(3.)));
    assert_eq!(old.snapshot.confirmed_result(at(1, 2)), Some(&Number(14.)));
    assert_eq!(old.snapshot.confirmed_result(at(2, 2)), Some(&Number(2.)));
    let edited = doc
        .edit(old.snapshot.version(), |tx| {
            set_value(tx, at(2, 1), V::Number(5.))
        })
        .unwrap();
    let current = calc
        .calculate(&doc, edited.version(), Command::Edit, CLOCK)
        .unwrap();
    assert!(current.failures.is_empty(), "{:?}", current.failures);
    for (i, expected) in [8., 29., 1.].into_iter().enumerate() {
        let target = at(i as u32, 2);
        assert!(calc.dependents(at(2, 1)).contains(&target));
        assert!(current.evaluated.contains(&target));
        assert_eq!(
            current.snapshot.confirmed_result(target),
            Some(&Number(expected))
        );
    }
    assert_eq!(old.snapshot.confirmed_result(at(1, 2)), Some(&Number(14.)));
}

#[test]
fn date_criteria_share_the_formula_calendar_including_serial_sixty() {
    let model = book([
        (0, 0, V::Number(59.)),
        (1, 0, V::Number(60.)),
        (2, 0, V::Number(61.)),
        (3, 0, V::Number(62.)),
    ]);
    numbers(
        &model,
        &[
            (r#"=COUNTIFS(A1:A4,">=2/29/1900",A1:A4,"<3/2/1900")"#, 2.),
            (r#"=SUMIF(A1:A4,"<=1900-02-29")"#, 119.),
            (r#"=SUMIF(A1:A4,">"&DATE(1900,2,29))"#, 123.),
        ],
    );
}

#[test]
fn sumsq_and_sample_deviation_return_typed_errors_before_those_of_ranges_and_arrays() {
    let model = book([
        (0, 0, V::Number(1.)),
        (1, 0, V::Error("#N/A".into())),
        (2, 0, V::Number(3.)),
        (3, 0, V::Error("#REF!".into())),
        (4, 0, V::Number(5.)),
    ]);
    for (function, n) in [("SUMSQ", 35.), ("STDEV", 2.), ("STDEV.S", 2.)] {
        for data in ["A1,A3,A5", "{1,3,5}"] {
            check(&model, &format!("={function}({data})"), Number(n));
        }
        for data in ["A1:A5", "A1,A2,A3,A4,A5", "{1,#N/A,3,#REF!,5}"] {
            check(
                &model,
                &format!("={function}({data})"),
                Error("#N/A".into()),
            );
        }
        check(
            &model,
            &format!("={function}(A1:A5,#REF!,#N/A)"),
            Error("#REF!".into()),
        );
        check(
            &model,
            &format!("={function}(1,NA(),3)"),
            Error("#N/A".into()),
        );
    }
    errors(
        &model,
        &[
            ("=AGGREGATE(7,0,A1:A5)", "#N/A"),
            ("=SUBTOTAL(7,A1:A5)", "#N/A"),
        ],
    );
    check(&model, "=AGGREGATE(7,2,A1:A5)", Number(2.));
}
