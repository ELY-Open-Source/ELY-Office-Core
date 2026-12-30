use eoc_model::{
    CalculatedValue, Capability, CellAddress, ChangeSet, Comment, CommentReply, CommentTarget,
    CommentThread, DiagnosticKind, Document, Model, ModelError, Object, ObjectId, SheetProtection,
    SheetVisibility, Table, Worksheet,
};

fn sheet(name: &str, protected: bool) -> Result<(Model, ObjectId), ModelError> {
    let mut table = Table::new(8, 8).unwrap();
    table.grid_mut().set_locked(0..1, 0..1, false).unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    model.set_sheet(
        id,
        Worksheet {
            name: name.into(),
            visibility: SheetVisibility::Visible,
            protection: if protected {
                SheetProtection::Locked
            } else {
                SheetProtection::None
            },
        },
    )?;
    Ok((model, id))
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn note(address: CellAddress, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Cell(address),
        author: String::new(),
        created_unix_ms: 0,
        text: text.into(),
    }
}

fn reply(text: &str, parent: Option<usize>) -> CommentReply {
    CommentReply {
        author: String::new(),
        created_unix_ms: 0,
        text: text.into(),
        parent,
    }
}

#[test]
fn note_visibility_text_removal_and_history_are_independent_of_cell_inputs()
-> Result<(), ModelError> {
    let (model, table) = sheet("Sheet1", false)?;
    let doc = Document::new(model)?;
    let at = at(table, 0, 0);
    let round = doc.begin_calculation(doc.snapshot()?.version())?;
    let start = doc.publish_calculation(round, [(at, CalculatedValue::Number(7.))])?;
    let inserted = doc.edit(start.version(), |tx| {
        tx.insert_comment(note(at, "形式"))?;
        Ok(())
    })?;
    let id = inserted.model().cell_comment(at).unwrap();
    assert_eq!(inserted.model().cell_note_visible(id)?, Some(false));
    assert_eq!(start.model().cell_comment(at), None);
    let shown = doc.edit(inserted.version(), |tx| tx.set_note_visible(id, true))?;
    assert_eq!(shown.model().cell_note_visible(id)?, Some(true));
    assert_eq!(shown.model().comment(id)?, inserted.model().comment(id)?);
    let edited = doc.edit(shown.version(), |tx| tx.edit_note(id, "形势".into()))?;
    assert_eq!(edited.model().comment(id)?, &note(at, "形势"));
    let unchanged = doc.edit(edited.version(), |tx| {
        tx.edit_note(id, "形势".into())?;
        tx.set_note_visible(id, true)
    })?;
    assert!(unchanged.changes().is_empty());
    let hidden = doc.edit(unchanged.version(), |tx| tx.set_note_visible(id, false))?;
    let removed = doc.edit(hidden.version(), |tx| {
        assert_eq!(tx.remove_comment(id)?, note(at, "形势"));
        Ok(())
    })?;
    assert_eq!(
        removed.model().cell_note_visible(id),
        Err(ModelError::MissingComment(id))
    );
    assert_eq!(removed.model().cell_comment(at), None);
    for snapshot in [&inserted, &shown, &edited, &hidden, &removed] {
        assert_eq!(
            snapshot.changes(),
            &ChangeSet {
                comments: [id].into(),
                ..Default::default()
            }
        );
        assert_eq!(snapshot.version().calculation, start.version().calculation);
        assert_eq!(snapshot.result(at), Some(&CalculatedValue::Number(7.)));
    }
    let back = doc.undo(removed.version())?;
    assert_eq!(back.model().cell_note_visible(id)?, Some(false));
    let back = doc.undo(back.version())?;
    assert_eq!(back.model().cell_note_visible(id)?, Some(true));
    assert_eq!(back.model().comment(id)?.text, "形势");
    let back = doc.undo(back.version())?;
    assert_eq!(back.model().comment(id)?.text, "形式");
    let back = doc.undo(back.version())?;
    assert_eq!(back.model().cell_note_visible(id)?, Some(false));
    let back = doc.undo(back.version())?;
    assert_eq!(back.model().cell_comment(at), None);
    let again = doc.redo(back.version())?;
    assert_eq!(again.model().cell_comment(at), Some(id));
    assert_eq!(again.model().cell_note_visible(id)?, Some(false));
    Ok(())
}

#[test]
fn empty_and_resolved_cell_threads_are_read_only_without_flattening_replies()
-> Result<(), ModelError> {
    let (mut model, table) = sheet("Sheet1", false)?;
    let empty = model.record_cell_thread(note(at(table, 0, 0), ""), CommentThread::default())?;
    let body = CommentThread {
        resolved: true,
        replies: vec![
            reply("", None),
            reply("\t ", Some(0)),
            reply("形式", Some(1)),
        ],
    };
    let root = Comment {
        author: "A".into(),
        created_unix_ms: 1_700_000_000_123,
        ..note(at(table, 1, 2), "\n")
    };
    let discussion = model.record_cell_thread(root.clone(), body.clone())?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    for id in [empty, discussion] {
        assert_eq!(initial.model().cell_note_visible(id)?, None);
        for operation in 0..5 {
            let result = doc.edit(initial.version(), |tx| match operation {
                0 => tx.edit_note(id, "形势".into()),
                1 => tx.set_note_visible(id, true),
                2 => tx.remove_comment(id).map(drop),
                3 => tx.reply_to_comment(id, reply("形势", None)).map(drop),
                _ => tx.set_comment_resolved(id, false),
            });
            assert_eq!(result.err(), Some(ModelError::ReadOnly));
        }
    }
    assert_eq!(doc.snapshot()?.version(), initial.version());
    assert_eq!(
        initial.model().comment_thread(empty)?,
        &CommentThread::default()
    );
    assert_eq!(initial.model().comment(discussion)?, &root);
    assert_eq!(initial.model().comment_thread(discussion)?, &body);
    assert!(!doc.can_undo(initial.version())?);
    Ok(())
}

#[test]
fn only_native_records_accept_empty_text_and_invalid_metadata_never_claims_an_anchor()
-> Result<(), ModelError> {
    let (mut model, table) = sheet("Sheet1", false)?;
    let first = at(table, 0, 0);
    let second = at(table, 0, 1);
    let empty = model.record_cell_note(note(first, ""), true)?;
    let spaces = model.record_cell_note(
        Comment {
            author: " \t".into(),
            ..note(second, " \n\t")
        },
        false,
    )?;
    assert_eq!(model.comment(empty)?.text, "");
    assert_eq!(model.comment(spaces)?.text, " \n\t");
    assert_eq!(model.comment(spaces)?.author, " \t");
    let thread = model.record_cell_thread(
        note(at(table, 1, 0), ""),
        CommentThread {
            resolved: false,
            replies: vec![CommentReply {
                author: " ".into(),
                ..reply("", None)
            }],
        },
    )?;
    assert_eq!(model.comment_thread(thread)?.replies[0].author, " ");
    assert_eq!(model.comment_thread(thread)?.replies[0].text, "");
    assert_eq!(
        model.record_cell_thread(note(first, "A"), CommentThread::default()),
        Err(ModelError::DuplicateCell(first))
    );
    let free = at(table, 2, 3);
    for invalid in [
        Comment {
            author: "\u{1}".into(),
            ..note(free, "A")
        },
        Comment {
            created_unix_ms: i64::MAX,
            ..note(free, "A")
        },
        note(free, "\0"),
    ] {
        assert_eq!(
            model.record_cell_note(invalid, false),
            Err(ModelError::InvalidComment)
        );
    }
    for invalid in [reply("A", Some(0)), reply("\u{1}", None)] {
        assert_eq!(
            model.record_cell_thread(
                note(free, "A"),
                CommentThread {
                    resolved: false,
                    replies: vec![invalid],
                }
            ),
            Err(ModelError::InvalidComment)
        );
    }
    assert_eq!(model.cell_comment(free), None);
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    assert_eq!(
        doc.edit(initial.version(), |tx| {
            tx.insert_comment(Comment {
                author: " ".into(),
                ..note(free, "A")
            })
            .map(drop)
        })
        .err(),
        Some(ModelError::InvalidComment)
    );
    for invalid in ["", "\n\t", "\u{3}"] {
        assert_eq!(
            doc.edit(initial.version(), |tx| tx
                .insert_comment(note(free, invalid))
                .map(drop))
                .err(),
            Some(ModelError::InvalidComment)
        );
        assert_eq!(
            doc.edit(initial.version(), |tx| {
                tx.set_note_visible(empty, false)?;
                tx.edit_note(spaces, invalid.into())
            })
            .err(),
            Some(ModelError::InvalidComment)
        );
    }
    assert_eq!(
        doc.snapshot()?.model().cell_note_visible(empty)?,
        Some(true)
    );
    assert!(!doc.can_undo(initial.version())?);
    Ok(())
}

#[test]
fn writable_and_locked_notes_share_the_same_transaction_protection() -> Result<(), ModelError> {
    let (mut model, table) = sheet("Sheet1", true)?;
    let free = model.record_cell_note(note(at(table, 0, 0), "A"), false)?;
    let locked = model.record_cell_note(note(at(table, 0, 1), "B"), true)?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    for operation in 0..4 {
        let result = doc.edit(initial.version(), |tx| {
            tx.edit_note(free, "C".into())?;
            match operation {
                0 => tx.edit_note(locked, "D".into()),
                1 => tx.set_note_visible(locked, false),
                2 => tx.remove_comment(locked).map(drop),
                _ => tx.insert_comment(note(at(table, 1, 1), "D")).map(drop),
            }
        });
        assert_eq!(
            result.err(),
            Some(ModelError::Restricted {
                object: Some(table),
                level: Capability::ReadOnly,
                reason: DiagnosticKind::ProtectedRegion,
            })
        );
        assert_eq!(doc.snapshot()?.version(), initial.version());
    }
    let changed = doc.edit(initial.version(), |tx| tx.edit_note(free, "C".into()))?;
    assert_eq!(changed.model().comment(free)?.text, "C");
    assert_eq!(changed.model().comment(locked)?.text, "B");
    Ok(())
}

#[test]
fn loading_another_sheet_keeps_visibility_and_thread_identity_in_undo_history()
-> Result<(), ModelError> {
    let (mut first, a) = sheet("Sheet1", false)?;
    let id = first.record_cell_note(note(at(a, 0, 1), "A"), true)?;
    let (doc, mut loader) = Document::begin_load(first, false)?;
    let edited = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.set_note_visible(id, false)
    })?;
    let (mut second, b) = sheet("S2", false)?;
    let note_b = second.record_cell_note(note(at(b, 0, 0), "B"), true)?;
    let thread = second.record_cell_thread(note(at(b, 1, 2), ""), CommentThread::default())?;
    let baseline = loader.append(&doc, second)?;
    assert_eq!(baseline.model().cell_note_visible(id)?, Some(true));
    let loaded = doc.snapshot()?;
    assert_eq!(loaded.model().cell_note_visible(id)?, Some(false));
    assert_eq!(loaded.changes().comments, [note_b, thread].into());
    assert_eq!(edited.model().cell_comment(at(b, 1, 2)), None);
    let undo = doc.undo(loaded.version())?;
    assert_eq!(undo.model().cell_note_visible(id)?, Some(true));
    let redo = doc.redo(undo.version())?;
    assert_eq!(redo.model().cell_note_visible(id)?, Some(false));
    for state in [loaded, undo, redo] {
        assert_eq!(state.model().cell_note_visible(note_b)?, Some(true));
        assert_eq!(state.model().cell_note_visible(thread)?, None);
        assert_eq!(state.model().cell_comment(at(b, 1, 2)), Some(thread));
        assert_eq!(state.model().cell_comments(b).count(), 2);
    }
    Ok(())
}
