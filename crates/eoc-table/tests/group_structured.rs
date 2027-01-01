use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, FormulaKind,
    FormulaRegion, ModelError, Object, ObjectId, Snapshot, Transaction,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{Axis, Resize, configure, resize, set_array_formula, set_number_format, set_value},
    eval::Context,
    structured,
    workbook::{add_sheet, copy_sheet, new_workbook, protect_sheet, rename_sheet, table},
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(
    table: ObjectId,
    first_row: u32,
    first_column: u32,
    row_count: u32,
    column_count: u32,
) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column,
        row_count,
        column_count,
    }
}

fn expression(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

fn dynamic(tx: &mut Transaction<'_>, range: CellRange, source: &str) -> Result<(), ModelError> {
    let mut grid = table(tx.model(), range.table)?.clone();
    grid.set_value(range.first_row, range.first_column, expression(source))
        .unwrap();
    let mut groups = grid.formula_regions().to_vec();
    groups.push(FormulaRegion {
        rows: range.first_row..range.first_row + range.row_count,
        columns: range.first_column..range.first_column + range.column_count,
        kind: FormulaKind::Dynamic,
    });
    grid.set_formula_regions(groups).unwrap();
    tx.replace(range.table, Object::Table(grid))
}

fn recalculate(doc: &Document, engine: &mut Calculator) -> Snapshot {
    let settings = Context {
        now: 45_000.,
        seed: 7,
        cell_limit: 1024,
    };
    let report = engine
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            Command::Edit,
            settings,
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert!(engine.pending().is_empty());
    report.snapshot
}

fn sales(tx: &mut Transaction<'_>, sheet: ObjectId) -> Result<u32, ModelError> {
    set_value(tx, at(sheet, 0, 0), CellValue::Text("Qty".into()))?;
    set_value(tx, at(sheet, 0, 1), CellValue::Text("Amount".into()))?;
    set_value(tx, at(sheet, 1, 0), CellValue::Number(2.))?;
    set_value(tx, at(sheet, 2, 0), CellValue::Number(3.))?;
    structured::create(tx, area(sheet, 0, 0, 3, 2), "Sales")
}

#[test]
fn all_exceptions_still_leave_a_template_for_future_rows_after_moving_both_axes()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let sheet = empty.model().order()[0];
    let initial = doc.edit(empty.version(), |tx| {
        let id = sales(tx, sheet)?;
        structured::set_calculated(tx, sheet, id, 2, Some("=A2+$A2+A$2+$E$1+[@Qty]".into()))?;
        set_value(tx, at(sheet, 0, 4), CellValue::Number(2.))?;
        set_value(tx, at(sheet, 2, 4), CellValue::Number(4.))?;
        set_value(tx, at(sheet, 1, 1), CellValue::Number(17.))?;
        set_value(tx, at(sheet, 2, 1), expression("=E3+1"))?;
        set_number_format(tx, at(sheet, 1, 1), Some("0.00".into()))?;
        set_number_format(tx, at(sheet, 3, 1), Some("0.0%".into()))?;
        configure(tx, sheet, |grid| grid.set_bold(2..3, 1..2, true))?;
        let other = add_sheet(tx, "S2")?;
        set_value(tx, at(other, 0, 0), expression("=SUM(Sales[Amount])"))
    })?;
    let other = initial.model().order()[1];
    let previous = initial.model().structured_table("Sales").unwrap().1;
    let changed = doc.edit(initial.version(), |tx| {
        resize(tx, sheet, Axis::Columns, 0, 1, Resize::Insert)?;
        resize(tx, sheet, Axis::Rows, 0, 1, Resize::Insert)?;
        set_value(tx, at(sheet, 4, 1), CellValue::Number(4.))
    })?;
    let t = changed.model().structured_table("Sales").unwrap().1;
    assert_eq!(t.id, previous.id);
    assert_eq!(t.columns[1].id, previous.columns[1].id);
    assert_eq!(t.range(sheet), area(sheet, 1, 1, 4, 2));
    assert_eq!(
        t.columns[1].calculated.as_deref(),
        Some("=B3+$B3+B$3+$F$2+[@Qty]")
    );
    let grid = table(changed.model(), sheet)?;
    assert_eq!(grid.value(2, 2), CellValue::Number(17.));
    assert_eq!(grid.number_format(2, 2), Some("0.00"));
    assert_eq!(grid.formula(3, 2), Some("=F4+1"));
    assert!(grid.grid().unwrap().is_bold(3, 2));
    assert_eq!(grid.formula(4, 2), Some("=B5+$B5+B$3+$F$2+[@Qty]"));
    assert_eq!(
        grid.formula_kind(4, 2),
        Some(&FormulaKind::CalculatedColumn)
    );
    assert_eq!(grid.number_format(4, 2), Some("0.0%"));
    let calculated = recalculate(&doc, &mut Calculator::default());
    assert_eq!(
        calculated.confirmed_result(at(sheet, 4, 2)),
        Some(&Value::Number(16.))
    );
    assert_eq!(
        calculated.confirmed_result(at(other, 0, 0)),
        Some(&Value::Number(38.))
    );
    let restored = doc.undo(calculated.version())?;
    assert_eq!(
        table(restored.model(), sheet)?,
        table(initial.model(), sheet)?
    );
    let redone = doc.redo(restored.version())?;
    assert_eq!(table(redone.model(), sheet)?, grid);
    Ok(())
}

#[test]
fn table_column_and_sheet_renames_preserve_dynamic_sources_and_downstream_spill_references()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let sheet = empty.model().order()[0];
    let initial = doc.edit(empty.version(), |tx| {
        sales(tx, sheet)?;
        let other = add_sheet(tx, "S2")?;
        dynamic(tx, area(other, 0, 0, 2, 1), "=_xlfn.UNIQUE(Sales[Qty])")?;
        set_value(tx, at(other, 0, 7), CellValue::Number(0.))?;
        dynamic(
            tx,
            area(other, 0, 2, 2, 1),
            "=_xlfn.SEQUENCE(2,1,Sheet1!A2+S2!$H$1)",
        )?;
        set_value(tx, at(other, 0, 5), expression("=SUM(A1#)+SUM(C1#)"))
    })?;
    let other = initial.model().order()[1];
    let id = initial.model().structured_table("Sales").unwrap().1.id;
    let mut engine = Calculator::default();
    let first = recalculate(&doc, &mut engine);
    assert_eq!(
        first.confirmed_result(at(other, 0, 5)),
        Some(&Value::Number(10.))
    );
    let renamed = doc.edit(first.version(), |tx| {
        structured::rename_column(tx, sheet, id, 1, "Price")?;
        structured::rename(tx, sheet, id, "SalesNew")
    })?;
    let data = table(renamed.model(), other)?;
    assert_eq!(data.formula(0, 0), Some("=_xlfn.UNIQUE(SalesNew[Price])"));
    assert_eq!(data.formula_kind(0, 0), Some(&FormulaKind::Dynamic));
    assert_eq!(
        data.formula_regions()[0].range(other),
        area(other, 0, 0, 1, 1)
    );
    assert_eq!(
        data.formula_regions()[1].range(other),
        area(other, 0, 2, 2, 1)
    );
    let updated = doc.edit(renamed.version(), |tx| {
        rename_sheet(tx, sheet, "S 3")?;
        set_value(tx, at(sheet, 3, 0), CellValue::Number(4.))
    })?;
    let data = table(updated.model(), other)?;
    assert_eq!(
        data.formula(0, 2),
        Some("=_xlfn.SEQUENCE(2,1,'S 3'!A2+S2!$H$1)")
    );
    assert_eq!(data.formula_kind(0, 2), Some(&FormulaKind::Dynamic));
    assert_eq!(
        data.formula_regions()[1].range(other),
        area(other, 0, 2, 1, 1)
    );
    let result = recalculate(&doc, &mut engine);
    assert_eq!(result.spill(at(other, 0, 0)), Some(area(other, 0, 0, 3, 1)));
    assert_eq!(result.spill(at(other, 0, 2)), Some(area(other, 0, 2, 2, 1)));
    assert_eq!(
        result.confirmed_result(at(other, 0, 5)),
        Some(&Value::Number(14.))
    );
    let copied = doc.edit(result.version(), |tx| {
        let copy = copy_sheet(tx, other, "S 4")?;
        set_value(tx, at(copy, 0, 7), CellValue::Number(10.))
    })?;
    let copy = copied.model().sheet_by_name("S 4").unwrap();
    let data = table(copied.model(), copy)?;
    assert_eq!(
        data.formula(0, 2),
        Some("=_xlfn.SEQUENCE(2,1,'S 3'!A2+'S 4'!$H$1)")
    );
    assert_eq!(data.formula_kind(0, 2), Some(&FormulaKind::Dynamic));
    let result = recalculate(&doc, &mut engine);
    assert_eq!(result.spill(at(copy, 0, 2)), Some(area(copy, 0, 2, 2, 1)));
    assert_eq!(
        result.confirmed_result(at(copy, 0, 5)),
        Some(&Value::Number(34.))
    );
    assert_eq!(
        result.confirmed_result(at(other, 0, 5)),
        Some(&Value::Number(14.))
    );
    Ok(())
}

fn headers(tx: &mut Transaction<'_>, sheet: ObjectId) -> Result<(), ModelError> {
    for (column, title) in [(2, "Qty"), (3, "Price"), (4, "Amount")] {
        set_value(tx, at(sheet, 0, column), CellValue::Text(title.into()))?;
    }
    set_value(tx, at(sheet, 1, 4), CellValue::Number(1.))?;
    set_value(tx, at(sheet, 2, 4), CellValue::Number(2.))
}

#[test]
fn a_growing_table_and_an_intersecting_spill_must_both_release_the_output() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let sheet = empty.model().order()[0];
    let anchor = at(sheet, 3, 0);
    let horizontal = area(sheet, 3, 0, 1, 4);
    let other = at(sheet, 1, 1);
    let independent = area(sheet, 6, 0, 1, 2);
    let input = at(sheet, 0, 1);
    let total = at(sheet, 0, 7);
    let initial = doc.edit(empty.version(), |tx| {
        headers(tx, sheet)?;
        set_value(tx, input, CellValue::Number(1.))?;
        set_value(tx, other, expression("=SEQUENCE(B1,1,11)"))?;
        dynamic(tx, horizontal, "=SEQUENCE(1,4,5)")?;
        dynamic(tx, independent, "=SEQUENCE(1,2)")?;
        set_number_format(tx, at(sheet, 3, 2), Some("0.00".into()))?;
        configure(tx, sheet, |g| g.set_bold(3..4, 3..4, true))?;
        structured::create(tx, area(sheet, 0, 2, 3, 3), "Sales")?;
        set_value(tx, total, expression("=IFERROR(SUM(A4#),0)"))
    })?;
    let id = initial.model().structured_table("Sales").unwrap().1.id;
    let mut engine = Calculator::default();
    let start = recalculate(&doc, &mut engine);
    assert_eq!(start.spill(anchor), Some(horizontal));
    assert_eq!(start.confirmed_result(total), Some(&Value::Number(26.)));

    let extended = doc.edit(start.version(), |tx| {
        set_value(tx, at(sheet, 3, 4), CellValue::Number(3.))
    })?;
    let grid = table(extended.model(), sheet)?;
    assert_eq!(grid.structured_tables()[0].rows, 0..4);
    assert_eq!(
        grid.formula_regions()[0].range(sheet),
        area(sheet, 3, 0, 1, 1)
    );
    assert_eq!(grid.formula_regions()[1].range(sheet), independent);
    let blocked = recalculate(&doc, &mut engine);
    assert_eq!(blocked.spill(anchor), None);
    assert_eq!(
        blocked.confirmed_result(anchor),
        Some(&Value::Error("#SPILL!".into()))
    );
    assert_eq!(blocked.confirmed_result(total), Some(&Value::Number(0.)));
    assert_eq!(blocked.confirmed_result(at(sheet, 3, 3)), None);

    doc.edit(blocked.version(), |tx| {
        set_value(tx, input, CellValue::Number(3.))
    })?;
    let both = recalculate(&doc, &mut engine);
    assert_eq!(both.spill(other), Some(area(sheet, 1, 1, 3, 1)));
    assert_eq!(
        both.confirmed_result(at(sheet, 3, 1)),
        Some(&Value::Number(13.))
    );
    doc.edit(both.version(), |tx| structured::remove(tx, sheet, id))?;
    let one = recalculate(&doc, &mut engine);
    assert_eq!(
        one.confirmed_result(anchor),
        Some(&Value::Error("#SPILL!".into()))
    );
    assert_eq!(
        one.confirmed_result(at(sheet, 3, 1)),
        Some(&Value::Number(13.))
    );
    doc.edit(one.version(), |tx| {
        set_value(tx, input, CellValue::Number(1.))
    })?;
    let restored = recalculate(&doc, &mut engine);
    assert_eq!(restored.spill(anchor), Some(horizontal));
    assert_eq!(
        restored.confirmed_result(at(sheet, 3, 1)),
        Some(&Value::Number(6.))
    );
    assert_eq!(
        restored.confirmed_result(at(sheet, 3, 3)),
        Some(&Value::Number(8.))
    );
    assert_eq!(restored.confirmed_result(total), Some(&Value::Number(26.)));
    let grid = table(restored.model(), sheet)?;
    assert_eq!(grid.value(3, 4), CellValue::Number(3.));
    assert_eq!(grid.number_format(3, 2), Some("0.00"));
    assert!(grid.grid().unwrap().is_bold(3, 3));
    assert_eq!(
        start.confirmed_result(at(sheet, 3, 3)),
        Some(&Value::Number(8.))
    );
    Ok(())
}

#[test]
fn a_calculated_column_never_spills_inside_the_table_but_detaching_allows_its_last_row_to_expand()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let sheet = empty.model().order()[0];
    let before = doc.edit(empty.version(), |tx| {
        let id = sales(tx, sheet)?;
        structured::set_calculated(tx, sheet, id, 2, Some("=SEQUENCE(2,1,[@Qty])".into()))?;
        set_value(tx, at(sheet, 1, 1), CellValue::Number(17.))?;
        set_value(tx, at(sheet, 3, 0), CellValue::Number(4.))?;
        set_number_format(tx, at(sheet, 3, 1), Some("0.00".into()))
    })?;
    let id = before.model().structured_table("Sales").unwrap().1.id;
    let grid = table(before.model(), sheet)?;
    assert_eq!(grid.formula(3, 1), Some("=SEQUENCE(2,1,[@Qty])"));
    assert_eq!(
        grid.formula_kind(3, 1),
        Some(&FormulaKind::CalculatedColumn)
    );
    let mut engine = Calculator::default();
    let blocked = recalculate(&doc, &mut engine);
    for row in [2, 3] {
        assert_eq!(blocked.spill(at(sheet, row, 1)), None);
        assert_eq!(
            blocked.confirmed_result(at(sheet, row, 1)),
            Some(&Value::Error("#SPILL!".into()))
        );
    }
    doc.edit(blocked.version(), |tx| structured::remove(tx, sheet, id))?;
    let free = recalculate(&doc, &mut engine);
    assert_eq!(free.spill(at(sheet, 3, 1)), Some(area(sheet, 3, 1, 2, 1)));
    assert_eq!(
        free.confirmed_result(at(sheet, 4, 1)),
        Some(&Value::Number(5.))
    );
    let grid = table(free.model(), sheet)?;
    assert_eq!(grid.formula_kind(3, 1), Some(&FormulaKind::Ordinary));
    assert_eq!(grid.formula(3, 1), Some("=SEQUENCE(2,1,$A$4)"));
    assert_eq!(grid.number_format(3, 1), Some("0.00"));
    assert_eq!(grid.value(1, 1), CellValue::Number(17.));
    Ok(())
}

#[test]
fn auto_expansion_cannot_cover_an_anchor_a_fixed_group_or_a_protected_row() -> Result<(), ModelError>
{
    for fixed in [false, true] {
        let doc = new_workbook()?;
        let empty = doc.snapshot()?;
        let sheet = empty.model().order()[0];
        let before = doc.edit(empty.version(), |tx| {
            headers(tx, sheet)?;
            if fixed {
                set_array_formula(tx, area(sheet, 3, 0, 1, 4), "=SEQUENCE(1,4)")?;
            } else {
                dynamic(tx, area(sheet, 3, 2, 1, 2), "=SEQUENCE(1,2)")?;
            }
            structured::create(tx, area(sheet, 0, 2, 3, 3), "Sales")?;
            Ok(())
        })?;
        assert!(
            doc.edit(before.version(), |tx| set_value(
                tx,
                at(sheet, 3, 4),
                CellValue::Number(3.)
            ))
            .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert_eq!(
            table(doc.snapshot()?.model(), sheet)?,
            table(before.model(), sheet)?
        );
    }
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let sheet = empty.model().order()[0];
    let locked = doc.edit(empty.version(), |tx| {
        headers(tx, sheet)?;
        dynamic(tx, area(sheet, 3, 0, 1, 4), "=SEQUENCE(1,4)")?;
        structured::create(tx, area(sheet, 0, 2, 3, 3), "Sales")?;
        configure(tx, sheet, |g| g.set_locked(3..4, 4..5, false))?;
        protect_sheet(tx, sheet, true)
    })?;
    assert!(
        doc.edit(locked.version(), |tx| set_value(
            tx,
            at(sheet, 3, 4),
            CellValue::Number(3.)
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), locked.version());
    assert_eq!(
        table(doc.snapshot()?.model(), sheet)?,
        table(locked.model(), sheet)?
    );
    Ok(())
}

#[test]
fn large_headerless_table_covers_two_old_results_without_materializing_their_cells() {
    use eoc_model::{StructuredColumn, StructuredTable, Table, TableError, TableTotal};

    let mut grid = Table::new(1_048_576, 16_384).unwrap();
    let mut groups = Vec::new();
    for (column, count) in [(2, 400_000), (4, 800_000), (7, 1_000_000)] {
        grid.set_value(1, column, expression(&format!("=SEQUENCE({count})")))
            .unwrap();
        groups.push(FormulaRegion {
            rows: 1..1 + count,
            columns: column..column + 1,
            kind: FormulaKind::Dynamic,
        });
    }
    grid.set_formula_regions(groups.clone()).unwrap();
    let t = StructuredTable {
        id: 1,
        name: "Sales".into(),
        rows: 100..900_000,
        first_column: 2,
        columns: [(1, "Qty"), (2, "Price"), (3, "Amount")]
            .map(|(id, name)| StructuredColumn {
                id,
                name: name.into(),
                calculated: None,
                array: false,
                total: TableTotal::None,
                total_array: false,
            })
            .to_vec(),
        header: false,
        totals: false,
        filter: false,
        appearance: None,
    };
    let old = grid.clone();
    let overlap = StructuredTable {
        id: 2,
        name: "SalesNew".into(),
        rows: 600_000..1_000_000,
        ..t.clone()
    };
    assert_eq!(
        grid.set_structured_tables(vec![t.clone(), overlap]),
        Err(TableError::InvalidLayout)
    );
    assert_eq!(grid, old);
    grid.set_structured_tables(vec![t]).unwrap();
    assert_eq!(grid.cells().count(), 3);
    assert_eq!(grid.formula_regions()[0].rows, 1..2);
    assert_eq!(grid.formula_regions()[1].rows, 1..2);
    assert_eq!(grid.formula_regions()[2], groups[2]);
    let shrunk = grid.clone();
    assert_eq!(
        grid.set_formula_regions(groups),
        Err(TableError::InvalidLayout)
    );
    assert_eq!(grid, shrunk);
}
