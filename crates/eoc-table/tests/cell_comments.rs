use eoc_model::{
    CellAddress, CellRange, CellValue, Comment, CommentId, CommentReply, CommentTarget,
    CommentThread, Document, Model, ModelError, Object, ObjectId, SheetProtection, SheetVisibility,
    Snapshot, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS, Worksheet,
};
use eoc_table::{
    edit::{self, Axis, Resize},
    remap::{SortKey, copy_range, move_range, sort_rows},
    workbook::{self, SheetImpact, table},
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(start: CellAddress, row_count: u32, column_count: u32) -> CellRange {
    CellRange {
        table: start.table,
        first_row: start.row,
        first_column: start.column,
        row_count,
        column_count,
    }
}

fn sheet(model: &mut Model, name: &str, cells: Table) -> Result<ObjectId, ModelError> {
    let id = model.insert(Object::Table(cells))?;
    model.set_sheet(
        id,
        Worksheet {
            name: name.into(),
            visibility: SheetVisibility::Visible,
            protection: SheetProtection::None,
        },
    )?;
    Ok(id)
}

fn blank() -> Table {
    Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap()
}

fn root(address: CellAddress, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Cell(address),
        author: "A".into(),
        created_unix_ms: 1_700_000_000_123,
        text: text.into(),
    }
}

fn discussion() -> CommentThread {
    CommentThread {
        resolved: true,
        replies: vec![
            CommentReply {
                author: "B".into(),
                created_unix_ms: 1_700_000_000_234,
                text: "形式".into(),
                parent: None,
            },
            CommentReply {
                author: "C".into(),
                created_unix_ms: 1_700_000_000_345,
                text: "形势".into(),
                parent: Some(0),
            },
        ],
    }
}

fn verify(
    state: &Snapshot,
    id: CommentId,
    address: CellAddress,
    text: &str,
    visible: Option<bool>,
) -> Result<(), ModelError> {
    let model = state.model();
    assert_eq!(model.cell_comment(address), Some(id));
    assert_eq!(model.comment(id)?, &root(address, text));
    assert_eq!(model.cell_note_visible(id)?, visible);
    Ok(())
}

#[test]
fn sorting_rebinds_notes_and_threads_including_sparse_gaps_without_touching_other_columns()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let mut cells = blank();
    for (row, key, text) in [(1, 3., "C"), (2, 1., "A"), (3, 2., "B"), (5, 4., "D")] {
        cells.set_value(row, 0, CellValue::Number(key)).unwrap();
        cells
            .set_value(row, 1, CellValue::Text(text.into()))
            .unwrap();
    }
    let id = sheet(&mut model, "Sheet1", cells)?;
    let a = model.record_cell_note(root(at(id, 1, 1), "C"), true)?;
    let b = model.record_cell_thread(root(at(id, 2, 1), "A"), CommentThread::default())?;
    let c = model.record_cell_thread(root(at(id, 3, 1), "B"), discussion())?;
    let gap = model.record_cell_note(root(at(id, 4, 1), "EOC"), false)?;
    let outside = model.record_cell_note(root(at(id, 1, 2), "ABC"), false)?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let sorted = doc.edit(original.version(), |tx| {
        sort_rows(
            tx,
            area(at(id, 1, 0), 5, 2),
            &[SortKey {
                column: 0,
                descending: false,
            }],
        )
    })?;
    assert_eq!(sorted.changes().comments, [a, b, c, gap].into());
    verify(&sorted, a, at(id, 3, 1), "C", Some(true))?;
    verify(&sorted, b, at(id, 1, 1), "A", None)?;
    verify(&sorted, c, at(id, 2, 1), "B", None)?;
    verify(&sorted, gap, at(id, 5, 1), "EOC", Some(false))?;
    verify(&sorted, outside, at(id, 1, 2), "ABC", Some(false))?;
    assert_eq!(sorted.model().comment_thread(b)?, &CommentThread::default());
    assert_eq!(sorted.model().comment_thread(c)?, &discussion());
    for (row, text) in [(1, "A"), (2, "B"), (3, "C"), (4, "D")] {
        assert_eq!(
            table(sorted.model(), id)?.value(row, 1),
            CellValue::Text(text.into())
        );
    }
    assert!(table(sorted.model(), id)?.cell(5, 1).is_none());
    let undo = doc.undo(sorted.version())?;
    verify(&undo, a, at(id, 1, 1), "C", Some(true))?;
    verify(&undo, c, at(id, 3, 1), "B", None)?;
    let redo = doc.redo(undo.version())?;
    assert!(
        redo.model()
            .cell_comments(id)
            .eq(sorted.model().cell_comments(id))
    );
    assert_eq!(redo.model().comment_thread(c)?, &discussion());
    Ok(())
}

#[test]
fn overlap_and_cross_sheet_moves_keep_ids_and_reject_destruction_of_an_existing_note()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let mut input = blank();
    input.set_value(1, 1, CellValue::Text("B".into())).unwrap();
    input.set_value(1, 2, CellValue::Number(7.)).unwrap();
    let a = sheet(&mut model, "Sheet1", input)?;
    let b = sheet(&mut model, "S2", blank())?;
    let first = model.record_cell_note(root(at(a, 1, 1), "B"), true)?;
    let thread = model.record_cell_thread(root(at(a, 1, 2), "C"), discussion())?;
    let last = model.record_cell_note(root(at(a, 1, 3), "D"), false)?;
    let blocker = model.record_cell_note(root(at(b, 7, 1), "EOC"), false)?;
    let doc = Document::new(model)?;
    let shifted = doc.edit(doc.snapshot()?.version(), |tx| {
        move_range(tx, area(at(a, 1, 1), 1, 3), at(a, 1, 2))
    })?;
    verify(&shifted, first, at(a, 1, 2), "B", Some(true))?;
    verify(&shifted, thread, at(a, 1, 3), "C", None)?;
    verify(&shifted, last, at(a, 1, 4), "D", Some(false))?;
    let source = area(at(a, 1, 2), 1, 3);
    assert_eq!(
        doc.edit(shifted.version(), |tx| {
            tx.edit_note(first, "EOC".into())?;
            move_range(tx, source, at(b, 7, 0))
        })
        .err(),
        Some(ModelError::CommentInUse(blocker))
    );
    assert_eq!(
        doc.edit(shifted.version(), |tx| copy_range(tx, source, at(b, 4, 0)))
            .err(),
        Some(ModelError::ReadOnly)
    );
    assert_eq!(doc.snapshot()?.version(), shifted.version());
    let moved = doc.edit(shifted.version(), |tx| {
        tx.remove_comment(blocker)?;
        move_range(tx, source, at(b, 7, 0))
    })?;
    assert_eq!(
        moved.changes().comments,
        [first, thread, last, blocker].into()
    );
    assert_eq!(moved.model().cell_comments(a).count(), 0);
    verify(&moved, first, at(b, 7, 0), "B", Some(true))?;
    verify(&moved, thread, at(b, 7, 1), "C", None)?;
    verify(&moved, last, at(b, 7, 2), "D", Some(false))?;
    assert_eq!(moved.model().comment_thread(thread)?, &discussion());
    assert_eq!(table(moved.model(), b)?.value(7, 1), CellValue::Number(7.));
    let undo = doc.undo(moved.version())?;
    verify(&undo, blocker, at(b, 7, 1), "EOC", Some(false))?;
    verify(&undo, thread, at(a, 1, 3), "C", None)?;
    assert_eq!(undo.model().comment_thread(thread)?, &discussion());
    Ok(())
}

#[test]
fn a_thread_on_a_merged_area_stays_until_its_first_row_or_column_goes() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut cells = blank();
    cells
        .set_value(2, 2, CellValue::Text("ABC".into()))
        .unwrap();
    cells.merge(2, 2, 3, 2).unwrap();
    let id = sheet(&mut model, "Sheet1", cells)?;
    let thread = model.record_cell_thread(root(at(id, 2, 2), "ABC"), discussion())?;
    let deleted = model.record_cell_note(root(at(id, 1, 0), "A"), true)?;
    let moved = model.record_cell_note(root(at(id, 6, 5), "B"), false)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let state = doc.edit(start.version(), |tx| {
        edit::resize(tx, id, Axis::Rows, 1, 1, Resize::Delete)?;
        edit::resize(tx, id, Axis::Rows, 3, 1, Resize::Delete)?;
        edit::resize(tx, id, Axis::Columns, 3, 1, Resize::Delete)?;
        edit::resize(tx, id, Axis::Columns, 1, 1, Resize::Delete)?;
        edit::resize(tx, id, Axis::Rows, 1, 2, Resize::Insert)?;
        edit::resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)
    })?;
    assert_eq!(state.changes().comments, [thread, deleted, moved].into());
    assert_eq!(
        state.model().comment(deleted),
        Err(ModelError::MissingComment(deleted))
    );
    verify(&state, thread, at(id, 3, 2), "ABC", None)?;
    verify(&state, moved, at(id, 6, 4), "B", Some(false))?;
    let anchor = table(state.model(), id)?.cell(3, 2).unwrap();
    assert_eq!((anchor.row_span, anchor.column_span), (2, 1));
    assert_eq!(anchor.text, "ABC");
    for (at, count) in [(2, 3), (3, 1)] {
        assert_eq!(
            doc.edit(state.version(), |tx| {
                edit::resize(tx, id, Axis::Rows, at, count, Resize::Delete)
            })
            .err(),
            Some(ModelError::ReadOnly)
        );
    }
    assert_eq!(doc.snapshot()?.version(), state.version());
    let undo = doc.undo(state.version())?;
    verify(&undo, deleted, at(id, 1, 0), "A", Some(true))?;
    verify(&undo, thread, at(id, 2, 2), "ABC", None)?;
    verify(&undo, moved, at(id, 6, 5), "B", Some(false))?;
    assert_eq!(undo.model().comment_thread(thread)?, &discussion());
    Ok(())
}

// Excel 16.0.20625 keeps such an area merged and empty, and its note or thread is gone.
#[test]
fn the_first_row_or_column_of_a_merged_area_takes_its_comment_along() -> Result<(), ModelError> {
    for axis in [Axis::Rows, Axis::Columns] {
        let mut model = Model::default();
        model.allow_cell_threads();
        let mut cells = blank();
        for column in [2, 6] {
            cells.set_value(2, column, CellValue::Number(1.0)).unwrap();
            cells.merge(2, column, 3, 2).unwrap();
        }
        let id = sheet(&mut model, "Sheet1", cells)?;
        let note = model.record_cell_note(root(at(id, 2, 2), "A"), false)?;
        let thread = model.record_cell_thread(root(at(id, 2, 6), "B"), discussion())?;
        let doc = Document::new(model)?;
        let start = doc.snapshot()?;
        let state = doc.edit(start.version(), |tx| {
            edit::resize(tx, id, axis, 2, 1, Resize::Delete)
        })?;
        let (gone, span): (&[CommentId], _) = match axis {
            Axis::Rows => (&[note, thread], (2, 2)),
            Axis::Columns => (&[note], (3, 1)),
        };
        for &comment in gone {
            assert_eq!(
                state.model().comment(comment),
                Err(ModelError::MissingComment(comment))
            );
        }
        if axis == Axis::Columns {
            verify(&state, thread, at(id, 2, 5), "B", None)?;
        }
        let table = table(state.model(), id)?;
        let anchor = table.cell(2, 2).unwrap();
        assert_eq!((anchor.row_span, anchor.column_span), span);
        assert_eq!(table.value(2, 2), CellValue::Blank);
    }
    Ok(())
}

#[test]
fn note_copies_are_independent_and_sheet_removal_reports_them_before_confirmation()
-> Result<(), ModelError> {
    let doc = workbook::new_workbook()?;
    let initial = doc.snapshot()?;
    let a = initial.model().order()[0];
    let source = at(a, 1, 2);
    let original = doc.edit(initial.version(), |tx| {
        edit::set_value(tx, source, CellValue::Number(7.))?;
        let id = tx.insert_comment(root(source, "7"))?;
        tx.set_note_visible(id, true)
    })?;
    let id = original.model().cell_comment(source).unwrap();
    let duplicated = doc.edit(original.version(), |tx| {
        workbook::copy_sheet(tx, a, "S2")?;
        copy_range(tx, area(source, 1, 1), at(a, 3, 4))
    })?;
    let b = duplicated.model().sheet_by_name("S2").unwrap();
    let sheet_copy = duplicated.model().cell_comment(at(b, 1, 2)).unwrap();
    let range_copy = duplicated.model().cell_comment(at(a, 3, 4)).unwrap();
    assert_ne!(id, sheet_copy);
    assert_ne!(id, range_copy);
    assert_ne!(sheet_copy, range_copy);
    assert_eq!(
        duplicated.changes().comments,
        [sheet_copy, range_copy].into()
    );
    verify(&duplicated, sheet_copy, at(b, 1, 2), "7", Some(true))?;
    verify(&duplicated, range_copy, at(a, 3, 4), "7", Some(true))?;
    let changed = doc.edit(duplicated.version(), |tx| {
        tx.edit_note(sheet_copy, "8".into())?;
        tx.set_note_visible(range_copy, false)?;
        workbook::move_sheet(tx, b, 0)
    })?;
    assert_eq!(changed.model().order()[0], b);
    verify(&changed, id, source, "7", Some(true))?;
    verify(&changed, sheet_copy, at(b, 1, 2), "8", Some(true))?;
    verify(&changed, range_copy, at(a, 3, 4), "7", Some(false))?;
    let removal = workbook::removal(&changed, b)?;
    assert_eq!(removal.impacts(), &[SheetImpact::Comment(sheet_copy)]);
    let deleted = removal.confirm(&doc)?;
    assert_eq!(deleted.changes().comments, [sheet_copy].into());
    assert_eq!(deleted.model().cell_comment(at(b, 1, 2)), None);
    assert_eq!(
        deleted.model().cell_note_visible(sheet_copy),
        Err(ModelError::MissingComment(sheet_copy))
    );
    verify(&deleted, id, source, "7", Some(true))?;
    let restored = doc.undo(deleted.version())?;
    verify(&restored, sheet_copy, at(b, 1, 2), "8", Some(true))?;
    assert_eq!(restored.model().order()[0], b);
    assert!(removal.confirm(&doc).is_err());
    assert_eq!(doc.snapshot()?.version(), restored.version());
    Ok(())
}

#[test]
fn thread_copy_or_sheet_deletion_fails_even_with_no_replies_and_a_prior_note()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let id = sheet(&mut model, "Sheet1", blank())?;
    sheet(&mut model, "S2", blank())?;
    let note = model.record_cell_note(root(at(id, 0, 0), "A"), true)?;
    let thread = model.record_cell_thread(root(at(id, 0, 1), ""), CommentThread::default())?;
    assert_eq!(model.duplicate(id), Err(ModelError::ReadOnly));
    assert_eq!(model.order().len(), 2);
    assert_eq!(model.comments().count(), 2);
    let doc = Document::new(model)?;
    let state = doc.snapshot()?;
    assert_eq!(
        doc.edit(state.version(), |tx| workbook::copy_sheet(tx, id, "S3")
            .map(drop))
            .err(),
        Some(ModelError::ReadOnly)
    );
    let removal = workbook::removal(&state, id)?;
    assert_eq!(
        removal.impacts(),
        &[SheetImpact::Comment(note), SheetImpact::Comment(thread)]
    );
    assert_eq!(removal.confirm(&doc).err(), Some(ModelError::ReadOnly));
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), state.version());
    verify(&unchanged, note, at(id, 0, 0), "A", Some(true))?;
    verify(&unchanged, thread, at(id, 0, 1), "", None)?;
    assert!(!doc.can_undo(state.version())?);
    Ok(())
}

#[test]
fn inserting_at_the_fixed_edges_cannot_discard_an_unallocated_note_anchor() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let id = sheet(&mut model, "Sheet1", blank())?;
    let edge = at(id, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
    let key = model.record_cell_note(root(edge, "EOC"), true)?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    for axis in [Axis::Rows, Axis::Columns] {
        let failed = doc.edit(original.version(), |tx| {
            edit::resize(tx, id, axis, 0, 1, Resize::Insert)
        });
        assert_eq!(failed.err(), Some(ModelError::CommentInUse(key)));
    }
    assert_eq!(doc.snapshot()?.version(), original.version());
    assert_eq!(table(original.model(), id)?.allocated_blocks(), 0);
    let removed = doc.edit(original.version(), |tx| {
        edit::resize(tx, id, Axis::Columns, edge.column, 1, Resize::Delete)
    })?;
    assert_eq!(removed.model().cell_comment(edge), None);
    assert_eq!(removed.changes().comments, [key].into());
    assert!(removed.changes().cells.is_empty());
    verify(&doc.undo(removed.version())?, key, edge, "EOC", Some(true))?;
    Ok(())
}

#[test]
fn deduplication_keeps_first_notes_compacts_survivors_and_refuses_to_discard_a_thread()
-> Result<(), ModelError> {
    for with_thread in [false, true] {
        let mut model = Model::default();
        let mut input = blank();
        for (row, key) in ["EOC", "A", "A", "B", "B"].into_iter().enumerate() {
            input
                .set_value(row as u32, 0, CellValue::Text(key.into()))
                .unwrap();
            input
                .set_value(row as u32, 1, CellValue::Number(row as f64))
                .unwrap();
        }
        let id = sheet(&mut model, "Sheet1", input)?;
        let first = model.record_cell_note(root(at(id, 1, 1), "1"), true)?;
        let second = model.record_cell_note(root(at(id, 2, 1), "2"), true)?;
        let kept = model.record_cell_thread(root(at(id, 3, 1), "3"), discussion())?;
        let outside = model.record_cell_note(root(at(id, 2, 2), "EOC"), false)?;
        let last = root(at(id, 4, 1), "4");
        let last = if with_thread {
            model.record_cell_thread(last, CommentThread::default())?
        } else {
            model.record_cell_note(last, false)?
        };
        let doc = Document::new(model)?;
        let source = doc.snapshot()?;
        let result = eoc_table::organize::remove_duplicates(
            &doc,
            &source,
            area(at(id, 0, 0), 5, 2),
            &[0],
            true,
            10,
        );
        if with_thread {
            assert_eq!(result.err(), Some(ModelError::ReadOnly));
            let current = doc.snapshot()?;
            assert_eq!(current.version(), source.version());
            verify(&current, second, at(id, 2, 1), "2", Some(true))?;
            verify(&current, last, at(id, 4, 1), "4", None)?;
            assert!(!doc.can_undo(current.version())?);
            continue;
        }
        let (next, removed) = result?;
        assert_eq!(removed, 2);
        assert_eq!(next.changes().comments, [second, kept, last].into());
        verify(&next, first, at(id, 1, 1), "1", Some(true))?;
        verify(&next, kept, at(id, 2, 1), "3", None)?;
        verify(&next, outside, at(id, 2, 2), "EOC", Some(false))?;
        assert_eq!(next.model().comment_thread(kept)?, &discussion());
        assert_eq!(table(next.model(), id)?.value(2, 1), CellValue::Number(3.));
        for key in [second, last] {
            assert_eq!(
                next.model().comment(key),
                Err(ModelError::MissingComment(key))
            );
        }
        assert_eq!(next.model().cell_comment(at(id, 3, 1)), None);
        assert_eq!(next.model().cell_comment(at(id, 4, 1)), None);
        let undo = doc.undo(next.version())?;
        assert!(
            undo.model()
                .cell_comments(id)
                .eq(source.model().cell_comments(id))
        );
        assert_eq!(table(undo.model(), id)?.value(2, 1), CellValue::Number(2.));
    }
    Ok(())
}

#[test]
fn moving_a_note_on_a_blank_cell_still_checks_the_destination_protection() -> Result<(), ModelError>
{
    let doc = workbook::new_workbook()?;
    let start = doc.snapshot()?;
    let a = start.model().order()[0];
    let address = at(a, 2, 4);
    let base = doc.edit(start.version(), |tx| {
        let b = workbook::add_sheet(tx, "S2")?;
        workbook::protect_sheet(tx, b, true)?;
        tx.insert_comment(root(address, "EOC"))?;
        Ok(())
    })?;
    let b = base.model().sheet_by_name("S2").unwrap();
    let key = base.model().cell_comment(address).unwrap();
    let to = at(b, 1, 2);
    for copy in [false, true] {
        let result = doc.edit(base.version(), |tx| {
            if copy {
                copy_range(tx, area(address, 1, 1), to)
            } else {
                move_range(tx, area(address, 1, 1), to)
            }
        });
        assert!(
            matches!(result, Err(ModelError::Restricted { object: Some(sheet), .. }) if sheet == b)
        );
        let current = doc.snapshot()?;
        assert_eq!(current.version(), base.version());
        verify(&current, key, address, "EOC", Some(false))?;
        assert_eq!(current.model().cell_comment(to), None);
    }
    Ok(())
}
