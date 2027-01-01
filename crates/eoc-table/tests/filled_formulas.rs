use std::num::NonZeroUsize;

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellKind, CellValue as Input, Document, Object,
    ObjectId, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::calculation::{Calculator, Command, Report};
use eoc_table::edit::set_value;
use eoc_table::eval::{self, Context, EvalError};
use eoc_table::formula::parse;
use eoc_table::workbook::{new_workbook, table};

const CLOCK: Context = Context {
    now: 46_000.25,
    seed: 11,
    cell_limit: 1 << 20,
};
const ROWS: u32 = 300;

fn book(fill: impl FnOnce(&mut Table)) -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    fill(&mut grid);
    doc.edit(start.version(), |tx| tx.replace(id, Object::Table(grid)))
        .unwrap();
    (doc, id)
}

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    let version = doc.snapshot().unwrap().version();
    let report = calc.calculate(doc, version, command, CLOCK).unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.snapshot.pending().is_empty());
    report
}

/// Every formula equals its evaluation alone against the published values, and so do its inputs.
fn check(calc: &Calculator, state: &Snapshot, id: ObjectId) {
    let model = state.model();
    let grid = table(model, id).unwrap();
    for (row, column) in grid.indexed_cells(CellKind::Formula) {
        let at = CellAddress {
            table: id,
            row,
            column,
        };
        let source = grid.formula(row, column).unwrap();
        let expected = eval::evaluate(
            &parse(source).unwrap(),
            at,
            model,
            &CLOCK,
            |cell| {
                Ok(match grid.value(cell.row, cell.column) {
                    Input::Number(n) => Value::Number(n),
                    Input::Text(s) => Value::Text(s),
                    Input::Boolean(b) => Value::Boolean(b),
                    Input::Error(e) => Value::Error(e),
                    Input::Blank => Value::Blank,
                    Input::Formula(_) => {
                        let known = state.confirmed_result(cell).cloned();
                        return known.ok_or(EvalError::Pending(cell));
                    }
                })
            },
            |_| None,
            |area| {
                Ok(grid
                    .occupied(area.rows(), area.columns())
                    .map(|(row, column)| CellAddress {
                        table: area.table,
                        row,
                        column,
                    })
                    .collect())
            },
        )
        .unwrap();
        let found = state.confirmed_result(at).unwrap();
        assert_eq!(found, &expected.values[0], "{source} in row {}", row + 1);
        if let (Value::Number(a), Value::Number(b)) = (found, &expected.values[0]) {
            assert_eq!(a.to_bits(), b.to_bits(), "{source}");
        }
        let mut inputs = calc.dependencies(at);
        let mut known = expected.dependencies;
        for list in [&mut inputs, &mut known] {
            list.sort_unstable_by_key(|r| (r.first_row, r.first_column, r.row_count));
            list.dedup();
        }
        assert_eq!(inputs, known, "{source}");
    }
}

fn shapes(grid: &mut Table) {
    for row in 0..ROWS + 3 {
        let value = match row % 11 {
            3 => Input::Blank,
            5 => Input::Text("7".into()),
            7 => Input::Boolean(true),
            _ => Input::Number(f64::from(row % 13) - 4.5),
        };
        grid.set_value(row, 0, value).unwrap();
        grid.set_value(row, 1, Input::Number(f64::from(row % 3)))
            .unwrap();
    }
    // Rows below, rows above, the own column in both directions, fixed cells, sums and branches.
    grid.set_value(0, 3, Input::Number(1.)).unwrap();
    grid.set_value(ROWS + 1, 4, Input::Number(2.)).unwrap();
    for n in 2..=ROWS + 1 {
        for (column, source) in [
            (2, format!("=A{}*2-A{}", n + 2, n - 1)),
            (3, format!("=D{}+B{n}", n - 1)),
            (4, format!("=E{}-B{n}", n + 1)),
            (5, format!("=SUM(A{}:B{n})", n - 1)),
            (6, format!("=C{n}+D{n}*$B$2")),
            (7, format!("=IF(B{n}=1,G{n}/$A$3,IF(A{n}>0,F{n}))")),
            (8, format!("=SUM($A$1:$B$2)+0*A{n}")),
            (9, format!("=H{n}+H{n}+I{n}")),
        ] {
            grid.set_value(n - 1, column, Input::Formula(source))
                .unwrap();
        }
    }
    // A fill that breaks in the middle and one too short to be shared.
    grid.set_value(150, 6, Input::Formula("=A1-1".into()))
        .unwrap();
    for n in 1..=9 {
        grid.set_value(n, 12, Input::Formula(format!("=A{n}+1")))
            .unwrap();
    }
}

#[test]
fn filled_formulas_match_single_evaluation_through_edits_that_split_and_restore_them() {
    let (doc, id) = book(shapes);
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Rebuild);
    check(&calc, &first.snapshot, id);
    let edits = [
        (at(40, 0), Input::Number(99.)),
        (at(1, 1), Input::Number(5.)),
        (at(2, 0), Input::Number(0.)),
        (at(2, 0), Input::Number(3.)),
        (at(63, 1), Input::Number(1.)),
        (at(64, 1), Input::Blank),
        (at(0, 3), Input::Error("#N/A".into())),
        (at(0, 3), Input::Number(8.)),
        (at(ROWS + 1, 4), Input::Text("x".into())),
        (at(ROWS + 1, 4), Input::Number(1.)),
        (at(100, 3), Input::Formula("=5".into())),
        (at(100, 3), Input::Number(6.)),
        (at(100, 3), Input::Formula("=D100+B101".into())),
        (at(128, 7), Input::Blank),
        (at(128, 7), Input::Formula("=SUM(A:A)".into())),
        (at(290, 0), Input::Number(-3.)),
    ];
    for (cell, value) in edits {
        doc.edit(doc.snapshot().unwrap().version(), |tx| {
            set_value(tx, cell, value)
        })
        .unwrap();
        let report = run(&mut calc, &doc, Command::Edit);
        assert!(!report.rebuilt);
        check(&calc, &report.snapshot, id);
    }
    // A new calculator, on one thread or several, reaches the same bits.
    let known = doc.snapshot().unwrap();
    for threads in [1, 2, 7] {
        let mut other = Calculator::default();
        other.parallelism = NonZeroUsize::new(threads);
        let report = run(&mut other, &doc, Command::Rebuild);
        assert!(report.snapshot.results() == known.results(), "{threads}");
    }
}

#[test]
fn a_changed_block_reads_the_strips_it_needs_whatever_the_size_of_the_fill() {
    let work = |rows: u32| {
        let (doc, id) = book(|grid| {
            for n in 1..=rows {
                grid.set_value(n - 1, 0, Input::Number(f64::from(n)))
                    .unwrap();
                let first = Input::Formula(format!("=A{n}*2"));
                grid.set_value(n - 1, 1, first).unwrap();
                let second = Input::Formula(format!("=B{n}+$D$1"));
                grid.set_value(n - 1, 2, second).unwrap();
            }
        });
        let mut calc = Calculator::default();
        run(&mut calc, &doc, Command::Rebuild);
        doc.edit(doc.snapshot().unwrap().version(), |tx| {
            for row in 64..128 {
                let cell = CellAddress {
                    table: id,
                    row,
                    column: 0,
                };
                set_value(tx, cell, Input::Number(-1.))?;
            }
            Ok(())
        })
        .unwrap();
        let report = run(&mut calc, &doc, Command::Edit);
        assert_eq!(report.evaluated.len(), 128);
        (report.blocks.blocks, report.blocks.input_runs)
    };
    assert_eq!(work(200), (2, 3));
    assert_eq!(work(20_000), (2, 3));
}
