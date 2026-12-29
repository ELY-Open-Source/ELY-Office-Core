use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{
    Affinity, BatchEdit, CalculatedValue, Capability, Cell, CellAddress, CellRange, ChangeKind,
    DiagnosticKind, Document, Drawing, EditTarget, Location, Model, ModelError, Object, Shape,
    Snapshot, Style, StyleId, Table,
};

fn text(target: EditTarget, bytes: Range<usize>, value: &str) -> BatchEdit<'_> {
    BatchEdit::Text {
        target,
        bytes,
        value,
    }
}

fn style(target: EditTarget, style: Option<StyleId>) -> BatchEdit<'static> {
    BatchEdit::Style { target, style }
}

fn unchanged(doc: &Document, base: &Snapshot) -> Result<(), ModelError> {
    let live = doc.snapshot()?;
    assert_eq!(live.version(), base.version());
    assert_eq!(live.previous_version(), base.previous_version());
    assert_eq!(live.kind(), base.kind());
    assert_eq!(live.content_id(), base.content_id());
    assert_eq!(live.changes(), base.changes());
    assert_eq!(live.model().order(), base.model().order());
    for &id in base.model().order() {
        assert_eq!(live.model().object(id)?, base.model().object(id)?);
        assert_eq!(
            live.model().object_style(id)?,
            base.model().object_style(id)?
        );
    }
    Ok(())
}

#[test]
fn failure_at_item_999_preserves_all_cells_the_save_point_and_redo() -> Result<(), ModelError> {
    let mut model = Model::default();
    let format = model.insert_style(Style::default())?;
    let mut grid = Table::new(1000, 1).unwrap();
    grid.set(
        998,
        0,
        Cell {
            text: "L".into(),
            style: Some(format),
            ..Cell::default()
        },
    )
    .unwrap();
    grid.set(
        999,
        0,
        Cell {
            text: "e\u{301}!".into(),
            ..Cell::default()
        },
    )
    .unwrap();
    let original = Object::Table(grid);
    let table = model.insert(original.clone())?;
    let marker = model.insert(Object::Paragraph("a".into()))?;
    let address = |row| CellAddress {
        table,
        row,
        column: 0,
    };
    let cell = |row| EditTarget::Cell(address(row));
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(CellRange {
            table,
            first_row: 998,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        }),
    )?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let saved = doc.edit(initial.version(), |tx| {
        tx.replace(marker, Object::Paragraph("b".into()))
    })?;
    doc.mark_saved(&saved)?;
    let pending = doc.edit(saved.version(), |tx| {
        tx.replace(marker, Object::Paragraph("c".into()))
    })?;
    let mut base = doc.undo(pending.version())?;
    let anchor = base.anchor_utf8(cell(0), 0, Affinity::After)?;
    let mut foreign = Model::default();
    let absent = foreign.insert(Object::Paragraph("z".into()))?;
    let missing = foreign.insert_style(Style::default())?;
    let denied = ModelError::Restricted {
        object: Some(table),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    };
    let mut edits: Vec<_> = (0..998).map(|row| text(cell(row), 0..0, "x")).collect();
    for (last, error) in [
        (text(cell(998), 0..1, "x"), denied),
        (text(cell(998), 0..1, "L"), denied),
        (style(cell(998), None), denied),
        (style(cell(998), Some(format)), denied),
        (
            text(cell(1000), 0..0, "x"),
            ModelError::InvalidCell(address(1000)),
        ),
        (text(cell(999), 0..5, "x"), ModelError::InvalidLocation),
        (text(cell(999), 0..1, "x"), ModelError::InvalidLocation),
        (
            text(EditTarget::Object(absent), 0..0, "x"),
            ModelError::MissingObject(absent),
        ),
        (
            style(cell(999), Some(missing)),
            ModelError::MissingStyle(missing),
        ),
    ] {
        edits.push(last);
        assert_eq!(edits.len(), 999);
        assert_eq!(doc.edit_batch(base.version(), &edits).err(), Some(error));
        edits.truncate(998);
        unchanged(&doc, &base)?;
        let live = doc.snapshot()?;
        assert_eq!(live.content_id(), saved.content_id());
        assert_eq!(live.model().object(table)?, &original);
        assert_eq!(live.resolve_utf8(&anchor)?, 0);
        assert_eq!(doc.saved_revision()?, saved.version().revision);
        assert!(!doc.is_modified()?);
        assert!(!doc.needs_write(&live)?);
        let redone = doc.redo(live.version())?;
        assert_eq!(redone.content_id(), pending.content_id());
        assert_eq!(
            redone.model().object(marker)?,
            &Object::Paragraph("c".into())
        );
        assert_eq!(redone.model().object(table)?, &original);
        base = doc.undo(redone.version())?;
    }

    edits.push(text(cell(999), 0..3, "y"));
    let applied = doc.edit_batch(base.version(), &edits)?;
    assert_eq!(applied.version().revision, base.version().revision + 1);
    assert_eq!(applied.changes().cells.len(), 999);
    for row in 0..998 {
        assert_eq!(cell(row).text(applied.model())?, "x");
    }
    assert_eq!(cell(998).text(applied.model())?, "L");
    assert_eq!(cell(999).text(applied.model())?, "y!");
    assert_eq!(applied.resolve_utf8(&anchor)?, 1);
    assert_eq!(base.model().object(table)?, &original);
    assert!(doc.is_modified()?);
    assert_eq!(
        doc.redo(applied.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    let undone = doc.undo(applied.version())?;
    assert_eq!(undone.content_id(), saved.content_id());
    assert_eq!(undone.model().object(table)?, &original);
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(undone.version())?.content_id(),
        initial.content_id()
    );
    Ok(())
}

#[test]
fn mixed_targets_use_original_offsets_and_share_one_history_entry() -> Result<(), ModelError> {
    let mut model = Model::default();
    let format = model.insert_style(Style::default())?;
    let id = model.insert(Object::Paragraph("ab中de".into()))?;
    model.set_style(id, Some(format))?;
    let paragraph = EditTarget::Object(id);
    let drawing = model.insert(Object::Drawing(Drawing {
        left_emu: 10,
        top_emu: 20,
        width_emu: 30,
        height_emu: 40,
        shape: Shape::TextBox("AB".into()),
    }))?;
    let box_text = EditTarget::Object(drawing);
    let mut grid = Table::new(1, 3).unwrap();
    let merged = Cell {
        text: "xy".into(),
        column_span: 2,
        ..Cell::default()
    };
    grid.set(0, 0, merged.clone()).unwrap();
    let original = Object::Table(grid.clone());
    let table = model.insert(original.clone())?;
    let [a, b] = [0, 2].map(|column| CellAddress {
        table,
        row: 0,
        column,
    });
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let middle = base.anchor_utf8(paragraph, 2, Affinity::After)?;
    let edits = [
        text(paragraph, 5..7, "Q"),
        style(EditTarget::Cell(a), Some(format)),
        text(box_text, 1..1, "!"),
        text(paragraph, 1..2, "β"),
        style(paragraph, None),
        text(EditTarget::Cell(a), 1..2, "z"),
        text(paragraph, 0..1, "xy"),
        style(EditTarget::Cell(b), Some(format)),
    ];
    let edited = doc.edit_batch(base.version(), &edits)?;
    assert_eq!(edited.kind(), ChangeKind::Edit);
    assert_eq!(edited.previous_version(), base.version());
    assert_eq!(edited.version().revision, 1);
    assert_eq!(
        edited.changes().updated,
        BTreeSet::from([id, drawing, table])
    );
    assert_eq!(edited.changes().cells, BTreeSet::from([a, b]));
    grid.set(
        0,
        0,
        Cell {
            text: "xz".into(),
            style: Some(format),
            ..merged
        },
    )
    .unwrap();
    grid.set(
        0,
        2,
        Cell {
            style: Some(format),
            ..Cell::default()
        },
    )
    .unwrap();
    let expected = Object::Table(grid);
    let undone = doc.undo(edited.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    assert_eq!(
        doc.undo(undone.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), edited.content_id());
    assert_eq!(redone.version().revision, 3);
    for snapshot in [&edited, &redone] {
        assert_eq!(paragraph.text(snapshot.model())?, "xyβ中Q");
        assert_eq!(snapshot.model().object_style(id)?, None);
        assert_eq!(box_text.text(snapshot.model())?, "A!B");
        assert_eq!(snapshot.model().object(table)?, &expected);
        assert_eq!(snapshot.resolve_utf8(&middle)?, 4);
    }
    for snapshot in [&base, &undone] {
        assert_eq!(paragraph.text(snapshot.model())?, "ab中de");
        assert_eq!(snapshot.model().object_style(id)?, Some(format));
        assert_eq!(box_text.text(snapshot.model())?, "AB");
        assert_eq!(snapshot.model().object(table)?, &original);
        assert_eq!(snapshot.resolve_utf8(&middle)?, 2);
    }
    Ok(())
}

#[test]
fn invalid_ranges_and_duplicate_styles_reject_the_whole_batch() -> Result<(), ModelError> {
    let mut model = Model::default();
    let format = model.insert_style(Style::default())?;
    let target = EditTarget::Object(model.insert(Object::Paragraph("abc".into()))?);
    let mut grid = Table::new(1, 2).unwrap();
    grid.set(
        0,
        0,
        Cell {
            column_span: 2,
            ..Cell::default()
        },
    )
    .unwrap();
    let table = model.insert(Object::Table(grid))?;
    let [a, covered] = [0, 1].map(|column| CellAddress {
        table,
        row: 0,
        column,
    });
    let cell = EditTarget::Cell(a);
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let end = target.text(base.model())?.len();
    let invalid = ModelError::InvalidLocation;
    for (edits, error) in [
        (vec![], invalid),
        (vec![text(target, end..0, "x")], invalid),
        (
            vec![text(target, 1..3, "x"), text(target, 0..2, "y")],
            invalid,
        ),
        (
            vec![text(target, 1..1, "x"), text(target, 1..1, "y")],
            invalid,
        ),
        (
            vec![text(target, 1..2, "x"), text(target, 1..1, "y")],
            invalid,
        ),
        (
            vec![text(target, 0..0, "long"), text(target, 3..5, "y")],
            invalid,
        ),
        (vec![text(EditTarget::Object(table), 0..0, "x")], invalid),
        (
            vec![style(target, None), style(target, Some(format))],
            invalid,
        ),
        (
            vec![style(cell, None), style(cell, Some(format))],
            ModelError::DuplicateCell(a),
        ),
        (
            vec![
                text(target, 0..1, "x"),
                style(EditTarget::Cell(covered), None),
            ],
            ModelError::InvalidCell(covered),
        ),
    ] {
        assert_eq!(doc.edit_batch(base.version(), &edits).err(), Some(error));
        unchanged(&doc, &base)?;
    }
    assert_eq!(
        doc.undo(base.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn unchanged_values_leave_sparse_cells_and_both_history_stacks_alone() -> Result<(), ModelError> {
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph("abc".into()))?);
    let grid = Object::Table(Table::new(1, 1).unwrap());
    let table = model.insert(grid.clone())?;
    let cell = EditTarget::Cell(CellAddress {
        table,
        row: 0,
        column: 0,
    });
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let edited = doc.edit_batch(base.version(), &[text(target, 0..3, "x")])?;
    let undone = doc.undo(edited.version())?;
    let same = doc.edit_batch(
        undone.version(),
        &[
            text(target, 0..3, "abc"),
            style(target, None),
            text(cell, 0..0, ""),
            style(cell, None),
        ],
    )?;
    assert_eq!(same.content_id(), base.content_id());
    assert_eq!(same.model().object(table)?, &grid);
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&same)?);
    assert_eq!(
        doc.undo(same.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    assert_eq!(doc.redo(same.version())?.content_id(), edited.content_id());
    Ok(())
}

#[test]
fn a_batch_checks_the_document_and_all_version_counters() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("a".into()))?;
    let cell = CellAddress {
        table: model.insert(Object::Table(Table::new(1, 1).unwrap()))?,
        row: 0,
        column: 0,
    };
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let other = Document::new(Model::default())?;
    let edits = [text(EditTarget::Object(id), 0..1, "b")];
    assert_eq!(
        doc.edit_batch(other.snapshot()?.version(), &edits).err(),
        Some(ModelError::WrongDocument)
    );
    let refreshed = doc.invalidate_external(base.version())?;
    assert_eq!(
        doc.edit_batch(base.version(), &edits).err(),
        Some(ModelError::StaleExternal {
            expected: 0,
            actual: 1
        })
    );
    let round = doc.begin_calculation(refreshed.version())?;
    let value = CalculatedValue::Number(42.0);
    let calculated = doc.publish_calculation(round, [(cell, value.clone())])?;
    assert_eq!(
        doc.edit_batch(refreshed.version(), &edits).err(),
        Some(ModelError::StaleCalculation {
            expected: 0,
            actual: 1
        })
    );
    unchanged(&doc, &calculated)?;
    let edited = doc.edit_batch(calculated.version(), &edits)?;
    assert_eq!(
        doc.edit_batch(calculated.version(), &edits).err(),
        Some(ModelError::StaleRevision {
            expected: 0,
            actual: 1
        })
    );
    unchanged(&doc, &edited)?;
    assert_eq!(doc.snapshot()?.result(cell), Some(&value));
    Ok(())
}

#[test]
fn a_forbidden_style_change_also_blocks_the_allowed_text_edit() -> Result<(), ModelError> {
    let mut model = Model::default();
    let format = model.insert_style(Style::default())?;
    let target = EditTarget::Object(model.insert(Object::Paragraph("abc".into()))?);
    model.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let edits = [text(target, 0..1, "x"), style(target, Some(format))];
    assert_eq!(
        doc.edit_batch(base.version(), &edits).err(),
        Some(ModelError::Restricted {
            object: None,
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedStructure,
        })
    );
    unchanged(&doc, &base)?;
    let edited = doc.edit_batch(base.version(), &edits[..1])?;
    assert_eq!(target.text(edited.model())?, "xbc");
    Ok(())
}

#[test]
fn a_read_only_document_rejects_even_an_unchanged_batch() -> Result<(), ModelError> {
    let mut model = Model::default();
    let locked = EditTarget::Object(model.insert(Object::Paragraph("a".into()))?);
    let doc = Document::new_read_only(model)?;
    let base = doc.snapshot()?;
    assert_eq!(
        doc.edit_batch(base.version(), &[text(locked, 0..1, "a")])
            .err(),
        Some(ModelError::ReadOnly)
    );
    unchanged(&doc, &base)
}
