use std::sync::Arc;

use eoc_model::{
    CellAddress, CellRange, CellValue, Document, ModelError, ObjectId, PivotField, PivotFunction,
    PivotLayout, PivotMeasure, Snapshot,
};
use eoc_table::{
    edit::{
        Axis::{Columns, Rows},
        Resize::{Delete, Insert},
        resize, set_value,
    },
    pivot::{self, Status},
    workbook::{add_sheet, new_workbook, protect_sheet, table},
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(start: CellAddress, rows: u32) -> CellRange {
    CellRange {
        table: start.table,
        first_row: start.row,
        first_column: start.column,
        row_count: rows,
        column_count: 2,
    }
}

fn create(same_sheet: bool) -> (Document, Snapshot, CellRange, CellAddress) {
    let doc = new_workbook().unwrap();
    let blank = doc.snapshot().unwrap();
    let sheet = blank.model().order()[0];
    let initial = doc
        .edit(blank.version(), |tx| {
            if !same_sheet {
                add_sheet(tx, "Sheet2")?;
            }
            set_value(tx, at(sheet, 3, 2), CellValue::Text("K".into()))?;
            set_value(tx, at(sheet, 3, 3), CellValue::Text("N".into()))?;
            for (row, key, n) in [(4, "A", 4.), (5, "B", 3.), (6, "A", 2.)] {
                set_value(tx, at(sheet, row, 2), CellValue::Text(key.into()))?;
                set_value(tx, at(sheet, row, 3), CellValue::Number(n))?;
            }
            Ok(())
        })
        .unwrap();
    let owner = initial.model().order()[usize::from(!same_sheet)];
    let source = area(at(sheet, 3, 2), 4);
    let anchor = at(owner, 10, 6);
    let mut layout = PivotLayout::new("Pivot", source, anchor);
    layout.rows.push(PivotField::new(0));
    layout
        .values
        .push(PivotMeasure::new(1, PivotFunction::Sum, "N"));
    let saved = pivot::create(&doc, &initial, layout).unwrap();
    (doc, saved, source, anchor)
}

fn sum(snapshot: &Snapshot, anchor: CellAddress) -> CellValue {
    let output = pivot::get(snapshot, anchor).unwrap().output;
    table(snapshot.model(), anchor.table).unwrap().value(
        output.first_row + output.row_count - 1,
        output.first_column + 1,
    )
}

#[test]
fn independent_translation_of_source_and_report_reuses_the_cache_and_survives_history() {
    let (doc, snapshot, source, anchor) = create(false);
    let saved = pivot::get(&snapshot, anchor).unwrap();
    let moved = doc
        .edit(snapshot.version(), |tx| {
            resize(tx, source.table, Rows, 3, 2, Insert)?;
            resize(tx, source.table, Columns, 2, 1, Insert)?;
            resize(tx, anchor.table, Rows, 10, 1, Insert)?;
            resize(tx, anchor.table, Columns, 4, 2, Insert)
        })
        .unwrap();
    let new = at(anchor.table, 11, 8);
    let shifted = pivot::get(&moved, new).unwrap();
    assert_eq!(shifted.layout.source, area(at(source.table, 5, 3), 4));
    assert_eq!(shifted.output, area(new, 4));
    assert!(Arc::ptr_eq(&saved.cache, &shifted.cache));
    assert!(pivot::get(&moved, anchor).is_err());
    assert_eq!(pivot::status(&moved, new), Ok(Status::Current));
    assert_eq!(sum(&moved, new), CellValue::Number(9.));
    assert_eq!(
        table(moved.model(), anchor.table).unwrap().value(10, 6),
        CellValue::Blank
    );
    let undo = doc.undo(moved.version()).unwrap();
    assert_eq!(pivot::get(&undo, anchor).unwrap(), saved);
    let redo = doc.redo(undo.version()).unwrap();
    assert_eq!(pivot::get(&redo, new).unwrap(), shifted);
    let returned = doc
        .edit(redo.version(), |tx| {
            resize(tx, source.table, Rows, 3, 2, Delete)?;
            resize(tx, source.table, Columns, 2, 1, Delete)?;
            resize(tx, anchor.table, Rows, 10, 1, Delete)?;
            resize(tx, anchor.table, Columns, 4, 2, Delete)
        })
        .unwrap();
    assert_eq!(pivot::get(&returned, anchor).unwrap(), saved);
    assert_eq!(pivot::status(&returned, anchor), Ok(Status::Current));
    assert_eq!(sum(&returned, anchor), CellValue::Number(9.));
}

#[test]
fn inserted_and_deleted_data_rows_mark_the_source_changed_until_refresh() {
    let (doc, snapshot, source, anchor) = create(false);
    let first = pivot::get(&snapshot, anchor).unwrap();
    let expanded = doc
        .edit(snapshot.version(), |tx| {
            resize(tx, source.table, Rows, 5, 1, Insert)?;
            set_value(tx, at(source.table, 5, 2), CellValue::Text("A".into()))?;
            set_value(tx, at(source.table, 5, 3), CellValue::Number(5.))
        })
        .unwrap();
    let old = pivot::get(&expanded, anchor).unwrap();
    assert_eq!(old.layout.source.row_count, 5);
    assert!(Arc::ptr_eq(&old.cache, &first.cache));
    assert_eq!(old.cache.len(), 3);
    assert_eq!(sum(&expanded, anchor), CellValue::Number(9.));
    assert_eq!(
        pivot::status(&expanded, anchor),
        Ok(Status::SourceChanged(at(source.table, 5, 2)))
    );
    let updated = pivot::refresh(&doc, &expanded, anchor).unwrap();
    assert_eq!(sum(&updated, anchor), CellValue::Number(14.));
    assert_eq!(pivot::status(&updated, anchor), Ok(Status::Current));
    let reduced = doc
        .edit(updated.version(), |tx| {
            resize(tx, source.table, Rows, 6, 3, Delete)
        })
        .unwrap();
    let stale = pivot::get(&reduced, anchor).unwrap();
    assert_eq!(stale.layout.source.row_count, 3);
    assert_eq!(stale.cache.len(), 4);
    assert_eq!(sum(&reduced, anchor), CellValue::Number(14.));
    assert!(matches!(
        pivot::status(&reduced, anchor),
        Ok(Status::SourceChanged(_))
    ));
    let fresh = pivot::refresh(&doc, &reduced, anchor).unwrap();
    assert_eq!(sum(&fresh, anchor), CellValue::Number(9.));
    assert_eq!(pivot::get(&fresh, anchor).unwrap().cache.len(), 2);
    assert_eq!(pivot::status(&fresh, anchor), Ok(Status::Current));
    let undo = doc.undo(fresh.version()).unwrap();
    assert_eq!(pivot::get(&undo, anchor).unwrap(), stale);
}

#[test]
fn same_sheet_resize_accounts_for_both_rectangles_and_their_exclusive_endpoints() {
    let (doc, snapshot, source, anchor) = create(true);
    let sheet = source.table;
    let shifted = doc
        .edit(snapshot.version(), |tx| {
            resize(tx, sheet, Rows, 7, 1, Insert)?;
            resize(tx, sheet, Columns, 4, 2, Insert)?;
            resize(tx, sheet, Rows, 15, 1, Delete)?;
            resize(tx, sheet, Columns, 10, 1, Insert)
        })
        .unwrap();
    let new = at(sheet, 11, 8);
    assert_eq!(pivot::get(&shifted, new).unwrap().layout.source, source);
    assert_eq!(pivot::status(&shifted, new), Ok(Status::Current));
    let inner = doc
        .edit(shifted.version(), |tx| {
            resize(tx, sheet, Rows, 4, 1, Insert)
        })
        .unwrap();
    let report = at(sheet, 12, 8);
    let moved = pivot::get(&inner, report).unwrap();
    assert_eq!(moved.layout.source.row_count, 5);
    assert_eq!(moved.output, area(report, 4));
    assert!(Arc::ptr_eq(
        &moved.cache,
        &pivot::get(&snapshot, anchor).unwrap().cache
    ));
    assert_eq!(sum(&inner, report), CellValue::Number(9.));
    assert_eq!(
        pivot::status(&inner, report),
        Ok(Status::SourceChanged(at(sheet, 4, 2)))
    );
    let restored = doc
        .edit(inner.version(), |tx| resize(tx, sheet, Rows, 4, 1, Delete))
        .unwrap();
    assert_eq!(
        pivot::get(&restored, new).unwrap(),
        pivot::get(&shifted, new).unwrap()
    );
}

#[test]
fn unsupported_field_header_or_output_changes_are_rejected_as_one_edit() {
    let (doc, snapshot, source, anchor) = create(false);
    let before = pivot::get(&snapshot, anchor).unwrap();
    for (sheet, axis, pos, count, op) in [
        (source.table, Columns, 2, 2, Delete),
        (source.table, Columns, 1, 4, Delete),
        (source.table, Rows, 2, 2, Delete),
        (source.table, Rows, 4, 3, Delete),
        (anchor.table, Rows, 11, 1, Insert),
        (anchor.table, Columns, 7, 1, Insert),
        (anchor.table, Rows, 9, 2, Delete),
        (anchor.table, Columns, 6, 2, Delete),
    ] {
        let result = doc.edit(snapshot.version(), |tx| {
            set_value(tx, at(source.table, 0, 0), CellValue::Number(7.))?;
            resize(tx, sheet, axis, pos, count, op)
        });
        assert!(matches!(result, Err(ModelError::InvalidRange(_))));
        let current = doc.snapshot().unwrap();
        assert_eq!(current.version(), snapshot.version());
        assert_eq!(pivot::get(&current, anchor).unwrap(), before);
        assert_eq!(
            table(current.model(), source.table).unwrap().value(0, 0),
            CellValue::Blank
        );
    }
    let locked = doc
        .edit(snapshot.version(), |tx| {
            protect_sheet(tx, anchor.table, true)
        })
        .unwrap();
    assert!(
        doc.edit(locked.version(), |tx| resize(
            tx,
            source.table,
            Rows,
            3,
            1,
            Insert
        ))
        .is_err()
    );
    let unrelated = doc
        .edit(locked.version(), |tx| {
            resize(tx, source.table, Rows, 7, 1, Insert)
        })
        .unwrap();
    assert_eq!(pivot::get(&unrelated, anchor).unwrap(), before);
}

#[test]
fn a_source_gets_wider_or_narrower_while_the_report_stays_until_a_refresh() {
    let (doc, snapshot, source, anchor) = create(false);
    let before = pivot::get(&snapshot, anchor).unwrap();
    let mut base = snapshot.clone();
    for (pos, count, op, first, columns, lines, values) in [
        (3, 1, Insert, 2, 3, 1, 1),
        (2, 1, Delete, 2, 1, 0, 1),
        (1, 2, Delete, 1, 1, 0, 1),
        (3, 2, Delete, 2, 1, 1, 0),
    ] {
        let resized = doc
            .edit(base.version(), |tx| {
                resize(tx, source.table, Columns, pos, count, op)
            })
            .unwrap();
        let after = pivot::get(&resized, anchor).unwrap();
        let own = after.layout.source;
        assert_eq!((own.first_column, own.column_count), (first, columns));
        assert_eq!(after.layout.width, 2);
        assert_eq!(after.output, before.output);
        assert!(Arc::ptr_eq(&after.cache, &before.cache));
        assert_ne!(pivot::status(&resized, anchor), Ok(Status::Current));
        let fresh = pivot::refresh(&doc, &resized, anchor).unwrap();
        let layout = &pivot::get(&fresh, anchor).unwrap().layout;
        assert_eq!(layout.width, columns);
        assert_eq!((layout.rows.len(), layout.values.len()), (lines, values));
        assert_eq!(pivot::status(&fresh, anchor), Ok(Status::Current));
        base = doc.undo(fresh.version()).unwrap();
        base = doc.undo(base.version()).unwrap();
        assert_eq!(base.content_id(), snapshot.content_id());
    }
}

#[test]
fn dependent_reports_keep_the_other_formula_rewrites_in_the_same_plan() {
    let (doc, snapshot, source, anchor) = create(false);
    let original = pivot::get(&snapshot, anchor).unwrap();
    let mut layout = original.layout.clone();
    layout.name = "Pivot2".into();
    layout.anchor.row = 20;
    let second = layout.anchor;
    let both = pivot::create(&doc, &snapshot, layout).unwrap();
    let base = doc
        .edit(both.version(), |tx| {
            set_value(
                tx,
                at(anchor.table, 0, 8),
                CellValue::Formula("=Sheet1!D5".into()),
            )
        })
        .unwrap();
    let shifted = doc
        .edit(base.version(), |tx| {
            resize(tx, source.table, Rows, 3, 2, Insert)
        })
        .unwrap();
    let report = table(shifted.model(), anchor.table).unwrap();
    assert_eq!(report.formula(0, 8), Some("=Sheet1!D7"));
    assert_eq!(report.pivots().len(), 2);
    for site in [anchor, second] {
        let before = pivot::get(&base, site).unwrap();
        let after = pivot::get(&shifted, site).unwrap();
        assert_eq!(after.layout.source, area(at(source.table, 5, 2), 4));
        assert_eq!(after.output, before.output);
        assert!(Arc::ptr_eq(&after.cache, &before.cache));
        assert_eq!(pivot::status(&shifted, site), Ok(Status::Current));
    }
}
