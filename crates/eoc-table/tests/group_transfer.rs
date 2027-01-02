use std::collections::BTreeSet;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, FormulaKind, FormulaRegion,
    ModelError, Object, ObjectId, Snapshot, Transaction,
};
use eoc_table::{
    calculation::{Calculator, Command, DataTable},
    edit::{
        Axis, Resize, fill, merge, resize, set_array_formula, set_number_format, set_value, split,
    },
    eval::Context,
    remap::{copy_range, move_range, permute_rows},
    structured,
    workbook::{add_sheet, new_workbook, table},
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

fn formula(text: &str) -> CellValue {
    CellValue::Formula(text.into())
}

fn imported(
    tx: &mut Transaction<'_>,
    range: CellRange,
    kind: FormulaKind,
) -> Result<(), ModelError> {
    let mut draft = table(tx.model(), range.table)?.clone();
    let mut groups = draft.formula_regions().to_vec();
    groups.push(FormulaRegion {
        rows: range.first_row..range.first_row + range.row_count,
        columns: range.first_column..range.first_column + range.column_count,
        kind,
    });
    draft.set_formula_regions(groups).unwrap();
    tx.replace(range.table, Object::Table(draft))
}

fn calculate(doc: &Document, calculator: &mut Calculator) -> Snapshot {
    let context = Context {
        now: 45_000.,
        seed: 7,
        cell_limit: 256,
    };
    let report = calculator
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            Command::Edit,
            context,
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report.snapshot
}

#[test]
fn fixed_groups_shift_as_a_unit_and_do_not_allow_a_cut_through_implicit_members()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let original = area(id, 2, 1, 2, 2);
    let base = doc.edit(initial.version(), |tx| {
        set_array_formula(tx, original, "=A3+$A3+A$1+$A$1")?;
        set_value(tx, at(id, 0, 6), formula("=C4"))
    })?;
    for (axis, index, op) in [
        (Axis::Rows, 3, Resize::Insert),
        (Axis::Rows, 2, Resize::Delete),
        (Axis::Columns, 2, Resize::Insert),
        (Axis::Columns, 2, Resize::Delete),
    ] {
        assert!(
            doc.edit(base.version(), |tx| resize(tx, id, axis, index, 1, op))
                .is_err()
        );
    }
    let member = area(id, 3, 2, 1, 1);
    for result in [
        doc.edit(base.version(), |tx| move_range(tx, member, at(id, 6, 5))),
        doc.edit(base.version(), |tx| {
            copy_range(tx, area(id, 5, 5, 1, 1), at(id, 3, 2))
        }),
        doc.edit(base.version(), |tx| {
            move_range(tx, area(id, 5, 5, 1, 1), at(id, 2, 1))
        }),
        doc.edit(base.version(), |tx| permute_rows(tx, original, &[3, 2])),
        doc.edit(base.version(), |tx| merge(tx, area(id, 3, 2, 1, 2))),
    ] {
        assert!(result.is_err());
    }
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert_eq!(
        table(doc.snapshot()?.model(), id)?,
        table(base.model(), id)?
    );

    let inserted = doc.edit(base.version(), |tx| {
        resize(tx, id, Axis::Rows, 1, 2, Resize::Insert)?;
        resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)
    })?;
    let updated = table(inserted.model(), id)?;
    assert_eq!(updated.formula_regions()[0].range(id), area(id, 4, 2, 2, 2));
    assert_eq!(updated.formula_kind(5, 3), Some(&FormulaKind::Array));
    assert_eq!(updated.formula(4, 2), Some("=B5+$B5+B$1+$B$1"));
    assert_eq!(updated.formula(0, 7), Some("=D6"));
    let removed = doc.edit(inserted.version(), |tx| {
        resize(tx, id, Axis::Rows, 4, 2, Resize::Delete)
    })?;
    assert!(table(removed.model(), id)?.formula_regions().is_empty());
    assert_eq!(table(removed.model(), id)?.formula(0, 7), Some("=#REF!"));
    let undone = doc.undo(removed.version())?;
    assert_eq!(table(undone.model(), id)?, updated);
    let redone = doc.redo(undone.version())?;
    assert_eq!(table(redone.model(), id)?, table(removed.model(), id)?);
    Ok(())
}

#[test]
fn cross_sheet_copy_and_move_retain_array_bounds_and_distinguish_member_references()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let source = area(a, 2, 1, 2, 2);
    let base = doc.edit(initial.version(), |tx| {
        let b = add_sheet(tx, "S 2")?;
        set_value(tx, at(b, 0, 0), formula("=Sheet1!$C4"))?;
        set_array_formula(tx, source, "=A3+$A3+A$1+$A$1")
    })?;
    let b = base.model().order()[1];
    let copy = doc.edit(base.version(), |tx| copy_range(tx, source, at(b, 4, 4)))?;
    let dest = table(copy.model(), b)?;
    assert_eq!(dest.formula_regions()[0].range(b), area(b, 4, 4, 2, 2));
    assert_eq!(dest.formula(4, 4), Some("=D5+$A5+D$1+$A$1"));
    assert_eq!(dest.formula(0, 0), Some("=Sheet1!$C4"));
    assert_eq!(table(copy.model(), a)?, table(base.model(), a)?);

    let moved = doc.edit(copy.version(), |tx| move_range(tx, source, at(b, 4, 4)))?;
    let dest = table(moved.model(), b)?;
    assert!(table(moved.model(), a)?.formula_regions().is_empty());
    assert_eq!(dest.formula_regions().len(), 1);
    assert_eq!(dest.formula_kind(5, 5), Some(&FormulaKind::Array));
    assert_eq!(
        dest.formula(4, 4),
        Some("=Sheet1!A3+Sheet1!$A3+Sheet1!A$1+Sheet1!$A$1")
    );
    assert_eq!(dest.formula(0, 0), Some("='S 2'!$F6"));

    let overlap = doc.edit(moved.version(), |tx| {
        move_range(tx, area(b, 4, 4, 2, 2), at(b, 5, 4))
    })?;
    let dest = table(overlap.model(), b)?;
    assert_eq!(dest.formula_regions()[0].range(b), area(b, 5, 4, 2, 2));
    assert_eq!(dest.formula(0, 0), Some("='S 2'!$F7"));
    let cleared = doc.edit(overlap.version(), |tx| {
        copy_range(tx, area(a, 0, 0, 2, 2), at(b, 5, 4))
    })?;
    assert!(table(cleared.model(), b)?.formula_regions().is_empty());
    assert_eq!(table(cleared.model(), b)?.value(5, 4), CellValue::Blank);
    Ok(())
}

#[test]
fn shared_members_expand_before_copy_cut_and_interior_resize_while_an_override_survives()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let source = area(a, 2, 2, 3, 1);
    let base = doc.edit(initial.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_value(tx, at(a, 2, 2), formula("=A3+$A3+A$1+$A$1+Sheet1!A3"))?;
        set_value(tx, at(a, 3, 2), CellValue::Number(17.))?;
        set_value(tx, at(a, 4, 2), formula("=A5+$A5+A$1+$A$1+Sheet1!A5"))?;
        imported(
            tx,
            source,
            FormulaKind::Shared {
                index: 4,
                master: (2, 2),
                members: BTreeSet::from([(2, 2), (4, 2)]),
            },
        )
    })?;
    let b = base.model().order()[1];
    let copied = doc.edit(base.version(), |tx| copy_range(tx, source, at(b, 4, 4)))?;
    let target = table(copied.model(), b)?;
    assert_eq!(target.formula(4, 4), Some("=C5+$A5+C$1+$A$1+Sheet1!C5"));
    assert_eq!(target.value(5, 4), CellValue::Number(17.));
    assert_eq!(target.formula(6, 4), Some("=C7+$A7+C$1+$A$1+Sheet1!C7"));
    assert_eq!(table(copied.model(), a)?, table(base.model(), a)?);

    let cut = doc.edit(copied.version(), |tx| {
        move_range(tx, area(a, 4, 2, 1, 1), at(b, 8, 6))
    })?;
    assert_eq!(
        table(cut.model(), b)?.formula(8, 6),
        Some("=Sheet1!A5+Sheet1!$A5+Sheet1!A$1+Sheet1!$A$1+Sheet1!A5")
    );
    let old = table(cut.model(), a)?;
    assert!(old.formula_regions().is_empty());
    assert_eq!(old.formula(2, 2), Some("=A3+$A3+A$1+$A$1+Sheet1!A3"));
    assert_eq!(old.value(3, 2), CellValue::Number(17.));
    assert_eq!(old.value(4, 2), CellValue::Blank);

    let restored = doc.undo(cut.version())?;
    let changed = doc.edit(restored.version(), |tx| {
        resize(tx, a, Axis::Rows, 3, 1, Resize::Insert)
    })?;
    let old = table(changed.model(), a)?;
    assert!(old.formula_regions().is_empty());
    assert_eq!(old.value(4, 2), CellValue::Number(17.));
    assert_eq!(old.formula(5, 2), Some("=A6+$A6+A$1+$A$1+Sheet1!A6"));
    assert_eq!(
        table(changed.model(), b)?.formula(6, 4),
        Some("=C7+$A7+C$1+$A$1+Sheet1!C8")
    );
    Ok(())
}

#[test]
fn dynamic_results_shrink_to_the_anchor_when_blocked_and_follow_an_anchor_only_move()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let source = area(a, 2, 2, 3, 2);
    let anchor = at(a, 2, 2);
    let base = doc.edit(initial.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_value(tx, at(a, 1, 0), CellValue::Number(7.))?;
        set_value(tx, anchor, formula("=_xlfn.SEQUENCE(3,2,A2)"))?;
        set_value(tx, at(a, 0, 7), formula("=SUM(C3#)"))?;
        imported(tx, source, FormulaKind::Dynamic)
    })?;
    let b = base.model().order()[1];
    let mut engine = Calculator::default();
    let first = calculate(&doc, &mut engine);
    assert_eq!(first.spill(anchor), Some(source));
    assert_eq!(
        first.confirmed_result(at(a, 0, 7)),
        Some(&CalculatedValue::Number(57.))
    );

    let merged = doc.edit(first.version(), |tx| merge(tx, area(a, 3, 3, 1, 2)))?;
    assert_eq!(
        table(merged.model(), a)?.formula_regions()[0].range(a),
        area(a, 2, 2, 1, 1)
    );
    let blocked = calculate(&doc, &mut engine);
    assert!(blocked.spill(anchor).is_none());
    assert_eq!(
        blocked.confirmed_result(anchor),
        Some(&CalculatedValue::Error("#SPILL!".into()))
    );
    doc.edit(blocked.version(), |tx| split(tx, at(a, 3, 3)))?;
    let restored = calculate(&doc, &mut engine);
    assert_eq!(restored.spill(anchor), Some(source));
    assert_eq!(
        restored.confirmed_result(at(a, 4, 3)),
        Some(&CalculatedValue::Number(12.))
    );

    let original = doc.undo(restored.version())?;
    let original = doc.undo(original.version())?;
    assert_eq!(
        table(original.model(), a)?.formula_regions()[0].range(a),
        source
    );
    let moved = doc.edit(original.version(), |tx| {
        move_range(tx, area(a, 2, 2, 1, 1), at(b, 4, 1))
    })?;
    let old = table(moved.model(), a)?;
    assert!(old.formula_regions().is_empty());
    assert_eq!(old.formula(0, 7), Some("=SUM('S2'!B5#)"));
    let new = table(moved.model(), b)?;
    assert_eq!(new.formula_regions()[0].range(b), area(b, 4, 1, 1, 1));
    assert_eq!(new.formula(4, 1), Some("=_xlfn.SEQUENCE(3,2,Sheet1!A2)"));
    let shifted = doc.edit(moved.version(), |tx| {
        resize(tx, a, Axis::Rows, 1, 1, Resize::Insert)
    })?;
    let new = table(shifted.model(), b)?;
    assert_eq!(new.formula_kind(4, 1), Some(&FormulaKind::Dynamic));
    assert_eq!(new.formula(4, 1), Some("=_xlfn.SEQUENCE(3,2,Sheet1!A3)"));
    let result = calculate(&doc, &mut engine);
    assert_eq!(result.spill(at(b, 4, 1)), Some(area(b, 4, 1, 3, 2)));
    assert_eq!(
        result.confirmed_result(at(a, 0, 7)),
        Some(&CalculatedValue::Number(57.))
    );
    assert_eq!(
        result.confirmed_result(at(b, 6, 2)),
        Some(&CalculatedValue::Number(12.))
    );
    Ok(())
}

#[test]
fn moving_a_full_dynamic_group_and_overwriting_a_cached_member_never_erase_new_data()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let block = area(a, 2, 2, 2, 2);
    let base = doc.edit(initial.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_value(tx, at(a, 2, 2), formula("=SEQUENCE(2,2)"))?;
        set_value(tx, at(a, 0, 0), CellValue::Number(99.))?;
        imported(tx, block, FormulaKind::Dynamic)
    })?;
    let b = base.model().order()[1];
    let copied = doc.edit(base.version(), |tx| copy_range(tx, block, at(b, 8, 8)))?;
    assert_eq!(
        table(copied.model(), b)?.formula_regions()[0].range(b),
        area(b, 8, 8, 2, 2)
    );
    let moved = doc.edit(copied.version(), |tx| {
        move_range(tx, block, at(b, 2, 2))?;
        copy_range(tx, area(a, 0, 0, 1, 1), at(b, 3, 3))
    })?;
    assert!(table(moved.model(), a)?.formula_regions().is_empty());
    let target = table(moved.model(), b)?;
    assert_eq!(target.formula_regions()[0].range(b), area(b, 2, 2, 1, 1));
    assert_eq!(target.formula_regions()[1].range(b), area(b, 8, 8, 2, 2));
    assert_eq!(target.value(3, 3), CellValue::Number(99.));
    let calculated = calculate(&doc, &mut Calculator::default());
    assert_eq!(
        calculated.confirmed_result(at(b, 2, 2)),
        Some(&CalculatedValue::Error("#SPILL!".into()))
    );
    assert_eq!(calculated.spill(at(b, 8, 8)), Some(area(b, 8, 8, 2, 2)));
    assert_eq!(
        table(calculated.model(), b)?.value(3, 3),
        CellValue::Number(99.)
    );
    let inserted = doc.edit(calculated.version(), |tx| {
        resize(tx, b, Axis::Columns, 9, 1, Resize::Insert)
    })?;
    assert_eq!(
        table(inserted.model(), b)?.formula_regions()[1].range(b),
        area(b, 8, 8, 1, 1)
    );
    let deleted = doc.edit(inserted.version(), |tx| {
        resize(tx, b, Axis::Rows, 8, 1, Resize::Delete)
    })?;
    assert_eq!(table(deleted.model(), b)?.formula_regions().len(), 1);
    assert_eq!(
        table(deleted.model(), b)?.value(3, 3),
        CellValue::Number(99.)
    );
    Ok(())
}

#[test]
fn a_data_table_requires_the_template_and_local_inputs_in_the_draft_before_publication()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let spec = DataTable {
        results: area(a, 1, 1, 2, 2),
        row_input: Some(at(a, 0, 5)),
        column_input: Some(at(a, 0, 6)),
    };
    let base = doc.edit(initial.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_value(tx, at(a, 0, 0), formula("=$F$1+$G$1"))?;
        for (r, c, n) in [
            (0, 1, 1.),
            (0, 2, 2.),
            (1, 0, 10.),
            (2, 0, 20.),
            (0, 5, 4.),
            (0, 6, 8.),
        ] {
            set_value(tx, at(a, r, c), CellValue::Number(n))?;
        }
        spec.insert(tx)
    })?;
    let b = base.model().order()[1];
    for failure in [
        doc.edit(base.version(), |tx| {
            copy_range(tx, spec.results, at(b, 2, 2))
        }),
        doc.edit(base.version(), |tx| {
            move_range(tx, area(a, 0, 0, 3, 3), at(b, 4, 1))
        }),
        doc.edit(base.version(), |tx| {
            move_range(tx, area(a, 2, 2, 1, 1), at(b, 4, 1))
        }),
        doc.edit(base.version(), |tx| {
            copy_range(tx, area(b, 0, 0, 1, 1), at(a, 1, 2))
        }),
        doc.edit(base.version(), |tx| {
            resize(tx, a, Axis::Rows, 1, 1, Resize::Insert)
        }),
        doc.edit(base.version(), |tx| {
            resize(tx, a, Axis::Columns, 0, 1, Resize::Delete)
        }),
        doc.edit(base.version(), |tx| {
            resize(tx, a, Axis::Columns, 5, 1, Resize::Delete)
        }),
    ] {
        assert!(failure.is_err());
    }
    assert_eq!(doc.snapshot()?.version(), base.version());
    for id in [a, b] {
        assert_eq!(
            table(doc.snapshot()?.model(), id)?,
            table(base.model(), id)?
        );
    }
    let copied = doc.edit(base.version(), |tx| {
        copy_range(tx, area(a, 0, 0, 3, 3), at(b, 4, 1))
    })?;
    let dest = area(b, 5, 2, 2, 2);
    let local = DataTable {
        results: dest,
        row_input: Some(at(b, 0, 5)),
        column_input: Some(at(b, 0, 6)),
    };
    assert_eq!(DataTable::from_sheet(copied.model(), dest), Ok(local));
    let moved = doc.edit(copied.version(), |tx| {
        move_range(tx, area(a, 0, 0, 3, 7), at(b, 4, 1))
    })?;
    let adjusted = DataTable {
        results: dest,
        row_input: Some(at(b, 4, 6)),
        column_input: Some(at(b, 4, 7)),
    };
    assert!(table(moved.model(), a)?.formula_regions().is_empty());
    assert_eq!(DataTable::from_sheet(moved.model(), dest), Ok(adjusted));
    assert_eq!(
        table(moved.model(), b)?.formula(5, 2),
        Some("=TABLE($G$5,$H$5)")
    );
    let first = calculate(&doc, &mut Calculator::default());
    assert_eq!(
        first.confirmed_result(at(b, 6, 3)),
        Some(&CalculatedValue::Number(22.))
    );
    let shifted = doc.edit(first.version(), |tx| {
        resize(tx, b, Axis::Rows, 4, 1, Resize::Insert)?;
        resize(tx, b, Axis::Columns, 0, 1, Resize::Insert)
    })?;
    assert_eq!(
        table(shifted.model(), b)?.formula(6, 3),
        Some("=TABLE($H$6,$I$6)")
    );
    assert_eq!(
        table(shifted.model(), b)?.formula_regions()[0].range(b),
        area(b, 6, 3, 2, 2)
    );
    let again = calculate(&doc, &mut Calculator::default());
    assert_eq!(
        again.confirmed_result(at(b, 7, 4)),
        Some(&CalculatedValue::Number(22.))
    );
    let restored = doc.undo(again.version())?;
    assert_eq!(DataTable::from_sheet(restored.model(), dest), Ok(adjusted));
    Ok(())
}

#[test]
fn a_fill_to_the_left_or_up_leaves_its_source_as_it_was() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let before = doc.edit(initial.version(), |tx| {
        for (column, value) in [(5, 1.), (6, 2.), (7, 3.)] {
            set_value(tx, at(a, 5, column), CellValue::Number(value))?;
        }
        set_value(tx, at(a, 6, 7), formula("=H6"))?;
        set_array_formula(tx, area(a, 6, 5, 1, 2), "=F6:G6")
    })?;
    let source = area(a, 5, 5, 2, 3);
    let filled = doc.edit(before.version(), |tx| {
        fill(tx, source, area(a, 5, 1, 2, 7), 14)?;
        fill(tx, area(a, 5, 1, 2, 7), area(a, 4, 1, 3, 7), 21)
    })?;
    let (old, new) = (table(before.model(), a)?, table(filled.model(), a)?);
    for row in 5..7 {
        for column in 5..8 {
            assert_eq!(new.value(row, column), old.value(row, column));
        }
    }
    let line = |row| -> Vec<_> { (1..8).map(|column| new.value(row, column)).collect() };
    let n = CellValue::Number;
    assert_eq!(line(5), [n(3.), n(1.), n(2.), n(3.), n(1.), n(2.), n(3.)]);
    for (row, column, text) in [
        (6, 1, "=B6"),
        (6, 2, "=C6:D6"),
        (4, 1, "=B4"),
        (4, 2, "=C4:D4"),
        (4, 7, "=H4"),
    ] {
        assert_eq!(new.formula(row, column), Some(text));
    }
    assert_eq!(new.formula_regions().len(), 4);
    Ok(())
}

#[test]
fn array_fill_tiles_across_sheets_checks_both_edges_and_shifts_only_relative_axes()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let source = area(a, 2, 1, 2, 2);
    let before = doc.edit(initial.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_array_formula(tx, source, "=A3+$A3+A$1+$A$1+Sheet1!A3")?;
        set_number_format(tx, at(a, 3, 2), Some("0.00".into()))
    })?;
    let b = before.model().order()[1];
    let tiles = area(b, 4, 4, 4, 4);
    assert!(matches!(
        doc.edit(before.version(), |tx| fill(tx, source, tiles, 15)),
        Err(ModelError::ResourceLimit)
    ));
    for target in [area(b, 4, 4, 3, 4), area(b, 4, 4, 4, 3)] {
        assert!(
            matches!(doc.edit(before.version(), |tx| fill(tx, source, target, 16)), Err(ModelError::InvalidRange(r)) if r == source)
        );
    }
    assert!(
        doc.edit(before.version(), |tx| fill(
            tx,
            area(a, 2, 1, 1, 2),
            tiles,
            16
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    let filled = doc.edit(before.version(), |tx| fill(tx, source, tiles, 16))?;
    let result = table(filled.model(), b)?;
    assert_eq!(table(filled.model(), a)?, table(before.model(), a)?);
    assert_eq!(result.formula_regions().len(), 4);
    for (r, c, expression) in [
        (4, 4, "=D5+$A5+D$1+$A$1+Sheet1!D5"),
        (4, 6, "=F5+$A5+F$1+$A$1+Sheet1!F5"),
        (6, 4, "=D7+$A7+D$1+$A$1+Sheet1!D7"),
        (6, 6, "=F7+$A7+F$1+$A$1+Sheet1!F7"),
    ] {
        assert_eq!(result.formula(r, c), Some(expression));
        assert_eq!(
            result.formula_region(r + 1, c + 1).unwrap().range(b),
            area(b, r, c, 2, 2)
        );
        assert_eq!(result.formula_kind(r + 1, c + 1), Some(&FormulaKind::Array));
        assert_eq!(result.number_format(r + 1, c + 1), Some("0.00"));
    }
    let blank = area(a, 0, 0, 1, 1);
    assert!(
        doc.edit(filled.version(), |tx| fill(
            tx,
            blank,
            area(b, 4, 4, 3, 4),
            12
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), filled.version());
    let cleared = doc.edit(filled.version(), |tx| {
        fill(tx, blank, area(b, 4, 4, 2, 2), 4)
    })?;
    assert_eq!(table(cleared.model(), b)?.formula_regions().len(), 3);
    assert_eq!(table(cleared.model(), b)?.value(4, 4), CellValue::Blank);
    let undo = doc.undo(cleared.version())?;
    assert_eq!(table(undo.model(), b)?, result);
    let redo = doc.redo(undo.version())?;
    assert_eq!(table(redo.model(), b)?, table(cleared.model(), b)?);
    Ok(())
}

#[test]
fn fill_repeats_a_complete_what_if_table_and_fails_if_its_template_is_missing()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let data = DataTable {
        results: area(a, 2, 2, 1, 2),
        row_input: Some(at(a, 0, 0)),
        column_input: None,
    };
    let original = doc.edit(initial.version(), |tx| {
        add_sheet(tx, "S2")?;
        set_value(tx, at(a, 0, 0), CellValue::Number(7.))?;
        set_value(tx, at(a, 1, 2), CellValue::Number(3.))?;
        set_value(tx, at(a, 1, 3), CellValue::Number(5.))?;
        set_value(tx, at(a, 2, 1), formula("=$A$1*2"))?;
        data.insert(tx)
    })?;
    let b = original.model().order()[1];
    assert!(
        doc.edit(original.version(), |tx| fill(
            tx,
            data.results,
            area(b, 2, 2, 1, 2),
            2
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), original.version());
    let block = area(a, 1, 1, 2, 3);
    let filled = doc.edit(original.version(), |tx| {
        fill(tx, block, area(b, 4, 4, 4, 6), 24)
    })?;
    let grid = table(filled.model(), b)?;
    assert_eq!(grid.formula_regions().len(), 4);
    let result = calculate(&doc, &mut Calculator::default());
    for r in [5, 7] {
        for c in [5, 8] {
            assert_eq!(grid.formula(r, c - 1), Some("=$A$1*2"));
            assert_eq!(grid.formula(r, c), Some("=TABLE($A$1,)"));
            let spec = DataTable {
                results: area(b, r, c, 1, 2),
                row_input: Some(at(b, 0, 0)),
                column_input: None,
            };
            assert_eq!(
                DataTable::from_sheet(result.model(), spec.results),
                Ok(spec)
            );
            assert_eq!(
                result.confirmed_result(at(b, r, c)),
                Some(&CalculatedValue::Number(6.))
            );
            assert_eq!(
                result.confirmed_result(at(b, r, c + 1)),
                Some(&CalculatedValue::Number(10.))
            );
        }
    }
    assert!(
        doc.edit(result.version(), |tx| fill(
            tx,
            area(a, 0, 0, 1, 1),
            area(b, 5, 4, 1, 1),
            1
        ))
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), result.version());
    assert_eq!(table(doc.snapshot()?.model(), b)?, grid);
    Ok(())
}

#[test]
fn grouped_formulas_cannot_be_transferred_or_tiled_inside_a_structured_table()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let fixed = area(a, 1, 0, 2, 2);
    let spill = area(a, 1, 4, 2, 2);
    let base = doc.edit(initial.version(), |tx| {
        let b = add_sheet(tx, "S2")?;
        set_value(tx, at(b, 0, 0), CellValue::Text("A".into()))?;
        set_value(tx, at(b, 0, 1), CellValue::Text("B".into()))?;
        structured::create(tx, area(b, 0, 0, 3, 2), "TabA")?;
        set_array_formula(tx, fixed, "=SEQUENCE(2,2)")?;
        set_value(tx, at(a, 1, 4), formula("=SEQUENCE(2,2)"))?;
        imported(tx, spill, FormulaKind::Dynamic)
    })?;
    let b = base.model().order()[1];
    let target = area(b, 1, 0, 2, 2);
    for source in [fixed, spill] {
        assert!(
            doc.edit(base.version(), |tx| fill(tx, source, target, 4))
                .is_err()
        );
        assert!(
            doc.edit(base.version(), |tx| copy_range(tx, source, at(b, 1, 0)))
                .is_err()
        );
        assert!(
            doc.edit(base.version(), |tx| move_range(tx, source, at(b, 1, 0)))
                .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), base.version());
    }
    let first = doc.edit(base.version(), |tx| fill(tx, spill, area(b, 4, 2, 3, 3), 9))?;
    let target = table(first.model(), b)?;
    assert_eq!(
        target.structured_tables(),
        table(base.model(), b)?.structured_tables()
    );
    assert_eq!(target.formula_regions().len(), 4);
    assert_eq!(target.formula_regions()[0].range(b), area(b, 4, 2, 2, 2));
    for (r, c) in [(4, 4), (6, 2), (6, 4)] {
        assert_eq!(
            target.formula_region(r, c).unwrap().range(b),
            area(b, r, c, 1, 1)
        );
    }
    Ok(())
}
