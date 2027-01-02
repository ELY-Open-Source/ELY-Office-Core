use eoc_model::{
    Affinity, BatchEdit, CalculatedValue, Capability, Cell, CellAddress, CellRange, ChangeSet,
    Comment, CommentId, CommentTarget, DiagnosticKind, Document, EditTarget, Location, Model,
    ModelError, Object, ObjectId, Snapshot, Table,
};

fn comment(target: CommentTarget) -> Comment {
    Comment {
        target,
        author: "EOC".into(),
        created_unix_ms: 1_700_000_000_123,
        text: "形势".into(),
    }
}

fn text(paragraph: ObjectId) -> CommentTarget {
    CommentTarget::Text {
        paragraph,
        bytes: 0.."形式".len(),
    }
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn insert(
    doc: &Document,
    base: &Snapshot,
    target: CommentTarget,
) -> Result<(Snapshot, CommentId), ModelError> {
    let value = comment(target);
    let mut allocated = None;
    let next = doc.edit(base.version(), |tx| {
        let id = tx.insert_comment(value.clone())?;
        assert_eq!(tx.model().comment(id)?, &value);
        allocated = Some(id);
        Ok(())
    })?;
    let id = allocated.unwrap();
    assert_eq!(
        next.changes(),
        &ChangeSet {
            comments: [id].into(),
            slides: match value.target {
                CommentTarget::Slide { slide, .. } => [slide].into(),
                _ => Default::default(),
            },
            ..Default::default()
        }
    );
    assert_eq!(next.model().comment(id)?, &value);
    Ok((next, id))
}

#[test]
fn repeated_text_follows_the_actual_splices_and_history() -> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph("形式".repeat(2)))?;
    let target = EditTarget::Object(paragraph);
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let width = "形式".len();
    let left = start.anchor_utf8(target, 0, Affinity::After)?;
    let right = start.anchor_utf8(target, width, Affinity::Before)?;
    let selection = start.comment_target(&left, &right)?;
    assert_eq!(selection, text(paragraph));
    let (noted, key) = insert(&doc, &start, selection)?;
    assert_eq!(start.model().comments().count(), 0);
    assert!(doc.is_modified()?);
    let moved = doc.edit_batch(
        noted.version(),
        &[
            BatchEdit::Text {
                target,
                bytes: width..width,
                value: "形势",
            },
            BatchEdit::Text {
                target,
                bytes: 0..0,
                value: "形式",
            },
        ],
    )?;
    let expected = CommentTarget::Text {
        paragraph,
        bytes: width..2 * width,
    };
    assert_eq!(moved.comment_target(&left, &right)?, expected);
    assert_eq!(moved.model().comment(key)?, &comment(expected));
    assert_eq!(moved.changes().comments, [key].into());
    assert_eq!(noted.model().comment(key)?, &comment(text(paragraph)));
    let back = doc.undo(moved.version())?;
    assert_eq!(back.model().comment(key)?, noted.model().comment(key)?);
    let empty = doc.undo(back.version())?;
    assert_eq!(empty.changes().comments, [key].into());
    assert_eq!(
        empty.model().comment(key),
        Err(ModelError::MissingComment(key))
    );
    assert!(!doc.is_modified()?);
    let restored = doc.redo(empty.version())?;
    let redone = doc.redo(restored.version())?;
    assert_eq!(redone.model().comment(key)?, moved.model().comment(key)?);
    let trimmed = doc.edit(redone.version(), |tx| {
        tx.replace_utf8(target, &[(0..width, "")])
    })?;
    assert_eq!(trimmed.model().comment(key)?, &comment(text(paragraph)));
    Ok(())
}

#[test]
fn removing_or_rebinding_selected_content_requires_explicit_removal() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("形式".into()))?;
    let doc = Document::new(model)?;
    let (base, key) = insert(&doc, &doc.snapshot()?, text(id))?;
    let target = EditTarget::Object(id);
    let version = base.version();
    let end = "形式".len();
    for attempt in [
        doc.edit(version, |tx| tx.replace_utf8(target, &[(0..end, "")])),
        doc.edit(version, |tx| tx.replace_utf8(target, &[(3..end, "势")])),
        doc.edit(version, |tx| {
            tx.replace_utf8(target, &[(end..end, "\u{301}")])
        }),
        doc.edit(version, |tx| {
            tx.replace(id, Object::Paragraph("形式".repeat(2)))
        }),
        doc.edit(version, |tx| tx.remove(id).map(drop)),
        doc.edit(version, |tx| tx.duplicate(id).map(drop)),
    ] {
        assert_eq!(attempt.err(), Some(ModelError::CommentInUse(key)));
        assert_eq!(doc.snapshot()?.version(), version);
    }
    let removed = doc.edit(version, |tx| {
        assert_eq!(tx.remove_comment(key)?, comment(text(id)));
        assert_eq!(tx.remove_comment(key), Err(ModelError::MissingComment(key)));
        tx.remove(id).map(drop)
    })?;
    assert_eq!(removed.changes().comments, [key].into());
    assert_eq!(removed.changes().removed, [id].into());
    let restored = doc.undo(removed.version())?;
    assert_eq!(restored.model().comment(key)?, base.model().comment(key)?);
    assert_eq!(restored.model().object(id)?, base.model().object(id)?);
    Ok(())
}

#[test]
fn text_anchors_require_a_single_body_paragraph_and_complete_graphemes() -> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph("形式\u{301}".into()))?;
    let other = model.insert(Object::Paragraph("形式".into()))?;
    let table = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let first = base.anchor_utf8(EditTarget::Object(paragraph), 0, Affinity::After)?;
    let last = base.anchor_utf8(EditTarget::Object(other), 6, Affinity::Before)?;
    let at = base.anchor_utf8(EditTarget::Cell(cell(table, 0, 0)), 0, Affinity::After)?;
    assert_eq!(
        base.comment_target(&first, &last),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        base.comment_target(&at, &at),
        Err(ModelError::InvalidLocation)
    );
    let foreign = Document::new(Model::default())?.snapshot()?;
    assert_eq!(
        foreign.comment_target(&first, &first),
        Err(ModelError::WrongDocument)
    );
    for bytes in [0..0, 1..3, 0..6, 0..usize::MAX] {
        let target = CommentTarget::Text { paragraph, bytes };
        assert_eq!(
            insert(&doc, &base, target).err(),
            Some(ModelError::InvalidLocation)
        );
    }
    assert_eq!(
        insert(&doc, &base, text(table)).err(),
        Some(ModelError::InvalidLocation)
    );
    let invalid = cell(paragraph, 0, 0);
    assert_eq!(
        insert(&doc, &base, CommentTarget::Cell(invalid)).err(),
        Some(ModelError::InvalidCell(invalid))
    );
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn invalid_metadata_and_read_only_input_never_publish_a_comment() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("形式".into()))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let valid = comment(text(id));
    for bad in [
        Comment {
            author: " ".into(),
            ..valid.clone()
        },
        Comment {
            author: String::new(),
            ..valid.clone()
        },
        Comment {
            text: String::new(),
            ..valid.clone()
        },
        Comment {
            text: "\n\t".into(),
            ..valid.clone()
        },
        Comment {
            text: "\0".into(),
            ..valid.clone()
        },
        Comment {
            created_unix_ms: i64::MIN,
            ..valid.clone()
        },
        Comment {
            created_unix_ms: i64::MAX,
            ..valid.clone()
        },
    ] {
        let failed = doc.edit(base.version(), |tx| {
            tx.insert_comment(valid.clone())?;
            tx.insert_comment(bad).map(drop)
        });
        assert_eq!(failed.err(), Some(ModelError::InvalidComment));
    }
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert!(!doc.can_undo(base.version())?);
    let mut locked = Model::default();
    let locked_id = locked.insert(Object::Paragraph("形式".into()))?;
    let readonly = Document::new_read_only(locked)?;
    assert_eq!(
        insert(&readonly, &readonly.snapshot()?, text(locked_id)).err(),
        Some(ModelError::ReadOnly)
    );
    Ok(())
}

fn merged() -> Table {
    let mut grid = Table::new(3, 3).unwrap();
    grid.set(
        0,
        0,
        Cell {
            row_span: 2,
            column_span: 2,
            ..Default::default()
        },
    )
    .unwrap();
    grid
}

#[test]
fn notes_use_the_merge_anchor_and_do_not_change_cell_inputs() -> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(merged()))?;
    let anchor = cell(table, 0, 0);
    let target = CommentTarget::Cell(anchor);
    let doc = Document::new(model)?;
    let calculation = doc.begin_calculation(doc.snapshot()?.version())?;
    let base = doc.publish_calculation(calculation, [(anchor, CalculatedValue::Number(2.0))])?;
    for bad in [
        cell(table, 0, 1),
        cell(table, 1, 0),
        cell(table, 1, 1),
        cell(table, 3, 0),
    ] {
        assert_eq!(
            insert(&doc, &base, CommentTarget::Cell(bad)).err(),
            Some(ModelError::InvalidCell(bad))
        );
    }
    let (noted, key) = insert(&doc, &base, target.clone())?;
    assert_eq!(noted.result(anchor), Some(&CalculatedValue::Number(2.0)));
    assert_eq!(
        insert(&doc, &noted, target.clone()).err(),
        Some(ModelError::DuplicateCell(anchor))
    );
    let changed = doc.edit(noted.version(), |tx| {
        tx.replace_utf8(EditTarget::Cell(anchor), &[(0..0, "形式")])
    })?;
    assert_eq!(changed.model().comment(key)?, &comment(target));
    assert!(changed.changes().comments.is_empty());
    assert_eq!(changed.changes().cells, eoc_model::CellSet::from([anchor]));
    let back = doc.undo(changed.version())?;
    let removed = doc.undo(back.version())?;
    assert_eq!(removed.model().comments().count(), 0);
    let restored = doc.redo(removed.version())?;
    assert_eq!(restored.model().comment(key)?, noted.model().comment(key)?);
    Ok(())
}

#[test]
fn merging_over_a_note_or_shrinking_its_sheet_is_atomic() -> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(3, 3).unwrap()))?;
    let address = cell(table, 1, 1);
    let doc = Document::new(model)?;
    let (base, key) = insert(&doc, &doc.snapshot()?, CommentTarget::Cell(address))?;
    for object in [
        Object::Table(merged()),
        Object::Table(Table::new(1, 1).unwrap()),
        Object::Paragraph("形式".into()),
    ] {
        assert_eq!(
            doc.edit(base.version(), |tx| tx.replace(table, object))
                .err(),
            Some(ModelError::CommentInUse(key))
        );
    }
    let done = doc.edit(base.version(), |tx| {
        tx.remove_comment(key)?;
        tx.replace(table, Object::Table(merged()))
    })?;
    let restored = doc.undo(done.version())?;
    assert_eq!(
        restored.model().comment(key)?,
        &comment(CommentTarget::Cell(address))
    );
    Ok(())
}

#[test]
fn protected_regions_include_the_covered_cells_of_a_merged_note() -> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph("形式".into()))?;
    let table = model.insert(Object::Table(merged()))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(paragraph))?;
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(CellRange {
            table,
            first_row: 1,
            first_column: 1,
            row_count: 1,
            column_count: 1,
        }),
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let free = CommentTarget::Cell(cell(table, 2, 2));
    for (object, target) in [
        (paragraph, text(paragraph)),
        (table, CommentTarget::Cell(cell(table, 0, 0))),
    ] {
        let failed = doc.edit(base.version(), |tx| {
            tx.insert_comment(comment(free.clone()))?;
            tx.insert_comment(comment(target)).map(drop)
        });
        assert_eq!(
            failed.err(),
            Some(ModelError::Restricted {
                object: Some(object),
                level: Capability::ReadOnly,
                reason: DiagnosticKind::ProtectedRegion,
            })
        );
        assert_eq!(doc.snapshot()?.version(), base.version());
    }
    let (noted, key) = insert(&doc, &base, free)?;
    let back = doc.undo(noted.version())?;
    assert_eq!(back.changes().comments, [key].into());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn slide_positions_follow_ids_not_page_numbers() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let paragraph = model.insert(Object::Paragraph("形式".into()))?;
    let table = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let second = model.begin_slide()?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let position = |slide, x_emu, y_emu| CommentTarget::Slide {
        slide,
        x_emu,
        y_emu,
    };
    let foreign = Model::default().begin_slide()?;
    let bad = cell(table, 0, 0);
    for (target, error) in [
        (position(foreign, 0, 0), ModelError::MissingSlide(foreign)),
        (position(first, -1, 0), ModelError::InvalidLocation),
        (
            position(first, 0, 27_273_042_316_901),
            ModelError::InvalidLocation,
        ),
        (text(paragraph), ModelError::InvalidLocation),
        (CommentTarget::Cell(bad), ModelError::InvalidCell(bad)),
    ] {
        assert_eq!(insert(&doc, &base, target).err(), Some(error));
    }
    let target = position(first, 12700, 25400);
    let (noted, key) = insert(&doc, &base, target.clone())?;
    let moved = doc.edit(noted.version(), |tx| tx.move_slide(first, 1))?;
    assert_eq!(moved.model().slides(), &[second, first]);
    assert_eq!(moved.model().comment(key)?, &comment(target.clone()));
    assert!(moved.changes().comments.is_empty());
    assert_eq!(
        doc.edit(moved.version(), |tx| tx.remove_slide(first)).err(),
        Some(ModelError::CommentInUse(key))
    );
    let removed = doc.edit(moved.version(), |tx| {
        tx.remove_comment(key)?;
        tx.remove_slide(first)
    })?;
    assert_eq!(removed.model().slides(), &[second]);
    assert_eq!(removed.model().comments().count(), 0);
    let rescued = doc.undo(removed.version())?;
    let original = doc.undo(rescued.version())?;
    assert_eq!(original.model().slides(), &[first, second]);
    assert_eq!(original.model().comment(key)?, &comment(target));
    let again = doc.redo(original.version())?;
    let gone = doc.redo(again.version())?;
    assert_eq!(gone.model().comments().count(), 0);
    assert_eq!(gone.model().slides(), &[second]);
    Ok(())
}

#[test]
fn document_protection_applies_to_a_blank_slide() -> Result<(), ModelError> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    model.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let doc = Document::new(model)?;
    let target = CommentTarget::Slide {
        slide,
        x_emu: 0,
        y_emu: 0,
    };
    assert_eq!(
        insert(&doc, &doc.snapshot()?, target).err(),
        Some(ModelError::Restricted {
            object: None,
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedStructure,
        })
    );
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn progressive_load_keeps_the_local_comment_and_both_history_stacks() -> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph("形式".into()))?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let (base, key) = insert(&doc, &doc.snapshot()?, text(paragraph))?;
    let removed = doc.edit(base.version(), |tx| tx.remove_comment(key).map(drop))?;
    let live = doc.undo(removed.version())?;
    let mut chunk = Model::default();
    let added = chunk.insert(Object::Paragraph("形势".into()))?;
    let original = loader.append(&doc, chunk)?;
    assert_eq!(original.model().comments().count(), 0);
    let current = doc.snapshot()?;
    assert_eq!(current.model().comment(key)?, live.model().comment(key)?);
    assert_eq!(current.model().order(), &[paragraph, added]);
    let redone = doc.redo(current.version())?;
    assert_eq!(redone.model().comments().count(), 0);
    let back = doc.undo(redone.version())?;
    assert_eq!(back.model().comment(key)?, base.model().comment(key)?);
    let initial = doc.undo(back.version())?;
    assert_eq!(initial.model().comments().count(), 0);
    assert_eq!(initial.model().order(), &[paragraph, added]);
    assert!(!doc.is_modified()?);
    Ok(())
}
