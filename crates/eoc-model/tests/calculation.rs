use std::collections::BTreeSet;

use eoc_model::CalculatedValue::Number;
use eoc_model::{
    Cell, CellAddress, CellRange, ChangeKind, ChangeSet, Chart, ChartKind, Document, Model,
    ModelError, Object, ObjectId, Series, Snapshot, Style, Table, Version,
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
    Object::Chart(Chart {
        title: String::new(),
        series: vec![Series {
            name: "x".into(),
            kind: ChartKind::Line,
            values: CellRange {
                table,
                first_row: 0,
                first_column,
                row_count: 2,
                column_count: 1,
            },
        }],
    })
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
            cells: BTreeSet::from([a, b]),
            invalidated: BTreeSet::from([table, left, right]),
            ..ChangeSet::default()
        }
    );

    let partial = calculate(&doc, &[(a, 5.0)])?;
    assert_eq!(
        partial.changes(),
        &ChangeSet {
            cells: BTreeSet::from([a]),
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
