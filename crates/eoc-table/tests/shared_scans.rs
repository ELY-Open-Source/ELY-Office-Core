use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue as Input, Document, FilterColumn,
    FilterCondition, Object, ObjectId, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    calculation::{Calculator, Command, Failure, Report},
    edit::{Axis, Resize, configure, resize, set_value},
    eval::{self, Context, EvalError, Output},
    formula::parse,
    organize::apply_filter,
    remap::{SortKey, sort_rows},
    workbook::{new_workbook, table},
};

const CLOCK: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 16_384,
};
const OUTPUT: u32 = 7;

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: rows,
        column_count: columns,
    }
}

fn text(value: &str) -> Input {
    Input::Text(value.into())
}

fn book(
    data: impl IntoIterator<Item = (u32, u32, Input)>,
    formulas: &[impl AsRef<str>],
) -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let state = doc.snapshot().unwrap();
    let id = state.model().order()[0];
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for (row, column, value) in data {
        grid.set_value(row, column, value).unwrap();
    }
    for (row, source) in formulas.iter().enumerate() {
        grid.set_value(row as u32, OUTPUT, Input::Formula(source.as_ref().into()))
            .unwrap();
    }
    doc.edit(state.version(), |tx| tx.replace(id, Object::Table(grid)))
        .unwrap();
    (doc, id)
}

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    let result = calc
        .calculate(doc, doc.snapshot().unwrap().version(), command, CLOCK)
        .unwrap();
    assert!(result.failures.is_empty(), "{:?}", result.failures);
    assert!(result.cycles.is_empty());
    result
}

// The public evaluator has no cross-formula cache. Feed it the exact same immutable input values.
fn single(snapshot: &Snapshot, at: CellAddress, context: &Context) -> Result<Output, EvalError> {
    let model = snapshot.model();
    let sheet = table(model, at.table)?;
    let formula = parse(sheet.formula(at.row, at.column).unwrap()).unwrap();
    eval::evaluate(
        &formula,
        at,
        model,
        context,
        |address| {
            let mut value = match sheet.value(address.row, address.column) {
                Input::Blank => Value::Blank,
                Input::Number(n) => Value::Number(n),
                Input::Boolean(b) => Value::Boolean(b),
                Input::Text(s) => Value::Text(s),
                Input::Error(e) => Value::Error(e),
                Input::Formula(_) => return Err(EvalError::Pending(address)),
            };
            model.apply_precision(address, &mut value)?;
            Ok(value)
        },
        |_| None,
        |range| {
            assert_eq!(range.table, at.table);
            Ok(sheet
                .occupied(
                    range.first_row..range.first_row + range.row_count,
                    range.first_column..range.first_column + range.column_count,
                )
                .map(|(r, c)| cell(range.table, r, c))
                .collect())
        },
    )
}

fn equivalent(calc: &Calculator, state: &Snapshot) {
    let id = state.model().order()[0];
    let sheet = table(state.model(), id).unwrap();
    for ((row, column), _) in sheet.cells() {
        if column != OUTPUT || sheet.formula(row, column).is_none() {
            continue;
        }
        let at = cell(id, row, column);
        let source = sheet.formula(row, column).unwrap();
        let expected = single(state, at, &CLOCK).unwrap();
        if expected.values.len() == 1 {
            assert_eq!(calc.dependencies(at), expected.dependencies, "{source}");
        } else {
            let spill = state.spill(at).unwrap();
            assert_eq!(
                (spill.row_count, spill.column_count),
                (expected.rows, expected.columns)
            );
        }
        for (i, value) in expected.values.into_iter().enumerate() {
            let position = cell(
                id,
                row + i as u32 / expected.columns,
                column + i as u32 % expected.columns,
            );
            let actual = state.confirmed_result(position).unwrap();
            assert_eq!(*actual, value, "{source} {position:?}");
            if let (Value::Number(left), Value::Number(right)) = (actual, value) {
                assert_eq!(left.to_bits(), right.to_bits(), "{source}");
            }
        }
    }
}

fn check(state: &Snapshot, row: u32, expected: Value) {
    let at = cell(state.model().order()[0], row, OUTPUT);
    assert_eq!(state.confirmed_result(at), Some(&expected), "{at:?}");
}

#[test]
fn lookup_modes_preserve_duplicate_order_skipped_errors_sparse_gaps_and_wildcards() {
    use Input::{Boolean, Error, Number};
    let mut values = vec![
        (0, 0, Number(2.)),
        (1, 0, Number(1.)),
        (2, 0, Number(2.)),
        (3, 0, Number(4.)),
        (4, 0, Number(1.)),
        (5, 0, Number(5.)),
        (6, 0, Error("#DIV/0!".into())),
        (7, 0, Number(2.)),
        (8, 0, Error("#REF!".into())),
        (0, 2, text("A?")),
        (1, 2, text("A*")),
        (2, 2, text("A1")),
        (4, 2, text("a2")),
        (5, 2, text("")),
        (6, 2, Boolean(true)),
        (7, 2, Number(0.)),
        (8, 2, Error("#N/A".into())),
        (9, 2, text("A1")),
    ];
    values.extend((0..10).map(|i| (i, 1, Number(f64::from(10 + i)))));
    let formulas = [
        "=XMATCH(2,A1:A6)",
        "=XMATCH(2,A1:A6,0,-1)",
        "=XMATCH(3,A1:A6,-1)",
        "=XMATCH(3,A1:A6,-1,-1)",
        "=XMATCH(3,A1:A6,1)",
        "=MATCH(3,A1:A6,1)",
        "=MATCH(2,A1:A6,-1)",
        "=VLOOKUP(3,A1:B6,2,TRUE)",
        "=XMATCH(2,A:A)",
        "=XMATCH(8,A:A)",
        "=XMATCH(2,A:A,0,-1)",
        "=XLOOKUP(8,A:A,B:B,-1)",
        "=MATCH(5,A:A,0)",
        "=VLOOKUP(2,A:B,2,FALSE)",
        r#"=XLOOKUP("A~?",C:C,B:B,0,2)"#,
        r#"=XLOOKUP("A~*",C:C,B:B,0,2)"#,
        r#"=XMATCH("A?",C:C,2,-1)"#,
        r#"=XMATCH("A?",C:C,2,-1)"#,
        r#"=XMATCH("A?",C:C,0)"#,
        r#"=MATCH("A~*",C:C,0)"#,
        "=XMATCH(D1,C:C,0)",
        "=XMATCH(D1,C:C,0,-1)",
        "=XMATCH(D1,C1:C8,0,-1)",
        "=XMATCH(0,C:C)",
        r#"=XMATCH("",C:C)"#,
        "=XMATCH(TRUE,C:C)",
        "=XMATCH(3,A1:A6,0)",
        "=XMATCH(0,A1:A6,-1)",
        "=XMATCH(8,A1:A6,1)",
        "=XMATCH({1,2,3,4},A1:A6,-1,-1)",
        "=XLOOKUP({9,1,2},A1:A6,B1:B6,0)",
    ];
    let (doc, _) = book(values, &formulas);
    let mut calc = Calculator::default();
    let result = run(&mut calc, &doc, Command::Full);
    equivalent(&calc, &result.snapshot);
    assert_eq!(result.scans.lookup_builds, 4);
    assert!(result.scans.lookup_hits >= 20);
    for (row, n) in [
        (0, 1.),
        (1, 3.),
        (2, 1.),
        (3, 3.),
        (4, 4.),
        (5, 5.),
        (6, 1.),
        (7, 14.),
        (10, 8.),
        (11, -1.),
        (14, 10.),
        (15, 11.),
        (16, 10.),
        (20, 4.),
        (21, 1_048_576.),
        (22, 4.),
        (23, 8.),
        (24, 6.),
        (25, 7.),
    ] {
        check(&result.snapshot, row, Value::Number(n));
    }
    for (row, code) in [(9, "#N/A"), (26, "#N/A")] {
        check(&result.snapshot, row, Value::Error(code.into()));
    }
}

#[test]
fn multiple_criteria_preserve_row_order_rounding_error_priority_and_blank_rules() {
    use Input::{Boolean, Error, Number};
    let (doc, _) = book(
        [
            (0, 0, text("A")),
            (1, 0, text("a")),
            (2, 0, text("A")),
            (3, 0, text("B")),
            (4, 0, text("B")),
            (5, 0, text("C")),
            (6, 0, Number(1.)),
            (7, 0, text("1")),
            (8, 0, Boolean(true)),
            (9, 0, text("")),
            (10, 0, text("A*")),
            (11, 0, Number(1.0f64.next_up())),
            (0, 1, Number(1e16)),
            (1, 1, Number(1.)),
            (2, 1, Number(-1e16)),
            (3, 1, Error("#DIV/0!".into())),
            (4, 1, Error("#N/A".into())),
            (5, 1, Boolean(true)),
            (6, 1, Number(4.)),
            (7, 1, Number(6.)),
            (8, 1, Number(8.)),
            (9, 1, Number(10.)),
            (10, 1, Number(12.)),
            (11, 1, Number(14.)),
            (12, 1, Number(16.)),
            (0, 2, Number(1.)),
            (1, 2, Number(1.)),
            (2, 2, Number(1.)),
            (3, 2, Number(2.)),
            (4, 2, Number(1.)),
            (5, 2, Number(2.)),
            (6, 2, Number(0.)),
            (7, 2, Boolean(false)),
            (8, 2, Boolean(true)),
            (9, 2, Number(2.)),
            (10, 2, Number(1.)),
            (11, 2, Number(4.)),
        ],
        &[
            r#"=SUMIFS(B:B,A:A,"A",C:C,1)"#,
            r#"=SUMIFS(B:B,A:A,"B",C:C,1)"#,
            r#"=SUMIFS(B:B,A:A,"B",C:C,2)"#,
            r#"=SUMIFS(B:B,A:A,"C",C:C,2)"#,
            r#"=SUMIF(A:A,"a",B1)"#,
            r#"=SUMIF(A:A,"B",B1)"#,
            r#"=SUMIF(A:A,"C",B1)"#,
            "=COUNTIF(A:A,1)",
            "=COUNTIF(A:A,A12)",
            "=XMATCH(A12,A:A)",
            "=XMATCH(1,A:A)",
            r#"=COUNTIF(A:A,"")"#,
            r#"=COUNTIF(A:A,"<>")"#,
            r#"=COUNTIFS(A:A,"",C:C,"")"#,
            r#"=COUNTIF(A:A,"A~*")"#,
            r#"=COUNTIF(A:A,"A?")"#,
            r#"=COUNTIF(A:A,"A?")"#,
            r##"=COUNTIF(B:B,"#N/A")"##,
            "=AVERAGEIFS(B:B,C:C,0)",
            "=AVERAGEIF(C:C,0,B1)",
            r#"=MAXIFS(B:B,A:A,"A*",C:C,">0")"#,
            r#"=MINIFS(B:B,A:A,"A*",C:C,">0")"#,
            r#"=COUNTIFS(A:A,"A*",C:C,1)"#,
            r#"=COUNTIFS(A:A,"A*",C:C,4)"#,
            r#"=AVERAGEIF(A:A,"Z",B1)"#,
            r#"=SUMIFS(B:B,A:A,"C",C:C,1)"#,
            "=COUNTIF(A:A,TRUE)",
            "=COUNTIFS(C:C,1,C:C,1)",
            "=SUMIF(B:B,4,B1)",
            r#"=COUNTIFS(A1:A13,{"A","B","C"},C1:C13,1)"#,
        ],
    );
    let mut calc = Calculator::default();
    let result = run(&mut calc, &doc, Command::Full);
    equivalent(&calc, &result.snapshot);
    assert!(result.scans.aggregate_hits >= 8);
    for (row, n) in [
        (0, 1.),
        (3, 0.),
        (4, 1.),
        (6, 0.),
        (7, 3.),
        (8, 3.),
        (9, 12.),
        (10, 7.),
        (11, 1_048_565.),
        (13, 1_048_564.),
        (14, 1.),
        (15, 1.),
        (17, 1.),
        (19, 4.),
        (25, 0.),
    ] {
        check(&result.snapshot, row, Value::Number(n));
    }
    for (row, code) in [(1, "#N/A"), (2, "#DIV/0!"), (5, "#DIV/0!"), (24, "#DIV/0!")] {
        check(&result.snapshot, row, Value::Error(code.into()));
    }
}

#[test]
fn hidden_and_filtered_rows_remain_inputs_but_subtotal_still_respects_visibility() {
    let mut values = vec![(0, 0, text("N")), (0, 1, text("X")), (0, 2, text("Y"))];
    for row in 1..=4 {
        values.push((row, 0, Input::Number(f64::from(row))));
        values.push((row, 1, text(if row == 3 { "B" } else { "A" })));
        values.push((row, 2, Input::Number(f64::from(row * 10))));
    }
    let (doc, id) = book(
        values,
        &[
            "=XMATCH(2,A2:A5)",
            "=XMATCH(3,A2:A5)",
            "=XLOOKUP(3,A2:A5,C2:C5)",
            r#"=SUMIFS(C2:C5,B2:B5,"B")"#,
            r#"=SUMIFS(C2:C5,B2:B5,"A")"#,
            "=SUBTOTAL(109,C2:C5)",
            "=SUBTOTAL(9,C2:C5)",
        ],
    );
    let manual = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            configure(tx, id, |g| g.rows.set_hidden(2..3, true))
        })
        .unwrap();
    let filtered = apply_filter(
        &doc,
        &manual,
        area(id, 5, 3),
        vec![FilterColumn {
            column: 1,
            condition: FilterCondition::Values {
                items: vec!["A".into()],
                blank: false,
            },
        }],
    )
    .unwrap();
    let data = table(filtered.model(), id).unwrap();
    assert!(data.grid().unwrap().rows.is_hidden(2));
    assert!(data.is_filtered_out(3));
    let mut calc = Calculator::default();
    let result = run(&mut calc, &doc, Command::Full);
    equivalent(&calc, &result.snapshot);
    for (i, n) in [2., 3., 30., 30., 70., 50., 70.].into_iter().enumerate() {
        check(&result.snapshot, i as u32, Value::Number(n));
    }
    assert_eq!(
        (result.scans.lookup_hits, result.scans.aggregate_hits),
        (2, 1)
    );
}

#[test]
fn selected_dependencies_follow_key_type_order_row_changes_and_new_remote_cells() {
    use Input::Number;
    let (doc, id) = book(
        [
            (0, 0, Number(1.)),
            (0, 1, Number(10.)),
            (1, 0, Number(2.)),
            (1, 1, Number(20.)),
            (2, 0, Number(2.)),
            (2, 1, Number(30.)),
        ],
        &[
            "=XLOOKUP(2,A:A,B:B,-1)",
            "=XLOOKUP(2,A:A,B:B,-1,0,-1)",
            "=SUMIF(A:A,2,B1)",
            "=COUNTIF(A:A,2)",
            "=SUMIF(A:A,1,B1)",
        ],
    );
    let mut calc = Calculator::default();
    let original = run(&mut calc, &doc, Command::Full);
    equivalent(&calc, &original.snapshot);
    check(&original.snapshot, 0, Value::Number(20.));
    check(&original.snapshot, 1, Value::Number(30.));
    let first = cell(id, 0, OUTPUT);
    assert!(calc.dependents(cell(id, 1, 1)).contains(&first));
    doc.edit(original.snapshot.version(), |tx| {
        set_value(tx, cell(id, 1, 0), text("2"))
    })
    .unwrap();
    let changed = run(&mut calc, &doc, Command::Edit);
    equivalent(&calc, &changed.snapshot);
    check(&changed.snapshot, 0, Value::Number(30.));
    check(&changed.snapshot, 2, Value::Number(50.));
    assert!(!calc.dependents(cell(id, 1, 1)).contains(&first));
    assert!(calc.dependents(cell(id, 2, 1)).contains(&first));
    doc.edit(changed.snapshot.version(), |tx| {
        set_value(tx, cell(id, 1, 0), Number(2.))?;
        sort_rows(
            tx,
            area(id, 3, 2),
            &[SortKey {
                column: 1,
                descending: true,
            }],
        )
    })
    .unwrap();
    let sorted = run(&mut calc, &doc, Command::Edit);
    equivalent(&calc, &sorted.snapshot);
    check(&sorted.snapshot, 0, Value::Number(30.));
    check(&sorted.snapshot, 1, Value::Number(20.));
    for action in [Resize::Insert, Resize::Delete] {
        doc.edit(doc.snapshot().unwrap().version(), |tx| {
            resize(tx, id, Axis::Rows, 1, 1, action)
        })
        .unwrap();
        let resized = run(&mut calc, &doc, Command::Edit);
        equivalent(&calc, &resized.snapshot);
        check(&resized.snapshot, 0, Value::Number(30.));
    }
    let remote = cell(id, WORKSHEET_ROWS - 1, 0);
    assert!(calc.dependents(remote).contains(&first));
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        set_value(tx, remote, Number(2.))?;
        set_value(tx, cell(id, remote.row, 1), Number(80.))
    })
    .unwrap();
    let extended = run(&mut calc, &doc, Command::Edit);
    equivalent(&calc, &extended.snapshot);
    check(&extended.snapshot, 1, Value::Number(80.));
    check(&extended.snapshot, 2, Value::Number(130.));
    check(&extended.snapshot, 3, Value::Number(3.));
    check(&original.snapshot, 0, Value::Number(20.));
    let cold = run(&mut Calculator::default(), &doc, Command::Rebuild);
    for row in 0..5 {
        let at = cell(id, row, OUTPUT);
        assert_eq!(
            extended.snapshot.confirmed_result(at),
            cold.snapshot.confirmed_result(at)
        );
    }
}

#[test]
fn a_later_spill_into_an_indexed_empty_range_invalidates_it_in_the_same_round() {
    let (doc, id) = book(
        [
            (0, 2, Input::Number(4.)),
            (3, 0, Input::Formula("=SEQUENCE(C1)".into())),
        ],
        &[
            "=XMATCH(2,A5:A9)",
            r#"=COUNTIF(A5:A9,">0")"#,
            r#"=SUMIF(A5:A9,">0")"#,
        ],
    );
    let mut calc = Calculator::default();
    let full = run(&mut calc, &doc, Command::Full);
    check(&full.snapshot, 0, Value::Number(1.));
    check(&full.snapshot, 1, Value::Number(3.));
    check(&full.snapshot, 2, Value::Number(9.));
    assert!(full.scans.lookup_builds > 0);
    doc.edit(full.snapshot.version(), |tx| {
        set_value(tx, cell(id, 0, 2), Input::Number(1.))
    })
    .unwrap();
    let short = run(&mut calc, &doc, Command::Edit);
    check(&short.snapshot, 0, Value::Error("#N/A".into()));
    check(&short.snapshot, 1, Value::Number(0.));
    check(&short.snapshot, 2, Value::Number(0.));
}

#[test]
fn index_hits_still_spend_logical_read_limits_and_stop_at_the_first_error() {
    use Input::{Error, Number};
    let (doc, id) = book(
        [
            (0, 0, Number(1.)),
            (1, 0, Number(2.)),
            (2, 0, Number(3.)),
            (3, 0, Number(4.)),
            (0, 1, Error("#DIV/0!".into())),
            (1, 1, Number(20.)),
            (2, 1, Number(30.)),
            (3, 1, Number(40.)),
        ],
        &[
            "=SUMIF(A:A,1,B:B)",
            "=SUMIF(A:A,2,B:B)",
            "=XMATCH(1,A1:A4)",
            "=XMATCH(4,A1:A4)",
            "=XLOOKUP(4,A1:A4,B1:B4)",
            "=XLOOKUP(1,A1:A4,B1:B4)",
            "=COUNTIFS(A:A,0,B:B,1)",
            "=COUNTIFS(A:A,2,B:B,20)",
            "=SUMIF(A:A,1,B:B)",
            "=SUMIF(A:A,3,B:B)",
        ],
    );
    let context = Context {
        cell_limit: 4,
        ..CLOCK
    };
    let start = doc.snapshot().unwrap();
    let report = Calculator::default()
        .calculate(&doc, start.version(), Command::Full, context)
        .unwrap();
    assert_eq!(report.failures.len(), 4);
    for row in 0..10 {
        let at = cell(id, row, OUTPUT);
        match single(&start, at, &context) {
            Ok(result) => assert_eq!(
                report.snapshot.confirmed_result(at),
                Some(&result.values[0])
            ),
            Err(EvalError::Limit) => {
                assert_eq!(report.failures.get(&at), Some(&Failure::Limit));
                assert_eq!(report.snapshot.confirmed_result(at), None);
            }
            Err(e) => panic!("{e:?}"),
        }
    }
    check(&report.snapshot, 0, Value::Error("#DIV/0!".into()));
    check(&report.snapshot, 8, Value::Error("#DIV/0!".into()));
    assert!(report.scans.aggregate_hits >= 3);
}

#[test]
fn whole_column_lookups_and_two_key_sums_read_three_sparse_sources_once_per_round() {
    const ROWS: u32 = 4096;
    const QUERIES: u32 = 51;
    let mut values = Vec::new();
    let mut sums = [[0.; 3]; 17];
    let mut counts = [0.; 17];
    let mut last = [0.; 17];
    for row in 0..ROWS {
        let group = row % 17;
        let tag = row % 3;
        let amount = f64::from(row + 1);
        values.extend([
            (row, 0, Input::Number(f64::from(group))),
            (row, 1, Input::Number(amount)),
            (row, 2, Input::Number(f64::from(tag))),
        ]);
        sums[group as usize][tag as usize] += amount;
        counts[group as usize] += 1.;
        last[group as usize] = amount;
    }
    let mut formulas = Vec::new();
    for row in 0..QUERIES {
        values.push((row, 3, Input::Number(f64::from(row % 17))));
        values.push((row, 4, Input::Number(f64::from(row % 3))));
        let n = row + 1;
        formulas.extend([
            format!("=XLOOKUP(D{n},A:A,B:B,0,0,-1)"),
            format!("=COUNTIF(A:A,D{n})"),
            format!("=SUMIFS(B:B,A:A,D{n},C:C,E{n})"),
        ]);
    }
    let (doc, _) = book(values, &formulas);
    let mut calc = Calculator::default();
    for command in [Command::Full, Command::Rebuild] {
        let report = run(&mut calc, &doc, command);
        assert_eq!(
            report.scans,
            eval::ScanStats {
                lookup_builds: 1,
                lookup_hits: (QUERIES - 1) as usize,
                aggregate_builds: 2,
                aggregate_hits: (2 * (QUERIES - 1)) as usize,
                cells_read: (ROWS * 3) as usize,
            }
        );
        for i in 0..QUERIES {
            let group = (i % 17) as usize;
            check(&report.snapshot, i * 3, Value::Number(last[group]));
            check(&report.snapshot, i * 3 + 1, Value::Number(counts[group]));
            check(
                &report.snapshot,
                i * 3 + 2,
                Value::Number(sums[group][(i % 3) as usize]),
            );
        }
    }
    let unchanged = run(&mut calc, &doc, Command::Recalculate);
    assert_eq!(unchanged.scans, eval::ScanStats::default());
}

#[test]
fn whole_number_columns_filter_like_single_cells() {
    let near = |steps: i64| f64::from_bits(100f64.to_bits().wrapping_add_signed(steps));
    let edges = [
        100.0,
        near(1),
        near(-1),
        near(40),
        near(127),
        near(-127),
        near(128),
        near(129),
        near(-129),
        -100.0,
        -near(1),
        -near(-60),
        0.0,
        1e-300,
        5e9,
        -7e12,
        0.1,
        1e300,
    ];
    let mut sources = Vec::new();
    for target in ["100", "-100", "0", "1E-300", "5000000000"] {
        for op in ["=", "<>", "<", "<=", ">", ">="] {
            let test = format!("A1:A5000,\"{op}{target}\"");
            sources.push(format!("=COUNTIF({test})"));
            sources.push(format!("=SUMIFS(B1:B5000,{test},C1:C5000,\"<>3\")"));
            sources.push(format!("=AVERAGEIFS(C1:C5000,{test})"));
            sources.push(format!("=MAXIFS(B1:B5000,{test},A1:A5000,\"<1E299\")"));
            sources.push(format!("=MINIFS(A1:A5000,{test})"));
        }
    }
    sources.push("=SUMIFS(D1:D5000,A1:A5000,\">0\")".into());
    sources.push("=COUNTIFS(A1:A6000,\"<>100\",C1:C6000,\"<5\")".into());
    type Variant = fn(u32, u32) -> bool;
    let variants: [Variant; 4] = [
        |_, _| true,
        |row, _| row % 3 != 1,
        |row, column| (row, column) != (4321, 1),
        |row, _| row < 65,
    ];
    for (index, keep) in variants.into_iter().enumerate() {
        let data = (0..5000u32).flat_map(|row| {
            [
                edges[(row * 7 % 18) as usize],
                f64::from(row) * 4e6,
                f64::from(row % 9),
                f64::from(row) * 0.1,
            ]
            .into_iter()
            .enumerate()
            .filter(move |&(column, _)| keep(row, column as u32))
            .map(move |(column, n)| (row, column as u32, Input::Number(n)))
        });
        let (doc, id) = book(data, &sources);
        if index == 3 {
            let state = doc.snapshot().unwrap();
            doc.edit(state.version(), |tx| {
                let mut grid = table(state.model(), id).unwrap().clone();
                grid.set_value(7, 1, text("note")).unwrap();
                grid.set_value(9, 0, Input::Error("#N/A".into())).unwrap();
                tx.replace(id, Object::Table(grid))
            })
            .unwrap();
        }
        let mut calc = Calculator::default();
        run(&mut calc, &doc, Command::Full);
        equivalent(&calc, &doc.snapshot().unwrap());
    }
}
