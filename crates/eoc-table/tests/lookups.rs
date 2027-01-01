use Value::{Boolean, Error, Number, Text};
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Model, Object, Table,
    WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    eval::{Context, EvalError, Output, evaluate},
    formula::parse,
};

struct Sheet {
    model: Model,
    at: CellAddress,
}

impl Sheet {
    fn new(cells: impl IntoIterator<Item = (u32, u32, CellValue)>) -> Self {
        let mut sheet = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
        for (r, c, value) in cells {
            sheet.set_value(r, c, value).unwrap();
        }
        let mut model = Model::default();
        let table = model.insert(Object::Table(sheet)).unwrap();
        Self {
            model,
            at: CellAddress {
                table,
                row: 4,
                column: 7,
            },
        }
    }

    fn run(&self, formula: &str, cell_limit: usize) -> Result<Output, EvalError> {
        let Object::Table(sheet) = self.model.object(self.at.table)? else {
            unreachable!()
        };
        evaluate(
            &parse(formula).unwrap(),
            self.at,
            &self.model,
            &Context {
                now: 45_123.75,
                seed: 57,
                cell_limit,
            },
            |at| {
                Ok(match sheet.value(at.row, at.column) {
                    CellValue::Number(n) => Number(n),
                    CellValue::Text(s) => Text(s),
                    CellValue::Error(s) => Error(s),
                    CellValue::Boolean(b) => Boolean(b),
                    CellValue::Blank => Value::Blank,
                    CellValue::Formula(_) => return Err(EvalError::Pending(at)),
                })
            },
            |_| None,
            |area| {
                let mut addresses: Vec<_> = sheet
                    .cells()
                    .filter_map(|((row, column), _)| {
                        (row.wrapping_sub(area.first_row) < area.row_count
                            && column.wrapping_sub(area.first_column) < area.column_count)
                            .then_some(CellAddress {
                                table: area.table,
                                row,
                                column,
                            })
                    })
                    .collect();
                addresses.reverse();
                Ok(addresses)
            },
        )
    }

    fn check(&self, formula: &str, rows: u32, columns: u32, values: &[Value]) {
        let out = self.run(formula, 256).unwrap();
        assert_eq!((out.rows, out.columns), (rows, columns), "{formula}");
        assert_eq!(out.values, values, "{formula}");
    }

    fn one(&self, formula: &str, value: Value) {
        self.check(formula, 1, 1, &[value]);
    }

    fn numbers(&self, formula: &str, rows: u32, columns: u32, numbers: &[f64]) {
        let values: Vec<_> = numbers.iter().copied().map(Number).collect();
        self.check(formula, rows, columns, &values);
    }
}

#[test]
fn host_combinations_use_actual_lookup_keys_spills_and_range_fallbacks() {
    let sheet = Sheet::new([
        (0, 0, CellValue::Number(2.0)),
        (2, 0, CellValue::Number(4.0)),
        (0, 1, CellValue::Number(3.0)),
        (0, 5, CellValue::Number(3.0)),
        (1, 5, CellValue::Number(1.0)),
        (2, 5, CellValue::Number(2.0)),
        (3, 5, CellValue::Number(3.0)),
    ]);
    for (formula, answer) in [
        (
            "=XLOOKUP(2,F2:F4,F2:F4*10)+INDEX(F1:F4,MATCH(1,F1:F4,0))",
            21.0,
        ),
        ("=SUM(SORT(UNIQUE(F1:F4),1,-1))", 6.0),
        ("=ROWS(FILTER(F1:F4,F1:F4>1))*SUM(SEQUENCE(3))", 18.0),
        ("=ROW(A1)+A1", 3.0),
        ("=MAX(IFERROR(INDEX(B1:B2,0),0))", 3.0),
        ("=MAX(XLOOKUP(9,A1:A3,A1:A3,INDEX(B1:B2,0)))", 3.0),
        ("=MAX(FILTER(B1:B2,B1:B2<0,INDEX(B1:B2,0)))", 3.0),
        ("=MAX(SORT(A1:B1))", 3.0),
        ("=MAX(SORTBY(A1:B1,C1))", 3.0),
    ] {
        sheet.one(formula, Number(answer));
    }
}

#[test]
fn reference_identity_survives_index_and_selected_xlookup_result() {
    let sheet = Sheet::new([
        (0, 0, CellValue::Number(3.0)),
        (1, 0, CellValue::Number(1.0)),
        (2, 0, CellValue::Number(2.0)),
        (0, 1, CellValue::Number(30.0)),
        (1, 1, CellValue::Number(10.0)),
        (2, 1, CellValue::Number(20.0)),
    ]);
    for formula in [
        "=ISREF(INDEX(A1:B3,2,1))",
        "=ISREF(INDEX(A1:B3,0,2))",
        "=ISREF(XLOOKUP(2,A1:A3,B1:B3))",
        "=ISREF(IF(1,A1,0))",
    ] {
        sheet.one(formula, Boolean(true));
    }
    for formula in [
        "=ISREF(INDEX({1,2},2))",
        "=ISREF(A1+0)",
        "=ISREF(#REF!)",
        "=ISREF(VLOOKUP(1,A1:B3,2,0))",
    ] {
        sheet.one(formula, Boolean(false));
    }
    sheet.one("=SUM(A1:INDEX(A:A,3))", Number(6.0));
    sheet.one(
        "=SUM(XLOOKUP(3,A1:A3,B1:B3):XLOOKUP(2,A1:A3,B1:B3))",
        Number(60.0),
    );
    sheet.one("=INDEX((A1:A3,B1:B3),2,1,2)", Number(10.0));
    sheet.one("=INDEX(A1:B1,2)", Number(30.0));
    sheet.numbers("=INDEX(A1:B3,0,2)", 3, 1, &[30.0, 10.0, 20.0]);
    sheet.numbers("=INDEX(A1:B3,2,0)", 1, 2, &[1.0, 10.0]);
    sheet.numbers("=INDEX(A1:B3,{3;1},{2,1})", 2, 2, &[20.0, 2.0, 30.0, 3.0]);
    sheet.numbers("=XLOOKUP(1,A1:A3,A1:B3)", 1, 2, &[1.0, 10.0]);
    sheet.numbers("=XLOOKUP(30,A1:B1,A1:B3)", 3, 1, &[30.0, 10.0, 20.0]);
    sheet.one("=INDEX(A1:B3,4,1)", Error("#REF!".into()));
    sheet.one("=INDEX((A1:A3,B1:B3),1,1,3)", Error("#REF!".into()));
}

#[test]
fn dimension_queries_do_not_dereference_values_or_schedule_pending_cells() {
    let sheet = Sheet::new([(1, 2, CellValue::Formula("=1+1".into()))]);
    for (formula, answer) in [
        ("=ROW()", 5.0),
        ("=COLUMN()", 8.0),
        ("=ROWS(C:C)", f64::from(WORKSHEET_ROWS)),
        ("=COLUMNS(2:2)", f64::from(WORKSHEET_COLUMNS)),
        ("=ROWS(INDEX(A1:C3,0,3))", 3.0),
        ("=COLUMNS({1,2,3;4,5,6})", 3.0),
    ] {
        let result = sheet.run(formula, 8).unwrap();
        assert_eq!(result.values, [Number(answer)], "{formula}");
        assert!(result.dependencies.is_empty(), "{formula}");
    }
    sheet.numbers("=ROW(C2:E4)", 3, 1, &[2.0, 3.0, 4.0]);
    sheet.numbers("=COLUMN(C2:E4)", 1, 3, &[3.0, 4.0, 5.0]);
    sheet.one("=COLUMN(2)", Error("#VALUE!".into()));
    assert_eq!(
        sheet.run("=INDEX(A1:C3,2,3)", 8),
        Err(EvalError::Pending(CellAddress {
            table: sheet.at.table,
            row: 1,
            column: 2,
        }))
    );
}

#[test]
fn legacy_and_modern_modes_pick_the_correct_neighbor_and_duplicate() {
    let sheet = Sheet::new([]);
    for (formula, answer) in [
        ("=MATCH(2,{1,2,2,4})", 3.0),
        ("=MATCH(2,{1,2,2,4},0)", 2.0),
        ("=MATCH(3,{5,4,2,1},-1)", 2.0),
        ("=MATCH(3,{1,2,4,5},1)", 2.0),
        ("=VLOOKUP(3,{1,10;2,20;2,25;4,40},2)", 25.0),
        ("=VLOOKUP(2,{1,10;2,20;2,25;4,40},2,FALSE)", 20.0),
        ("=XMATCH(2,{1,2,2,4})", 2.0),
        ("=XMATCH(2,{1,2,2,4},0,-1)", 3.0),
        ("=XMATCH(3,{5,2,4,1},-1)", 2.0),
        ("=XMATCH(3,{5,2,4,1},1)", 3.0),
        ("=XMATCH(3,{1,2,4,5},-1,2)", 2.0),
        ("=XMATCH(3,{1,2,4,5},1,2)", 3.0),
        ("=XMATCH(3,{5,4,2,1},-1,-2)", 3.0),
        ("=XMATCH(3,{5,4,2,1},1,-2)", 2.0),
        ("=XLOOKUP(2,{1,2,2,4},{10,20,25,40},,0,-1)", 25.0),
        ("=XLOOKUP(3,{1,2,4,5},{10,20,40,50},,-1,2)", 20.0),
        ("=XLOOKUP(3,{5,4,2,1},{50,40,20,10},,1,-2)", 40.0),
        ("=XLOOKUP(0,{1,2},{10,20},7,-1)", 7.0),
        ("=XLOOKUP(8,{1,2},{10,20},7,1)", 7.0),
        ("=XLOOKUP(2,{#REF!,2},{1,2},8)", 2.0),
        ("=MATCH(5,{21,13,8,5,5,3,2,1},1)", 5.0),
        ("=MATCH(7,{21,13,8,5,5,3,2,1},1)", 8.0),
        (r#"=XMATCH("abc",{1,"x",TRUE,9},-1)"#, 4.0),
        (r#"=XMATCH("x",{TRUE,FALSE,"a"},1)"#, 2.0),
        ("=XMATCH(5,{5,5,5,5,5},0,2)", 1.0),
        ("=XMATCH(5,{5,5,5,5,5},0,-2)", 5.0),
        (r#"=XMATCH("ss",{"ß"})"#, 1.0),
        (r#"=XMATCH("^a.*e$",{"Apple","apple"},3)"#, 2.0),
        (r#"=XMATCH(7,{"17","7"},3)"#, 1.0),
    ] {
        sheet.one(formula, Number(answer));
    }
    sheet.numbers(
        "=VLOOKUP({2;1},{1,10,11;2,20,21},{3,2},0)",
        2,
        1,
        &[21.0, 11.0],
    );
    sheet.numbers("=XMATCH({1;3;2},{3;2;1})", 3, 1, &[3.0, 1.0, 2.0]);
    sheet.numbers(
        "=XLOOKUP({2;9;1},{1;2},{10,11;20,21},7)",
        3,
        1,
        &[20.0, 7.0, 10.0],
    );
}

#[test]
fn wildcard_modes_fold_case_respect_escapes_and_distinguish_text_from_numbers() {
    let sheet = Sheet::new([]);
    for (formula, answer) in [
        (r#"=MATCH("p?",{"P7","P8"},0)"#, 1.0),
        (r#"=MATCH("P~*",{"P7","P*"},0)"#, 2.0),
        (r#"=MATCH("P~~",{"P7","P~"},0)"#, 2.0),
        (r#"=VLOOKUP("p*",{"P7",10;"P8",20},2,0)"#, 10.0),
        (r#"=XLOOKUP("p*",{"P7","P*"},{1,2})"#, 2.0),
        (r#"=XLOOKUP("p*",{"P7","P8"},{1,2},,2,-1)"#, 2.0),
        (r#"=XMATCH("p~?",{"P7","P?"},2)"#, 2.0),
        (r#"=XMATCH("*",{1,"P7"},2)"#, 2.0),
        (r#"=XMATCH("2",{2,"2"})"#, 2.0),
        (r#"=XLOOKUP(2,{"2",2},{10,20})"#, 20.0),
    ] {
        sheet.one(formula, Number(answer));
    }
}

#[test]
fn lookup_misses_shape_errors_and_matched_error_values_stay_distinct() {
    let sheet = Sheet::new([]);
    for (formula, code) in [
        ("=XLOOKUP(8,{1,2},{10,20})", "#N/A"),
        ("=XLOOKUP(8,{1,2},{10,20},,0,-1)", "#N/A"),
        ("=VLOOKUP(8,{1,10;2,20},2,0)", "#N/A"),
        ("=VLOOKUP(1,{1,10;2,20},3,0)", "#REF!"),
        ("=VLOOKUP(1,{1,10;2,20},0,0)", "#VALUE!"),
        ("=MATCH(1,{1,2;3,4},0)", "#N/A"),
        (r#"=MATCH("ss",{"ß"},0)"#, "#N/A"),
        (r#"=XMATCH("[",{"a"},3)"#, "#VALUE!"),
        ("=XMATCH(1,{1,2;3,4})", "#VALUE!"),
        ("=XMATCH(1,{1,2},0,3)", "#VALUE!"),
        ("=XLOOKUP(1,{1,2},{1;2},8)", "#VALUE!"),
        ("=XLOOKUP(1,{1,2},{#N/A,2},8)", "#N/A"),
        ("=XLOOKUP(#DIV/0!,{1,2},{1,2},8)", "#DIV/0!"),
        ("=XLOOKUP(3,{#REF!,2},{1,2})", "#N/A"),
        ("=XMATCH(8,{5,4,2,1},1,-2)", "#N/A"),
        ("=XMATCH(0,{1,2,4,5},-1,2)", "#N/A"),
    ] {
        sheet.one(formula, Error(code.into()));
    }
}

#[test]
fn unused_fallback_and_unselected_return_cells_do_not_request_calculation() {
    let sheet = Sheet::new([
        (0, 0, CellValue::Number(2.0)),
        (1, 0, CellValue::Number(3.0)),
        (0, 1, CellValue::Number(20.0)),
        (1, 1, CellValue::Formula("=1+1".into())),
        (0, 3, CellValue::Formula("=2+2".into())),
    ]);
    for formula in [
        "=XLOOKUP(2,A1:A2,B1:B2,D1+1)",
        "=FILTER(B1:B2,A1:A2=2,D1+1)",
        "=VLOOKUP(2,A1:B2,2,0)",
        "=INDEX(B1:B2,1)",
    ] {
        let out = sheet.run(formula, 8).unwrap();
        assert_eq!(out.values, [Number(20.0)]);
        assert!(
            out.dependencies.iter().all(|area| {
                area.first_column + area.column_count <= 1
                    || area.first_column == 1 && area.first_row == 0 && area.row_count == 1
            }),
            "{formula}"
        );
    }
    for formula in [
        "=XLOOKUP(9,A1:A2,B1:B2,D1+1)",
        "=FILTER(B1:B2,A1:A2=9,D1+1)",
    ] {
        assert_eq!(
            sheet.run(formula, 8),
            Err(EvalError::Pending(CellAddress {
                table: sheet.at.table,
                row: 0,
                column: 3,
            }))
        );
    }
}

#[test]
fn sparse_full_columns_preserve_gaps_positions_and_dependency_ranges() {
    let last = WORKSHEET_ROWS - 1;
    let sheet = Sheet::new([
        (0, 0, CellValue::Number(1.0)),
        (0, 1, CellValue::Number(7.0)),
        (last, 0, CellValue::Number(5.0)),
        (last, 1, CellValue::Number(9.0)),
    ]);
    let whole = CellRange {
        table: sheet.at.table,
        first_row: 0,
        first_column: 0,
        row_count: WORKSHEET_ROWS,
        column_count: 1,
    };
    for (formula, answer) in [
        ("=XLOOKUP(5,A:A,B:B)", 9.0),
        ("=MATCH(5,A:A,0)", f64::from(WORKSHEET_ROWS)),
        ("=XMATCH(5,A:A,0,-1)", f64::from(WORKSHEET_ROWS)),
        ("=VLOOKUP(5,A:B,2,0)", 9.0),
        ("=XMATCH(,A:A)", 2.0),
        ("=XMATCH(,A:A,0,-1)", f64::from(last)),
    ] {
        let result = sheet.run(formula, 4).unwrap();
        assert_eq!(result.values, [Number(answer)], "{formula}");
        assert!(result.dependencies.contains(&whole), "{formula}");
    }
    let filtered = sheet.run("=FILTER(B:B,A:A)", 4).unwrap();
    assert_eq!(filtered.values, [Number(7.0), Number(9.0)]);
    assert!(filtered.dependencies.contains(&whole));
    let unique = sheet.run("=UNIQUE(A:A)", 4).unwrap();
    assert_eq!(unique.values, [Number(1.0), Number(0.0), Number(5.0)]);
    assert!(unique.dependencies.contains(&whole));
    assert_eq!(
        sheet.run("=UNIQUE(A:A,,TRUE)", 4).unwrap().values,
        [Number(1.0), Number(5.0)]
    );
    assert_eq!(sheet.run("=TAKE(B:B,-1)", 1).unwrap().values, [Number(9.0)]);
    assert_eq!(sheet.run("=TRANSPOSE(B:B)", 4), Err(EvalError::Limit));
}

#[test]
fn filter_take_and_transpose_select_the_right_axis_and_retain_cell_types() {
    let sheet = Sheet::new([]);
    sheet.numbers(
        "=FILTER({1,2;3,4;5,6},{0;1;1})",
        2,
        2,
        &[3.0, 4.0, 5.0, 6.0],
    );
    sheet.numbers(
        "=FILTER({1,2,3;4,5,6},{1,0,1})",
        2,
        2,
        &[1.0, 3.0, 4.0, 6.0],
    );
    sheet.numbers("=FILTER({1,2;3,4},{0;0},{5,6})", 1, 2, &[5.0, 6.0]);
    sheet.numbers("=TAKE(FILTER({1;2;3;4},{1;0;1;1}),-2)", 2, 1, &[3.0, 4.0]);
    sheet.numbers("=TAKE({1,2,3;4,5,6},,-1)", 2, 1, &[3.0, 6.0]);
    sheet.numbers("=TAKE({1,2,3;4,5,6},-8,2)", 2, 2, &[1.0, 2.0, 4.0, 5.0]);
    sheet.check(
        r#"=TRANSPOSE({1,"P7",TRUE;#N/A,FALSE,3})"#,
        3,
        2,
        &[
            Number(1.0),
            Error("#N/A".into()),
            Text("P7".into()),
            Boolean(false),
            Boolean(true),
            Number(3.0),
        ],
    );
    for (formula, code) in [
        ("=TAKE({1;2},0)", "#CALC!"),
        ("=TAKE({1;2},1,0)", "#CALC!"),
        ("=FILTER({1;2},{0;0})", "#CALC!"),
        ("=FILTER({1;2},{0;0},)", "#CALC!"),
        ("=FILTER({1;2},{1;#REF!},8)", "#REF!"),
        ("=FILTER({1;2},{1,0},8)", "#VALUE!"),
        ("=FILTER({1,2;3,4},{1,0;0,1},8)", "#VALUE!"),
    ] {
        sheet.one(formula, Error(code.into()));
    }
}

#[test]
fn sort_and_sortby_accept_multiple_keys_and_keep_the_original_order_of_ties() {
    let sheet = Sheet::new([
        (0, 0, CellValue::Number(2.0)),
        (2, 0, CellValue::Number(1.0)),
    ]);
    sheet.numbers("=SORT(A1:A3,1,-1)", 3, 1, &[2.0, 1.0, 0.0]);
    sheet.numbers(
        "=SORT({3,1,2;30,10,20},1,1,TRUE)",
        2,
        3,
        &[1.0, 2.0, 3.0, 10.0, 20.0, 30.0],
    );
    sheet.numbers(
        "=SORT({1,2;2,3;1,4},{1,2},{1,-1})",
        3,
        2,
        &[1.0, 4.0, 1.0, 2.0, 2.0, 3.0],
    );
    sheet.numbers(
        "=SORTBY({1;2;3;4},{2;1;2;1},1,{3;2;3;4},-1)",
        4,
        1,
        &[4.0, 2.0, 1.0, 3.0],
    );
    sheet.numbers(
        "=SORTBY({1,2,3;4,5,6},{3,1,2})",
        2,
        3,
        &[2.0, 3.0, 1.0, 5.0, 6.0, 4.0],
    );
    sheet.numbers(
        r#"=SORTBY({1,2,3,4},{"P7","p7","P8","P7"})"#,
        1,
        4,
        &[1.0, 2.0, 4.0, 3.0],
    );
    for formula in [
        "=SORT({1;2},2)",
        "=SORT({1;2},1,0)",
        "=SORTBY({1;2},{1,2})",
        "=SORTBY({1,2;3,4},{1;2},1,{2,1})",
    ] {
        sheet.one(formula, Error("#VALUE!".into()));
    }
}

#[test]
fn unique_compares_entire_records_case_insensitively_and_once_keeps_only_singletons() {
    let sheet = Sheet::new([]);
    sheet.numbers(
        "=UNIQUE({3,1;2,3;3,1;3,2})",
        3,
        2,
        &[3.0, 1.0, 2.0, 3.0, 3.0, 2.0],
    );
    sheet.numbers(
        "=UNIQUE({3,1;2,3;3,1;3,2},,TRUE)",
        2,
        2,
        &[2.0, 3.0, 3.0, 2.0],
    );
    sheet.numbers(
        "=UNIQUE({3,1,3,3;2,2,2,1},TRUE)",
        2,
        3,
        &[3.0, 1.0, 3.0, 2.0, 2.0, 1.0],
    );
    sheet.check(
        r#"=UNIQUE({"P7";"p7";"1";1;TRUE;"P7"})"#,
        4,
        1,
        &[
            Text("P7".into()),
            Text("1".into()),
            Number(1.0),
            Boolean(true),
        ],
    );
    sheet.one("=UNIQUE({1;2;2;1},,TRUE)", Error("#CALC!".into()));
}

#[test]
fn matrix_product_and_inverse_preserve_shape_pivot_sign_and_numeric_precision() {
    let sheet = Sheet::new([]);
    sheet.numbers(
        "=MUNIT(3)",
        3,
        3,
        &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    );
    sheet.numbers(
        "=MMULT({1,2,3;4,5,6},{7,8;9,10;11,12})",
        2,
        2,
        &[58.0, 64.0, 139.0, 154.0],
    );
    sheet.numbers("=MINVERSE({0,2;4,0})", 2, 2, &[0.0, 0.25, 0.5, 0.0]);
    sheet.one("=MDETERM({0,2;4,0})", Number(-8.0));
    sheet.one("=MDETERM({1,2;2,4})", Number(0.0));
    for (formula, expected) in [
        ("=MDETERM({3,6,1;1,1,0;3,10,2})", 1.0_f64),
        ("=MDETERM({3,6;1,1})", -3.0),
        ("=MDETERM({1E200,0,0;0,1E200,0;0,0,1E-200})", 1E200),
    ] {
        let result = sheet.run(formula, 64).unwrap();
        let [Number(actual)] = result.values.as_slice() else {
            panic!("{formula}")
        };
        assert!(
            (actual - expected).abs() <= expected.abs().max(1.0) * 1E-12,
            "{formula}"
        );
    }
    let product = sheet
        .run(
            "=MMULT({3,6,1;1,1,0;3,10,2},MINVERSE({3,6,1;1,1,0;3,10,2}))",
            64,
        )
        .unwrap();
    assert_eq!((product.rows, product.columns), (3, 3));
    for (i, value) in product.values.iter().enumerate() {
        let Number(actual) = value else {
            panic!("{value:?}")
        };
        let expected = if i % 4 == 0 { 1.0 } else { 0.0 };
        assert!((actual - expected).abs() <= 1E-12);
    }
}

#[test]
fn matrix_dimension_non_numeric_singular_and_budget_failures_are_distinct() {
    let sheet = Sheet::new([]);
    for (formula, code) in [
        ("=MINVERSE({1,2;2,4})", "#NUM!"),
        ("=MDETERM({1,3,8,5;1,3,6,1})", "#VALUE!"),
        ("=MINVERSE({1,2,3})", "#VALUE!"),
        ("=MMULT({1,2},{1,2})", "#VALUE!"),
        ("=MINVERSE(A1:B2)", "#VALUE!"),
        (r#"=MMULT({1,"2"},{1;2})"#, "#VALUE!"),
        ("=MDETERM({1,TRUE;2,3})", "#VALUE!"),
        ("=MMULT({1,#N/A},{1;2})", "#N/A"),
        ("=MUNIT(0)", "#VALUE!"),
    ] {
        sheet.one(formula, Error(code.into()));
    }
    assert_eq!(sheet.run("=MUNIT(1000)", 8), Err(EvalError::Limit));
    assert_eq!(
        sheet.run("=MINVERSE(MUNIT(110))", 13_000),
        Err(EvalError::Limit)
    );
}
