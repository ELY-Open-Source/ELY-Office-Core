use eoc_model::{
    CalculatedValue, Capability, CellAddress, CellDirection, CellKind, CellRange, CellValue,
    ModelError, Object, ObjectId, SheetProtection, SheetVisibility, WORKSHEET_COLUMNS,
    WORKSHEET_ROWS,
};
use eoc_table::{edit::*, workbook::*};

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn range(table: ObjectId, r: u32, c: u32, h: u32, w: u32) -> CellRange {
    CellRange {
        table,
        first_row: r,
        first_column: c,
        row_count: h,
        column_count: w,
    }
}

#[test]
fn last_cell_allocates_one_block_and_display_does_not_determine_the_type() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let last = cell(id, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
    let number = doc.edit(initial.version(), |tx| {
        set_value(tx, last, CellValue::Number(0.0))
    })?;
    let t = table(number.model(), id)?;
    assert_eq!((t.rows(), t.columns()), (1_048_576, 16_384));
    assert_eq!(t.allocated_blocks(), 1);
    assert_eq!(t.cells().count(), 1);
    assert_eq!(
        t.indexed_cells(CellKind::Number).collect::<Vec<_>>(),
        [(1048575, 16383)]
    );
    assert_eq!(table(initial.model(), id)?.allocated_blocks(), 0);
    let round = doc.begin_calculation(number.version())?;
    let computed = doc.publish_calculation(round, [(last, CalculatedValue::Number(0.0))])?;
    let text = doc.edit(computed.version(), |tx| {
        set_value(tx, last, CellValue::Text("0".into()))
    })?;
    assert!(text.changes().cells.contains(&last));
    assert!(text.result(last).is_none());
    let mixed = doc.edit(text.version(), |tx| {
        for (i, value) in [
            CellValue::Blank,
            CellValue::Text(String::new()),
            CellValue::Error("#DIV/0!".into()),
            CellValue::Boolean(false),
            CellValue::Formula("=1/0".into()),
            CellValue::Number(0.0),
        ]
        .into_iter()
        .enumerate()
        {
            set_value(tx, cell(id, 64, i as u32), value)?;
        }
        Ok(())
    })?;
    let t = table(mixed.model(), id)?;
    assert_eq!(t.allocated_blocks(), 2);
    assert_eq!(t.formatted_cells().count(), 0);
    for (i, kind) in [
        CellKind::Blank,
        CellKind::Text,
        CellKind::Error,
        CellKind::Boolean,
        CellKind::Formula,
        CellKind::Number,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(t.cell_kind(64, i as u32), kind);
        assert_eq!(t.indexed_cells(kind).next(), Some((64, i as u32)));
    }
    assert_eq!(t.value(64, 0), CellValue::Blank);
    assert_eq!(t.value(64, 1), CellValue::Text(String::new()));
    assert_eq!(t.value(last.row, last.column), CellValue::Text("0".into()));
    assert!(
        doc.edit(mixed.version(), |tx| resize(
            tx,
            id,
            Axis::Columns,
            0,
            1,
            Resize::Insert
        ))
        .is_err()
    );
    assert!(
        doc.edit(mixed.version(), |tx| set_value(
            tx,
            last,
            CellValue::Number(f64::INFINITY)
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), mixed.version());
    Ok(())
}

#[test]
fn rename_copy_delete_scope_and_external_references_follow_stable_sheet_ids()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let created = doc.edit(start.version(), |tx| {
        let second = add_sheet(tx, "S 2")?;
        set_value(tx, cell(second, 0, 0), CellValue::Number(4.0))?;
        define_name(tx, None, "Tax", "=Sheet1!A1")?;
        define_name(tx, Some(second), "Tax", "=A1*2")?;
        tx.set_workbook_link("1", "file:///tmp/book.xlsx")?;
        set_value(
            tx,
            cell(id, 0, 0),
            CellValue::Formula("='S 2'!Tax+'S 2'!$A1+'[1]S 2'!B2".into()),
        )?;
        rename_sheet(tx, second, "O'Brien")?;
        let third = copy_sheet(tx, second, "S3")?;
        set_value(tx, cell(third, 0, 0), CellValue::Number(9.0))?;
        move_sheet(tx, third, 0)?;
        set_visibility(tx, third, SheetVisibility::VeryHidden)
    })?;
    let m = created.model();
    let (third, second) = (m.order()[0], m.order()[2]);
    assert_eq!(m.sheet_by_name("o'brien"), Some(second));
    assert_eq!(
        m.sheet(third).unwrap().visibility,
        SheetVisibility::VeryHidden
    );
    assert_eq!(
        table(m, id)?.formula(0, 0),
        Some("='O''Brien'!Tax+'O''Brien'!$A1+'[1]S 2'!B2")
    );
    assert_eq!(m.workbook_link("1"), Some("file:///tmp/book.xlsx"));
    assert_eq!(m.resolve_name(id, "tax")?.unwrap().sheet, None);
    assert_eq!(m.resolve_name(third, "TAX")?.unwrap().sheet, Some(third));
    assert_eq!(table(m, second)?.value(0, 0), CellValue::Number(4.0));
    assert_eq!(table(m, third)?.value(0, 0), CellValue::Number(9.0));
    assert!(matches!(
        doc.edit(created.version(), |tx| rename_sheet(tx, id, "s3")),
        Err(ModelError::NameConflict)
    ));
    let confirm = removal(&created, second)?;
    assert_eq!(
        confirm.impacts(),
        &[
            SheetImpact::Formula(cell(id, 0, 0)),
            SheetImpact::Name {
                sheet: Some(second),
                name: "Tax".into()
            }
        ]
    );
    let deleted = confirm.confirm(&doc)?;
    assert_eq!(
        table(deleted.model(), id)?.formula(0, 0),
        Some("=#REF!+#REF!+'[1]S 2'!B2")
    );
    assert!(deleted.model().defined_name(Some(second), "Tax").is_none());
    assert!(removal(&deleted, id).is_err());
    assert!(confirm.confirm(&doc).is_err());
    let undone = doc.undo(deleted.version())?;
    assert!(confirm.confirm(&doc).is_err());
    assert_eq!(undone.model().sheet_by_name("O'BRIEN"), Some(second));
    assert_eq!(table(undone.model(), id)?, table(m, id)?);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.model().order(), &[third, id]);
    Ok(())
}

#[test]
fn three_dimensional_ranges_report_interior_removal_and_shrink_at_the_endpoints()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let sheets = doc.edit(start.version(), |tx| {
        for name in ["S1", "S2", "S3"] {
            add_sheet(tx, name)?;
        }
        set_value(
            tx,
            cell(id, 0, 0),
            CellValue::Formula("=SUM(S1:S3!A1,S3:S1!B1)".into()),
        )?;
        define_name(tx, None, "AllYears", "=SUM(S1:S3!C1)")
    })?;
    let order = sheets.model().order();
    let pending = removal(&sheets, order[2])?;
    assert_eq!(pending.impacts().len(), 2);
    let middle = pending.confirm(&doc)?;
    assert_eq!(
        table(middle.model(), id)?.formula(0, 0),
        Some("=SUM(S1:S3!A1,S3:S1!B1)")
    );
    let restored = doc.undo(middle.version())?;
    let first = removal(&restored, order[1])?.confirm(&doc)?;
    assert_eq!(
        table(first.model(), id)?.formula(0, 0),
        Some("=SUM('S2:S3'!A1,'S3:S2'!B1)")
    );
    assert_eq!(
        first
            .model()
            .defined_name(None, "ALLYEARS")
            .unwrap()
            .formula,
        "=SUM('S2:S3'!C1)"
    );
    Ok(())
}

#[test]
fn merge_protection_checks_the_whole_span_even_for_raw_replacements() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let protected = doc.edit(start.version(), |tx| {
        merge(tx, range(id, 0, 0, 2, 2))?;
        configure(tx, id, |grid| grid.set_locked(0..1, 0..3, false))?;
        protect_sheet(tx, id, true)
    })?;
    assert_eq!(
        protected.model().cell_capability(cell(id, 0, 0))?,
        Capability::ReadOnly
    );
    let raw = doc.edit(protected.version(), |tx| {
        let mut t = table(tx.model(), id)?.clone();
        t.set_value(0, 0, CellValue::Boolean(true)).unwrap();
        tx.replace(id, Object::Table(t))
    });
    assert!(matches!(raw, Err(ModelError::Restricted { .. })));
    assert!(
        doc.edit(protected.version(), |tx| configure(tx, id, |g| g
            .set_locked(1..2, 0..2, false)))
            .is_err()
    );
    let undo = doc.undo(protected.version())?;
    assert_eq!(
        undo.model().sheet(id).unwrap().protection,
        SheetProtection::None
    );
    let again = doc.redo(undo.version())?;
    let accepted = doc.edit(again.version(), |tx| {
        set_value(tx, cell(id, 0, 2), CellValue::Number(3.0))
    })?;
    let rejected = doc.edit(accepted.version(), |tx| {
        set_value(tx, cell(id, 0, 2), CellValue::Number(7.0))?;
        set_value(tx, cell(id, 1, 2), CellValue::Number(1.0))
    });
    assert!(matches!(rejected, Err(ModelError::Restricted { .. })));
    assert_eq!(
        table(doc.snapshot()?.model(), id)?.value(0, 2),
        CellValue::Number(3.0)
    );
    Ok(())
}

#[test]
fn fill_uses_a_snapshot_and_keeps_mixed_references_and_the_merge_anchor() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let source = range(id, 1, 1, 1, 1);
    let built = doc.edit(start.version(), |tx| {
        set_value(
            tx,
            cell(id, 1, 1),
            CellValue::Formula("=$A1+B$2+$C$3".into()),
        )?;
        fill(tx, source, range(id, 1, 1, 3, 2), 6)?;
        set_value(tx, cell(id, 65, 1), CellValue::Number(9.0))?;
        configure(tx, id, |g| {
            g.set_wrap(65..66, 1..2, true)?;
            g.set_direction(65..66, 1..2, CellDirection::RightToLeft)
        })?;
        merge(tx, range(id, 65, 1, 4, 3))
    })?;
    assert_eq!(
        table(built.model(), id)?.formula(3, 2),
        Some("=$A3+C$2+$C$3")
    );
    assert!(matches!(
        doc.edit(built.version(), |tx| fill(
            tx,
            source,
            range(id, 4, 4, 1000, 1000),
            99
        )),
        Err(ModelError::ResourceLimit)
    ));
    let projected = doc.edit(built.version(), |tx| {
        resize(tx, id, Axis::Rows, 64, 3, Resize::Delete)
    })?;
    let t = table(projected.model(), id)?;
    // The value goes with the row that held it, as in Excel.
    assert_eq!(t.value(64, 1), CellValue::Blank);
    assert_eq!(t.cell(64, 1).unwrap().row_span, 2);
    assert!(t.grid().unwrap().is_wrapped(64, 1));
    assert_eq!(
        t.grid().unwrap().direction(64, 1),
        CellDirection::RightToLeft
    );
    assert_eq!(t.rows(), WORKSHEET_ROWS);
    assert!(
        doc.edit(projected.version(), |tx| set_value(
            tx,
            cell(id, 65, 1),
            CellValue::Blank
        ))
        .is_err()
    );
    let unmerged = doc.edit(projected.version(), |tx| split(tx, cell(id, 64, 1)))?;
    assert_eq!(table(unmerged.model(), id)?.merged_cells().count(), 0);
    Ok(())
}
