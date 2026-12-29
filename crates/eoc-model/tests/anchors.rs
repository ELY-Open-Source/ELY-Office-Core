use std::collections::BTreeSet;

use eoc_model::{
    Affinity::{After, Before},
    Capability, Cell, CellAddress, CellRange, DiagnosticKind, Document, Drawing, EditTarget,
    Location, Model, ModelError, Object, Shape, Snapshot, Style, Table, TextAnchor,
};

fn paragraph(text: &str) -> Result<(Document, EditTarget), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(text.into()))?;
    Ok((Document::new(model)?, EditTarget::Object(id)))
}

fn pair(
    snapshot: &Snapshot,
    target: EditTarget,
    byte: usize,
) -> Result<[TextAnchor; 2], ModelError> {
    Ok([
        snapshot.anchor_utf8(target, byte, Before)?,
        snapshot.anchor_utf8(target, byte, After)?,
    ])
}

fn positions(snapshot: &Snapshot, anchors: &[TextAnchor; 2]) -> Result<[usize; 2], ModelError> {
    Ok([
        snapshot.resolve_utf8(&anchors[0])?,
        snapshot.resolve_utf8(&anchors[1])?,
    ])
}

#[test]
fn repeated_prefixes_follow_the_edit_even_when_saved_content_returns() -> Result<(), ModelError> {
    let (doc, target) = paragraph("")?;
    let saved = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "中中")])
    })?;
    doc.mark_saved(&saved)?;
    let start = pair(&saved, target, 0)?;
    let middle = pair(&saved, target, 3)?;
    assert_eq!(middle[0].target(), target);
    assert_eq!(middle[0].affinity(), Before);
    assert_eq!(middle[1].affinity(), After);
    let prefixed = doc.edit(saved.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "中")])
    })?;
    assert_eq!(positions(&prefixed, &start)?, [0, 3]);
    assert_eq!(positions(&prefixed, &middle)?, [6, 6]);
    let from_prefix = pair(&prefixed, target, 6)?;
    let retyped = doc.edit(prefixed.version(), |tx| {
        tx.replace_utf8(target, &[(6..9, "")])
    })?;
    assert!(!doc.is_modified()?);
    assert_eq!(retyped.content_id(), saved.content_id());
    assert_eq!(positions(&retyped, &middle)?, [6, 6]);
    assert_eq!(positions(&saved, &middle)?, [3, 3]);

    let undo = doc.undo(retyped.version())?;
    let fork = doc.undo(undo.version())?;
    assert_eq!(positions(&fork, &from_prefix)?, [3, 3]);
    let appended = doc.edit(fork.version(), |tx| {
        tx.replace_utf8(target, &[(6..6, "中")])
    })?;
    assert_eq!(
        target.text(appended.model())?,
        target.text(prefixed.model())?
    );
    assert_eq!(positions(&appended, &from_prefix)?, [3, 3]);
    assert_eq!(positions(&prefixed, &pair(&appended, target, 3)?)?, [6, 6]);
    assert_eq!(
        doc.redo(appended.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    Ok(())
}

#[test]
fn mixed_text_accepts_only_complete_graphemes_in_utf8() -> Result<(), ModelError> {
    let clusters = ["中", "e\u{301}", "👩🏽\u{200d}💻", "ب\u{64e}", "\r\n"];
    let text = clusters.concat();
    let (doc, target) = paragraph(&text)?;
    let base = doc.snapshot()?;
    let mut start = 0;
    for cluster in clusters {
        let end = start + cluster.len();
        let anchor = base.anchor_utf8(target, start, After)?;
        assert_eq!(base.resolve_utf8(&anchor)?, start);
        for split in start + 1..end {
            assert_eq!(
                base.anchor_utf8(target, split, Before).err(),
                Some(ModelError::InvalidLocation)
            );
            let rejected = doc.edit(base.version(), |tx| {
                tx.replace_utf8(target, &[(start..split, "")])
            });
            assert_eq!(rejected.err(), Some(ModelError::InvalidLocation));
        }
        start = end;
    }
    assert_eq!(positions(&base, &pair(&base, target, start)?)?, [start; 2]);
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert_eq!(
        doc.undo(base.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn a_join_on_either_side_snaps_to_the_outer_grapheme_boundaries() -> Result<(), ModelError> {
    for (text, byte, insert) in [("e!", 1, "\u{301}"), ("\u{301}!", 0, "e")] {
        let (doc, target) = paragraph(text)?;
        let base = doc.snapshot()?;
        let anchors = pair(&base, target, byte)?;
        let joined = doc.edit(base.version(), |tx| {
            tx.replace_utf8(target, &[(byte..byte, insert)])
        })?;
        assert_eq!(target.text(joined.model())?, "e\u{301}!");
        assert_eq!(positions(&joined, &anchors)?, [0, 3]);
        let undone = doc.undo(joined.version())?;
        assert_eq!(positions(&undone, &anchors)?, [byte; 2]);
        assert_eq!(positions(&doc.redo(undone.version())?, &anchors)?, [0, 3]);
    }

    let (doc, target) = paragraph("👩\u{200d}💻")?;
    let joined = doc.snapshot()?;
    let split = doc.edit(joined.version(), |tx| {
        tx.replace(target.object(), Object::Paragraph("👩💻".into()))
    })?;
    let between = pair(&split, target, "👩".len())?;
    assert_eq!(positions(&joined, &between)?, [0, "👩\u{200d}💻".len()]);
    Ok(())
}

#[test]
fn disjoint_edits_keep_the_middle_font_run_and_use_original_offsets() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("a中efz".into()))?;
    model.record_font(id, 1..5, "Middle")?;
    let target = EditTarget::Object(id);
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let middle = pair(&base, target, 4)?;
    let replaced = pair(&base, target, 6)?;
    let edited = doc.edit(base.version(), |tx| {
        tx.replace_utf8(target, &[(0..1, "👩"), (5..7, "V")])
    })?;
    assert_eq!(target.text(edited.model())?, "👩中eV");
    assert_eq!(positions(&edited, &middle)?, [7, 7]);
    assert_eq!(positions(&edited, &replaced)?, [8, 9]);
    let moved = pair(&edited, target, 7)?;
    let undone = doc.undo(edited.version())?;
    assert_eq!(positions(&undone, &moved)?, [4, 4]);
    assert_eq!(target.text(undone.model())?, "a中efz");
    for (snapshot, bytes) in [(&edited, 4..8), (&undone, 1..5)] {
        let diagnostics = snapshot.diagnostics(&Default::default())?;
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(
            diagnostics[0].location,
            Location::Text {
                object: id,
                bytes,
                family: "Middle".into(),
            }
        );
    }
    Ok(())
}

#[test]
fn direct_and_explicit_edits_follow_the_same_text_box_through_moves() -> Result<(), ModelError> {
    let mut model = Model::default();
    let drawing = |text: &str| {
        Object::Drawing(Drawing {
            left_emu: 10,
            top_emu: 20,
            width_emu: 30,
            height_emu: 40,
            shape: Shape::TextBox(text.into()),
        })
    };
    let id = model.insert(drawing("AB"))?;
    let other = model.insert(drawing("AB"))?;
    let target = EditTarget::Object(id);
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let anchors = pair(&base, target, 1)?;
    let untouched = pair(&base, EditTarget::Object(other), 1)?;
    let moved = doc.edit(base.version(), |tx| {
        tx.replace(id, drawing("A中B"))?;
        tx.replace_utf8(target, &[(0..0, "!")])?;
        tx.move_to(id, 1)
    })?;
    assert_eq!(moved.model().order(), [other, id]);
    assert_eq!(moved.model().object(id)?, &drawing("!A中B"));
    assert_eq!(positions(&moved, &anchors)?, [2, 5]);
    assert_eq!(positions(&moved, &untouched)?, [1, 1]);
    let removed = doc.edit(moved.version(), |tx| {
        tx.remove(id)?;
        Ok(())
    })?;
    assert_eq!(
        removed.resolve_utf8(&anchors[0]),
        Err(ModelError::MissingObject(id))
    );
    let restored = doc.undo(removed.version())?;
    assert_eq!(positions(&restored, &anchors)?, [2, 5]);
    let original = doc.undo(restored.version())?;
    assert_eq!(positions(&original, &anchors)?, [1, 1]);
    assert_eq!(original.model().order(), [id, other]);
    Ok(())
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

#[test]
fn replacing_a_sparse_table_tracks_added_removed_and_updated_cell_text() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut grid = Table::new(1_048_576, 16_384).unwrap();
    grid.set(0, 0, cell("AB")).unwrap();
    grid.set(0, 1, cell("AB")).unwrap();
    grid.set(0, 2, cell("AB")).unwrap();
    let table = model.insert(Object::Table(grid.clone()))?;
    let [updated, removed, same, added] = [(0, 0), (0, 1), (0, 2), (1_048_575, 16_383)]
        .map(|(row, column)| CellAddress { table, row, column });
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let changed = pair(&base, EditTarget::Cell(updated), 1)?;
    let erased = pair(&base, EditTarget::Cell(removed), 1)?;
    let stable = pair(&base, EditTarget::Cell(same), 1)?;
    let empty = pair(&base, EditTarget::Cell(added), 0)?;
    grid.set(0, 0, cell("A中B")).unwrap();
    grid.remove(0, 1).unwrap();
    grid.set(added.row, added.column, cell("😃")).unwrap();
    let next = doc.edit(base.version(), |tx| tx.replace(table, Object::Table(grid)))?;
    assert_eq!(
        next.changes().cells,
        BTreeSet::from([added, removed, updated])
    );
    assert_eq!(positions(&next, &changed)?, [1, 4]);
    assert_eq!(positions(&next, &erased)?, [0, 0]);
    assert_eq!(positions(&next, &stable)?, [1, 1]);
    assert_eq!(positions(&next, &empty)?, [0, 4]);
    let from_empty = pair(&next, EditTarget::Cell(removed), 0)?;
    let undo = doc.undo(next.version())?;
    assert_eq!(positions(&undo, &from_empty)?, [0, 2]);
    assert_eq!(positions(&undo, &erased)?, [1, 1]);
    assert_eq!(positions(&undo, &empty)?, [0, 0]);
    Ok(())
}

#[test]
fn cell_edits_preserve_the_merge_style_and_font_range() -> Result<(), ModelError> {
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let merged = Cell {
        row_span: 2,
        column_span: 2,
        style: Some(style),
        ..cell("a中z")
    };
    let mut grid = Table::new(2, 3).unwrap();
    grid.set(0, 0, merged.clone()).unwrap();
    let table = model.insert(Object::Table(grid))?;
    let at = |row, column| CellAddress { table, row, column };
    let first = at(0, 0);
    let target = EditTarget::Cell(first);
    model.record_cell_font(first, 1..4, "Middle")?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let empty = pair(&base, EditTarget::Cell(at(1, 2)), 0)?;
    for invalid in [at(0, 1), at(1, 0), at(1, 1), at(2, 0), at(0, 3)] {
        let bad = EditTarget::Cell(invalid);
        let error = Some(ModelError::InvalidCell(invalid));
        assert_eq!(base.anchor_utf8(bad, 0, After).err(), error);
        let edit = doc.edit(base.version(), |tx| tx.replace_utf8(bad, &[(0..0, "x")]));
        assert_eq!(edit.err(), error);
    }
    let whole = EditTarget::Object(table);
    assert_eq!(
        base.anchor_utf8(whole, 0, Before).err(),
        Some(ModelError::InvalidLocation)
    );
    let invalid = doc.edit(base.version(), |tx| tx.replace_utf8(whole, &[(0..0, "x")]));
    assert_eq!(invalid.err(), Some(ModelError::InvalidLocation));
    let next = doc.edit(base.version(), |tx| {
        tx.replace_utf8(target, &[(0..1, "hi"), (4..5, "")])?;
        tx.replace_utf8(EditTarget::Cell(at(1, 2)), &[(0..0, "文")])
    })?;
    assert_eq!(positions(&next, &empty)?, [0, 3]);
    assert_eq!(next.changes().cells, BTreeSet::from([first, at(1, 2)]));
    let Object::Table(edited) = next.model().object(table)? else {
        unreachable!()
    };
    assert_eq!(
        edited.cell(0, 0),
        Some(&Cell {
            text: "hi中".into(),
            ..merged
        })
    );
    let issues = next.diagnostics(&Default::default())?;
    assert_eq!(issues.len(), 1);
    assert_eq!(
        issues[0].location,
        Location::CellText {
            cell: first,
            bytes: 2..5,
            family: "Middle".into(),
        }
    );
    Ok(())
}

#[test]
fn invalid_batches_leave_the_draft_and_pending_redo_intact() -> Result<(), ModelError> {
    let (doc, target) = paragraph("abc中")?;
    let initial = doc.snapshot()?;
    let anchors = pair(&initial, target, 1)?;
    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(1..1, "X")])
    })?;
    let base = doc.undo(edited.version())?;
    let end = target.text(base.model())?.len();
    let bad = [
        vec![],
        vec![(end..0, "x")],
        vec![(0..2, "x"), (1..3, "y")],
        vec![(2..3, "x"), (0..1, "y")],
        vec![(1..1, "x"), (1..1, "y")],
        vec![(0..1, "x"), (3..4, "y")],
        vec![(0..1, "x"), (4..6, "y")],
        vec![(0..1, "x"), (6..usize::MAX, "y")],
    ];
    for edits in bad {
        let failed = doc.edit(base.version(), |tx| {
            let result = tx.replace_utf8(target, &edits);
            assert_eq!(target.text(tx.model())?, "abc中");
            result
        });
        assert_eq!(failed.err(), Some(ModelError::InvalidLocation));
    }
    let failed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "ok")])?;
        tx.replace_utf8(target, &[(5..6, "")])
    });
    assert_eq!(failed.err(), Some(ModelError::InvalidLocation));
    let current = doc.snapshot()?;
    assert_eq!(current.version(), base.version());
    assert_eq!(current.content_id(), base.content_id());
    assert_eq!(target.text(current.model())?, "abc中");
    assert_eq!(positions(&current, &anchors)?, [1, 1]);
    assert!(!doc.is_modified()?);
    let redone = doc.redo(current.version())?;
    assert_eq!(positions(&redone, &anchors)?, [1, 2]);
    assert_eq!(target.text(redone.model())?, "aXbc中");
    Ok(())
}

#[test]
fn a_protected_cell_rejects_the_transaction_but_allows_its_neighbor() -> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(1, 2).unwrap()))?;
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(CellRange {
            table,
            first_row: 0,
            first_column: 1,
            row_count: 1,
            column_count: 1,
        }),
    )?;
    let [open, locked] = [0, 1].map(|column| {
        EditTarget::Cell(CellAddress {
            table,
            row: 0,
            column,
        })
    });
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let caret = pair(&base, open, 0)?;
    let failed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(open, &[(0..0, "AB")])?;
        tx.replace_utf8(locked, &[(0..0, "X")])
    });
    assert_eq!(
        failed.err(),
        Some(ModelError::Restricted {
            object: Some(table),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), base.version());
    assert_eq!(open.text(current.model())?, "");
    let next = doc.edit(base.version(), |tx| tx.replace_utf8(open, &[(0..0, "Y")]))?;
    assert_eq!(positions(&next, &caret)?, [0, 1]);
    assert_eq!(locked.text(next.model())?, "");
    Ok(())
}

#[test]
fn an_anchor_cannot_cross_document_boundaries() -> Result<(), ModelError> {
    let (left, target) = paragraph("中")?;
    let (right, _) = paragraph("中")?;
    let anchor = left.snapshot()?.anchor_utf8(target, 3, After)?;
    let foreign = right.snapshot()?;
    assert_eq!(
        foreign.resolve_utf8(&anchor),
        Err(ModelError::WrongDocument)
    );
    assert_eq!(
        foreign.anchor_utf8(target, 3, After).err(),
        Some(ModelError::MissingObject(target.object()))
    );
    Ok(())
}
