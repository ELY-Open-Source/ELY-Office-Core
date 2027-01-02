//! Acceptance flow A04: one workbook through cross-sheet edits, a row insert, a rename and a spill conflict.

use std::collections::BTreeMap;

use eoc_model::{
    CalculatedValue as Value, CellAddress as Address, CellRange, CellValue, Chart, ChartKind,
    Document, ModelError, Object, ObjectId, Series, Snapshot,
};
use eoc_table::calculation::{Calculator, Command, Report};
use eoc_table::edit::{Axis, Resize, resize, set_value};
use eoc_table::eval::Context;
use eoc_table::workbook::{add_sheet, define_name, new_workbook, rename_sheet, table};

type Result<T = ()> = std::result::Result<T, ModelError>;

const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 11,
    cell_limit: 65_536,
};

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn formula(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

struct Book {
    doc: Document,
    calc: Calculator,
    data: ObjectId,
    report: ObjectId,
    chart: ObjectId,
}

fn book() -> Result<Book> {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let data = blank.model().order()[0];
    let mut report = None;
    let mut chart = None;
    doc.edit(blank.version(), |tx| {
        rename_sheet(tx, data, "Data")?;
        let other = add_sheet(tx, "Report")?;
        for (row, (quantity, price)) in [(2., 125.), (3., 40.), (8., 10.)].into_iter().enumerate() {
            let row = row as u32;
            set_value(tx, at(data, row, 0), CellValue::Number(quantity))?;
            set_value(tx, at(data, row, 1), CellValue::Number(price))?;
            let source = format!("=A{0}*B{0}", row + 1);
            set_value(tx, at(data, row, 2), CellValue::Formula(source))?;
        }
        define_name(tx, None, "Amounts", "=Data!$C$1:$C$3")?;
        set_value(tx, at(other, 0, 0), formula("=SUM(Amounts)"))?;
        set_value(tx, at(other, 1, 0), formula("=Data!C2*2"))?;
        set_value(tx, at(other, 2, 0), formula("=A1-A2"))?;
        set_value(
            tx,
            at(other, 0, 2),
            formula("=FILTER(Data!A1:A3,Data!A1:A3>2)"),
        )?;
        set_value(tx, at(other, 0, 4), formula("=SUM(C1#)"))?;
        let values = CellRange {
            table: data,
            first_row: 0,
            first_column: 2,
            row_count: 3,
            column_count: 1,
        };
        let series = Series::new("S".into(), ChartKind::Column, values);
        chart = Some(tx.insert(Object::Chart(Chart::new("C".into(), vec![series])))?);
        report = Some(other);
        Ok(())
    })?;
    Ok(Book {
        doc,
        calc: Calculator::default(),
        data,
        report: report.unwrap(),
        chart: chart.unwrap(),
    })
}

impl Book {
    fn run(&mut self, command: Command) -> Report {
        let version = self.doc.snapshot().unwrap().version();
        let report = self
            .calc
            .calculate(&self.doc, version, command, CONTEXT)
            .unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        report
    }

    /// Compare every occupied or spilled cell of both sheets with the reference.
    fn check(&self, snapshot: &Snapshot, data: &[(u32, u32, f64)], report: &[(u32, u32, Value)]) {
        let mut expected: BTreeMap<(ObjectId, u32, u32), Value> = data
            .iter()
            .map(|&(r, c, n)| ((self.data, r, c), Value::Number(n)))
            .collect();
        expected.extend(
            report
                .iter()
                .map(|(r, c, value)| ((self.report, *r, *c), value.clone())),
        );
        let mut seen = BTreeMap::new();
        for id in [self.data, self.report] {
            for row in 0..8 {
                for column in 0..8 {
                    let value = match table(snapshot.model(), id).unwrap().value(row, column) {
                        CellValue::Number(n) => Value::Number(n),
                        CellValue::Blank | CellValue::Formula(_) => {
                            match snapshot.confirmed_result(at(id, row, column)) {
                                Some(value) => value.clone(),
                                None => continue,
                            }
                        }
                        other => panic!("{other:?}"),
                    };
                    seen.insert((id, row, column), value);
                }
            }
        }
        assert_eq!(seen, expected);
    }
}

fn number(n: f64) -> Value {
    Value::Number(n)
}

#[test]
fn a04_every_cell_matches_the_reference_after_each_step_and_a_forced_calculation() -> Result {
    let mut book = book()?;
    let (data, other) = (book.data, book.report);
    let first = book.run(Command::Edit).snapshot;
    book.check(
        &first,
        &[
            (0, 0, 2.),
            (0, 1, 125.),
            (0, 2, 250.),
            (1, 0, 3.),
            (1, 1, 40.),
            (1, 2, 120.),
            (2, 0, 8.),
            (2, 1, 10.),
            (2, 2, 80.),
        ],
        &[
            (0, 0, number(450.)),
            (1, 0, number(240.)),
            (2, 0, number(210.)),
            (0, 2, number(3.)),
            (1, 2, number(8.)),
            (0, 4, number(11.)),
        ],
    );

    // Change an input used from the other sheet, then insert a row through the named range.
    book.doc.edit(first.version(), |tx| {
        set_value(tx, at(data, 1, 0), CellValue::Number(5.))
    })?;
    let changed = book.run(Command::Edit).snapshot;
    assert_eq!(
        changed.confirmed_result(at(other, 0, 0)),
        Some(&number(530.))
    );
    book.doc.edit(changed.version(), |tx| {
        resize(tx, data, Axis::Rows, 1, 1, Resize::Insert)
    })?;
    let inserted = book.run(Command::Edit).snapshot;
    let model = inserted.model();
    assert_eq!(
        model.defined_name(None, "Amounts").unwrap().formula,
        "=Data!$C$1:$C$4"
    );
    assert_eq!(table(model, data)?.formula(2, 2), Some("=A3*B3"));
    assert_eq!(table(model, other)?.formula(1, 0), Some("=Data!C3*2"));
    assert_eq!(
        inserted.chart_data(book.chart)?.series[0].values,
        [Some(250.), None, Some(200.), Some(80.)]
    );

    // A renamed sheet rewrites formulas and the name. No value may change.
    book.doc.edit(inserted.version(), |tx| {
        rename_sheet(tx, data, "Orders 2026")
    })?;
    let renamed = book.run(Command::Edit).snapshot;
    let model = renamed.model();
    assert_eq!(
        model.defined_name(None, "Amounts").unwrap().formula,
        "='Orders 2026'!$C$1:$C$4"
    );
    assert_eq!(
        table(model, other)?.formula(1, 0),
        Some("='Orders 2026'!C3*2")
    );
    let reference = [
        (0, 0, 2.),
        (0, 1, 125.),
        (0, 2, 250.),
        (2, 0, 5.),
        (2, 1, 40.),
        (2, 2, 200.),
        (3, 0, 8.),
        (3, 1, 10.),
        (3, 2, 80.),
    ];
    let totals = [
        (0, 0, number(530.)),
        (1, 0, number(400.)),
        (2, 0, number(130.)),
        (0, 2, number(5.)),
        (1, 2, number(8.)),
        (0, 4, number(13.)),
    ];
    book.check(&renamed, &reference, &totals);

    // Typing into the spill area blocks the array and reaches its users.
    book.doc.edit(renamed.version(), |tx| {
        set_value(tx, at(other, 1, 2), CellValue::Number(99.))
    })?;
    let blocked = book.run(Command::Edit).snapshot;
    let spill = Value::Error("#SPILL!".into());
    assert_eq!(blocked.confirmed_result(at(other, 0, 2)), Some(&spill));
    assert_eq!(blocked.confirmed_result(at(other, 0, 4)), Some(&spill));
    assert_eq!(
        table(blocked.model(), other)?.value(1, 2),
        CellValue::Number(99.)
    );

    // Undo restores the reference. A forced and a rebuilt calculation agree with it.
    let undone = book.doc.undo(blocked.version())?;
    assert_eq!(undone.content_id(), renamed.content_id());
    for command in [Command::Edit, Command::Full, Command::Rebuild] {
        let report = book.run(command);
        book.check(&report.snapshot, &reference, &totals);
        assert_eq!(report.snapshot.pending_formulas().count(), 0);
        assert_eq!(
            report.snapshot.chart_data(book.chart)?.series[0].values,
            [Some(250.), None, Some(200.), Some(80.)]
        );
    }
    Ok(())
}

/// Every value was read from Excel 16.0.20625 with the same formulas, free and blocked.
#[test]
fn a04_a_spill_reference_waits_for_an_array_that_is_calculated_after_it() -> Result {
    let spill = Value::Error("#SPILL!".into());
    // The second formula spills only for more than one row. With one row it is a plain cell.
    for source in ["=SEQUENCE(B1,2)", "=IF(B1>1,SEQUENCE(B1,2),1)"] {
        let doc = new_workbook()?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        // A1 and A2 come before D1 in calculation order, H1 after it.
        doc.edit(blank.version(), |tx| {
            for (row, column, text) in [
                (0, 0, "=SUM(D1#)"),
                (1, 0, "=ROWS(D1#)"),
                (0, 3, source),
                (0, 7, "=@D1#"),
                (0, 9, "=D1#"),
            ] {
                set_value(tx, at(id, row, column), formula(text))?;
            }
            set_value(tx, at(id, 0, 1), CellValue::Number(3.))
        })?;
        let mut kept = Calculator::default();
        let mut check = |rows: u32, blocked: bool| {
            let run = |calc: &mut Calculator, command| {
                let version = doc.snapshot().unwrap().version();
                let report = calc.calculate(&doc, version, command, CONTEXT).unwrap();
                assert!(report.failures.is_empty(), "{:?}", report.failures);
                assert!(report.cycles.is_empty());
                assert_eq!(report.snapshot.pending_formulas().count(), 0);
                report.snapshot
            };
            let columns = if rows == 1 && source.starts_with("=IF") {
                1
            } else {
                2
            };
            let count = rows * columns;
            let (total, height, single, corner) = if blocked {
                (spill.clone(), number(1.), spill.clone(), spill.clone())
            } else {
                let total = number(f64::from(count * (count + 1) / 2));
                // H1 meets the array in no row or column when it has several of both.
                let single = if count == 1 {
                    number(1.)
                } else {
                    Value::Error("#VALUE!".into())
                };
                (total, number(f64::from(rows)), single, number(1.))
            };
            // The calculator that saw every step, then new ones that know nothing yet.
            for (new, command) in [
                (false, Command::Edit),
                (true, Command::Full),
                (true, Command::Rebuild),
                (false, Command::Full),
            ] {
                let seen = if new {
                    run(&mut Calculator::default(), command)
                } else {
                    run(&mut kept, command)
                };
                for (row, column, value) in [
                    (0, 0, &total),
                    (1, 0, &height),
                    (0, 7, &single),
                    (0, 9, &corner),
                ] {
                    let got = seen.confirmed_result(at(id, row, column));
                    assert_eq!(got, Some(value), "{source} {rows} {blocked} {row} {column}");
                }
            }
        };
        let set = |row, column, value: CellValue| {
            let version = doc.snapshot().unwrap().version();
            doc.edit(version, |tx| set_value(tx, at(id, row, column), value))
                .unwrap();
        };
        check(3, false);
        set(0, 1, CellValue::Number(1.));
        check(1, false);
        set(0, 1, CellValue::Number(4.));
        check(4, false);
        set(2, 4, CellValue::Number(9.));
        check(4, true);
        set(2, 4, CellValue::Blank);
        check(4, false);
    }
    Ok(())
}
