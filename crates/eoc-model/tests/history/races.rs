use std::sync::Barrier;
use std::thread;

use eoc_model::{
    DiagnosticKind, Document, EditTarget, Location, Model, ModelError, Object, Snapshot, Typing,
};

fn paragraph() -> Result<(Model, EditTarget), ModelError> {
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph(String::new()))?);
    Ok((model, target))
}

fn race<A: Send, B>(left: impl FnOnce() -> A + Send, right: impl FnOnce() -> B) -> (A, B) {
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            start.wait();
            left()
        });
        start.wait();
        let result = right();
        (worker.join().unwrap(), result)
    })
}

#[test]
fn competing_typists_publish_once_and_only_the_winner_can_continue() -> Result<(), ModelError> {
    for resume_winner in [false, true] {
        let (model, target) = paragraph()?;
        let doc = Document::new(model)?;
        let base = doc.snapshot()?;
        let v = base.version();
        let mut a = Typing::default();
        let mut b = Typing::default();
        let (left, right) = race(
            || doc.type_utf8(v, target, 0, "1", &mut a),
            || doc.type_utf8(v, target, 0, "2", &mut b),
        );
        let (first, rejected, winner, loser, text) = if left.is_ok() {
            (left?, right, &mut a, &mut b, "1")
        } else {
            (right?, left, &mut b, &mut a, "2")
        };
        let stale = ModelError::StaleRevision {
            expected: 0,
            actual: 1,
        };
        assert_eq!(rejected.err(), Some(stale));
        assert_eq!(doc.can_undo(v), Err(stale));
        assert_eq!(first.previous_version(), v);
        assert_eq!(first.version().revision, 1);
        assert_eq!(doc.snapshot()?.content_id(), first.content_id());
        assert_eq!(target.text(first.model())?, text);

        let typing = if resume_winner { winner } else { loser };
        let next = doc.type_utf8(first.version(), target, 1, "3", typing)?;
        assert_eq!(target.text(next.model())?, format!("{text}3"));
        let mut back = doc.undo(next.version())?;
        if !resume_winner {
            assert_eq!(back.content_id(), first.content_id());
            back = doc.undo(back.version())?;
        }
        assert_eq!(back.content_id(), base.content_id());
        assert!(!doc.can_undo(back.version())?);
        assert!(!doc.is_modified()?);
    }
    Ok(())
}

fn replay_saved_split(
    doc: &Document,
    original: &Snapshot,
    saved: &Snapshot,
    latest: &Snapshot,
) -> Result<(), ModelError> {
    let base = doc.snapshot()?;
    assert_eq!(base.content_id(), original.content_id());
    assert!(!doc.can_undo(base.version())?);
    assert!(doc.can_redo(base.version())?);
    assert!(doc.is_modified()?);
    let middle = doc.redo(base.version())?;
    assert_eq!(middle.content_id(), saved.content_id());
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&middle)?);
    let end = doc.redo(middle.version())?;
    assert_eq!(end.content_id(), latest.content_id());
    assert!(!doc.can_redo(end.version())?);
    assert!(doc.is_modified()?);
    assert!(doc.needs_write(&end)?);
    assert_eq!(doc.saved_revision()?, saved.version().revision);
    Ok(())
}

#[test]
fn a_save_racing_the_next_keystroke_preserves_the_saved_boundary() -> Result<(), ModelError> {
    let (model, target) = paragraph()?;
    let doc = Document::new(model)?;
    let mut typing = Typing::default();
    let base = doc.snapshot()?;
    let a = doc.type_utf8(base.version(), target, 0, "1", &mut typing)?;
    let saved = doc.type_utf8(a.version(), target, 1, "2", &mut typing)?;
    let (receipt, next) = race(
        || doc.mark_saved(&saved),
        || doc.type_utf8(saved.version(), target, 2, "3", &mut typing),
    );
    receipt?;
    let latest = next?;
    assert_eq!(latest.previous_version(), saved.version());
    assert_eq!(latest.version().revision, 3);
    assert_eq!(target.text(latest.model())?, "123");
    assert_eq!(doc.saved_revision()?, 2);
    assert!(doc.is_modified()?);
    let middle = doc.undo(latest.version())?;
    assert_eq!(middle.content_id(), saved.content_id());
    assert_eq!(target.text(middle.model())?, "12");
    assert!(!doc.is_modified()?);
    doc.undo(middle.version())?;
    replay_saved_split(&doc, &base, &saved, &latest)
}

#[test]
fn a_save_racing_undo_splits_the_group_on_either_side_of_the_cursor() -> Result<(), ModelError> {
    let (model, target) = paragraph()?;
    let doc = Document::new(model)?;
    let mut typing = Typing::default();
    let base = doc.snapshot()?;
    let saved = doc.type_utf8(base.version(), target, 0, "1", &mut typing)?;
    let latest = doc.type_utf8(saved.version(), target, 1, "2", &mut typing)?;
    let (receipt, undo) = race(|| doc.mark_saved(&saved), || doc.undo(latest.version()));
    receipt?;
    let back = undo?;
    assert_eq!(back.previous_version(), latest.version());
    assert_eq!(back.version().revision, 3);
    assert_eq!(doc.snapshot()?.version(), back.version());
    assert_eq!(doc.saved_revision()?, 1);
    if back.content_id() == saved.content_id() {
        assert!(!doc.is_modified()?);
        doc.undo(back.version())?;
    } else {
        assert_eq!(back.content_id(), base.content_id());
    }
    replay_saved_split(&doc, &base, &saved, &latest)
}

#[test]
fn loading_extends_grouped_history_and_separates_adjacent_keystrokes() -> Result<(), ModelError> {
    let (mut model, target) = paragraph()?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let mut typing = Typing::default();
    let start = doc.snapshot()?;
    let a = doc.type_utf8(start.version(), target, 0, "1", &mut typing)?;
    assert!(matches!(
        doc.mark_saved(&a),
        Err(ModelError::Restricted {
            reason: DiagnosticKind::Loading,
            ..
        })
    ));
    let b = doc.type_utf8(a.version(), target, 1, "2", &mut typing)?;
    let mut chunk = Model::default();
    let tail = chunk.insert(Object::Paragraph("5".into()))?;
    let source = loader.append(&doc, chunk)?;
    let loaded = doc.snapshot()?;
    assert_eq!(loaded.version().revision, b.version().revision);
    assert_eq!(loaded.version().external, 1);
    assert_eq!(loaded.content_id(), b.content_id());
    assert_eq!(b.model().order(), [target.object()]);
    let stale = ModelError::StaleExternal {
        expected: 0,
        actual: 1,
    };
    assert_eq!(doc.can_undo(b.version()), Err(stale));
    assert_eq!(doc.can_redo(b.version()), Err(stale));
    let c = doc.type_utf8(loaded.version(), target, 2, "3", &mut typing)?;
    let d = doc.type_utf8(c.version(), target, 3, "4", &mut typing)?;
    assert_eq!(doc.mark_saved(&b), Err(stale));
    let middle = doc.undo(d.version())?;
    assert_eq!(middle.content_id(), b.content_id());
    let base = doc.undo(middle.version())?;
    assert_eq!(base.content_id(), source.content_id());
    assert_eq!(doc.saved_revision()?, 0);
    assert!(!doc.is_modified()?);
    assert!(!doc.can_undo(base.version())?);
    let first = doc.redo(base.version())?;
    let last = doc.redo(first.version())?;
    assert_eq!(first.content_id(), b.content_id());
    assert_eq!(last.content_id(), d.content_id());
    assert!(!doc.can_redo(last.version())?);
    for (snapshot, value) in [
        (&base, ""),
        (&middle, "12"),
        (&first, "12"),
        (&last, "1234"),
    ] {
        snapshot.model().check_save()?;
        assert_eq!(target.text(snapshot.model())?, value);
        assert_eq!(snapshot.model().order(), [target.object(), tail]);
        assert_eq!(EditTarget::Object(tail).text(snapshot.model())?, "5");
    }
    Ok(())
}
