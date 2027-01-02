//! What becomes of a comment when the change under it is decided. Word 16.0.20625 gave the results.
use std::ops::Range;

use eoc_model::{
    Comment, CommentReply, CommentSpot, CommentTarget, CommentThread, ContentControl, Document,
    Model, ModelError, Object, ObjectId, ParagraphProperties, ReviewDecision, Revision, RevisionId,
    RevisionKind, Snapshot,
};

type Result<T> = std::result::Result<T, ModelError>;

fn comment(paragraph: ObjectId, bytes: Range<usize>) -> Comment {
    Comment {
        target: CommentTarget::Text { paragraph, bytes },
        author: "A".into(),
        created_unix_ms: 0,
        text: "C1".into(),
    }
}

fn thread() -> CommentThread {
    CommentThread {
        resolved: false,
        replies: vec![CommentReply {
            author: "B".into(),
            created_unix_ms: 1,
            text: "R1".into(),
            parent: None,
        }],
    }
}

/// The text under the only comment, which still has its reply.
fn under(snapshot: &Snapshot) -> Result<Option<String>> {
    let model = snapshot.model();
    let mut all = model.comments();
    let Some((key, comment)) = all.next() else {
        return Ok(None);
    };
    assert!(all.next().is_none());
    assert_eq!(model.comment_thread(key)?, &thread());
    let CommentTarget::Text { paragraph, bytes } = &comment.target else {
        return Err(ModelError::InvalidLocation);
    };
    let Object::Paragraph(text) = model.object(*paragraph)? else {
        return Err(ModelError::InvalidLocation);
    };
    Ok(Some(text[bytes.clone()].to_owned()))
}

const TEXT: &str = "AAxxxxKKBB";

#[test]
fn a_comment_goes_with_its_last_letter_and_shrinks_to_what_is_left() -> Result<()> {
    // The comment, the removed text, and what is left under the comment when that is accepted.
    for (bytes, removed, left) in [
        (2..6, 2..6, None),
        (2..8, 2..6, Some("KK")),
        (0..6, 2..6, None),
        (2..8, 3..5, Some("xxKK")),
        (2..6, 0..10, None),
        (0..2, 2..6, Some("AA")),
        (6..8, 2..6, Some("KK")),
    ] {
        for one in [false, true] {
            let name = format!("{bytes:?} without {removed:?}, one: {one}");
            let mut model = Model::default();
            let id = model.insert(Object::Paragraph(TEXT.into()))?;
            model.record_comment(comment(id, bytes.clone()), thread())?;
            let doc = Document::new(model)?;
            let start = doc.snapshot()?;
            let open = doc.track_text(start.version(), id, removed.clone(), "", "me", None)?;
            let key = open.model().revisions(id)?[0].id;
            for (decision, expected) in [
                (ReviewDecision::Accept, left),
                (ReviewDecision::Reject, Some(&TEXT[bytes.clone()])),
            ] {
                let now = doc.snapshot()?;
                let decided = doc.review(now.version(), one.then_some(key), decision)?;
                assert_eq!(under(&decided)?.as_deref(), expected, "{name} {decision:?}");
                assert!(decided.model().revisions(id)?.is_empty());
                let back = doc.undo(decided.version())?;
                assert_eq!(back.model().comments().count(), 1);
            }
            let now = doc.snapshot()?;
            let first = doc.undo(now.version())?;
            assert_eq!(
                under(&first)?.as_deref(),
                Some(&TEXT[bytes.clone()]),
                "{name}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_reference_behind_the_removed_text_leaves_the_comment_on_the_other_letters() -> Result<()> {
    // The range of the comment in the final text, and the removed bytes before its edges.
    for (bytes, hidden, left, whole) in [
        (0..2, [0, 4], Some("AA"), "AAxxxx"),
        (2..2, [0, 4], None, "xxxx"),
        (2..4, [0, 0], Some("KK"), "xxxxKK"),
        (2..2, [1, 3], None, "xx"),
    ] {
        let mut model = Model::default();
        let id = model.insert(Object::Paragraph("AAKKBB".into()))?;
        let removal = Revision {
            id: RevisionId::new()?,
            bytes: 2..2,
            end: false,
            removed: Vec::new(),
            author: "First".into(),
            created_unix_ms: None,
            kind: RevisionKind::Deletion {
                text: "xxxx".into(),
                formats: Vec::new(),
            },
        };
        model.record_revisions(id, vec![removal])?;
        for bad in [[0, 5], [3, 3]] {
            let spot = CommentSpot {
                hidden: bad,
                held: false,
            };
            let refused = model.record_comment_at(comment(id, 2..2), thread(), spot);
            assert_eq!(refused, Err(ModelError::InvalidLocation));
        }
        let spot = CommentSpot {
            hidden,
            held: false,
        };
        model.record_comment_at(comment(id, bytes.clone()), thread(), spot)?;
        let doc = Document::new(model)?;
        for (decision, expected) in [
            (ReviewDecision::Accept, left),
            (ReviewDecision::Reject, Some(whole)),
        ] {
            let now = doc.snapshot()?;
            let decided = doc.review(now.version(), None, decision)?;
            assert_eq!(
                under(&decided)?.as_deref(),
                expected,
                "{bytes:?} {decision:?}"
            );
            doc.undo(decided.version())?;
        }
    }
    Ok(())
}

#[test]
fn a_comment_follows_its_removed_letters_through_enter_and_joined_paragraphs() -> Result<()> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("Front".into()))?;
    let id = model.insert(Object::Paragraph(TEXT.into()))?;
    model.insert(Object::Paragraph("Next".into()))?;
    model.record_comment(comment(id, 2..6), thread())?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let open = doc.track_text(start.version(), id, 2..6, "", "me", None)?;
    for at in [0, 1, 2, 4, 6] {
        let now = doc.snapshot()?;
        let cut = doc.edit(now.version(), |tx| tx.split_paragraph(id, at).map(drop))?;
        let back = doc.review(cut.version(), None, ReviewDecision::Reject)?;
        assert_eq!(under(&back)?.as_deref(), Some("xxxx"), "cut at {at}");
        doc.undo(back.version())?;
        let now = doc.snapshot()?;
        let gone = doc.review(now.version(), None, ReviewDecision::Accept)?;
        assert_eq!(under(&gone)?, None, "cut at {at}");
        doc.undo(gone.version())?;
        let now = doc.snapshot()?;
        doc.undo(now.version())?;
    }
    // The end of the paragraph in front goes as well, and its text comes before the comment.
    let now = doc.snapshot()?;
    assert_eq!(now.model().order(), open.model().order());
    let ended = doc.track_removal(now.version(), (first, 5), (id, 0), "other", None)?;
    let key = ended.model().revisions(first)?[0].id;
    let joined = doc.review(ended.version(), Some(key), ReviewDecision::Accept)?;
    let back = doc.review(joined.version(), None, ReviewDecision::Reject)?;
    assert_eq!(under(&back)?.as_deref(), Some("xxxx"));
    Ok(())
}

#[test]
fn what_cannot_be_settled_stays_open_while_the_rest_is_decided() -> Result<()> {
    let insertion = || -> Result<Revision> {
        Ok(Revision {
            id: RevisionId::new()?,
            bytes: 1..2,
            end: false,
            removed: Vec::new(),
            author: "First".into(),
            created_unix_ms: None,
            kind: RevisionKind::Insertion,
        })
    };
    let mut model = Model::default();
    let mut ids = Vec::new();
    for locked in [false, true, false] {
        let id = model.insert(Object::Paragraph("AB".into()))?;
        if locked {
            let control = ContentControl {
                bytes: 1..2,
                tag: "A".into(),
                alias: None,
                lock_content: true,
                lock_control: false,
            };
            let properties = ParagraphProperties {
                controls: vec![control],
                ..ParagraphProperties::default()
            };
            model.set_paragraph_properties(id, properties)?;
        }
        model.record_revisions(id, vec![insertion()?])?;
        ids.push(id);
    }
    let doc = Document::new(model)?;
    for (decision, expected) in [
        (ReviewDecision::Accept, ["AB", "AB", "AB"]),
        (ReviewDecision::Reject, ["A", "AB", "A"]),
    ] {
        let now = doc.snapshot()?;
        let before = now.model().revisions(ids[1])?.to_vec();
        let decided = doc.review(now.version(), None, decision)?;
        let model = decided.model();
        for (&id, text) in ids.iter().zip(expected) {
            assert_eq!(model.object(id)?, &Object::Paragraph(text.into()));
        }
        assert!(model.revisions(ids[0])?.is_empty() && model.revisions(ids[2])?.is_empty());
        assert_eq!(model.revisions(ids[1])?, before);
        // Alone it is refused with the reason.
        let refused = doc.review(decided.version(), None, decision);
        assert!(
            matches!(refused, Err(ModelError::Restricted { object: Some(id), .. }) if id == ids[1])
        );
        doc.undo(decided.version())?;
    }
    Ok(())
}

#[test]
fn a_comment_goes_with_a_removed_paragraph_and_comes_back_with_it() -> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("Whole".into()))?;
    let next = model.insert(Object::Paragraph("Next".into()))?;
    model.record_comment(comment(id, 0..5), thread())?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let open = doc.track_removal(start.version(), (id, 0), (next, 0), "me", None)?;
    assert_eq!(under(&open)?.as_deref(), Some(""));
    for (decision, expected) in [
        (ReviewDecision::Accept, None),
        (ReviewDecision::Reject, Some("Whole")),
    ] {
        let now = doc.snapshot()?;
        let decided = doc.review(now.version(), None, decision)?;
        assert_eq!(under(&decided)?.as_deref(), expected, "{decision:?}");
        doc.undo(decided.version())?;
    }
    Ok(())
}
