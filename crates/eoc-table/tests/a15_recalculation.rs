//! Acceptance flow A15: protected merges, moved sparklines, missing links, unknown functions and scripts.

use eoc_model::{
    CalculatedValue as Value, CalculationMode, CalculationState as State, CellAddress as Address,
    CellRange, CellValue, Document, ModelError, ObjectId, SheetAnnotations, Snapshot, Sparkline,
};
use eoc_table::calculation::{Calculator, Command, Failure, Report};
use eoc_table::edit::{configure, merge, set_annotations, set_value, split};
use eoc_table::eval::Context;
use eoc_table::grid::{GridView, Selection};
use eoc_table::remap::move_range;
use eoc_table::script::{Batch, Error, capture};
use eoc_table::workbook::{new_workbook, protect_sheet, table};
use eoc_text::{Fonts, TextStyle};

type Result<T = ()> = std::result::Result<T, ModelError>;

const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 11,
    cell_limit: 65_536,
};

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn area(table: ObjectId, row: u32, column: u32, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table,
        first_row: row,
        first_column: column,
        row_count: rows,
        column_count: columns,
    }
}

fn formula(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    let version = doc.snapshot().unwrap().version();
    calc.calculate(doc, version, command, CONTEXT).unwrap()
}

#[test]
fn a15_a_protected_merge_refuses_edits_and_undo_restores_a_moved_sparkline_source() -> Result {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let source = area(id, 0, 0, 3, 1);
    let line = Sparkline {
        origin: None,
        anchor: at(id, 0, 4),
        source,
        absolute: [false; 4],
        look: None,
    };
    let base = doc.edit(blank.version(), |tx| {
        for row in 0..3 {
            set_value(tx, at(id, row, 0), CellValue::Number(f64::from(row) + 1.))?;
        }
        set_value(tx, at(id, 5, 0), CellValue::Text("A".into()))?;
        merge(tx, area(id, 5, 0, 2, 2))?;
        set_annotations(
            tx,
            id,
            SheetAnnotations {
                rules: Vec::new(),
                sparklines: vec![line.clone()],
            },
        )
    })?;

    // Moving the data takes the sparkline source along, moving the sparkline keeps it.
    let moved = doc.edit(base.version(), |tx| move_range(tx, source, at(id, 10, 2)))?;
    let lines = |snapshot: &Snapshot| {
        table(snapshot.model(), id)
            .unwrap()
            .annotations()
            .sparklines
            .clone()
    };
    assert_eq!(lines(&moved)[0].source, area(id, 10, 2, 3, 1));
    assert_eq!(lines(&moved)[0].anchor, line.anchor);
    let shifted = doc.edit(moved.version(), |tx| {
        move_range(tx, area(id, 0, 4, 1, 1), at(id, 3, 6))
    })?;
    assert_eq!(lines(&shifted)[0].anchor, at(id, 3, 6));
    assert_eq!(lines(&shifted)[0].source, area(id, 10, 2, 3, 1));
    let back = doc.undo(shifted.version())?;
    let back = doc.undo(back.version())?;
    assert_eq!(back.content_id(), base.content_id());
    assert_eq!(lines(&back), [line]);

    // Only part of the merge is unlocked, so neither its value nor its shape may change.
    let locked = doc.edit(back.version(), |tx| {
        configure(tx, id, |grid| grid.set_locked(5..6, 0..1, false))?;
        protect_sheet(tx, id, true)
    })?;
    let refused = [
        doc.edit(locked.version(), |tx| {
            set_value(tx, at(id, 5, 0), CellValue::Number(1.))
        }),
        doc.edit(locked.version(), |tx| split(tx, at(id, 5, 0))),
        doc.edit(locked.version(), |tx| {
            move_range(tx, area(id, 5, 0, 2, 2), at(id, 20, 0))
        }),
    ];
    for result in refused {
        assert!(result.is_err());
        let current = doc.snapshot()?;
        assert_eq!(current.version(), locked.version());
        assert_eq!(current.content_id(), locked.content_id());
    }
    Ok(())
}

#[test]
fn a15_missing_links_and_unknown_functions_expire_their_users_and_match_a_full_calculation()
-> Result {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let cell = |column| at(id, 0, column);
    doc.edit(blank.version(), |tx| {
        tx.set_workbook_link("1", "Rates.xlsx")?;
        for (column, value) in [
            CellValue::Number(2.),
            formula("='[1]Sheet1'!A1*A1"),
            formula("=B1+1"),
            formula("=X_UNKNOWN(A1)"),
            formula("=D1&\"!\""),
            formula("=A1*10"),
            formula("=IF(A1>2,F1,C1)"),
        ]
        .into_iter()
        .enumerate()
        {
            set_value(tx, cell(column as u32), value)?;
        }
        Ok(())
    })?;
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Edit);
    assert_eq!(first.failures[&cell(2)], Failure::Dependency(cell(1)));
    assert_eq!(
        first.failures[&cell(3)],
        Failure::Unsupported("X_UNKNOWN".into())
    );
    assert_eq!(first.failures[&cell(4)], Failure::Dependency(cell(3)));
    assert_eq!(first.failures[&cell(6)], Failure::Dependency(cell(2)));
    for column in [1, 2, 3, 4, 6] {
        assert_eq!(first.snapshot.confirmed_result(cell(column)), None);
        assert_ne!(
            first.snapshot.calculation_state(cell(column)),
            State::Calculated
        );
    }
    assert_eq!(
        first.snapshot.confirmed_result(cell(5)),
        Some(&Value::Number(20.))
    );

    doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, cell(0), CellValue::Number(3.))
    })?;
    let read = |report: &Report| -> Vec<(State, Option<Value>, Option<Failure>)> {
        (0..7)
            .map(|column| {
                let at = cell(column);
                (
                    report.snapshot.calculation_state(at),
                    report.snapshot.confirmed_result(at).cloned(),
                    report.failures.get(&at).cloned(),
                )
            })
            .collect()
    };
    let incremental = read(&run(&mut calc, &doc, Command::Edit));
    assert_eq!(incremental[5].1, Some(Value::Number(30.)));
    assert_eq!(incremental[6].1, Some(Value::Number(30.)));
    assert_eq!(read(&run(&mut calc, &doc, Command::Full)), incremental);
    assert_eq!(
        read(&run(&mut Calculator::default(), &doc, Command::Rebuild)),
        incremental
    );
    Ok(())
}

#[test]
fn a15_a_manual_recalculation_during_a_script_refuses_its_late_result() -> Result {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let mut settings = blank.model().calculation_settings();
    settings.mode = CalculationMode::Manual;
    doc.edit(blank.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        set_value(tx, at(id, 0, 0), CellValue::Number(2.))?;
        set_value(tx, at(id, 0, 1), formula("=A1*2"))
    })?;
    let mut calc = Calculator::default();
    let ready = run(&mut calc, &doc, Command::Recalculate).snapshot;
    let mut view = GridView::new(400, 200, 1., 1.).unwrap();
    view.selection = Some(Selection::new(table(ready.model(), id)?, (0, 0), (0, 2)).unwrap());
    let captured = capture(&ready, id, &view).unwrap();
    assert_eq!(captured.cells()[1].value, Value::Number(4.));

    // The user recalculates by hand while the script is still running.
    let again = run(&mut calc, &doc, Command::Full).snapshot;
    assert_eq!(again.version().revision, ready.version().revision);
    assert_ne!(again.version().calculation, ready.version().calculation);
    let batch = Batch {
        writes: vec![(2, Value::Number(7.))],
        header_bold: Some(true),
        autofit: false,
    };
    let result = captured.apply(
        &doc,
        id,
        &view,
        &batch,
        &mut Fonts::default(),
        &TextStyle::default(),
    );
    assert!(
        matches!(
            result,
            Err(Error::Model(ModelError::StaleCalculation { .. }))
        ),
        "{:?}",
        result.err()
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), again.version());
    assert_eq!(table(current.model(), id)?.value(0, 2), CellValue::Blank);
    assert_eq!(
        current.confirmed_result(at(id, 0, 1)),
        Some(&Value::Number(4.))
    );

    // A fresh capture of the new round is accepted as one step.
    let fresh = capture(&current, id, &view).unwrap();
    let written = fresh
        .apply(
            &doc,
            id,
            &view,
            &batch,
            &mut Fonts::default(),
            &TextStyle::default(),
        )
        .unwrap();
    assert_eq!(
        table(written.model(), id)?.value(0, 2),
        CellValue::Number(7.)
    );
    assert_eq!(
        doc.undo(written.version())?.content_id(),
        current.content_id()
    );
    Ok(())
}

#[test]
fn a15_locked_formulas_follow_their_unlocked_inputs_but_take_no_typing() -> Result {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    doc.edit(blank.version(), |tx| {
        set_value(tx, at(id, 0, 0), CellValue::Number(2.))?;
        set_value(tx, at(id, 0, 1), formula("=A1*2"))?;
        set_value(tx, at(id, 0, 2), formula("=SEQUENCE(A1)"))?;
        configure(tx, id, |grid| grid.set_locked(0..1, 0..1, false))?;
        protect_sheet(tx, id, true)
    })?;
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Edit).snapshot;
    assert_eq!(
        first.confirmed_result(at(id, 0, 1)),
        Some(&Value::Number(4.))
    );
    let typed = doc.edit(first.version(), |tx| {
        set_value(tx, at(id, 0, 0), CellValue::Number(3.))
    })?;
    assert_eq!(typed.confirmed_result(at(id, 0, 1)), None);
    let next = run(&mut calc, &doc, Command::Edit).snapshot;
    assert_eq!(
        next.confirmed_result(at(id, 0, 1)),
        Some(&Value::Number(6.))
    );
    assert_eq!(
        next.confirmed_result(at(id, 2, 2)),
        Some(&Value::Number(3.))
    );
    let refused = doc.edit(next.version(), |tx| {
        set_value(tx, at(id, 0, 1), CellValue::Number(9.))
    });
    assert!(matches!(refused.err(), Some(ModelError::Restricted { .. })));
    assert_eq!(doc.snapshot()?.version(), next.version());
    Ok(())
}
