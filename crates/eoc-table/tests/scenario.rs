use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellAddress as Address, CellRange, CellValue, Document, FormulaKind,
    FormulaRegion, Model, Object, ObjectId, Snapshot, Table, Worksheet,
};
use eoc_table::calculation::{
    Calculator, Command, DataTable, Error, Failure, Mode, Report, stale_caches,
};
use eoc_table::edit::{Axis, Resize, resize, set_value};
use eoc_table::eval::Context;
use eoc_table::remap::move_range;
use eoc_table::workbook::{add_sheet, new_workbook, table};

const CONTEXT: Context = Context {
    now: 45888.75,
    seed: 7,
    cell_limit: 16_384,
};

fn cell(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn area(top: Address, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table: top.table,
        first_row: top.row,
        first_column: top.column,
        row_count: rows,
        column_count: columns,
    }
}

fn formula(s: &str) -> CellValue {
    CellValue::Formula(s.into())
}

fn sheet(doc: &Document) -> ObjectId {
    doc.snapshot().unwrap().model().order()[0]
}

fn set(doc: &Document, entries: impl IntoIterator<Item = (u32, u32, CellValue)>) -> Snapshot {
    let id = sheet(doc);
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        for (r, c, value) in entries {
            set_value(tx, cell(id, r, c), value)?;
        }
        Ok(())
    })
    .unwrap()
}

fn run(calc: &mut Calculator, doc: &Document, command: Command, now: f64) -> Report {
    let context = Context { now, ..CONTEXT };
    let report = calc
        .calculate(doc, doc.snapshot().unwrap().version(), command, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    report
}

fn number(snapshot: &Snapshot, at: Address, n: f64) {
    assert_eq!(
        snapshot.confirmed_result(at),
        Some(&Value::Number(n)),
        "{at:?}"
    );
}

fn two_variables() -> (Document, DataTable) {
    let doc = new_workbook().unwrap();
    let id = sheet(&doc);
    set(
        &doc,
        [
            (0, 0, CellValue::Number(2.)),
            (1, 0, CellValue::Number(3.)),
            (0, 1, formula("=A1*2")),
            (1, 1, formula("=B1+A2")),
            (1, 3, formula("=B2*10")),
            (1, 4, CellValue::Number(4.)),
            (1, 5, CellValue::Number(5.)),
            (2, 3, CellValue::Number(7.)),
            (3, 3, CellValue::Number(11.)),
            (2, 4, formula("=TABLE($A$1,$A$2)")),
            (0, 6, formula("=NOW()")),
            (0, 7, formula("=E3+F4")),
            (1, 7, formula("=1+1")),
        ],
    );
    let spec = DataTable {
        results: area(cell(id, 2, 4), 2, 2),
        row_input: Some(cell(id, 0, 0)),
        column_input: Some(cell(id, 1, 0)),
    };
    (doc, spec)
}

#[test]
fn automatic_exclusion_keeps_the_table_and_its_users_pending_until_manual_recalculation() {
    let (doc, spec) = two_variables();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let anchor = at(2, 4);
    let base = doc.snapshot().unwrap();
    let mut calc = Calculator::default();
    calc.register_table(&base, spec).unwrap();
    calc.mode_override = Some(Mode::AutomaticExceptTables);
    let excluded = run(&mut calc, &doc, Command::Edit, 1.);
    assert!(!excluded.evaluated.contains(&anchor));
    for pending in [anchor, at(0, 7)] {
        assert!(calc.pending().contains(&pending));
        assert!(excluded.snapshot.confirmed_result(pending).is_none());
    }
    number(&excluded.snapshot, at(0, 6), 1.);
    number(&excluded.snapshot, at(1, 3), 70.);
    let recalc = run(&mut calc, &doc, Command::Recalculate, 2.);
    assert!(recalc.evaluated.contains(&anchor));
    assert_eq!(recalc.snapshot.spill(anchor), Some(spec.results));
    for (r, c, n) in [
        (2, 4, 150.),
        (2, 5, 170.),
        (3, 4, 190.),
        (3, 5, 210.),
        (0, 7, 360.),
        (0, 6, 2.),
    ] {
        number(&recalc.snapshot, at(r, c), n);
    }
    for input in [
        at(0, 0),
        at(1, 0),
        at(0, 1),
        at(1, 1),
        at(1, 3),
        at(1, 4),
        at(3, 3),
    ] {
        assert!(calc.dependents(input).contains(&anchor), "{input:?}");
    }
    assert_eq!(
        table(base.model(), id).unwrap(),
        table(recalc.snapshot.model(), id).unwrap()
    );
    assert_eq!(recalc.snapshot.version().revision, base.version().revision);
    assert!(base.result(anchor).is_none());
    let updated = set(&doc, [(1, 4, CellValue::Number(8.))]);
    let skipped = run(&mut calc, &doc, Command::Edit, 3.);
    assert!(!skipped.evaluated.contains(&anchor));
    assert!(calc.pending().contains(&anchor));
    number(&skipped.snapshot, at(0, 6), 3.);
    let full = run(&mut calc, &doc, Command::Full, 4.);
    for (r, c, n) in [
        (2, 4, 230.),
        (3, 4, 270.),
        (3, 5, 210.),
        (0, 7, 440.),
        (0, 6, 4.),
        (0, 1, 4.),
        (1, 1, 7.),
    ] {
        number(&full.snapshot, at(r, c), n);
    }
    assert_eq!(
        table(updated.model(), id).unwrap(),
        table(full.snapshot.model(), id).unwrap()
    );
    number(&recalc.snapshot, anchor, 150.);
    let restored = doc.undo(full.snapshot.version()).unwrap();
    assert_eq!(
        table(restored.model(), id).unwrap().value(1, 4),
        CellValue::Number(4.)
    );
    calc.mode_override = Some(Mode::Automatic);
    let rebuilt = run(&mut calc, &doc, Command::Rebuild, 5.);
    assert!(rebuilt.rebuilt);
    number(&rebuilt.snapshot, anchor, 150.);
    let repeat = run(&mut calc, &doc, Command::Edit, 6.);
    assert!(repeat.evaluated.contains(&anchor));
    number(&repeat.snapshot, at(0, 6), 6.);
}

#[test]
fn a_column_substitutes_a_sparse_blank_across_multiple_formulas_and_keeps_typed_errors() {
    let doc = new_workbook().unwrap();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let base = set(
        &doc,
        [
            (1, 0, CellValue::Number(2.)),
            (0, 1, formula("=SUM(A1:A2)")),
            (0, 2, formula("=B1")),
            (0, 3, formula(r#"=IF(A1=0,"001",10/A1)"#)),
            (0, 4, formula("=10/A1")),
            (1, 1, CellValue::Number(1.)),
            (2, 1, CellValue::Number(0.)),
            (3, 1, formula("=1+1")),
            (1, 2, formula("=TABLE(,A1)")),
        ],
    );
    let mut calc = Calculator::default();
    calc.register_table(
        &base,
        DataTable {
            results: area(at(1, 2), 3, 3),
            row_input: None,
            column_input: Some(at(0, 0)),
        },
    )
    .unwrap();
    let report = run(&mut calc, &doc, Command::Full, 1.);
    let s = &report.snapshot;
    for (r, c, n) in [
        (1, 2, 3.),
        (2, 2, 2.),
        (3, 2, 4.),
        (1, 3, 10.),
        (3, 3, 5.),
        (1, 4, 10.),
        (3, 4, 5.),
        (0, 1, 2.),
    ] {
        number(s, at(r, c), n);
    }
    assert_eq!(
        s.confirmed_result(at(2, 3)),
        Some(&Value::Text("001".into()))
    );
    assert_eq!(
        s.confirmed_result(at(2, 4)),
        Some(&Value::Error("#DIV/0!".into()))
    );
    assert!(table(s.model(), id).unwrap().cell(0, 0).is_none());
    assert!(s.result(at(0, 0)).is_none());
    set(&doc, [(0, 0, CellValue::Number(4.))]);
    let changed = run(&mut calc, &doc, Command::Edit, 2.);
    number(&changed.snapshot, at(0, 1), 6.);
    number(&changed.snapshot, at(1, 2), 3.);
    number(&changed.snapshot, at(3, 2), 4.);
    assert_eq!(
        table(changed.snapshot.model(), id).unwrap().value(0, 0),
        CellValue::Number(4.)
    );
}

#[test]
fn manual_row_trials_follow_dynamic_references_and_range_does_not_refresh_unrelated_volatile_cells()
{
    let doc = new_workbook().unwrap();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let start = set(
        &doc,
        [
            (0, 0, CellValue::Number(9.)),
            (1, 0, CellValue::Number(3.)),
            (2, 0, CellValue::Number(4.)),
            (1, 2, CellValue::Number(2.)),
            (1, 3, CellValue::Number(5.)),
            (1, 4, CellValue::Number(7.)),
            (2, 1, formula("=A1*A1")),
            (3, 1, formula(r#"=IF(A1=2,INDIRECT("A2"),A3)"#)),
            (2, 2, formula("=TABLE(A1,)")),
            (0, 6, formula("=NOW()")),
            (0, 7, formula("=3+4")),
        ],
    );
    let anchor = at(2, 2);
    let spec = DataTable {
        results: area(anchor, 2, 3),
        row_input: Some(at(0, 0)),
        column_input: None,
    };
    let mut calc = Calculator::default();
    calc.register_table(&start, spec).unwrap();
    calc.mode_override = Some(Mode::Manual);
    let edit = run(&mut calc, &doc, Command::Edit, 1.);
    assert!(edit.evaluated.is_empty());
    let full = run(&mut calc, &doc, Command::Full, 2.);
    for (r, c, n) in [
        (2, 2, 4.),
        (2, 3, 25.),
        (2, 4, 49.),
        (3, 2, 3.),
        (3, 3, 4.),
        (3, 4, 4.),
        (2, 1, 81.),
        (3, 1, 4.),
        (0, 6, 2.),
    ] {
        number(&full.snapshot, at(r, c), n);
    }
    assert!(calc.dependents(at(1, 0)).contains(&anchor));
    assert!(calc.dependents(at(2, 0)).contains(&anchor));
    let ordinary = run(&mut calc, &doc, Command::Range(area(at(0, 7), 1, 1)), 3.);
    assert_eq!(
        ordinary.evaluated.into_iter().collect::<Vec<_>>(),
        [at(0, 7)]
    );
    number(&ordinary.snapshot, at(0, 6), 2.);
    number(&ordinary.snapshot, anchor, 4.);
    set(&doc, [(1, 0, CellValue::Number(11.))]);
    let selected = run(&mut calc, &doc, Command::Range(spec.results), 4.);
    assert!(selected.evaluated.contains(&anchor));
    assert!(!selected.evaluated.contains(&at(0, 6)));
    number(&selected.snapshot, at(3, 2), 11.);
    number(&selected.snapshot, at(3, 3), 4.);
    let fresh = run(&mut calc, &doc, Command::Full, 5.);
    number(&fresh.snapshot, at(0, 6), 5.);
    number(&fresh.snapshot, at(2, 1), 81.);
}

#[test]
fn invalid_geometry_mismatched_inputs_and_limited_rounds_publish_no_trial_inputs() {
    let (doc, spec) = two_variables();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let start = doc.snapshot().unwrap();
    let mut calc = Calculator::default();
    for invalid in [
        DataTable {
            results: area(at(0, 0), 1, 1),
            ..spec
        },
        DataTable {
            results: area(at(2, 4), u32::MAX, 2),
            ..spec
        },
        DataTable {
            row_input: None,
            column_input: None,
            ..spec
        },
        DataTable {
            row_input: spec.column_input,
            ..spec
        },
        DataTable {
            column_input: Some(at(2, 3)),
            ..spec
        },
        DataTable {
            row_input: Some(at(0, 2)),
            ..spec
        },
        DataTable {
            row_input: spec.column_input,
            column_input: spec.row_input,
            ..spec
        },
        DataTable {
            results: area(at(3, 4), 1, 1),
            ..spec
        },
    ] {
        assert_eq!(
            calc.register_table(&start, invalid),
            Err(Error::InvalidSettings)
        );
    }
    calc.register_table(&start, spec).unwrap();
    assert!(matches!(
        calc.calculate_until(
            &doc,
            start.version(),
            Command::Full,
            CONTEXT,
            &AtomicBool::new(true)
        ),
        Err(Error::Cancelled)
    ));
    assert_eq!(doc.snapshot().unwrap().version(), start.version());
    let anchor = at(2, 4);
    let limited = calc
        .calculate(
            &doc,
            start.version(),
            Command::Full,
            Context {
                cell_limit: 3,
                ..CONTEXT
            },
        )
        .unwrap();
    assert_eq!(limited.failures.get(&anchor), Some(&Failure::Limit));
    assert_eq!(limited.snapshot.spill(anchor), None);
    assert!(limited.snapshot.result(at(3, 5)).is_none());
    assert_eq!(
        table(start.model(), id).unwrap(),
        table(limited.snapshot.model(), id).unwrap()
    );
    let current = run(&mut calc, &doc, Command::Full, 1.);
    number(&current.snapshot, anchor, 150.);
    let (other, other_spec) = two_variables();
    let other_anchor = cell(other_spec.results.table, 2, 4);
    let foreign = calc
        .calculate(
            &other,
            other.snapshot().unwrap().version(),
            Command::Full,
            CONTEXT,
        )
        .unwrap();
    assert!(matches!(
        foreign.failures.get(&other_anchor),
        Some(Failure::Unsupported(_))
    ));
    assert_eq!(foreign.snapshot.spill(other_anchor), None);
}

#[test]
fn requesting_only_the_bottom_right_value_refreshes_the_table_without_refreshing_its_users() {
    let (doc, spec) = two_variables();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let start = set(
        &doc,
        [(0, 8, formula("=F4")), (0, 9, formula("=SUM(F3:F4)"))],
    );
    let anchor = at(2, 4);
    let mut calc = Calculator::default();
    calc.register_table(&start, spec).unwrap();
    calc.mode_override = Some(Mode::AutomaticExceptTables);
    let skipped = run(&mut calc, &doc, Command::Edit, 1.);
    for pending in [anchor, at(0, 8), at(0, 9)] {
        assert!(calc.pending().contains(&pending));
        assert!(skipped.snapshot.result(pending).is_none());
    }
    let selected = run(&mut calc, &doc, Command::Range(area(at(3, 5), 1, 1)), 2.);
    assert_eq!(selected.evaluated.into_iter().collect::<Vec<_>>(), [anchor]);
    number(&selected.snapshot, at(3, 5), 210.);
    number(&selected.snapshot, at(0, 6), 1.);
    assert!(calc.pending().contains(&at(0, 8)));
    assert!(calc.pending().contains(&at(0, 9)));
    let users = run(&mut calc, &doc, Command::Range(area(at(0, 8), 1, 2)), 3.);
    number(&users.snapshot, at(0, 8), 210.);
    number(&users.snapshot, at(0, 9), 380.);
    assert!(!users.evaluated.contains(&anchor));
    number(&users.snapshot, at(0, 6), 1.);
}

#[test]
fn an_occupied_output_does_not_overwrite_the_blocker_and_clearing_it_allows_a_retry() {
    let (doc, spec) = two_variables();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let start = set(&doc, [(3, 5, CellValue::Number(9.))]);
    let mut calc = Calculator::default();
    calc.register_table(&start, spec).unwrap();
    let blocked = run(&mut calc, &doc, Command::Full, 1.);
    let anchor = at(2, 4);
    assert_eq!(blocked.snapshot.spill(anchor), None);
    assert_eq!(
        blocked.snapshot.result(anchor),
        Some(&Value::Error("#SPILL!".into()))
    );
    assert!(blocked.snapshot.result(at(3, 5)).is_none());
    assert_eq!(
        table(blocked.snapshot.model(), id).unwrap().value(3, 5),
        CellValue::Number(9.)
    );
    set(&doc, [(3, 5, CellValue::Blank)]);
    let retry = run(&mut calc, &doc, Command::Edit, 2.);
    assert_eq!(retry.snapshot.spill(anchor), Some(spec.results));
    number(&retry.snapshot, at(3, 5), 210.);
    number(&retry.snapshot, at(0, 7), 360.);
}

#[test]
fn a_later_non_scalar_trial_discards_prior_results_and_an_edited_template_can_be_retried() {
    let doc = new_workbook().unwrap();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let start = set(
        &doc,
        [
            (0, 0, CellValue::Number(4.)),
            (0, 2, formula("=IF(A1=2,SEQUENCE(2),A1)")),
            (1, 1, CellValue::Number(1.)),
            (2, 1, CellValue::Number(2.)),
            (1, 2, formula("=TABLE(,A1)")),
        ],
    );
    let anchor = at(1, 2);
    let spec = DataTable {
        results: area(anchor, 2, 1),
        row_input: None,
        column_input: Some(at(0, 0)),
    };
    let mut calc = Calculator::default();
    calc.register_table(&start, spec).unwrap();
    let report = calc
        .calculate(&doc, start.version(), Command::Full, CONTEXT)
        .unwrap();
    assert_eq!(
        report.failures.get(&anchor),
        Some(&Failure::Unsupported("TABLE".into()))
    );
    assert_eq!(report.snapshot.spill(anchor), None);
    assert!(report.snapshot.result(anchor).is_none());
    assert!(report.snapshot.result(at(2, 2)).is_none());
    number(&report.snapshot, at(0, 2), 4.);
    assert_eq!(
        table(report.snapshot.model(), id).unwrap().value(0, 0),
        CellValue::Number(4.)
    );
    set(&doc, [(0, 2, formula("=A1+1"))]);
    let fixed = run(&mut calc, &doc, Command::Edit, 2.);
    number(&fixed.snapshot, at(0, 2), 5.);
    number(&fixed.snapshot, anchor, 2.);
    number(&fixed.snapshot, at(2, 2), 3.);
}

#[test]
fn row_and_column_tables_use_the_saved_mode_and_rebuild_from_the_sheet() {
    let doc = new_workbook().unwrap();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let base = set(
        &doc,
        [
            (0, 0, CellValue::Number(2.)),
            (1, 0, CellValue::Number(3.)),
            (1, 2, CellValue::Number(4.)),
            (1, 3, CellValue::Number(5.)),
            (2, 1, formula("=A1*2")),
            (3, 1, formula("=A1+1")),
            (5, 2, formula("=A2*3")),
            (5, 3, formula("=A2-1")),
            (6, 1, CellValue::Number(7.)),
            (7, 1, CellValue::Number(11.)),
            (0, 7, formula("=D4+D8")),
        ],
    );
    let row = DataTable {
        results: area(at(2, 2), 2, 2),
        row_input: Some(at(0, 0)),
        column_input: None,
    };
    let column = DataTable {
        results: area(at(6, 2), 2, 2),
        row_input: None,
        column_input: Some(at(1, 0)),
    };
    let inserted = doc
        .edit(base.version(), |tx| {
            let mut settings = tx.model().calculation_settings();
            settings.mode = Mode::Manual;
            tx.set_calculation_settings(settings)?;
            row.insert(tx)?;
            column.insert(tx)
        })
        .unwrap();
    let t = table(inserted.model(), id).unwrap();
    assert_eq!(t.formula(2, 2), Some("=TABLE($A$1,)"));
    assert_eq!(t.formula(6, 2), Some("=TABLE(,$A$2)"));
    assert_eq!(t.formula_regions().len(), 2);
    assert!(
        table(base.model(), id)
            .unwrap()
            .formula_regions()
            .is_empty()
    );
    for spec in [row, column] {
        assert_eq!(
            DataTable::from_sheet(inserted.model(), spec.results),
            Ok(spec)
        );
        let r = spec.results.first_row + 1;
        assert_eq!(t.formula_kind(r, 3), Some(&FormulaKind::DataTable));
        assert_eq!(t.value(r, 3), CellValue::Blank);
    }
    let mut calc = Calculator::default();
    let manual = run(&mut calc, &doc, Command::Edit, 1.);
    assert!(manual.evaluated.is_empty());
    assert!(calc.pending().contains(&at(2, 2)));
    let selected = run(&mut calc, &doc, Command::Range(area(at(7, 3), 1, 1)), 2.);
    assert_eq!(
        selected.evaluated.into_iter().collect::<Vec<_>>(),
        [at(6, 2)]
    );
    number(&selected.snapshot, at(7, 3), 10.);
    assert!(selected.snapshot.result(at(3, 3)).is_none());
    let full = run(&mut calc, &doc, Command::Recalculate, 3.);
    for (r, c, n) in [
        (2, 2, 8.),
        (2, 3, 10.),
        (3, 2, 5.),
        (3, 3, 6.),
        (6, 2, 21.),
        (6, 3, 6.),
        (7, 2, 33.),
        (7, 3, 10.),
        (0, 7, 16.),
    ] {
        number(&full.snapshot, at(r, c), n);
    }
    set(&doc, [(1, 3, CellValue::Number(9.))]);
    assert!(run(&mut calc, &doc, Command::Edit, 4.).evaluated.is_empty());
    let rebuilt = run(&mut Calculator::default(), &doc, Command::Rebuild, 5.);
    number(&rebuilt.snapshot, at(3, 3), 10.);
    number(&rebuilt.snapshot, at(0, 7), 20.);
    number(&full.snapshot, at(3, 3), 6.);
}

#[test]
fn a_saved_two_variable_table_supersedes_a_temporary_registration_and_follows_history() {
    let (doc, spec) = two_variables();
    let id = sheet(&doc);
    let at = |r, c| cell(id, r, c);
    let mut calc = Calculator::default();
    let base = doc.snapshot().unwrap();
    calc.register_table(&base, spec).unwrap();
    let installed = doc
        .edit(base.version(), |tx| {
            let mut settings = tx.model().calculation_settings();
            settings.mode = Mode::AutomaticExceptTables;
            tx.set_calculation_settings(settings)?;
            spec.insert(tx)
        })
        .unwrap();
    assert_eq!(
        DataTable::from_sheet(installed.model(), spec.results),
        Ok(spec)
    );
    let deferred = run(&mut calc, &doc, Command::Edit, 1.);
    assert!(deferred.snapshot.confirmed_result(at(3, 5)).is_none());
    assert!(calc.pending().contains(&at(2, 4)));
    assert!(calc.pending().contains(&at(0, 7)));
    number(&deferred.snapshot, at(1, 3), 70.);
    let full = run(&mut calc, &doc, Command::Recalculate, 2.);
    number(&full.snapshot, at(3, 5), 210.);
    number(&full.snapshot, at(0, 7), 360.);
    let shortened = DataTable {
        results: area(at(2, 4), 1, 2),
        ..spec
    };
    assert_eq!(
        calc.register_table(&full.snapshot, shortened),
        Err(Error::InvalidSettings)
    );
    calc.register_table(&full.snapshot, spec).unwrap();
    assert!(
        doc.edit(full.snapshot.version(), |tx| shortened.remove(tx))
            .is_err()
    );
    assert_eq!(doc.snapshot().unwrap().version(), full.snapshot.version());
    let removed = doc
        .edit(full.snapshot.version(), |tx| spec.remove(tx))
        .unwrap();
    let t = table(removed.model(), id).unwrap();
    assert!(t.formula_regions().is_empty());
    assert_eq!(t.value(2, 4), CellValue::Blank);
    assert_eq!(t.value(1, 3), formula("=B2*10"));
    assert_eq!(t.value(3, 3), CellValue::Number(11.));
    assert!(removed.result(at(3, 5)).is_none());
    let absent = run(&mut calc, &doc, Command::Full, 3.);
    number(&absent.snapshot, at(0, 7), 0.);
    assert!(!absent.evaluated.contains(&at(2, 4)));
    let restored = doc.undo(absent.snapshot.version()).unwrap();
    assert_eq!(
        DataTable::from_sheet(restored.model(), spec.results),
        Ok(spec)
    );
    let again = run(&mut calc, &doc, Command::Rebuild, 4.);
    number(&again.snapshot, at(3, 5), 210.);
    doc.redo(again.snapshot.version()).unwrap();
    set(&doc, [(2, 4, formula("=TABLE($A$1,$A$2)"))]);
    let unsupported = calc
        .calculate(
            &doc,
            doc.snapshot().unwrap().version(),
            Command::Full,
            CONTEXT,
        )
        .unwrap();
    assert!(matches!(
        unsupported.failures.get(&at(2, 4)),
        Some(Failure::Unsupported(_))
    ));
    assert!(unsupported.snapshot.result(at(3, 5)).is_none());
}

fn imported_group(kind: FormulaKind, source: &str) -> (Model, ObjectId) {
    let mut t = Table::new(32, 24).unwrap();
    for (r, c, value) in [
        (0, 0, CellValue::Number(2.)),
        (1, 2, CellValue::Number(4.)),
        (1, 3, CellValue::Number(5.)),
        (1, 4, CellValue::Number(6.)),
        (2, 1, formula("=A1*2")),
        (2, 2, formula(source)),
        (0, 7, formula("=D3")),
        (0, 8, formula("=SUM(D3:E3)")),
        (0, 9, formula("=I1+1")),
        (0, 10, formula("=1+1")),
    ] {
        t.set_value(r, c, value).unwrap();
    }
    t.set_formula_regions(vec![FormulaRegion {
        kind,
        rows: 2..3,
        columns: 2..5,
    }])
    .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(t)).unwrap();
    model
        .set_sheet(
            id,
            Worksheet {
                name: "Sheet1".into(),
                visibility: Default::default(),
                protection: Default::default(),
            },
        )
        .unwrap();
    (model, id)
}

#[test]
fn a_broken_input_fails_only_the_table_and_consumers_of_its_members() {
    for source in [
        "=TABLE(#REF!,)",
        "=TABLE(,)",
        "=TABLE(A1:A1,)",
        "=TABLE(A1,A1)",
        "=TABLE(Sheet2!A1,)",
        "=TABLE('[1]Sheet1'!A1,)",
        "=TABLE(B3,)",
        "=TABLE(A1+1,)",
        "=TABLE(A1)",
    ] {
        let (model, id) = imported_group(FormulaKind::DataTable, source);
        let at = |r, c| cell(id, r, c);
        assert_eq!(
            DataTable::from_sheet(&model, area(at(2, 2), 1, 3)),
            Err(Error::InvalidSettings),
            "{source}"
        );
        let doc = Document::new(model).unwrap();
        let report = Calculator::default()
            .calculate(
                &doc,
                doc.snapshot().unwrap().version(),
                Command::Full,
                CONTEXT,
            )
            .unwrap();
        assert_eq!(
            report.failures.get(&at(2, 2)),
            Some(&Failure::Unsupported("TABLE".into())),
            "{source}"
        );
        for i in 7..=9 {
            assert!(
                matches!(report.failures.get(&at(0, i)), Some(Failure::Dependency(_))),
                "{source}"
            );
            assert!(report.snapshot.confirmed_result(at(0, i)).is_none());
        }
        assert!(report.snapshot.spill(at(2, 2)).is_none());
        assert!(report.snapshot.result(at(2, 3)).is_none());
        number(&report.snapshot, at(0, 10), 2.);
    }
    let (model, id) = imported_group(FormulaKind::DataTable, "=table('Sheet1'!$A1,)");
    let spec = DataTable::from_sheet(&model, area(cell(id, 2, 2), 1, 3)).unwrap();
    assert_eq!(spec.row_input, Some(cell(id, 0, 0)));
    assert_eq!(spec.column_input, None);
}

#[test]
fn creation_is_atomic_for_occupied_anchors_members_and_invalid_inputs() {
    let (doc, spec) = two_variables();
    let id = sheet(&doc);
    let anchor = cell(id, 2, 4);
    for blocked in [anchor, cell(id, 3, 5)] {
        let base = set(
            &doc,
            [
                (2, 4, CellValue::Blank),
                (blocked.row, blocked.column, CellValue::Number(9.)),
            ],
        );
        assert!(doc.edit(base.version(), |tx| spec.insert(tx)).is_err());
        let current = doc.snapshot().unwrap();
        assert_eq!(current.version(), base.version());
        let t = table(current.model(), id).unwrap();
        assert!(t.formula_regions().is_empty());
        assert_eq!(t.value(blocked.row, blocked.column), CellValue::Number(9.));
    }
    let empty = set(&doc, [(3, 5, CellValue::Blank)]);
    for invalid in [
        DataTable {
            row_input: None,
            column_input: None,
            ..spec
        },
        DataTable {
            row_input: Some(cell(id, 1, 4)),
            ..spec
        },
        DataTable {
            row_input: Some(cell(id, u32::MAX, u32::MAX)),
            ..spec
        },
        DataTable {
            results: area(anchor, u32::MAX, 2),
            ..spec
        },
    ] {
        assert!(doc.edit(empty.version(), |tx| invalid.insert(tx)).is_err());
        assert_eq!(doc.snapshot().unwrap().version(), empty.version());
    }
    let ready = doc.edit(empty.version(), |tx| spec.insert(tx)).unwrap();
    let t = table(ready.model(), id).unwrap();
    assert_eq!(t.formula(2, 4), Some("=TABLE($A$1,$A$2)"));
    for at in [anchor, cell(id, 3, 5)] {
        assert!(
            doc.edit(ready.version(), |tx| set_value(tx, at, CellValue::Blank))
                .is_err()
        );
    }
    let report = run(&mut Calculator::default(), &doc, Command::Edit, 1.);
    number(&report.snapshot, cell(id, 3, 5), 210.);
}

#[test]
fn cached_dependents_follow_the_owner_even_when_the_referenced_member_has_no_cache() {
    for (kind, source) in [
        (FormulaKind::Array, "=SEQUENCE(1,3,A1)"),
        (FormulaKind::Dynamic, "=SEQUENCE(1,3,A1)"),
        (FormulaKind::DataTable, "=TABLE(A1,)"),
    ] {
        let (mut model, id) = imported_group(kind, source);
        let at = |r, c| cell(id, r, c);
        let cached = [at(2, 2), at(2, 4), at(0, 7), at(0, 8), at(0, 9)];
        let expected = if source.starts_with("=TABLE") {
            [8., 12., 10., 22., 23.]
        } else {
            [2., 4., 3., 7., 8.]
        };
        for (address, value) in cached.into_iter().zip(expected).chain([(at(0, 10), 2.)]) {
            model
                .record_formula_cache(area(address, 1, 1), Some(Value::Number(value)))
                .unwrap();
        }
        assert!(model.formula_cache(at(2, 3)).is_none());
        let doc = Document::new(model).unwrap();
        let original = doc.snapshot().unwrap();
        assert!(
            stale_caches(original.model(), &original)
                .unwrap()
                .is_empty()
        );
        let edited = set(&doc, [(0, 0, CellValue::Number(3.))]);
        assert_eq!(
            stale_caches(original.model(), &edited).unwrap(),
            cached.into_iter().collect(),
            "{source}"
        );
        let confirmed = run(&mut Calculator::default(), &doc, Command::Full, 1.);
        assert!(
            stale_caches(original.model(), &confirmed.snapshot)
                .unwrap()
                .is_empty()
        );
        number(&confirmed.snapshot, at(0, 10), 2.);
    }
}

#[test]
fn selecting_an_uncomputed_legacy_array_member_refreshes_its_entire_group() {
    let (model, id) = imported_group(FormulaKind::Array, "=SEQUENCE(1,3,2)");
    let doc = Document::new(model).unwrap();
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::Manual);
    let selected = run(
        &mut calc,
        &doc,
        Command::Range(area(cell(id, 2, 4), 1, 1)),
        1.,
    );
    assert_eq!(
        selected.evaluated.into_iter().collect::<Vec<_>>(),
        [cell(id, 2, 2)]
    );
    for (c, n) in [(2, 2.), (3, 3.), (4, 4.)] {
        number(&selected.snapshot, cell(id, 2, c), n);
    }
    assert!(selected.snapshot.confirmed_result(cell(id, 0, 7)).is_none());
}

/// Excel 16.0.20625 shows the error in all results after one of the inputs was deleted or cut to
/// another sheet.
#[test]
fn a_table_whose_input_cell_goes_shows_the_reference_error() {
    for deleted in [true, false] {
        let (doc, spec) = two_variables();
        let id = sheet(&doc);
        let base = doc.snapshot().unwrap();
        let start = doc.edit(base.version(), |tx| spec.insert(tx)).unwrap();
        let mut results = spec.results;
        let after = doc
            .edit(start.version(), |tx| {
                if deleted {
                    results.first_row -= 1;
                    return resize(tx, id, Axis::Rows, 0, 1, Resize::Delete);
                }
                let other = add_sheet(tx, "Other")?;
                move_range(tx, area(cell(id, 1, 0), 1, 1), cell(other, 0, 0)).map(drop)
            })
            .unwrap();
        let shown = table(after.model(), id).unwrap();
        assert!(shown.formula_regions().is_empty());
        for row in results.first_row..results.first_row + 2 {
            for column in results.first_column..results.first_column + 2 {
                assert_eq!(shown.value(row, column), CellValue::Error("#REF!".into()));
            }
        }
        let back = doc.undo(after.version()).unwrap();
        assert_eq!(back.content_id(), start.content_id());
    }
}
