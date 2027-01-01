use std::collections::BTreeSet;
use std::num::NonZeroUsize;

use eoc_model::{
    CalculatedValue as Value, CellAddress as Address, CellRange, CellValue as Input, Document,
    Object, ObjectId, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::{
    calculation::{Calculator, Command, Failure, Mode, Report},
    edit::set_value,
    eval::{self, Context, EvalError},
    formula::parse,
    workbook::{new_workbook, table},
};

const CLOCK: Context = Context {
    now: 43550.75,
    seed: 443,
    cell_limit: 4096,
};

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn book(fill: impl FnOnce(&mut Table)) -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let before = doc.snapshot().unwrap();
    let id = before.model().order()[0];
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    fill(&mut grid);
    doc.edit(before.version(), |tx| tx.replace(id, Object::Table(grid)))
        .unwrap();
    (doc, id)
}

fn run(calc: &mut Calculator, doc: &Document, command: Command, threads: usize) -> Report {
    calc.parallelism = NonZeroUsize::new(threads);
    calc.calculate(doc, doc.snapshot().unwrap().version(), command, CLOCK)
        .unwrap()
}

fn direct(snapshot: &Snapshot, at_cell: Address) -> Value {
    let model = snapshot.model();
    let grid = table(model, at_cell.table).unwrap();
    let code = parse(grid.formula(at_cell.row, at_cell.column).unwrap()).unwrap();
    let value = eval::evaluate(
        &code,
        at_cell,
        model,
        &CLOCK,
        |addr| {
            let mut value = match grid.value(addr.row, addr.column) {
                Input::Number(x) => Value::Number(x),
                Input::Text(x) => Value::Text(x),
                Input::Blank => Value::Blank,
                Input::Boolean(x) => Value::Boolean(x),
                Input::Error(x) => Value::Error(x),
                Input::Formula(_) => {
                    return snapshot
                        .confirmed_result(addr)
                        .cloned()
                        .ok_or(EvalError::Pending(addr));
                }
            };
            model.apply_precision(addr, &mut value)?;
            Ok(value)
        },
        |_| None,
        |area| {
            Ok(grid
                .occupied(
                    area.first_row..area.first_row + area.row_count,
                    area.first_column..area.first_column + area.column_count,
                )
                .map(|(r, c)| at(area.table, r, c))
                .collect())
        },
    )
    .unwrap();
    assert_eq!((value.rows, value.columns), (1, 1));
    let mut result = value.values.into_iter().next().unwrap();
    model.apply_precision(at_cell, &mut result).unwrap();
    result
}

fn check(report: &Report) {
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    for &address in &report.evaluated {
        let expected = direct(&report.snapshot, address);
        let got = report.snapshot.confirmed_result(address);
        if let (Some(Value::Number(n)), Value::Number(x)) = (got, &expected) {
            assert_eq!(n.to_bits(), x.to_bits(), "{address:?}");
        } else {
            assert_eq!(got, Some(&expected), "{address:?}");
        }
    }
}

#[test]
fn partitions_match_scalar_evaluation_including_blanks_typed_errors_and_reduction_order() {
    let (doc, id) = book(|grid| {
        for row in 0..197 {
            let n = row + 1;
            let inputs = match row % 6 {
                0 => [Input::Number(1e16), Input::Number(1.), Input::Number(-1e16)],
                1 => [
                    Input::Error("#N/A".into()),
                    Input::Error("#NUM!".into()),
                    Input::Blank,
                ],
                2 => [
                    Input::Text("12".into()),
                    Input::Boolean(true),
                    Input::Number(-0.0),
                ],
                3 => [Input::Blank, Input::Blank, Input::Blank],
                4 => [
                    Input::Number(0.1 + 0.2),
                    Input::Number(0.3),
                    Input::Boolean(false),
                ],
                _ => [
                    Input::Number(f64::from_bits(1)),
                    Input::Text("00123".into()),
                    Input::Number(-5.),
                ],
            };
            for (col, value) in inputs.into_iter().enumerate() {
                grid.set_value(row, col as u32, value).unwrap();
            }
            for (index, source) in [
                format!("=SUM(A{n}:C{n})"),
                format!("=AVERAGE(A{n}:C{n})"),
                format!("=MIN(A{n}:C{n})"),
                format!("=MAX(A{n}:C{n})"),
                format!("=COUNT(A{n}:C{n})"),
                format!("=COUNTA(A{n}:C{n})"),
                format!("=PRODUCT(A{n}:C{n})"),
                format!("=A{n}-B{n}"),
                format!("=(A{n}-B{n})"),
                format!("=A{n}=B{n}"),
                format!("=A{n}/B{n}"),
                format!("=-A{n}%+B{n}^2"),
                format!("=A{n}"),
                format!("=D{n}+E{n}+D{n}"),
                format!("=SUM(D{n}:P{n})"),
            ]
            .into_iter()
            .enumerate()
            {
                grid.set_value(row, 3 + index as u32, Input::Formula(source))
                    .unwrap();
            }
        }
    });
    let mut engine = Calculator::default();
    let one = run(&mut engine, &doc, Command::Rebuild, 1);
    assert_eq!(one.blocks.max_threads, 1);
    assert_eq!(one.blocks.formulas, 197 * 15);
    assert_eq!(one.blocks.layers, 2);
    assert!(one.blocks.input_runs < one.blocks.formulas);
    assert!(one.blocks.errors > 0 && one.blocks.blank_inputs > 0);
    assert_eq!(
        one.snapshot.confirmed_result(at(id, 0, 3)),
        Some(&Value::Number(1.))
    );
    assert_eq!(
        one.snapshot.confirmed_result(at(id, 1, 3)),
        Some(&Value::Error("#N/A".into()))
    );
    check(&one);
    for (command, threads) in [
        (Command::Full, 2),
        (Command::Rebuild, 5),
        (Command::Full, 3),
    ] {
        let report = run(&mut engine, &doc, command, threads);
        assert_eq!(report.blocks.max_threads, threads);
        assert_eq!(report.blocks.formulas, one.blocks.formulas);
        assert_eq!(report.blocks.input_runs, one.blocks.input_runs);
        assert_eq!(report.evaluated, one.evaluated);
        assert!(report.failures.is_empty());
        for &addr in &one.evaluated {
            assert_eq!(
                report.snapshot.confirmed_result(addr),
                one.snapshot.confirmed_result(addr)
            );
        }
    }
    for size in [1, 7, 64, 197 * 15] {
        engine.block_size = NonZeroUsize::new(size);
        for threads in [1, 3] {
            let report = run(&mut engine, &doc, Command::Rebuild, threads);
            assert_eq!(report.blocks.formulas, one.blocks.formulas);
            assert_eq!(report.blocks.max_formulas, size.div_ceil(64) * 64);
            assert_eq!(report.evaluated, one.evaluated);
            for &addr in &one.evaluated {
                assert_eq!(
                    report.snapshot.confirmed_result(addr),
                    one.snapshot.confirmed_result(addr)
                );
            }
        }
    }
}

#[test]
fn a_block_size_splits_formulas_along_a_row_without_changing_their_results() {
    let (doc, _) = book(|grid| {
        for column in 0..100 {
            let input = Input::Number(f64::from(column) + 0.1);
            grid.set_value(0, column, input).unwrap();
            let letter = |n: u32| char::from(b'A' + n as u8);
            let name = match column / 26 {
                0 => letter(column).to_string(),
                n => format!("{}{}", letter(n - 1), letter(column % 26)),
            };
            let code = format!("={name}1*{name}1-{column}");
            grid.set_value(1, column, Input::Formula(code)).unwrap();
        }
    });
    let mut engine = Calculator::default();
    let base = run(&mut engine, &doc, Command::Rebuild, 1);
    check(&base);
    assert_eq!((base.blocks.formulas, base.blocks.max_formulas), (100, 64));
    for size in [1, 7, 64, 200] {
        engine.block_size = NonZeroUsize::new(size);
        for threads in [1, 3] {
            let report = run(&mut engine, &doc, Command::Rebuild, threads);
            assert_eq!(report.blocks.blocks, 100_usize.div_ceil(size));
            assert_eq!(report.blocks.max_formulas, size.min(100));
            assert_eq!(report.evaluated, base.evaluated);
            for &addr in &base.evaluated {
                assert_eq!(
                    report.snapshot.confirmed_result(addr),
                    base.snapshot.confirmed_result(addr)
                );
            }
        }
    }
}

#[test]
fn selection_is_local_and_shared_dependencies_leave_one_ready_layer_at_a_time() {
    let (doc, id) = book(|grid| {
        for row in 0..257 {
            grid.set_value(row, 0, Input::Number(row as f64)).unwrap();
            let n = row + 1;
            for (c, formula) in [
                (1, format!("=A{n}+1")),
                (2, format!("=B{n}+B{n}")),
                (3, format!("=C{n}-B{n}")),
                (4, format!("=D{n}^2")),
                (5, format!("=A{n}*0.01")),
            ] {
                grid.set_value(row, c, Input::Formula(formula)).unwrap();
            }
        }
    });
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::Manual);
    let idle = run(&mut calc, &doc, Command::Edit, 4);
    assert_eq!(idle.snapshot.pending_formulas().count(), 257 * 5);
    let selection = Command::Range(CellRange {
        table: id,
        first_row: 1,
        first_column: 1,
        row_count: 255,
        column_count: 3,
    });
    let local = run(&mut calc, &doc, selection, 4);
    assert_eq!(local.blocks.formulas, 255 * 3);
    assert_eq!(
        (
            local.blocks.layers,
            local.blocks.blocks,
            local.blocks.max_threads
        ),
        (3, 12, 4)
    );
    assert_eq!(local.evaluated.len(), 255 * 3);
    assert_eq!(local.snapshot.pending_formulas().count(), 257 * 5 - 255 * 3);
    assert!(local.snapshot.confirmed_result(at(id, 150, 4)).is_none());
    check(&local);
    let all = run(&mut calc, &doc, Command::Recalculate, 4);
    assert!(all.snapshot.pending_formulas().next().is_none());
    let input = at(id, 150, 0);
    doc.edit(all.snapshot.version(), |tx| {
        set_value(tx, input, Input::Number(10.0))
    })
    .unwrap();
    let changed = run(&mut calc, &doc, Command::Recalculate, 4);
    assert_eq!(
        changed.evaluated,
        (1..=5).map(|c| at(id, 150, c)).collect::<BTreeSet<_>>()
    );
    assert_eq!(
        changed.snapshot.confirmed_result(at(id, 150, 4)),
        Some(&Value::Number(121.0))
    );
    assert_eq!(
        all.snapshot.confirmed_result(at(id, 150, 4)),
        Some(&Value::Number(22801.0))
    );
}

#[test]
fn invalid_references_missing_functions_and_read_budgets_keep_scalar_semantics() {
    let (doc, id) = book(|grid| {
        for row in 0..130 {
            let n = row + 1;
            grid.set_value(row, 0, Input::Number(n as f64)).unwrap();
            for (c, s) in [
                (1, format!("=A{n}+A{n}")),
                (2, format!("=UnlistedFn(A{n})")),
                (3, format!("=C{n}*2")),
                (4, format!("='missing'!A{n}")),
                (5, format!("=A{n}*3")),
            ] {
                grid.set_value(row, c, Input::Formula(s)).unwrap();
            }
        }
    });
    let mut engine = Calculator::default();
    engine.parallelism = NonZeroUsize::new(3);
    let report = engine
        .calculate(
            &doc,
            doc.snapshot().unwrap().version(),
            Command::Full,
            Context {
                cell_limit: 1,
                ..CLOCK
            },
        )
        .unwrap();
    assert_eq!(report.blocks.formulas, 130);
    for row in 0..130 {
        assert_eq!(report.failures.get(&at(id, row, 1)), Some(&Failure::Limit));
        assert!(matches!(
            report.failures[&at(id, row, 2)],
            Failure::Unsupported(_)
        ));
        assert_eq!(
            report.failures[&at(id, row, 3)],
            Failure::Dependency(at(id, row, 2))
        );
        assert_eq!(
            report.snapshot.confirmed_result(at(id, row, 4)),
            Some(&Value::Error("#REF!".into()))
        );
        assert_eq!(
            report.snapshot.confirmed_result(at(id, row, 5)),
            Some(&Value::Number((row + 1) as f64 * 3.))
        );
    }
}
