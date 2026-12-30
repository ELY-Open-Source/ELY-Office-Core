use super::*;
use eoc::doc::{ReviewView, review_text};
use eoc::model::{
    Comment, CommentReply, CommentTarget, ModelError, ParagraphProperties, ReferenceKind,
    ReviewDecision, TextReference,
};

fn paragraph_ids(snapshot: &Snapshot) -> Result<[ObjectId; 3], Failure> {
    snapshot
        .model()
        .order()
        .try_into()
        .map_err(|_| Failure::assertion("review", "paragraph_count"))
}

fn check_reference(snapshot: &Snapshot, case: &Case, expected: &str) -> Outcome {
    let [_, amount, _] = paragraph_ids(snapshot)?;
    let model = snapshot.model();
    let references = &model.paragraph_properties(amount)?.references;
    check(
        matches!(references.as_slice(),[r] if r.bytes==(0..expected.len()) &&
        matches!(&r.kind,ReferenceKind::Bookmark(key) if key==&case.observe["bookmark"])),
        "review",
        "bookmark",
    )?;
    check(
        matches!(model.object(amount)?,Object::Paragraph(s) if s==expected),
        "review",
        "amount",
    )
}

pub(crate) fn run(case: &Case) -> Outcome {
    let name = text(&case.before["bookmark"])?;
    let original = text(&case.before["original"])?;
    let revised = text(&case.before["revised"])?;
    let price = text(&case.before["amount"])?;
    let comment = text(&case.before["comment"])?;
    let actor = text(&case.input["author"])?;
    let time = case.input["time_ms"].as_i64().ok_or_else(invalid)?;
    let reply = CommentReply {
        author: actor.into(),
        created_unix_ms: time,
        text: text(&case.input["reply"])?.into(),
        parent: None,
    };
    let replacement = text(&case.input["replace"])?;
    let formats = [Docx(Strict), Docx(Transitional)];
    if case.failure
        != json!({"input":"foreign_comment","reject":"MissingComment","keep":"snapshot_and_history"})
    {
        return Err(invalid());
    }
    for format in formats {
        let mut seed = Session::default();
        let owner = seed.create(format)?;
        let doc = seed.document(owner)?;
        let start = doc.snapshot()?;
        let first = start.model().order()[0];
        let filled = doc.edit(start.version(), |tx| {
            tx.replace(first, Object::Paragraph(original.into()))?;
            let amount = tx.insert(Object::Paragraph(price.into()))?;
            tx.set_paragraph_properties(
                amount,
                ParagraphProperties {
                    references: vec![TextReference {
                        bytes: 0..price.len(),
                        kind: ReferenceKind::Bookmark(name.into()),
                    }],
                    ..Default::default()
                },
            )?;
            let last = tx.insert(Object::Paragraph(comment.into()))?;
            tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: last,
                    bytes: 0..comment.len(),
                },
                author: "EOC".into(),
                created_unix_ms: time,
                text: comment.into(),
            })?;
            Ok(())
        })?;
        let existing = doc.track_text(
            filled.version(),
            first,
            0..original.len(),
            revised,
            "EOC",
            Some(time),
        )?;
        let foreign = existing.model().comments().next().ok_or_else(invalid)?.0;
        let mut session = Session::default();
        let doc_id = session.open_bytes(&seed.encode(&existing, SaveTarget::NewFile)?)?;
        let doc = session.document(doc_id)?;
        let before = doc.snapshot()?;
        let [first, amount, _] = paragraph_ids(&before)?;
        check_reference(&before, case, text(&case.observe["original"])?)?;
        let failed = doc.edit(before.version(), |tx| {
            tx.reply_to_comment(foreign, reply.clone())?;
            Ok(())
        });
        check(
            matches!(failed,Err(ModelError::MissingComment(id)) if id==foreign)
                && doc.snapshot()?.version() == before.version()
                && !doc.can_undo(before.version())?,
            "review",
            "snapshot_and_history",
        )?;
        let root = before.model().comments().next().ok_or_else(invalid)?.0;
        let responded = doc.edit(before.version(), |tx| {
            tx.reply_to_comment(root, reply.clone())?;
            tx.set_comment_resolved(root, true)
        })?;
        let changed = doc.track_text(
            responded.version(),
            amount,
            0..price.len(),
            replacement,
            actor,
            Some(time),
        )?;
        check(
            changed.model().revisions(first)? == before.model().revisions(first)?,
            "review",
            "unrelated_changes",
        )?;
        let mut copy = Session::default();
        let saved = copy.open_bytes(&session.encode(&changed, SaveTarget::NewFile)?)?;
        let reopened = copy.document(saved)?;
        let state = reopened.snapshot()?;
        let [first, amount, last] = paragraph_ids(&state)?;
        let model = state.model();
        check_reference(&state, case, text(&case.observe["final"])?)?;
        let (root, found) = model.comments().next().ok_or_else(invalid)?;
        let thread = model.comment_thread(root)?;
        check(
            model.comments().count() == 1
                && found.target
                    == (CommentTarget::Text {
                        paragraph: last,
                        bytes: 0..comment.len(),
                    })
                && found.text == comment
                && found.author == "EOC"
                && found.created_unix_ms == time
                && thread.replies.as_slice() == std::slice::from_ref(&reply)
                && case.observe["reply"] == reply.text
                && case.observe["resolved"] == thread.resolved,
            "review",
            "thread",
        )?;
        let changes = model.revisions(amount)?;
        check(
            changes.len() == 2
                && changes
                    .iter()
                    .all(|r| r.author == actor && r.created_unix_ms == Some(time))
                && case.observe["unaffected"] == model.revisions(first)?.len()
                && review_text(model, first, ReviewView::Original)?.text == original
                && review_text(model, first, ReviewView::Final)?.text == revised,
            "review",
            "authorship",
        )?;
        for (view, key) in [
            (ReviewView::Original, "original"),
            (ReviewView::Final, "final"),
            (ReviewView::Markup, "markup"),
        ] {
            check(
                review_text(model, amount, view)?.text == text(&case.observe[key])?,
                "review",
                "projection",
            )?;
        }
        let restored = reopened.review(state.version(), None, ReviewDecision::Reject)?;
        check_reference(&restored, case, price)?;
        let mut original_copy = Session::default();
        let next = original_copy.open_bytes(&copy.encode(&restored, SaveTarget::NewFile)?)?;
        let clean = original_copy.document(next)?.snapshot()?;
        check_reference(&clean, case, price)?;
        let clean_root = clean.model().comments().next().ok_or_else(invalid)?.0;
        check(
            clean.model().comment_thread(clean_root)? == thread,
            "review",
            "after_reject",
        )?;
        let pending = reopened.undo(restored.version())?;
        let accepted = reopened.review(pending.version(), None, ReviewDecision::Accept)?;
        check_reference(&accepted, case, replacement)?;
        check(
            accepted.model().revisions(first)?.is_empty()
                && accepted.model().revisions(amount)?.is_empty(),
            "review",
            "after_accept",
        )?;
    }
    check(
        case.observe["formats"] == formats.len(),
        "review",
        "formats",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn payment_requires_a_live_bookmark_and_an_unchanged_comment_owner() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_review")
            .ok_or_else(invalid)?;
        run(row)?;
        row.observe["bookmark"] = json!("Other");
        assert_eq!(run(row).unwrap_err().code, "bookmark");
        row.observe["bookmark"] = row.before["bookmark"].clone();
        row.observe["resolved"] = json!(false);
        assert_eq!(run(row).unwrap_err().code, "thread");
        row.observe["resolved"] = json!(true);
        row.input["replace"] = json!("100.0");
        row.observe["final"] = row.input["replace"].clone();
        row.observe["markup"] = json!("1250.00100.0");
        run(row)
    }
}
