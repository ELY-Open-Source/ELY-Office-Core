use eoc_model::{
    Comment, CommentReply, CommentTarget, CommentThread, DiagnosticKind, Document, Location, Model,
    ModelError, SlideId, SlideNavigation,
};

fn comment(slide: SlideId) -> Comment {
    Comment {
        target: CommentTarget::Slide {
            slide,
            x_emu: 12700,
            y_emu: 9525,
        },
        author: "EOC".into(),
        text: "形式".into(),
        created_unix_ms: 1_714_000_000_999,
    }
}

fn reply(parent: Option<usize>) -> CommentReply {
    CommentReply {
        parent,
        author: "EOC".into(),
        created_unix_ms: 1_714_000_001_000,
        text: "形势".into(),
    }
}

#[test]
fn copied_slide_review_has_new_identity_stable_source_and_independent_history()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let id = model.record_comment(comment(page), CommentThread::default())?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let notes = doc.edit(initial.version(), |tx| {
        tx.set_slide_notes(page, "初版往返校验文本\n\n形式".into())
    })?;
    assert_eq!(
        notes.changes().slides.iter().copied().collect::<Vec<_>>(),
        [page]
    );
    assert!(notes.changes().comments.is_empty());
    let first = doc.edit(notes.version(), |tx| {
        assert_eq!(tx.reply_to_comment(id, reply(None))?, 0);
        assert_eq!(tx.reply_to_comment(id, reply(Some(0)))?, 1);
        tx.set_comment_resolved(id, true)
    })?;
    assert!(first.changes().comments.contains(&id));
    assert!(first.changes().slides.contains(&page));
    let copy = doc.edit(first.version(), |tx| {
        let next = tx.duplicate_slide(page)?;
        let child = tx.duplicate_slide(next)?;
        tx.move_slide(child, 0)
    })?;
    let child = copy.model().slides()[0];
    let next = copy.model().slides()[2];
    assert_eq!(copy.model().slides(), &[child, page, next]);
    let find = |p| {
        copy.model()
            .comments()
            .find_map(|(i, c)| (c == &comment(p)).then_some(i))
            .unwrap()
    };
    let second = find(next);
    let third = find(child);
    assert_ne!(third, second);
    assert_eq!(copy.model().comment_source(id)?, None);
    for (page, key) in [(next, second), (child, third)] {
        assert_eq!(copy.model().slide_notes(page)?, "初版往返校验文本\n\n形式");
        assert_eq!(copy.model().comment_source(key)?, Some(id));
        assert_eq!(
            copy.model().comment_thread(key)?,
            first.model().comment_thread(id)?
        );
    }
    let changed = doc.edit(copy.version(), |tx| {
        tx.edit_comment(third, "形势".into())?;
        tx.set_comment_resolved(third, false)?;
        tx.set_slide_notes(child, String::new())?;
        tx.remove_comment(second)?;
        tx.remove_slide(next)
    })?;
    assert_eq!(changed.model().slide_notes(child)?, "");
    assert_eq!(
        changed.model().slide_notes(next),
        Err(ModelError::MissingSlide(next))
    );
    assert_eq!(
        changed.model().comment_source(second),
        Err(ModelError::MissingComment(second))
    );
    assert_eq!(changed.model().comment_source(third)?, Some(id));
    assert_eq!(changed.model().comment(id)?, &comment(page));
    assert!(changed.model().comment_thread(id)?.resolved);
    assert!(!changed.model().comment_thread(third)?.resolved);
    assert_eq!(
        changed.model().comment_thread(third)?.replies,
        [reply(None), reply(Some(0))]
    );
    let restored = doc.undo(changed.version())?;
    assert_eq!(
        restored.model().slide_notes(child)?,
        restored.model().slide_notes(page)?
    );
    assert_eq!(restored.model().comment(third)?, &comment(child));
    assert_eq!(
        doc.redo(restored.version())?.model().comment(third)?.text,
        "形势"
    );
    assert_eq!(initial.model().slide_notes(page)?, "");
    Ok(())
}

#[test]
fn invalid_and_read_only_review_changes_never_publish_a_partial_draft() -> Result<(), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let id = model.record_comment(comment(page), CommentThread::default())?;
    let foreign = Model::default().begin_slide()?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    for (text, err) in [
        ("\0", ModelError::InvalidSlideNotes),
        ("A\u{ffff}", ModelError::InvalidSlideNotes),
    ] {
        assert_eq!(
            doc.edit(base.version(), |tx| {
                tx.edit_comment(id, "形势".into())?;
                tx.set_slide_notes(page, text.into())
            })
            .err(),
            Some(err)
        );
    }
    assert_eq!(
        doc.edit(base.version(), |tx| tx
            .set_slide_notes(foreign, "形式".into()))
            .err(),
        Some(ModelError::MissingSlide(foreign))
    );
    assert_eq!(
        doc.edit(base.version(), |tx| {
            tx.set_slide_notes(page, "形势".into())?;
            tx.reply_to_comment(id, reply(Some(0))).map(drop)
        })
        .err(),
        Some(ModelError::InvalidComment)
    );
    assert_eq!(
        doc.edit(base.version(), |tx| tx.edit_comment(id, " ".into()))
            .err(),
        Some(ModelError::InvalidComment)
    );
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert!(!doc.is_modified()?);
    let mut locked = Model::default();
    let page = locked.begin_slide()?;
    let id = locked.record_comment(comment(page), CommentThread::default())?;
    locked.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let doc = Document::new(locked)?;
    let version = doc.snapshot()?.version();
    for result in [
        doc.edit(version, |tx| tx.set_slide_notes(page, "形式".into())),
        doc.edit(version, |tx| tx.edit_comment(id, "形势".into())),
        doc.edit(version, |tx| tx.reply_to_comment(id, reply(None)).map(drop)),
    ] {
        assert!(matches!(
            result,
            Err(ModelError::Restricted {
                reason: DiagnosticKind::ProtectedStructure,
                ..
            })
        ));
    }
    assert_eq!(doc.snapshot()?.version(), version);
    Ok(())
}

#[test]
fn late_pages_publish_notes_and_replies_to_both_undo_stacks_and_the_saved_base()
-> Result<(), ModelError> {
    let mut first = Model::default();
    let page = first.begin_slide()?;
    first.set_slide_notes(page, "形式".into())?;
    first.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(first, false)?;
    let a = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.set_slide_notes(page, "形势".into())
    })?;
    let b = doc.edit(a.version(), |tx| tx.set_slide_notes(page, String::new()))?;
    doc.undo(b.version())?;
    let mut chunk = Model::default();
    let late = chunk.begin_slide()?;
    chunk.set_slide_notes(late, "修订后往返校验文本".into())?;
    let key = chunk.record_comment(
        comment(late),
        CommentThread {
            resolved: true,
            replies: vec![reply(None)],
        },
    )?;
    let saved = loader.append_slides(&doc, chunk, &SlideNavigation::default())?;
    let now = doc.snapshot()?;
    let back = doc.undo(now.version())?;
    assert!(!doc.is_modified()?);
    let again = doc.redo(back.version())?;
    let clear = doc.redo(again.version())?;
    for (snapshot, text) in [
        (saved, "形式"),
        (now, "形势"),
        (back, "形式"),
        (again, "形势"),
        (clear, ""),
    ] {
        assert_eq!(snapshot.model().slide_notes(page)?, text);
        assert_eq!(snapshot.model().slide_notes(late)?, "修订后往返校验文本");
        assert_eq!(snapshot.model().comment(key)?, &comment(late));
        assert_eq!(snapshot.model().comment_thread(key)?.replies, [reply(None)]);
    }
    Ok(())
}
