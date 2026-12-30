use std::iter::once_with;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use eoc_model::{
    CalculatedValue::{Error, Number},
    CalculationSettings,
    CalculationState::{Calculated, Computing, Failed, FileCache, Stale, Uncomputed},
    CellAddress, CellRange, CellValue, Document, FormulaKind, FormulaRegion, Model, ModelError,
    Object, ObjectId, Style, Table,
};

fn at(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn area(cell: CellAddress) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count: 1,
        column_count: 1,
    }
}

fn sheet() -> Result<(Model, ObjectId), ModelError> {
    let mut data = Table::new(1_048_576, 16_384).unwrap();
    data.set_value(0, 0, CellValue::Number(2.0)).unwrap();
    for (column, formula) in [
        (1, "=A1+1"),
        (2, "=B1+1"),
        (3, "=1/0"),
        (4, "=NA()"),
        (5, "=A1+2"),
        (6, "=SEQUENCE(A1)"),
    ] {
        data.set_value(0, column, CellValue::Formula(formula.into()))
            .unwrap();
    }
    let mut model = Model::default();
    let id = model.insert(Object::Table(data))?;
    model.record_formula_cache(area(at(id, 1)), Some(Number(3.0)))?;
    model.record_formula_cache(area(at(id, 2)), Some(Number(4.0)))?;
    model.record_formula_cache(area(at(id, 3)), Some(Error("#DIV/0!".into())))?;
    model.record_formula_cache(area(at(id, 4)), None)?;
    Ok((model, id))
}

fn replace(model: &Model, cell: CellAddress, value: CellValue) -> Result<Object, ModelError> {
    let Object::Table(data) = model.object(cell.table)? else {
        return Err(ModelError::InvalidCell(cell));
    };
    let mut next = data.clone();
    next.set_value(cell.row, cell.column, value).unwrap();
    Ok(Object::Table(next))
}

#[test]
fn file_markers_and_confirmed_error_values_are_independent_of_recalculation_intent()
-> Result<(), ModelError> {
    let (mut model, id) = sheet()?;
    let [input, known, stale, division, missing, empty, spill] =
        [0, 1, 2, 3, 4, 5, 6].map(|n| at(id, n));
    model.set_calculation_settings(CalculationSettings {
        full_calc_on_load: true,
        ..CalculationSettings::default()
    })?;
    assert_eq!(
        model.record_stale_formula_cache(input),
        Err(ModelError::InvalidCell(input))
    );
    for cell in [stale, stale, empty] {
        model.record_stale_formula_cache(cell)?;
    }
    assert!(model.stale_formula_cells().eq([stale, empty]));
    assert!(model.cached_formula_cells().eq([known, stale, division]));
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    for (cell, state) in [
        (known, FileCache),
        (stale, Stale),
        (division, FileCache),
        (missing, Uncomputed),
        (empty, Stale),
        (spill, Uncomputed),
    ] {
        assert_eq!(initial.calculation_state(cell), state);
        assert_eq!(doc.calculation_state(initial.version(), cell)?, state);
        assert_eq!(initial.result(cell), None);
        assert_eq!(initial.confirmed_result(cell), None);
    }
    assert!(!doc.needs_write(&initial)?);
    let same = doc.publish_calculation(
        doc.begin_calculation(initial.version())?,
        [(known, Number(3.0))],
    )?;
    assert_eq!(same.calculation_state(known), Calculated);
    assert!(!doc.needs_write(&same)?);
    let refreshed = doc.publish_calculation(
        doc.begin_calculation(same.version())?,
        [(stale, Number(4.0))],
    )?;
    assert_eq!(refreshed.calculation_state(stale), Calculated);
    assert!(refreshed.model().stale_formula_cache(stale));
    assert!(refreshed.calculated_cells().eq([(stale, &Number(4.0))]));
    assert!(doc.needs_write(&refreshed)?);
    doc.mark_saved(&refreshed)?;
    assert!(!doc.needs_write(&refreshed)?);

    let values = [(division, "#DIV/0!"), (missing, "#N/A"), (spill, "#SPILL!")];
    let calculated = doc.publish_calculation(
        doc.begin_calculation(refreshed.version())?,
        values.map(|(cell, code)| (cell, Error(code.into()))),
    )?;
    for (cell, code) in values {
        assert_eq!(calculated.confirmed_result(cell), Some(&Error(code.into())));
        assert_eq!(calculated.calculation_state(cell), Calculated);
    }
    assert_eq!(initial.calculation_state(stale), Stale);
    assert_eq!(initial.calculation_state(division), FileCache);
    Ok(())
}

#[test]
fn only_the_live_ticket_exposes_computing_and_bad_batches_leave_no_partial_marks()
-> Result<(), ModelError> {
    let (model, id) = sheet()?;
    let [input, first, second, last] = [0, 1, 2, 3].map(|n| at(id, n));
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let version = original.version();
    let mut old = doc.begin_calculation(version)?;
    old.mark_computing([first])?;
    assert_eq!(
        old.mark_computing([second, last, input]),
        Err(ModelError::InvalidCell(input))
    );
    assert_eq!(doc.calculation_state(version, second)?, FileCache);
    old.mark_computing([second, first])?;
    let active = thread::scope(|scope| {
        scope
            .spawn(|| [first, second, last].map(|at| doc.calculation_state(version, at)))
            .join()
            .unwrap()
    });
    assert_eq!(active, [Ok(Computing), Ok(Computing), Ok(FileCache)]);
    assert_eq!(old.snapshot().calculation_state(first), FileCache);
    assert_eq!(doc.snapshot()?.calculation_state(second), FileCache);
    assert!(!doc.needs_write(&original)?);
    let mut next = doc.begin_calculation(version)?;
    next.mark_computing([last])?;
    old.mark_computing([first])?;
    assert_eq!(doc.calculation_state(version, first)?, FileCache);
    assert_eq!(doc.calculation_state(version, last)?, Computing);
    let stale = ModelError::StaleCalculation {
        expected: old.round(),
        actual: next.round(),
    };
    assert_eq!(doc.publish_calculation(old, []).err(), Some(stale));
    assert_eq!(doc.calculation_state(version, last)?, Computing);
    drop(next);
    assert_eq!(doc.calculation_state(version, last)?, FileCache);

    let mut cancelled = doc.begin_calculation(version)?;
    cancelled.mark_computing([first, second])?;
    let stop = AtomicBool::new(false);
    let inputs = [(first, Number(3.0))].into_iter().chain(once_with(|| {
        assert_eq!(doc.calculation_state(version, first), Ok(Computing));
        assert_eq!(doc.snapshot().unwrap().calculation_state(first), FileCache);
        stop.store(true, Ordering::Release);
        (second, Number(4.0))
    }));
    assert_eq!(
        doc.publish_calculation_until(cancelled, inputs, &stop)
            .err(),
        Some(ModelError::Cancelled)
    );
    assert_eq!(doc.snapshot()?.version(), version);
    assert_eq!(doc.calculation_state(version, first)?, FileCache);
    let mut invalid = doc.begin_calculation(version)?;
    invalid.mark_computing([first])?;
    assert_eq!(
        doc.publish_calculation(invalid, [(first, Number(f64::NAN))])
            .err(),
        Some(ModelError::InvalidNumber(first))
    );
    assert_eq!(doc.calculation_state(version, first)?, FileCache);
    let past = at(id, 16_384);
    assert_eq!(
        doc.calculation_state(version, past),
        Err(ModelError::InvalidCell(past))
    );
    let mut valid = doc.begin_calculation(version)?;
    valid.mark_computing([second])?;
    let completed = doc.publish_calculation(valid, [(second, Number(4.0))])?;
    assert_eq!(
        doc.calculation_state(completed.version(), second)?,
        Calculated
    );
    assert_eq!(
        doc.calculation_state(completed.version(), first)?,
        FileCache
    );
    assert_eq!(
        doc.calculation_state(version, second),
        Err(ModelError::StaleCalculation {
            expected: version.calculation,
            actual: completed.version().calculation,
        })
    );
    Ok(())
}

#[test]
fn failed_and_uncomputed_results_keep_only_the_file_source_until_their_own_retry()
-> Result<(), ModelError> {
    let (model, id) = sheet()?;
    let [input, first, second, cached, absent] = [0, 1, 2, 3, 4].map(|n| at(id, n));
    let doc = Document::new(model)?;
    let known = doc.publish_calculation(
        doc.begin_calculation(doc.snapshot()?.version())?,
        [(first, Number(5.0)), (second, Number(6.0))],
    )?;
    let mut ticket = doc.begin_calculation(known.version())?;
    assert_eq!(
        ticket.mark_uncomputed(input),
        Err(ModelError::InvalidCell(input))
    );
    assert_eq!(
        ticket.mark_failed(input),
        Err(ModelError::InvalidCell(input))
    );
    ticket.mark_failed(first)?;
    ticket.mark_uncomputed(second)?;
    ticket.mark_pending([first, second, cached, absent])?;
    let failed = doc.publish_calculation(ticket, [])?;
    assert!(
        failed
            .pending_formulas()
            .eq([first, second, cached, absent])
    );
    for (cell, state, value) in [(first, Failed, 3.0), (second, Uncomputed, 4.0)] {
        assert_eq!(failed.calculation_state(cell), state);
        assert_eq!(failed.result(cell), None);
        assert_eq!(failed.confirmed_result(cell), None);
        assert_eq!(failed.model().formula_cache(cell), Some(&Number(value)));
        assert!(failed.changes().cells.contains(&cell));
    }
    assert_eq!(known.confirmed_result(first), Some(&Number(5.0)));
    assert_eq!(failed.calculation_state(cached), Stale);
    assert_eq!(failed.calculation_state(absent), Uncomputed);
    let styled = doc.edit(failed.version(), |tx| {
        let key = tx.insert_style(Style::default())?;
        tx.set_style(id, Some(key))
    })?;
    assert_eq!(styled.calculation_state(first), Failed);
    assert_eq!(styled.calculation_state(second), Uncomputed);
    let mut conflict = doc.begin_calculation(styled.version())?;
    conflict.mark_failed(first)?;
    assert_eq!(
        doc.publish_calculation(conflict, [(first, Number(9.0))])
            .err(),
        Some(ModelError::InvalidCell(first))
    );
    assert_eq!(doc.snapshot()?.version(), styled.version());
    let partial = doc.publish_calculation(
        doc.begin_calculation(styled.version())?,
        [(second, Number(4.0))],
    )?;
    assert_eq!(partial.calculation_state(first), Failed);
    assert_eq!(partial.calculation_state(second), Calculated);
    assert!(partial.pending_formulas().eq([first, cached, absent]));
    let retried = doc.publish_calculation(
        doc.begin_calculation(partial.version())?,
        [
            (first, Number(3.0)),
            (cached, Error("#DIV/0!".into())),
            (absent, Error("#N/A".into())),
        ],
    )?;
    assert_eq!(retried.calculation_state(first), Calculated);
    assert_eq!(retried.pending_formulas().count(), 0);
    assert_eq!(failed.calculation_state(first), Failed);
    Ok(())
}

#[test]
fn input_history_and_external_refresh_revoke_the_active_round_and_old_confirmations()
-> Result<(), ModelError> {
    let (model, id) = sheet()?;
    let [input, cached, other, fresh] = [0, 1, 2, 5].map(|n| at(id, n));
    let doc = Document::new(model)?;
    let ready = doc.publish_calculation(
        doc.begin_calculation(doc.snapshot()?.version())?,
        [(cached, Number(3.0)), (fresh, Number(4.0))],
    )?;
    let mut ticket = doc.begin_calculation(ready.version())?;
    ticket.mark_computing([cached, fresh])?;
    let edit = doc.edit(ready.version(), |tx| {
        tx.replace(id, replace(tx.model(), input, CellValue::Number(5.0))?)
    })?;
    assert_eq!(edit.calculation_state(other), Stale);
    for cell in [cached, fresh] {
        assert_eq!(doc.calculation_state(edit.version(), cell)?, Stale);
        assert_eq!(edit.result(cell), ready.confirmed_result(cell));
        assert_eq!(edit.confirmed_result(cell), None);
    }
    let stale = ModelError::StaleRevision {
        expected: ready.version().revision,
        actual: edit.version().revision,
    };
    assert_eq!(doc.calculation_state(ready.version(), fresh), Err(stale));
    assert_eq!(doc.publish_calculation(ticket, []).err(), Some(stale));
    let partial = doc.publish_calculation(
        doc.begin_calculation(edit.version())?,
        [(cached, Number(6.0))],
    )?;
    assert_eq!(partial.calculation_state(cached), Calculated);
    assert_eq!(partial.calculation_state(other), FileCache);
    assert_eq!(partial.calculation_state(fresh), Stale);
    let undo = doc.undo(partial.version())?;
    let redo = doc.redo(undo.version())?;
    for snapshot in [&undo, &redo] {
        assert_eq!(snapshot.calculation_state(cached), Stale);
        assert_eq!(snapshot.calculation_state(fresh), Stale);
        assert_eq!(snapshot.confirmed_result(cached), None);
    }

    let updated = doc.publish_calculation(
        doc.begin_calculation(redo.version())?,
        [(cached, Number(6.0)), (fresh, Number(7.0))],
    )?;
    let mut in_progress = doc.begin_calculation(updated.version())?;
    in_progress.mark_computing([fresh])?;
    let external = doc.invalidate_external(updated.version())?;
    assert_eq!(external.result(fresh), None);
    assert_eq!(doc.calculation_state(external.version(), fresh)?, Stale);
    assert_eq!(external.calculation_state(cached), Stale);
    assert_eq!(
        doc.publish_calculation(in_progress, []).err(),
        Some(ModelError::StaleExternal {
            expected: updated.version().external,
            actual: external.version().external,
        })
    );
    let changed = doc.edit(external.version(), |tx| {
        tx.replace(
            id,
            replace(tx.model(), fresh, CellValue::Formula("=A1+3".into()))?,
        )
    })?;
    assert_eq!(changed.calculation_state(fresh), Uncomputed);
    assert_eq!(changed.calculation_state(cached), Stale);
    assert_eq!(ready.calculation_state(fresh), Calculated);
    assert_eq!(ready.confirmed_result(fresh), Some(&Number(4.0)));
    Ok(())
}

#[test]
fn late_sheets_and_copies_retain_only_their_own_file_markers() -> Result<(), ModelError> {
    let (mut initial, first) = sheet()?;
    initial.record_stale_formula_cache(at(first, 2))?;
    let (doc, mut loader) = Document::begin_load(initial, false)?;
    let before = doc.snapshot()?;
    let mut active = doc.begin_calculation(before.version())?;
    active.mark_computing([at(first, 1)])?;
    let (mut chunk, second) = sheet()?;
    chunk.record_stale_formula_cache(at(second, 5))?;
    let baseline = loader.append(&doc, chunk)?;
    let loaded = doc.snapshot()?;
    assert_eq!(loaded.version(), baseline.version());
    assert_eq!(
        doc.calculation_state(loaded.version(), at(first, 1))?,
        FileCache
    );
    drop(active);
    assert_eq!(loaded.calculation_state(at(first, 2)), Stale);
    assert_eq!(loaded.calculation_state(at(second, 2)), FileCache);
    assert_eq!(loaded.calculation_state(at(second, 5)), Stale);
    assert!(
        loaded
            .model()
            .stale_formula_cells()
            .eq([at(first, 2), at(second, 5)])
    );
    assert!(
        matches!(before.model().object(second), Err(ModelError::MissingObject(id)) if id == second)
    );

    let copied = doc.edit(loaded.version(), |tx| {
        tx.duplicate(second)?;
        Ok(())
    })?;
    let copy = *copied.model().order().last().unwrap();
    assert_ne!(copy, second);
    let original = at(second, 5);
    let target = at(copy, 5);
    assert!(copied.model().stale_formula_cache(target));
    let replaced = doc.edit(copied.version(), |tx| {
        tx.replace(copy, replace(tx.model(), target, CellValue::Number(7.0))?)
    })?;
    assert!(!replaced.model().stale_formula_cache(target));
    assert!(replaced.model().stale_formula_cache(original));
    let restored = doc.undo(replaced.version())?;
    assert!(restored.model().stale_formula_cache(target));
    let removed = doc.edit(restored.version(), |tx| {
        tx.remove(second)?;
        Ok(())
    })?;
    assert!(!removed.model().stale_formula_cache(original));
    assert!(removed.model().stale_formula_cache(target));
    assert_eq!(
        doc.calculation_state(removed.version(), original),
        Err(ModelError::MissingObject(second))
    );
    assert_eq!(baseline.calculation_state(original), Stale);
    Ok(())
}

#[test]
fn an_array_has_one_scheduled_anchor_and_individually_confirmed_members() -> Result<(), ModelError>
{
    let mut data = Table::new(4, 3).unwrap();
    data.set_value(0, 0, CellValue::Formula("=SEQUENCE(1,3)".into()))
        .unwrap();
    data.set_formula_regions(vec![FormulaRegion {
        rows: 0..1,
        columns: 0..3,
        kind: FormulaKind::Array,
    }])
    .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(data))?;
    let [anchor, second, last] = [0, 1, 2].map(|n| at(id, n));
    let span = CellRange {
        column_count: 3,
        ..area(anchor)
    };
    model.record_formula_cache(area(anchor), Some(Number(1.0)))?;
    model.record_formula_cache(area(second), Some(Number(2.0)))?;
    model.record_stale_formula_cache(anchor)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    assert_eq!(base.calculation_state(second), Stale);
    assert_eq!(base.calculation_state(last), Stale);
    assert!(!base.model().stale_formula_cache(last));
    let mut ticket = doc.begin_calculation(base.version())?;
    assert_eq!(
        ticket.mark_computing([second]),
        Err(ModelError::InvalidCell(second))
    );
    ticket.mark_computing([anchor])?;
    assert_eq!(doc.calculation_state(base.version(), anchor)?, Computing);
    assert_eq!(doc.calculation_state(base.version(), second)?, Stale);
    ticket.set_spill(span)?;
    let done = doc.publish_calculation(
        ticket,
        [
            (anchor, Number(1.0)),
            (second, Number(2.0)),
            (last, Number(3.0)),
        ],
    )?;
    let mut ticket = doc.begin_calculation(done.version())?;
    ticket.mark_pending([anchor])?;
    let deferred = doc.publish_calculation(ticket, [])?;
    assert!(deferred.pending_formulas().eq([anchor]));
    for cell in [anchor, second, last] {
        assert_eq!(done.calculation_state(cell), Calculated);
        assert_eq!(deferred.calculation_state(cell), Stale);
        assert_eq!(deferred.confirmed_result(cell), None);
    }
    let mut broken = doc.begin_calculation(deferred.version())?;
    broken.mark_failed(anchor)?;
    let failed = doc.publish_calculation(broken, [])?;
    assert_eq!(failed.spill(anchor), None);
    assert_eq!(failed.calculation_state(anchor), Failed);
    assert_eq!(failed.calculation_state(second), Stale);
    assert_eq!(failed.result(second), None);
    assert_eq!(failed.model().formula_cache(second), Some(&Number(2.0)));
    Ok(())
}

#[test]
fn removing_the_last_deferred_formula_clears_only_the_temporary_load_request()
-> Result<(), ModelError> {
    for (configured, requested, deferred, first_flag, final_flag) in [
        (false, true, true, Some(true), None),
        (false, true, false, Some(true), Some(true)),
        (true, true, true, None, None),
        (true, false, true, Some(false), Some(false)),
    ] {
        let (mut model, id) = sheet()?;
        model.set_calculation_settings(CalculationSettings {
            full_calc_on_load: configured,
            ..CalculationSettings::default()
        })?;
        let [first, second] = [1, 2].map(|n| at(id, n));
        let doc = Document::new(model)?;
        let mut ticket = doc.begin_calculation(doc.snapshot()?.version())?;
        if deferred {
            ticket.mark_pending([first, second])?;
        }
        ticket.set_recalculate_on_load(requested);
        let pending = doc.publish_calculation(ticket, [])?;
        assert_eq!(pending.recalculate_on_load(), first_flag);
        let one = doc.edit(pending.version(), |tx| {
            tx.replace(id, replace(tx.model(), first, CellValue::Blank)?)
        })?;
        assert_eq!(one.recalculate_on_load(), first_flag);
        assert_eq!(one.pending_formulas().next(), deferred.then_some(second));
        let none = doc.edit(one.version(), |tx| {
            tx.replace(id, replace(tx.model(), second, CellValue::Number(4.0))?)
        })?;
        assert_eq!(none.pending_formulas().count(), 0);
        assert_eq!(none.recalculate_on_load(), final_flag);
        assert_eq!(
            none.model().calculation_settings().full_calc_on_load,
            configured
        );
        assert_eq!(pending.recalculate_on_load(), first_flag);
    }
    Ok(())
}
