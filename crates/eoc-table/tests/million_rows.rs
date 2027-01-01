//! The T2 workbook of PRD 12.3, at a small size by default and at full size on request.
use std::num::NonZeroUsize;
use std::time::Instant;

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue as Input, Document, Object,
    ObjectId, Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::calculation::{Calculator, Command, Report};
use eoc_table::edit::set_value;
use eoc_table::eval::Context;
use eoc_table::remap::{SortKey, sort_confirmed};
use eoc_table::workbook::{add_sheet, new_workbook, rename_sheet};

const FULL: u32 = 1_000_000;
const CLOCK: Context = Context {
    now: 46_000.,
    seed: 1,
    cell_limit: 1 << 26,
};

struct Book {
    doc: Document,
    data: ObjectId,
    params: ObjectId,
    summary: ObjectId,
    /// Record number of each data row, in sheet order.
    order: Vec<u32>,
}

#[derive(Debug, PartialEq)]
struct Expected {
    groups: Vec<f64>,
    amounts: f64,
    total: f64,
    valid: f64,
}

fn amount(i: u32) -> f64 {
    f64::from((1 + i % 10) * (100 + i % 997) - i % 5)
}

fn valid(i: u32) -> bool {
    !i.is_multiple_of(7)
}

/// Every record once. The step shares no factor with the row count, so nothing repeats.
fn shuffled(rows: u32) -> Vec<u32> {
    let step = 611_953;
    (0..u64::from(rows))
        .map(|n| ((n * step + 17) % u64::from(rows)) as u32 + 1)
        .collect()
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn sheet(cells: impl IntoIterator<Item = (u32, u32, Input)>) -> Object {
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for (row, column, value) in cells {
        grid.set_value(row, column, value).unwrap();
    }
    Object::Table(grid)
}

fn formula(source: String) -> Input {
    Input::Formula(source)
}

impl Book {
    fn new(rows: u32) -> Self {
        let doc = new_workbook().unwrap();
        let data = doc.snapshot().unwrap().model().order()[0];
        let order = shuffled(rows);
        let last = rows + 1;
        let names = [
            "编号", "组别", "数量", "单价", "折扣", "有效", "金额", "计入",
        ];
        let header = (0..)
            .zip(names)
            .map(|(c, name)| (0, c, Input::Text(name.into())));
        let records = (1..).zip(&order).flat_map(|(row, &i)| {
            let n = row + 1;
            let number = |v: u32| Input::Number(f64::from(v));
            (0..)
                .zip([
                    number(i),
                    Input::Text(format!("K{:02}", i % 100)),
                    number(1 + i % 10),
                    number(100 + i % 997),
                    number(i % 5),
                    number(u32::from(valid(i))),
                    formula(format!("=C{n}*D{n}-E{n}")),
                    formula(format!("=IF(F{n}=1,G{n}*Params!$A$1,0)")),
                ])
                .map(move |(column, value)| (row, column, value))
        });
        let content = sheet(header.chain(records));
        let groups = (1..=100).flat_map(|row| {
            let n = row + 1;
            let sum = format!("=SUMIFS(Data!$H$2:$H${last},Data!$B$2:$B${last},A{n})");
            [
                (row, 0, Input::Text(format!("K{:02}", row - 1))),
                (row, 1, formula(sum)),
            ]
        });
        let totals = [
            (101, 1, formula("=SUM(B2:B101)".into())),
            (101, 2, formula(format!("=SUM(Data!H2:H{last})"))),
            (101, 3, formula(format!("=COUNTIF(Data!F2:F{last},1)"))),
        ];
        let totals = sheet(groups.chain(totals));
        let mut ids = Vec::new();
        doc.edit(doc.snapshot().unwrap().version(), |tx| {
            rename_sheet(tx, data, "Data")?;
            let params = add_sheet(tx, "Params")?;
            set_value(tx, at(params, 0, 0), Input::Number(1.))?;
            tx.replace(data, content)?;
            let summary = add_sheet(tx, "Summary")?;
            tx.replace(summary, totals)?;
            let sparse = add_sheet(tx, "Sparse")?;
            let corner = at(sparse, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
            ids.extend([params, summary]);
            set_value(tx, corner, Input::Number(42.))
        })
        .unwrap();
        Self {
            doc,
            data,
            params: ids[0],
            summary: ids[1],
            order,
        }
    }

    fn set(&self, cell: CellAddress, value: Input) {
        self.doc
            .edit(self.doc.snapshot().unwrap().version(), |tx| {
                set_value(tx, cell, value)
            })
            .unwrap();
    }

    fn run(&self, calc: &mut Calculator, command: Command) -> Report {
        let version = self.doc.snapshot().unwrap().version();
        let report = calc.calculate(&self.doc, version, command, CLOCK).unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.cycles.is_empty());
        assert!(report.snapshot.pending_formulas().next().is_none());
        report
    }

    fn row_of(&self, record: u32) -> u32 {
        self.order.iter().position(|&i| i == record).unwrap() as u32 + 1
    }

    /// Integer totals of the records, computed without any formula.
    fn expected(&self, factor: f64) -> Expected {
        let mut groups = vec![0.; 100];
        let (mut amounts, mut count) = (0., 0.);
        for &i in &self.order {
            amounts += amount(i);
            if valid(i) {
                count += 1.;
                groups[(i % 100) as usize] += amount(i) * factor;
            }
        }
        Expected {
            total: groups.iter().sum(),
            groups,
            amounts,
            valid: count,
        }
    }

    fn found(&self, state: &Snapshot) -> Expected {
        let number = |table, row, column| match state.confirmed_result(at(table, row, column)) {
            Some(&Value::Number(n)) => n,
            other => panic!("{row},{column}: {other:?}"),
        };
        let summary = |row, column| number(self.summary, row, column);
        assert_eq!(summary(101, 1), summary(101, 2));
        Expected {
            groups: (1..=100).map(|row| summary(row, 1)).collect(),
            amounts: (1..=self.order.len() as u32)
                .map(|row| number(self.data, row, 6))
                .sum(),
            total: summary(101, 2),
            valid: summary(101, 3),
        }
    }
}

fn timed<T>(label: &str, step: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = step();
    println!("{label}: {:.1} ms", start.elapsed().as_secs_f64() * 1e3);
    result
}

fn check(rows: u32) {
    let book = timed("build", || Book::new(rows));
    let formulas = 2 * rows as usize + 103;
    let mut calc = Calculator::default();
    let base = book.expected(1.);
    if rows == FULL {
        assert_eq!(base.valid, 857_143.);
        assert_eq!(base.amounts, 3_286_973_387.);
        assert_eq!(base.groups[0], 5_121_718.);
        assert_eq!(base.total, 2_817_412_002.);
    }

    let first = timed("rebuild", || book.run(&mut calc, Command::Rebuild));
    assert!(first.rebuilt);
    assert_eq!(first.evaluated.len(), formulas);
    assert_eq!(book.found(&first.snapshot), base);

    let full = timed("full", || book.run(&mut calc, Command::Full));
    assert_eq!(full.evaluated.len(), formulas);
    assert_eq!(book.found(&full.snapshot), base);

    // A price touches its own two formulas, every group, both totals and nothing else.
    let record = rows / 2;
    let price = at(book.data, book.row_of(record), 3);
    let old = f64::from(100 + record % 997);
    book.set(price, Input::Number(old + 1.));
    let one = timed("one row", || book.run(&mut calc, Command::Edit));
    assert_eq!(one.evaluated.len(), 104);
    let added = f64::from(1 + record % 10);
    let mut expected = book.expected(1.);
    expected.amounts += added;
    expected.total += added;
    expected.groups[(record % 100) as usize] += added;
    assert_eq!(book.found(&one.snapshot), expected);
    book.set(price, Input::Number(old));
    let back = timed("one row back", || book.run(&mut calc, Command::Edit));
    assert_eq!(back.evaluated.len(), 104);
    assert_eq!(book.found(&back.snapshot), base);

    book.set(at(book.params, 0, 0), Input::Number(2.));
    let doubled = timed("parameter", || book.run(&mut calc, Command::Edit));
    // A row marked invalid never reads the parameter, so its formula does not depend on it.
    assert_eq!(doubled.evaluated.len(), base.valid as usize + 102);
    assert_eq!(book.found(&doubled.snapshot), book.expected(2.));

    // One thread and the default give the same bits for every formula.
    let mut single = Calculator::default();
    single.parallelism = NonZeroUsize::new(1);
    let serial = timed("one thread", || book.run(&mut single, Command::Rebuild));
    assert_eq!(serial.evaluated.len(), formulas);
    let mut compared = 0;
    for table in [book.data, book.summary] {
        for (cell, value) in doubled.snapshot.results_in(table, 0..rows + 1, 0..8) {
            assert_eq!(serial.snapshot.confirmed_result(cell), Some(value));
            compared += 1;
        }
    }
    assert_eq!(compared, formulas);
}

fn check_sort(rows: u32) {
    let book = Book::new(rows);
    let mut calc = Calculator::default();
    let base = book.expected(1.);
    drop(book.run(&mut calc, Command::Rebuild));

    // Group up, price down, then record number, as PRD 12.3 orders the table.
    let before = book.doc.snapshot().unwrap();
    let keys = [(1, false), (3, true), (0, false)]
        .map(|(column, descending)| SortKey { column, descending });
    let area = CellRange {
        table: book.data,
        first_row: 1,
        first_column: 0,
        row_count: rows,
        column_count: 8,
    };
    let sorted = timed("sort", || {
        sort_confirmed(&book.doc, &before, area, &keys).unwrap()
    });
    let mut records = book.order.clone();
    records.sort_unstable_by_key(|&i| (i % 100, std::cmp::Reverse(i % 997), i));
    let cells = |state: &Snapshot| {
        let Ok(Object::Table(sheet)) = state.model().object(book.data) else {
            panic!("the data sheet is a table")
        };
        sheet.clone()
    };
    let (old, new) = (cells(&before), cells(&sorted));
    for (row, &i) in (1..).zip(&records) {
        assert_eq!(new.value(row, 0), Input::Number(f64::from(i)));
        assert_eq!(new.formula(row, 6), old.formula(row, 6));
        assert_eq!(new.formula(row, 7), old.formula(row, 7));
    }
    let after = timed("sorted", || book.run(&mut calc, Command::Edit));
    assert_eq!(book.found(&after.snapshot), base);
    for (row, &i) in (1..).zip(&records).step_by(97) {
        let shown = after.snapshot.confirmed_result(at(book.data, row, 6));
        assert_eq!(shown, Some(&Value::Number(amount(i))));
    }
    let undone = timed("undo", || book.doc.undo(after.snapshot.version()).unwrap());
    assert_eq!(cells(&undone), old);
}

#[test]
fn edits_recalculate_only_their_dependents_in_a_table_of_filled_formulas() {
    check(3_000);
}

#[test]
fn a_sorted_table_keeps_its_formulas_and_totals_and_can_be_undone() {
    check_sort(3_000);
}

#[test]
#[ignore = "full size, run in a release build"]
fn a_million_rows_give_the_published_totals() {
    check(FULL);
}

#[test]
#[ignore = "full size, run in a release build"]
fn a_million_rows_sort_in_the_published_order() {
    check_sort(FULL);
}
