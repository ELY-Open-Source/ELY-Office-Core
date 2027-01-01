//! Acceptance flow A29: keys, spills and a pivot table under edits, cancellation and several threads.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::{
    CalculatedValue as Value, CellAddress as Address, CellRange, CellValue, Document, ModelError,
    ObjectId, PivotField, PivotFunction, PivotLayout, PivotMeasure, Snapshot,
};
use eoc_table::calculation::{Calculator, Command, Error, Report};
use eoc_table::edit::{Axis, Resize, resize, set_value};
use eoc_table::eval::Context;
use eoc_table::pivot::{self, Status};
use eoc_table::workbook::{add_sheet, new_workbook, table};

type Result<T = ()> = std::result::Result<T, ModelError>;

const ROWS: u32 = 300;
const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 29,
    cell_limit: 1 << 20,
};

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn formula(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

/// Keys in A, amounts in B, a lookup column, a filtered spill and its users on a second sheet.
fn book() -> Result<(Document, ObjectId, ObjectId)> {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let data = blank.model().order()[0];
    let mut out = None;
    doc.edit(blank.version(), |tx| {
        let other = add_sheet(tx, "Out")?;
        set_value(tx, at(data, 0, 0), CellValue::Text("Key".into()))?;
        set_value(tx, at(data, 0, 1), CellValue::Text("N".into()))?;
        for row in 1..=ROWS {
            set_value(
                tx,
                at(data, row, 0),
                CellValue::Text(format!("K{}", row % 40)),
            )?;
            set_value(
                tx,
                at(data, row, 1),
                CellValue::Number(f64::from(row * 7 % 100)),
            )?;
        }
        for row in 0..60 {
            let source = format!("=SUMIFS(Sheet1!B:B,Sheet1!A:A,\"K{row}\")");
            set_value(tx, at(other, row, 0), CellValue::Formula(source))?;
        }
        set_value(
            tx,
            at(other, 0, 2),
            formula("=FILTER(Sheet1!B2:B301,Sheet1!B2:B301>H1)"),
        )?;
        set_value(tx, at(other, 0, 4), formula("=SUM(C1#)"))?;
        set_value(tx, at(other, 0, 5), formula("=ROWS(C1#)"))?;
        set_value(tx, at(other, 0, 7), CellValue::Number(90.))?;
        out = Some(other);
        Ok(())
    })?;
    Ok((doc, data, out.unwrap()))
}

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    let version = doc.snapshot().unwrap().version();
    let report = calc.calculate(doc, version, command, CONTEXT).unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    report
}

fn results(snapshot: &Snapshot) -> BTreeMap<Address, Value> {
    snapshot
        .calculated_cells()
        .filter_map(|(cell, _)| Some((cell, snapshot.confirmed_result(cell)?.clone())))
        .collect()
}

/// One thread, eight threads and a rebuilt index must all give the incremental results.
/// Returns the snapshot of the last of these rounds.
fn agree(doc: &Document, expected: &Snapshot) -> Result<Snapshot> {
    let source = results(expected);
    let mut last = expected.clone();
    for (threads, command) in [
        (1, Command::Full),
        (8, Command::Full),
        (8, Command::Rebuild),
    ] {
        let mut calc = Calculator::default();
        calc.parallelism = NonZeroUsize::new(threads);
        let report = run(&mut calc, doc, command);
        assert_eq!(results(&report.snapshot), source, "{threads} {command:?}");
        last = report.snapshot;
    }
    Ok(last)
}

fn amounts(snapshot: &Snapshot, data: ObjectId, above: f64) -> Vec<f64> {
    let sheet = table(snapshot.model(), data).unwrap();
    (1..=ROWS)
        .filter_map(|row| match sheet.value(row, 1) {
            CellValue::Number(n) if n > above => Some(n),
            _ => None,
        })
        .collect()
}

#[test]
fn a29_edits_resizes_and_undo_agree_between_threads_rebuild_and_increment() -> Result {
    let (doc, data, out) = book()?;
    let mut calc = Calculator::default();
    let base = run(&mut calc, &doc, Command::Edit).snapshot;
    let base = agree(&doc, &base)?;
    let spill = |snapshot: &Snapshot, above| {
        let expected = amounts(snapshot, data, above);
        for (row, n) in expected.iter().enumerate() {
            assert_eq!(
                snapshot.confirmed_result(at(out, row as u32, 2)),
                Some(&Value::Number(*n))
            );
        }
        assert_eq!(
            snapshot.confirmed_result(at(out, expected.len() as u32, 2)),
            None
        );
        assert_eq!(
            snapshot.confirmed_result(at(out, 0, 5)),
            Some(&Value::Number(expected.len() as f64))
        );
        assert_eq!(
            snapshot.confirmed_result(at(out, 0, 4)),
            Some(&Value::Number(expected.iter().sum()))
        );
        expected.len()
    };
    let narrow = spill(&base, 90.);

    // Rename keys one after the other. Each step only shows its own round.
    let mut last = base;
    for row in [1, 150, 299] {
        let old = last.clone();
        let edited = doc.edit(last.version(), |tx| {
            set_value(tx, at(data, row, 0), CellValue::Text("K39".into()))
        })?;
        assert!(edited.pending_formulas().count() > 0);
        last = run(&mut calc, &doc, Command::Edit).snapshot;
        assert_eq!(last.pending_formulas().count(), 0);
        assert_ne!(results(&last), results(&old));
    }
    let last = agree(&doc, &last)?;

    // Widen the spill, block it, clear the way and shrink it again.
    let wide = doc.edit(last.version(), |tx| {
        set_value(tx, at(out, 0, 7), CellValue::Number(50.))
    })?;
    let wide_result = run(&mut calc, &doc, Command::Edit).snapshot;
    assert!(spill(&wide_result, 50.) > narrow);
    let wide_result = agree(&doc, &wide_result)?;
    let stale = doc.edit(wide.version(), |tx| {
        set_value(tx, at(out, 5, 2), CellValue::Text("X".into()))
    });
    assert!(matches!(
        stale.err(),
        Some(ModelError::StaleCalculation { .. })
    ));
    let blocked = doc.edit(wide_result.version(), |tx| {
        set_value(tx, at(out, 5, 2), CellValue::Text("X".into()))
    })?;
    let blocked = {
        assert_eq!(
            blocked.version().revision,
            wide_result.version().revision + 1
        );
        run(&mut calc, &doc, Command::Edit).snapshot
    };
    assert_eq!(
        blocked.confirmed_result(at(out, 0, 2)),
        Some(&Value::Error("#SPILL!".into()))
    );
    assert_eq!(blocked.confirmed_result(at(out, 1, 2)), None);
    doc.undo(blocked.version())?;
    let free = run(&mut calc, &doc, Command::Edit).snapshot;
    assert_eq!(results(&free), results(&wide_result));

    // Insert and delete rows inside the source.
    doc.edit(free.version(), |tx| {
        resize(tx, data, Axis::Rows, 100, 5, Resize::Insert)
    })?;
    let inserted = run(&mut calc, &doc, Command::Edit).snapshot;
    assert_eq!(
        inserted.confirmed_result(at(out, 0, 4)),
        free.confirmed_result(at(out, 0, 4))
    );
    let inserted = agree(&doc, &inserted)?;
    doc.edit(inserted.version(), |tx| {
        resize(tx, data, Axis::Rows, 100, 5, Resize::Delete)
    })?;
    let deleted = run(&mut calc, &doc, Command::Edit).snapshot;
    assert_eq!(results(&deleted), results(&free));
    agree(&doc, &deleted).map(drop)
}

#[test]
fn a29_input_and_cancellation_during_a_round_never_publish_its_results() -> Result {
    let (doc, data, out) = book()?;
    let mut calc = Calculator::default();
    let base = run(&mut calc, &doc, Command::Edit).snapshot;
    let other = new_workbook()?;
    let foreign = other.snapshot()?;

    // A cancelled round leaves the previous results marked as waiting.
    let edited = doc.edit(base.version(), |tx| {
        set_value(tx, at(data, 1, 1), CellValue::Number(1000.))
    })?;
    let cancel = AtomicBool::new(false);
    cancel.store(true, Ordering::Release);
    let stopped = calc.calculate_until(&doc, edited.version(), Command::Edit, CONTEXT, &cancel);
    assert_eq!(stopped.err(), Some(Error::Cancelled));
    let waiting = doc.snapshot()?;
    assert_eq!(waiting.version(), edited.version());
    assert_eq!(waiting.confirmed_result(at(out, 0, 4)), None);

    // A round that starts before an input cannot publish after it.
    let ticket = doc.begin_calculation(edited.version())?;
    let typed = doc.edit(edited.version(), |tx| {
        set_value(tx, at(data, 2, 1), CellValue::Number(2000.))
    })?;
    assert!(matches!(
        doc.publish_calculation(ticket, [(at(out, 0, 4), Value::Number(-1.))]),
        Err(ModelError::StaleRevision { .. })
    ));
    assert_eq!(doc.snapshot()?.version(), typed.version());

    // The other workbook takes its turn with the same calculator and changes nothing here.
    calc.calculate(&other, foreign.version(), Command::Edit, CONTEXT)
        .unwrap();
    assert_eq!(doc.snapshot()?.version(), typed.version());
    let done = run(&mut calc, &doc, Command::Edit).snapshot;
    let expected: f64 = amounts(&done, data, 90.).iter().sum();
    assert_eq!(
        done.confirmed_result(at(out, 0, 4)),
        Some(&Value::Number(expected))
    );
    agree(&doc, &done)?;
    let undone = doc.undo(doc.snapshot()?.version())?;
    let undone = doc.undo(undone.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    let back = run(&mut calc, &doc, Command::Edit).snapshot;
    assert_eq!(results(&back), results(&base));
    Ok(())
}

#[test]
fn a29_a_pivot_report_stays_old_until_it_is_refreshed() -> Result {
    let (doc, data, _) = book()?;
    let mut calc = Calculator::default();
    let base = run(&mut calc, &doc, Command::Edit).snapshot;
    let anchor = at(data, 0, 4);
    let source = CellRange {
        table: data,
        first_row: 0,
        first_column: 0,
        row_count: ROWS + 1,
        column_count: 2,
    };
    let mut layout = PivotLayout::new("P", source, anchor);
    layout.rows = vec![PivotField::new(0)];
    layout.values = vec![PivotMeasure {
        field: 1,
        function: PivotFunction::Sum,
        caption: "Total".into(),
    }];
    let made = pivot::create(&doc, &base, layout).unwrap();
    assert_eq!(pivot::status(&made, anchor).unwrap(), Status::Current);
    let shown = |snapshot: &Snapshot| -> f64 {
        let sheet = table(snapshot.model(), data).unwrap();
        (0..60)
            .find_map(|row| match (sheet.value(row, 4), sheet.value(row, 5)) {
                (CellValue::Text(key), CellValue::Number(n)) if key == "K5" => Some(n),
                _ => None,
            })
            .unwrap()
    };
    let sum = |snapshot: &Snapshot| -> f64 {
        let sheet = table(snapshot.model(), data).unwrap();
        (1..=ROWS)
            .filter_map(|row| match (sheet.value(row, 0), sheet.value(row, 1)) {
                (CellValue::Text(key), CellValue::Number(n)) if key == "K5" => Some(n),
                _ => None,
            })
            .sum()
    };
    assert_eq!(shown(&made), sum(&made));
    doc.edit(made.version(), |tx| {
        set_value(tx, at(data, 5, 1), CellValue::Number(500.))
    })?;
    let changed = run(&mut calc, &doc, Command::Full).snapshot;
    assert_ne!(pivot::status(&changed, anchor).unwrap(), Status::Current);
    assert_eq!(shown(&changed), shown(&made));
    let fresh = pivot::refresh(&doc, &changed, anchor).unwrap();
    assert_eq!(pivot::status(&fresh, anchor).unwrap(), Status::Current);
    assert_eq!(shown(&fresh), sum(&fresh));
    assert_ne!(shown(&fresh), shown(&made));
    Ok(())
}
