use super::*;

fn records() -> Model {
    book([
        (0, 0, text("A")),
        (0, 1, text("N")),
        (0, 2, text("B")),
        (1, 0, text("A")),
        (1, 1, V::Number(2.)),
        (1, 2, V::Number(4.)),
        (2, 0, text("AB")),
        (2, 1, V::Number(4.)),
        (2, 2, V::Number(8.)),
        (3, 0, text("B")),
        (3, 1, V::Number(8.)),
        (3, 2, V::Error("#N/A".into())),
        (4, 0, text("A")),
        (4, 1, V::Number(6.)),
        (5, 0, text("C")),
        (5, 1, V::Number(10.)),
        (5, 2, text("X")),
        (0, 4, text("a")),
        (0, 5, text("N")),
        (0, 6, text("n")),
        (1, 4, text("A")),
        (1, 5, text(">=2")),
        (1, 6, text("<6")),
        (2, 4, text("=B")),
        (0, 7, text("A")),
        (1, 7, text("=A")),
        (0, 8, text("A")),
        (1, 8, text("=B")),
        (0, 9, text("A")),
        (1, 9, text("=Z")),
        (0, 10, text("X")),
        (1, 10, V::Formula("=B2>$M$1".into())),
        (0, 11, text("A")),
        (1, 11, text("A?")),
        (2, 11, text("=C")),
        (0, 12, V::Number(6.)),
        (0, 13, text("X")),
        (1, 13, text("A")),
    ])
}

#[test]
fn database_functions_select_records_by_header_index_and_case_insensitive_prefix() {
    let model = records();
    numbers(
        &model,
        &[
            (r#"=DSUM(A1:C6,"n",E1:E2)"#, 12.),
            ("=DAVERAGE(A1:C6,2,E1:E2)", 4.),
            ("=DMAX(A1:C6,2,E1:E2)", 6.),
            ("=DMIN(A1:C6,2,E1:E2)", 2.),
            ("=DPRODUCT(A1:C6,2,E1:E2)", 48.),
            ("=DSTDEV(A1:C6,2,E1:E2)", 2.),
            ("=DSTDEVP(A1:C6,2,E1:E2)", (8.0_f64 / 3.0).sqrt()),
            ("=DVAR(A1:C6,2,E1:E2)", 4.),
            ("=DVARP(A1:C6,2,E1:E2)", 8. / 3.),
            ("=DCOUNT(A1:C6,3,E1:E4)", 2.),
            ("=DCOUNTA(A1:C6,3,E1:E4)", 4.),
            ("=DCOUNT(A1:C6,,E1:E2)", 3.),
            ("=DCOUNTA(A1:C6,,E1:E4)", 5.),
            ("=DSUM(A1:C6,3,E1:E2)", 12.),
            ("=DSUM(A1:C6,2,H1:H2)", 8.),
            ("=DGET(A1:C6,2,I1:I2)", 8.),
            ("=DSUM(A1:C6,2,J1:J2)", 0.),
            ("=DVARP(A1:C6,2,I1:I2)", 0.),
        ],
    );
    check(&model, "=DGET(A1:C6,1,I1:I2)", Value::Text("B".into()));
}

#[test]
fn database_predicates_intersect_repeated_columns_union_rows_and_copy_relative_references() {
    let model = records();
    numbers(
        &model,
        &[
            ("=DSUM(A1:C6,2,E1:G2)", 6.),
            ("=DSUM(A1:C6,2,E1:G3)", 14.),
            ("=DSUM(A1:C6,2,E1:G4)", 30.),
            ("=DSUM(A1:C6,2,L1:L3)", 14.),
            ("=DCOUNT(A1:C6,2,K1:K2)", 2.),
            ("=DSUM(A1:C6,2,K1:K2)+M1", 24.),
        ],
    );
    let output = run(&model, "=DSUM(A1:C6,2,K1:K2)", 32).unwrap();
    assert_eq!(output.values, [Number(18.)]);
    for row in 1..=5 {
        assert!(output.dependencies.contains(&CellRange {
            table: model.order()[0],
            first_row: row,
            first_column: 1,
            row_count: 1,
            column_count: 1,
        }));
    }
    assert!(output.dependencies.contains(&CellRange {
        table: model.order()[0],
        first_row: 0,
        first_column: 12,
        row_count: 1,
        column_count: 1,
    }));
}

#[test]
fn database_errors_distinguish_missing_multiple_invalid_and_ignored_matches() {
    let model = records();
    errors(
        &model,
        &[
            ("=DGET(A1:C6,2,J1:J2)", "#VALUE!"),
            ("=DGET(A1:C6,2,H1:H2)", "#NUM!"),
            ("=DGET(A1:C6,3,I1:I2)", "#N/A"),
            ("=DSUM(A1:C6,3,I1:I2)", "#N/A"),
            ("=DSUM(A1:C6,0,E1:E2)", "#VALUE!"),
            ("=DSUM(A1:C6,4,E1:E2)", "#VALUE!"),
            (r#"=DSUM(A1:C6,"X",E1:E2)"#, "#VALUE!"),
            ("=DSUM(A1:C6,2,N1:N2)", "#VALUE!"),
            ("=DSUM(A1:C6,2,E1)", "#VALUE!"),
            ("=DAVERAGE(A1:C6,2,J1:J2)", "#DIV/0!"),
            ("=DVAR(A1:C6,2,I1:I2)", "#DIV/0!"),
            ("=DSTDEV(A1:C6,2,I1:I2)", "#DIV/0!"),
            ("=DSTDEVP(A1:C6,2,J1:J2)", "#DIV/0!"),
        ],
    );
}

#[test]
fn sparse_database_keeps_the_last_record_and_counts_blank_positions_without_expanding_them() {
    let model = book([
        (0, 0, text("A")),
        (0, 1, text("N")),
        (1, 0, text("A")),
        (1, 1, V::Number(6.)),
        (WORKSHEET_ROWS - 1, 0, text("B")),
        (WORKSHEET_ROWS - 1, 1, V::Number(8.)),
        (0, 3, text("A")),
        (1, 3, text("=B")),
        (0, 4, text("A")),
        (1, 4, text("=")),
    ]);
    for (source, expected) in [
        ("=DGET(A:B,2,D1:D2)", 8.),
        ("=DSUM(A:B,2,D1:D2)", 8.),
        ("=DCOUNT(A:B,,E1:E2)", f64::from(WORKSHEET_ROWS - 3)),
    ] {
        assert_eq!(
            run(&model, source, 8).unwrap().values,
            [Number(expected)],
            "{source}"
        );
    }
}
