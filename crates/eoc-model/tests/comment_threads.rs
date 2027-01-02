use eoc_model::{
    Comment, CommentId, CommentReply, CommentTarget, CommentThread, Document, EditTarget, Model,
    ModelError, Object, ObjectId,
};

const WHEN: i64 = 1_700_000_000_123;

fn root(p: ObjectId) -> Comment {
    Comment {
        target: CommentTarget::Text {
            paragraph: p,
            bytes: 1..7,
        },
        author: "A".into(),
        text: "形式".into(),
        created_unix_ms: WHEN,
    }
}

fn reply(parent: Option<usize>) -> CommentReply {
    CommentReply {
        author: "B".into(),
        text: "形势".into(),
        created_unix_ms: WHEN + 1,
        parent,
    }
}

fn load() -> Result<(Document, ObjectId, CommentId), ModelError> {
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("0形式1".into()))?;
    let id = model.record_comment(root(p), CommentThread::default())?;
    Ok((Document::new(model)?, p, id))
}

#[test]
fn reply_resolution_removal_and_rebasing_share_the_comment_history() -> Result<(), ModelError> {
    let (doc, p, id) = load()?;
    let base = doc.snapshot()?;
    let discussion = doc.edit(base.version(), |tx| {
        assert_eq!(tx.reply_to_comment(id, reply(None))?, 0);
        assert_eq!(tx.reply_to_comment(id, reply(Some(0)))?, 1);
        tx.set_comment_resolved(id, true)
    })?;
    assert_eq!(discussion.changes().comments, [id].into());
    assert_eq!(base.model().comment_thread(id)?, &CommentThread::default());
    let thread = CommentThread {
        resolved: true,
        replies: vec![reply(None), reply(Some(0))],
    };
    assert_eq!(discussion.model().comment_thread(id)?, &thread);
    let shifted = doc.edit(discussion.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(0..1, "222")])
    })?;
    assert_eq!(shifted.model().comment_thread(id)?, &thread);
    assert_eq!(
        shifted.model().comment(id)?.target,
        CommentTarget::Text {
            paragraph: p,
            bytes: 3..9
        }
    );
    // In Word the whole thread goes with the last letter under it.
    let emptied = doc.edit(shifted.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(3..9, "")])
    })?;
    assert_eq!(
        emptied.model().comment_thread(id),
        Err(ModelError::MissingComment(id))
    );
    assert_eq!(emptied.changes().comments, [id].into());
    let shifted = doc.undo(emptied.version())?;
    assert_eq!(shifted.model().comment_thread(id)?, &thread);
    let reopened = doc.edit(shifted.version(), |tx| tx.set_comment_resolved(id, false))?;
    assert!(!reopened.model().comment_thread(id)?.resolved);
    assert_eq!(reopened.changes().comments, [id].into());
    let removed = doc.edit(reopened.version(), |tx| tx.remove_comment(id).map(drop))?;
    assert_eq!(
        removed.model().comment_thread(id),
        Err(ModelError::MissingComment(id))
    );
    let undo = doc.undo(removed.version())?;
    assert_eq!(undo.model().comment_thread(id)?.replies, thread.replies);
    let undo = doc.undo(undo.version())?;
    assert_eq!(undo.model().comment_thread(id)?, &thread);
    let undo = doc.undo(undo.version())?;
    assert_eq!(undo.model().comment(id)?, &root(p));
    let original = doc.undo(undo.version())?;
    assert_eq!(
        original.model().comment_thread(id)?,
        &CommentThread::default()
    );
    assert!(!doc.is_modified()?);
    let redo = doc.redo(original.version())?;
    assert_eq!(redo.model().comment_thread(id)?, &thread);
    Ok(())
}

#[test]
fn dangling_parents_foreign_comments_and_invalid_timestamps_cannot_publish()
-> Result<(), ModelError> {
    let (doc, _, id) = load()?;
    let version = doc.snapshot()?.version();
    let (_, _, foreign) = load()?;
    assert_eq!(
        doc.edit(version, |tx| tx.set_comment_resolved(foreign, true))
            .err(),
        Some(ModelError::MissingComment(foreign))
    );
    for invalid in [
        reply(Some(1)),
        CommentReply {
            author: " ".into(),
            ..reply(None)
        },
        CommentReply {
            author: String::new(),
            ..reply(None)
        },
        CommentReply {
            text: String::new(),
            ..reply(None)
        },
        CommentReply {
            text: "\u{0003}".into(),
            ..reply(None)
        },
        CommentReply {
            created_unix_ms: 253_402_300_800_000,
            ..reply(None)
        },
    ] {
        assert_eq!(
            doc.edit(version, |tx| {
                tx.reply_to_comment(id, reply(None))?;
                tx.reply_to_comment(id, invalid).map(drop)
            })
            .err(),
            Some(ModelError::InvalidComment)
        );
        assert_eq!(doc.snapshot()?.version(), version);
        assert!(
            doc.snapshot()?
                .model()
                .comment_thread(id)?
                .replies
                .is_empty()
        );
    }
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("0形式1".into()))?;
    let invalid = CommentThread {
        resolved: false,
        replies: vec![reply(Some(0))],
    };
    assert_eq!(
        model.record_comment(root(p), invalid),
        Err(ModelError::InvalidComment)
    );
    assert_eq!(model.comments().count(), 0);
    Ok(())
}
