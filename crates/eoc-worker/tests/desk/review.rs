use super::*;
use eoc::ReviewItem;
use eoc::desk::TrackedEdit;
use eoc::model::{ReviewDecision, RevisionId, RevisionKind};

fn track(edit: TrackedEdit) -> Command {
    Command::Track {
        edit,
        author: "Editor".to_owned(),
        created_unix_ms: Some(1_000),
    }
}

fn items(trace: &mut Trace) -> Result<Vec<ReviewItem>> {
    match trace.ask(Query::ReviewItems)? {
        Answer::ReviewItems(items) => Ok(items),
        other => panic!("{other:?}"),
    }
}

/// The open revisions with the object each belongs to.
fn open(trace: &mut Trace) -> Result<Vec<(ObjectId, RevisionId, RevisionKind)>> {
    let items = items(trace)?.into_iter();
    let revisions = items.filter_map(|item| match item {
        ReviewItem::Revision { object, revision } => Some((object, revision.id, revision.kind)),
        ReviewItem::Comment { .. } => None,
    });
    Ok(revisions.collect())
}

fn decide(revisions: Option<Vec<RevisionId>>, decision: ReviewDecision) -> Command {
    Command::Review {
        revisions,
        decision,
    }
}

#[test]
fn tracked_edits_are_listed_and_decided_one_by_one_or_together() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["Pay 100 now", "first second", "plain words"]))?;
        let ids: Vec<_> = trace.objects()?.iter().map(|object| object.id).collect();
        let [pay, order, words] = *ids.last_chunk::<3>().unwrap();
        let text = |trace: &mut Trace, id: ObjectId| trace.text(id.into_target());
        trace.edit(track(TrackedEdit::Text {
            object: pay,
            bytes: 4..7,
            text: "250".to_owned(),
        }))?;
        trace.edit(track(TrackedEdit::Move {
            object: order,
            bytes: 0..6,
            to: words,
            at: 5,
        }))?;
        let format = Format {
            bold: Some(true),
            ..Format::default()
        };
        trace.edit(track(TrackedEdit::Format {
            object: pay,
            bytes: 0..3,
            format,
        }))?;
        assert_eq!(text(trace, pay)?, "Pay 250 now");
        assert_eq!(text(trace, words)?, "plainfirst  words");
        let revisions = open(trace)?;
        let kinds: Vec<_> = revisions.iter().map(|(id, _, kind)| (*id, kind)).collect();
        assert!(
            matches!(
                kinds[..],
                [
                    (a, RevisionKind::Formatting { .. }),
                    (b, RevisionKind::Deletion { .. }),
                    (c, RevisionKind::Insertion),
                    (d, RevisionKind::MoveFrom { .. }),
                    (e, RevisionKind::MoveTo),
                ] if [a, b, c] == [pay; 3] && (d, e) == (order, words)
            ),
            "{kinds:?}"
        );
        let amount = vec![revisions[1].1, revisions[2].1];
        trace.edit(decide(Some(amount.clone()), ReviewDecision::Accept))?;
        assert_eq!(text(trace, pay)?, "Pay 250 now");
        let again = decide(Some(amount), ReviewDecision::Accept);
        assert_eq!(trace.edit(again).unwrap_err().code, ErrorCode::Conflict);
        // Both ends of a move follow one decision.
        let start = vec![revisions[3].1];
        trace.edit(decide(Some(start), ReviewDecision::Reject))?;
        assert_eq!(text(trace, order)?, "first second");
        assert_eq!(text(trace, words)?, "plain words");
        assert_eq!(open(trace)?.len(), 1);
        trace.edit(decide(None, ReviewDecision::Reject))?;
        assert_eq!(open(trace)?, []);
        trace.edit(Command::Undo)?;
        assert_eq!(open(trace)?.len(), 1);

        let comment = Comment {
            target: CommentTarget::Text {
                paragraph: pay,
                bytes: 0..3,
            },
            author: "Reader".to_owned(),
            created_unix_ms: 2_000,
            text: "sure?".to_owned(),
        };
        trace.edit(Command::Transaction(vec![Operation::InsertComment(
            comment.clone(),
        )]))?;
        let Some(ReviewItem::Comment {
            comment: stored,
            thread,
            ..
        }) = items(trace)?.pop()
        else {
            panic!("the comment comes last")
        };
        assert_eq!(stored, comment);
        assert!(!thread.resolved && thread.replies.is_empty());
        let outside = track(TrackedEdit::Text {
            object: pay,
            bytes: 4..99,
            text: String::new(),
        });
        assert_eq!(trace.edit(outside).unwrap_err().code, ErrorCode::Conflict);
        Ok(())
    });
}
