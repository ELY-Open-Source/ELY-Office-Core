use std::collections::BTreeSet;
use std::sync::mpsc::channel;
use std::thread;
use std::time::Duration;

use eoc_model::{
    Document, Drawing, Equation, Model, ModelError, Object, ObjectId, Shape, Snapshot, Style,
};

const WAIT: Duration = Duration::from_secs(10);

fn number(value: u64) -> Object {
    Object::Equation(Equation::Atom(value.to_string()))
}

fn pair() -> Result<(Document, [ObjectId; 2]), ModelError> {
    let mut model = Model::default();
    let ids = [model.insert(number(0))?, model.insert(number(0))?];
    Ok((Document::new(model)?, ids))
}

fn check_winner(
    doc: &Document,
    ids: [ObjectId; 2],
    before: &Snapshot,
    published: &Snapshot,
    winner: usize,
) -> Result<(), ModelError> {
    let current = doc.snapshot()?;
    assert_eq!(current.version(), published.version());
    assert_eq!(current.changes(), published.changes());
    for snapshot in [published, &current] {
        assert_eq!(snapshot.previous_version(), before.version());
        assert_eq!(snapshot.version().revision, 1);
        assert_eq!(snapshot.content_id(), published.content_id());
        assert_ne!(snapshot.content_id(), before.content_id());
        assert_eq!(snapshot.changes().updated, BTreeSet::from([ids[winner]]));
        assert_eq!(snapshot.model().object(ids[winner])?, &number(1));
        assert_eq!(snapshot.model().object(ids[1 - winner])?, &number(0));
    }
    for id in ids {
        assert_eq!(before.model().object(id)?, &number(0));
    }
    let undone = doc.undo(published.version())?;
    assert_eq!(undone.content_id(), before.content_id());
    assert_eq!(undone.version().revision, 2);
    assert_eq!(
        doc.undo(undone.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn preparing_a_write_leaves_readers_and_other_writers_free() -> Result<(), ModelError> {
    for winner in [0, 1] {
        let (doc, ids) = pair()?;
        let (other, independent) = pair()?;
        let before = doc.snapshot()?;
        let expected = before.version();
        let paused = ids[1 - winner];
        let published = thread::scope(|scope| {
            let (ready, prepared) = channel();
            let (release, resume) = channel();
            let shared = &doc;
            let writer = scope.spawn(move || {
                shared.edit(expected, |draft| {
                    draft.replace(paused, number(1))?;
                    ready.send(()).unwrap();
                    resume.recv_timeout(WAIT).unwrap();
                    Ok(())
                })
            });
            prepared.recv_timeout(WAIT).unwrap();
            let parallel = other.edit(other.snapshot()?.version(), |model| {
                model.replace(independent[0], number(2))
            })?;
            assert_eq!(parallel.model().object(independent[0])?, &number(2));
            let during = doc.snapshot()?;
            assert_eq!(during.version(), expected);
            assert_eq!(during.model().object(paused)?, &number(0));
            let published = doc.edit(expected, |model| model.replace(ids[winner], number(1)))?;
            release.send(()).unwrap();
            assert_eq!(
                writer.join().unwrap().err(),
                Some(ModelError::StaleRevision {
                    expected: 0,
                    actual: 1,
                })
            );
            Ok::<_, ModelError>(published)
        })?;
        check_winner(&doc, ids, &before, &published, winner)?;
        assert_eq!(
            other.snapshot()?.model().object(independent[0])?,
            &number(2)
        );
    }
    Ok(())
}

#[test]
fn competing_prepared_edits_publish_exactly_one_change() -> Result<(), ModelError> {
    let (doc, ids) = pair()?;
    let before = doc.snapshot()?;
    let expected = before.version();
    let results = thread::scope(|scope| {
        let (left, receive_left) = channel();
        let (right, receive_right) = channel();
        let writers = [(ids[0], left, receive_right), (ids[1], right, receive_left)];
        let shared = &doc;
        let handles = writers.map(|(id, ready, peer)| {
            scope.spawn(move || {
                shared.edit(expected, |draft| {
                    draft.replace(id, number(1))?;
                    ready.send(()).unwrap();
                    peer.recv_timeout(WAIT).unwrap();
                    Ok(())
                })
            })
        });
        handles.map(|handle| handle.join().unwrap())
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let winner = results.iter().position(Result::is_ok).unwrap();
    assert_eq!(
        results[1 - winner].as_ref().err(),
        Some(&ModelError::StaleRevision {
            expected: 0,
            actual: 1,
        })
    );
    check_winner(
        &doc,
        ids,
        &before,
        results[winner].as_ref().unwrap(),
        winner,
    )
}

#[test]
fn late_save_tracks_content_across_undo_redo_and_a_new_branch() -> Result<(), ModelError> {
    let (doc, [id, _]) = pair()?;
    let mut saved = doc.snapshot()?;
    assert_eq!(saved.version().revision, 0);
    assert_eq!(saved.version().calculation, 0);
    for value in 1..=42 {
        let previous = saved.version();
        saved = doc.edit(previous, |m| m.replace(id, number(value)))?;
        assert_eq!(saved.previous_version(), previous);
        assert_eq!(saved.version().revision, value);
    }
    let newer = doc.edit(saved.version(), |m| m.replace(id, number(43)))?;
    doc.mark_saved(&saved)?;
    assert_eq!(doc.saved_revision()?, 42);
    assert!(doc.is_modified()?);
    assert_eq!(doc.snapshot()?.version(), newer.version());
    assert_eq!(newer.version().revision, 43);
    let restored = doc.undo(newer.version())?;
    assert_eq!(restored.version().revision, 44);
    assert_eq!(restored.content_id(), saved.content_id());
    assert!(!doc.is_modified()?);
    let redone = doc.redo(restored.version())?;
    assert_eq!(redone.version().revision, 45);
    assert_eq!(redone.content_id(), newer.content_id());
    assert!(doc.is_modified()?);
    let fork = doc.undo(redone.version())?;
    assert_eq!(fork.version().revision, 46);
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.edit(saved.version(), |_| unreachable!()).err(),
        Some(ModelError::StaleRevision {
            expected: 42,
            actual: 46,
        })
    );
    let branch = doc.edit(fork.version(), |m| m.replace(id, number(47)))?;
    assert_eq!(branch.version().revision, 47);
    assert_eq!(doc.saved_revision()?, 42);
    assert_ne!(branch.content_id(), newer.content_id());
    assert!(doc.is_modified()?);
    assert_eq!(
        doc.redo(branch.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    assert_eq!(saved.model().object(id)?, &number(42));
    assert_eq!(newer.model().object(id)?, &number(43));
    assert_eq!(doc.snapshot()?.model().object(id)?, &number(47));
    Ok(())
}

#[test]
fn late_save_compares_content_when_the_user_retyped_the_saved_value() -> Result<(), ModelError> {
    let (doc, [id, _]) = pair()?;
    let target = doc.edit(doc.snapshot()?.version(), |m| m.replace(id, number(1)))?;
    let later = doc.edit(target.version(), |m| m.replace(id, number(2)))?;
    let same = doc.edit(later.version(), |m| m.replace(id, number(1)))?;
    assert!(doc.is_modified()?);
    doc.mark_saved(&target)?;
    assert_eq!(doc.saved_revision()?, 1);
    assert_eq!(doc.snapshot()?.version(), same.version());
    assert!(!doc.is_modified()?);
    let back = doc.undo(same.version())?;
    assert!(doc.is_modified()?);
    doc.redo(back.version())?;
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn mixed_edit_and_inverse_each_publish_a_single_change_set() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(number(1))?;
    let b = model.insert(number(2))?;
    let c = model.insert(number(3))?;
    let d = model.insert(number(4))?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let edited = doc.edit(original.version(), |m| {
        m.replace(a, number(10))?;
        m.move_to(c, 1)?;
        m.remove(d)?;
        m.insert(number(5))?;
        Ok(())
    })?;
    let added = edited.changes().inserted.first().copied().unwrap();
    assert_ne!(added, d);
    let undone = doc.undo(edited.version())?;
    let redone = doc.redo(undone.version())?;
    assert_eq!(edited.previous_version(), original.version());
    assert_eq!(undone.previous_version(), edited.version());
    assert_eq!(redone.previous_version(), undone.version());
    assert_eq!(redone.version().revision, 3);
    for snapshot in [&edited, &redone] {
        assert_eq!(snapshot.model().order(), [a, c, b, added]);
        assert_eq!(snapshot.model().object(a)?, &number(10));
        assert_eq!(snapshot.model().object(added)?, &number(5));
        assert_eq!(snapshot.changes().inserted, BTreeSet::from([added]));
        assert_eq!(snapshot.changes().removed, BTreeSet::from([d]));
        assert_eq!(snapshot.changes().updated, BTreeSet::from([a]));
        assert!(snapshot.changes().reordered.contains(&c));
    }
    assert_eq!(undone.changes().inserted, BTreeSet::from([d]));
    assert_eq!(undone.changes().removed, BTreeSet::from([added]));
    assert_eq!(undone.changes().updated, BTreeSet::from([a]));
    assert!(undone.changes().reordered.contains(&c));
    for snapshot in [&original, &undone] {
        assert_eq!(snapshot.model().order(), [a, b, c, d]);
        assert_eq!(snapshot.model().object(a)?, &number(1));
        assert_eq!(snapshot.model().object(d)?, &number(4));
        assert_eq!(
            snapshot.model().object(added).err(),
            Some(ModelError::MissingObject(added))
        );
    }
    Ok(())
}

#[test]
fn rejected_batch_preserves_links_history_and_pending_redo() -> Result<(), ModelError> {
    let drawing = |shape| {
        Object::Drawing(Drawing {
            left_emu: 10,
            top_emu: 20,
            width_emu: 30,
            height_emu: 40,
            shape,
        })
    };
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let a = model.insert(drawing(Shape::Rectangle))?;
    let b = model.insert(drawing(Shape::Ellipse))?;
    let line = drawing(Shape::Connector { start: a, end: b });
    let id = model.insert(line.clone())?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    doc.mark_saved(&original)?;
    let edited = doc.edit(original.version(), |m| m.set_style(a, Some(style)))?;
    let base = doc.undo(edited.version())?;
    let failed = doc.edit(base.version(), |m| {
        m.set_style(b, Some(style))?;
        m.move_to(id, 0)?;
        m.replace(id, drawing(Shape::Connector { start: b, end: b }))?;
        m.remove(b)?;
        Ok(())
    });
    assert_eq!(
        failed.err(),
        Some(ModelError::ObjectInUse {
            target: b,
            source: id
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), base.version());
    assert_eq!(current.previous_version(), base.previous_version());
    assert_eq!(current.content_id(), original.content_id());
    assert_eq!(current.changes(), base.changes());
    assert_eq!(current.model().order(), [a, b, id]);
    assert_eq!(current.model().object(id)?, &line);
    for endpoint in [a, b] {
        assert_eq!(current.model().object_style(endpoint)?, None);
        assert_eq!(
            current.model().dependents(endpoint)?.collect::<Vec<_>>(),
            [id]
        );
    }
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(current.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let redone = doc.redo(current.version())?;
    assert_eq!(redone.content_id(), edited.content_id());
    assert_eq!(redone.model().object_style(a)?, Some(style));
    assert_eq!(redone.model().object_style(b)?, None);
    Ok(())
}

#[test]
fn style_edits_follow_their_document_history() -> Result<(), ModelError> {
    let (doc, [object, _]) = pair()?;
    let (other, [independent, _]) = pair()?;
    let untouched = other.snapshot()?;
    let mut bold = Style::default();
    bold.format.bold = Some(true);
    let applied = doc.edit(doc.snapshot()?.version(), |draft| {
        let id = draft.insert_style(Style::default())?;
        assert_eq!(draft.model().style(id)?, &Style::default());
        draft.update_style(id, bold.clone())?;
        assert_eq!(draft.model().style(id)?, &bold);
        draft.set_style(object, Some(id))
    })?;
    let id = applied.model().object_style(object)?.unwrap();
    let missing = Err(ModelError::MissingStyle(id));
    assert_eq!(other.snapshot()?.model().style(id), missing);
    let removed = doc.edit(applied.version(), |draft| {
        draft.set_style(object, None)?;
        draft.remove_style(id)?;
        assert_eq!(draft.model().style(id), missing);
        Ok(())
    })?;
    let restored = doc.undo(removed.version())?;
    let redone = doc.redo(restored.version())?;
    for snapshot in [applied, restored] {
        assert_eq!(snapshot.model().style(id)?, &bold);
        assert_eq!(snapshot.model().object_style(object)?, Some(id));
    }
    for snapshot in [removed, redone] {
        assert_eq!(snapshot.model().style(id), missing);
        assert_eq!(snapshot.model().object_style(object)?, None);
    }
    let current = other.snapshot()?;
    assert_eq!(current.version(), untouched.version());
    assert_eq!(current.model().object_style(independent)?, None);
    assert_eq!(current.model().style(id), missing);
    Ok(())
}

#[test]
fn same_revision_from_another_document_is_not_a_valid_precondition() -> Result<(), ModelError> {
    let (doc, [id, _]) = pair()?;
    let (other, _) = pair()?;
    let local = doc.snapshot()?;
    let foreign = other.snapshot()?;
    assert_ne!(local.version(), foreign.version());
    assert_eq!(
        doc.edit(foreign.version(), |_| unreachable!()).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(
        doc.mark_saved(&foreign).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(doc.snapshot()?.version(), local.version());
    let changed = doc.edit(local.version(), |m| m.replace(id, number(2)))?;
    assert_eq!(
        doc.undo(foreign.version()).err(),
        Some(ModelError::WrongDocument)
    );
    let undone = doc.undo(changed.version())?;
    assert_eq!(
        doc.redo(foreign.version()).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(
        doc.redo(undone.version())?.content_id(),
        changed.content_id()
    );
    assert_eq!(other.snapshot()?.version(), foreign.version());
    Ok(())
}
