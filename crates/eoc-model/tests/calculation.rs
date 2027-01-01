use std::collections::BTreeSet;

use eoc_model::CalculatedValue::Number;
use eoc_model::{
    Cell, CellAddress, CellRange, CellSet, ChangeKind, ChangeSet, Chart, ChartKind, Document,
    Model, ModelError, Object, ObjectId, Series, Snapshot, Style, Table, Version,
};

fn grid(first: &str) -> Object {
    let mut table = Table::new(2, 2).unwrap();
    for (row, column, text) in [(0, 0, first), (0, 1, "3"), (1, 0, "5"), (1, 1, "7")] {
        let cell = Cell {
            text: text.into(),
            ..Cell::default()
        };
        table.set(row, column, cell).unwrap();
    }
    Object::Table(table)
}

fn chart(table: ObjectId, first_column: u32) -> Object {
    Object::Chart(Chart::new(
        String::new(),
        vec![Series::new(
            "x".into(),
            ChartKind::Line,
            CellRange {
                table,
                first_row: 0,
                first_column,
                row_count: 2,
                column_count: 1,
            },
        )],
    ))
}

fn address(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document, factors: &[(CellAddress, f64)]) -> Result<Snapshot, ModelError> {
    let before = doc.snapshot()?;
    let calculation = doc.begin_calculation(before.version())?;
    let round = calculation.round();
    assert!(round > before.version().calculation);
    let mut results = Vec::new();
    for &(cell, factor) in factors {
        let Object::Table(table) = calculation.snapshot().model().object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        let input = &table.cell(cell.row, cell.column).unwrap().text;
        results.push((cell, Number(input.parse::<f64>().unwrap() * factor)));
    }
    let next = doc.publish_calculation(calculation, results)?;
    assert_eq!(next.kind(), ChangeKind::Calculation);
    assert_eq!(next.previous_version(), before.version());
    assert_eq!(
        next.version(),
        Version {
            calculation: round,
            ..before.version()
        }
    );
    assert_eq!(next.content_id(), before.content_id());
    Ok(next)
}

#[test]
fn only_the_recalculated_column_and_its_chart_change() -> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(grid("2"))?;
    let left = model.insert(chart(table, 0))?;
    let right = model.insert(chart(table, 1))?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let a = address(table, 0, 0);
    let b = address(table, 1, 1);
    let initial = calculate(&doc, &[(a, 3.0), (b, 2.0)])?;
    assert_eq!(
        initial.changes(),
        &ChangeSet {
            cells: CellSet::from([a, b]),
            invalidated: BTreeSet::from([table, left, right]),
            ..ChangeSet::default()
        }
    );

    let partial = calculate(&doc, &[(a, 5.0)])?;
    assert_eq!(
        partial.changes(),
        &ChangeSet {
            cells: CellSet::from([a]),
            invalidated: BTreeSet::from([table, left]),
            ..ChangeSet::default()
        }
    );
    let same = calculate(&doc, &[(a, 5.0), (b, 2.0)])?;
    assert!(same.changes().is_empty());
    assert_eq!(original.result(a), None);
    assert_eq!(original.result(b), None);
    assert_eq!(initial.result(a), Some(&Number(6.0)));
    assert_eq!(initial.result(b), Some(&Number(14.0)));
    for snapshot in [&partial, &same, &doc.snapshot()?] {
        assert_eq!(snapshot.result(a), Some(&Number(10.0)));
        assert_eq!(snapshot.result(b), Some(&Number(14.0)));
        assert_eq!(snapshot.model().object(table)?, &grid("2"));
    }
    assert!(!doc.is_modified()?);
    assert_eq!(doc.saved_revision()?, original.version().revision);
    assert_eq!(
        doc.undo(same.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn editing_one_anchor_discards_only_its_result_and_recalculation_preserves_history()
-> Result<(), ModelError> {
    for restyle in [false, true] {
        let mut model = Model::default();
        let table = model.insert(grid("2"))?;
        let style = model.insert_style(Style::default())?;
        let doc = Document::new(model)?;
        let a = address(table, 0, 0);
        let b = address(table, 0, 1);
        let base = calculate(&doc, &[(a, 2.0), (b, 3.0)])?;
        let edit = doc.edit(base.version(), |draft| {
            draft.replace(table, grid("11"))?;
            if restyle {
                draft.set_style(table, Some(style))?;
            }
            Ok(())
        })?;
        assert_eq!(edit.result(a), None);
        assert_eq!(edit.result(b), Some(&Number(9.0)));
        assert_eq!(base.result(a), Some(&Number(4.0)));
        let refreshed = calculate(&doc, &[(a, 2.0)])?;
        assert_eq!(refreshed.result(a), Some(&Number(22.0)));
        assert_eq!(refreshed.result(b), Some(&Number(9.0)));
        assert!(doc.is_modified()?);
        let undo = doc.undo(refreshed.version())?;
        assert_eq!(undo.content_id(), base.content_id());
        assert_eq!(undo.result(a), None);
        assert_eq!(undo.result(b), Some(&Number(9.0)));
        let recalculated = calculate(&doc, &[(a, 2.0)])?;
        assert_eq!(recalculated.result(a), Some(&Number(4.0)));
        assert!(!doc.is_modified()?);
        let redo = doc.redo(recalculated.version())?;
        assert_eq!(redo.content_id(), edit.content_id());
        assert_eq!(redo.result(a), None);
        assert_eq!(redo.result(b), Some(&Number(9.0)));
        assert!(doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn removing_or_resizing_a_table_drops_all_its_results_only() -> Result<(), ModelError> {
    for dimensions in [None, Some((1, 2)), Some((2, 3))] {
        let mut model = Model::default();
        let table = model.insert(grid("2"))?;
        let other = model.insert(grid("11"))?;
        let doc = Document::new(model)?;
        let a = address(table, 0, 0);
        let b = address(table, 1, 1);
        let keep = address(other, 0, 0);
        let base = calculate(&doc, &[(a, 2.0), (b, 3.0), (keep, 4.0)])?;
        let edit = doc.edit(base.version(), |draft| {
            if let Some((rows, columns)) = dimensions {
                let mut replacement = Table::new(rows, columns).unwrap();
                replacement
                    .set(
                        0,
                        0,
                        Cell {
                            text: "2".into(),
                            ..Cell::default()
                        },
                    )
                    .unwrap();
                draft.replace(table, Object::Table(replacement))?;
            } else {
                draft.remove(table)?;
            }
            Ok(())
        })?;
        let undo = doc.undo(edit.version())?;
        for snapshot in [edit, undo] {
            assert_eq!(snapshot.result(a), None);
            assert_eq!(snapshot.result(b), None);
            assert_eq!(snapshot.result(keep), Some(&Number(44.0)));
        }
        assert_eq!(base.result(a), Some(&Number(4.0)));
        assert_eq!(base.result(b), Some(&Number(21.0)));
    }
    Ok(())
}

#[test]
fn invalid_second_result_never_publishes_a_valid_first_result() -> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(grid("2"))?;
    let chart = model.insert(chart(table, 1))?;
    let removed = model.insert(grid("5"))?;
    model.remove(removed)?;
    let doc = Document::new(model)?;
    let a = address(table, 0, 0);
    let b = address(table, 1, 1);
    let non_table = address(chart, 0, 0);
    let absent = address(removed, 0, 0);
    let past_row = address(table, 2, 0);
    let past_column = address(table, 0, 2);
    let base = calculate(&doc, &[(a, 2.0), (b, 3.0)])?;
    for (target, number, error) in [
        (a, 1.0, ModelError::DuplicateCell(a)),
        (past_row, 1.0, ModelError::InvalidCell(past_row)),
        (past_column, 1.0, ModelError::InvalidCell(past_column)),
        (non_table, 1.0, ModelError::InvalidCell(non_table)),
        (absent, 1.0, ModelError::MissingObject(removed)),
        (b, f64::NAN, ModelError::InvalidNumber(b)),
        (b, f64::INFINITY, ModelError::InvalidNumber(b)),
        (b, f64::NEG_INFINITY, ModelError::InvalidNumber(b)),
    ] {
        let calculation = doc.begin_calculation(base.version())?;
        let updates = [(a, Number(99.0)), (target, Number(number))];
        assert_eq!(
            doc.publish_calculation(calculation, updates).err(),
            Some(error)
        );
        let current = doc.snapshot()?;
        assert_eq!(current.version(), base.version());
        assert_eq!(current.content_id(), base.content_id());
        assert_eq!(current.changes(), base.changes());
        assert_eq!(current.result(a), Some(&Number(4.0)));
        assert_eq!(current.result(b), Some(&Number(21.0)));
        if target != a && target != b {
            assert_eq!(current.result(target), None);
        }
        assert!(!doc.is_modified()?);
    }
    Ok(())
}

#[test]
fn persistence_follows_cache_values_and_recalc_flags_instead_of_round_numbers()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(grid("2"))?;
    let cell = address(table, 0, 0);
    model.record_formula_cache(
        CellRange {
            table,
            first_row: 0,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        },
        Some(Number(2.0)),
    )?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    assert!(!doc.needs_write(&initial)?);
    let same = doc.publish_calculation(
        doc.begin_calculation(initial.version())?,
        [(cell, Number(2.0))],
    )?;
    assert_eq!(same.result(cell), Some(&Number(2.0)));
    assert_eq!(same.calculated_cells().count(), 0);
    assert!(!doc.needs_write(&same)?);
    let first = doc.publish_calculation(
        doc.begin_calculation(same.version())?,
        [(cell, Number(4.0))],
    )?;
    assert!(doc.needs_write(&first)?);
    assert!(!doc.is_modified()?);
    let second = doc.publish_calculation(
        doc.begin_calculation(first.version())?,
        [(cell, Number(6.0))],
    )?;
    doc.mark_saved(&first)?;
    assert!(!doc.needs_write(&first)?);
    assert!(doc.needs_write(&second)?);
    doc.mark_saved(&second)?;
    assert!(matches!(
        doc.mark_saved(&first),
        Err(ModelError::StaleCalculation { .. })
    ));
    assert!(!doc.needs_write(&second)?);
    let mut pending = doc.begin_calculation(second.version())?;
    pending.set_recalculate_on_load(true);
    let flag = doc.publish_calculation(pending, [])?;
    assert_eq!(flag.version().revision, initial.version().revision);
    assert_eq!(flag.recalculate_on_load(), Some(true));
    assert!(doc.needs_write(&flag)?);
    doc.mark_saved(&flag)?;
    let next = doc.publish_calculation(doc.begin_calculation(flag.version())?, [])?;
    assert!(!doc.needs_write(&next)?);
    let mut pending = doc.begin_calculation(next.version())?;
    pending.set_recalculate_on_load(false);
    let restored = doc.publish_calculation(pending, [(cell, Number(2.0))])?;
    assert!(doc.needs_write(&restored)?);
    assert_eq!(restored.calculated_cells().count(), 0);
    assert_eq!(restored.recalculate_on_load(), None);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn a_formula_cache_never_grants_edit_access_or_overrides_other_constraints()
-> Result<(), ModelError> {
    use eoc_model::{Capability, DiagnosticKind, Location};
    for extra in [
        None,
        Some(DiagnosticKind::ProtectedRegion),
        Some(DiagnosticKind::UnsupportedObject),
    ] {
        let mut model = Model::default();
        let table = model.insert(grid("2"))?;
        let cell = address(table, 0, 0);
        let area = CellRange {
            table,
            first_row: 0,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        };
        model.record_formula_cache(area, None)?;
        if let Some(kind) = extra {
            model.report(kind, Location::Cells(area))?;
        }
        assert!(model.cell_capability(cell)? >= Capability::Preserve);
        let doc = Document::new(model)?;
        let start = doc.snapshot()?;
        assert!(matches!(
            doc.edit(start.version(), |change| change.replace(table, grid("9"))),
            Err(ModelError::Restricted { .. })
        ));
        let result = doc.publish_calculation(
            doc.begin_calculation(start.version())?,
            [(cell, Number(3.0))],
        );
        if extra == Some(DiagnosticKind::UnsupportedObject) {
            assert!(
                matches!(result, Err(ModelError::Restricted {reason,..}) if Some(reason)==extra)
            );
            assert_eq!(doc.snapshot()?.version(), start.version());
        } else {
            // A sheet lock stops typing only. Its formulas follow their inputs as in Excel.
            let after = result?;
            assert_eq!(after.result(cell), Some(&Number(3.0)));
            assert!(matches!(
                doc.edit(after.version(), |change| change.replace(table, grid("9"))),
                Err(ModelError::Restricted { .. })
            ));
        }
    }
    Ok(())
}

fn spilled() -> Result<(Document, CellRange, ObjectId), ModelError> {
    let mut model = Model::default();
    let mut sheet = Table::new(2, 2).unwrap();
    sheet
        .set_value(0, 0, eoc_model::CellValue::Formula("=SEQUENCE(1,2)".into()))
        .unwrap();
    let table = model.insert(Object::Table(sheet))?;
    let dependent = model.insert(chart(table, 1))?;
    let region = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 2,
    };
    let doc = Document::new(model)?;
    let mut ticket = doc.begin_calculation(doc.snapshot()?.version())?;
    ticket.set_spill(region)?;
    let snapshot = doc.publish_calculation(
        ticket,
        [
            (address(table, 0, 0), Number(1.0)),
            (address(table, 0, 1), Number(2.0)),
        ],
    )?;
    doc.mark_saved(&snapshot)?;
    Ok((doc, region, dependent))
}

#[test]
fn deferring_a_spill_expires_every_member_and_its_chart_until_a_complete_result()
-> Result<(), ModelError> {
    let (doc, region, dependent) = spilled()?;
    let owner = address(region.table, 0, 0);
    let member = address(region.table, 0, 1);
    let original = doc.snapshot()?;
    let mut ticket = doc.begin_calculation(original.version())?;
    ticket.mark_pending([owner])?;
    let delayed = doc.publish_calculation(ticket, [])?;
    assert!(doc.needs_write(&delayed)?);
    assert_eq!(delayed.pending_formulas().collect::<Vec<_>>(), [owner]);
    assert!(delayed.changes().invalidated.contains(&dependent));
    assert_eq!(delayed.changes().cells, BTreeSet::from([owner, member]));
    for at in [owner, member] {
        assert_eq!(delayed.result(at), original.confirmed_result(at));
        assert_eq!(delayed.confirmed_result(at), None);
    }
    let mut ticket = doc.begin_calculation(delayed.version())?;
    ticket.mark_pending([])?;
    let still = doc.publish_calculation(ticket, [])?;
    assert_eq!(still.pending_formulas().collect::<Vec<_>>(), [owner]);
    let mut ticket = doc.begin_calculation(still.version())?;
    ticket.set_spill(region)?;
    let restored =
        doc.publish_calculation(ticket, [(owner, Number(1.0)), (member, Number(2.0))])?;
    assert_eq!(restored.pending_formulas().count(), 0);
    assert_eq!(restored.confirmed_result(member), Some(&Number(2.0)));
    assert!(!doc.needs_write(&restored)?);
    let mut ticket = doc.begin_calculation(restored.version())?;
    ticket.withdraw(owner)?;
    let failed = doc.publish_calculation(ticket, [])?;
    assert_eq!(failed.pending_formulas().collect::<Vec<_>>(), [owner]);
    assert_eq!(failed.spill(owner), None);
    assert_eq!(failed.result(member), None);
    assert!(failed.changes().invalidated.contains(&dependent));
    Ok(())
}

#[test]
fn partial_spills_and_invalid_deferrals_do_not_publish_or_corrupt_the_previous_round()
-> Result<(), ModelError> {
    let (doc, region, _) = spilled()?;
    let owner = address(region.table, 0, 0);
    let member = address(region.table, 0, 1);
    let original = doc.snapshot()?;
    let mut ticket = doc.begin_calculation(original.version())?;
    ticket.set_spill(region)?;
    assert_eq!(
        doc.publish_calculation(ticket, [(owner, Number(5.0))])
            .err(),
        Some(ModelError::InvalidCell(member))
    );
    let ticket = doc.begin_calculation(original.version())?;
    assert_eq!(
        doc.publish_calculation(ticket, [(member, Number(4.0))])
            .err(),
        Some(ModelError::InvalidCell(member))
    );
    let mut ticket = doc.begin_calculation(original.version())?;
    assert_eq!(
        ticket.mark_pending([owner, member]),
        Err(ModelError::InvalidCell(member))
    );
    assert_eq!(
        ticket.withdraw(member),
        Err(ModelError::InvalidCell(member))
    );
    let unchanged = doc.publish_calculation(ticket, [])?;
    assert_eq!(unchanged.pending_formulas().count(), 0);
    assert_eq!(unchanged.confirmed_result(member), Some(&Number(2.0)));
    assert!(!doc.needs_write(&unchanged)?);
    let scalar = doc.publish_calculation(
        doc.begin_calculation(unchanged.version())?,
        [(owner, Number(5.0))],
    )?;
    assert_eq!(scalar.spill(owner), None);
    assert_eq!(scalar.result(member), None);
    assert_eq!(original.confirmed_result(member), Some(&Number(2.0)));
    Ok(())
}
