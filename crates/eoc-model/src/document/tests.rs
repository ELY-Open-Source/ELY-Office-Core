use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::*;
use crate::{Cell, Equation, Object, Style, Table};

fn atom(s: &str) -> Object {
    Object::Equation(Equation::Atom(s.to_owned()))
}

#[test]
fn a_collision_only_in_redo_keeps_the_loader_and_all_history_unchanged() -> Result<(), ModelError> {
    let (doc, mut loader) = Document::begin_load(Model::default(), false)?;
    let first = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.insert(atom("1"))?;
        Ok(())
    })?;
    let id = first.model().order()[0];
    let before = doc.undo(first.version())?;
    let mut duplicate = first.model().fork();
    duplicate.insert(atom("2"))?;
    assert_eq!(
        loader.append(&doc, duplicate).err(),
        Some(ModelError::WrongDocument)
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), before.version());
    assert!(std::ptr::eq(current.model(), before.model()));
    assert!(!doc.is_modified()?);
    let mut chunk = Model::default();
    let source = chunk.insert(atom("3"))?;
    let baseline = loader.append(&doc, chunk)?;
    assert_eq!(baseline.model().order(), &[source]);
    assert_eq!(baseline.version().external, 1);
    let redone = doc.redo(doc.snapshot()?.version())?;
    assert_eq!(redone.content_id(), first.content_id());
    assert_eq!(redone.model().order(), &[id, source]);
    Ok(())
}

#[test]
fn exhausted_external_version_rejects_a_chunk_without_publishing() -> Result<(), ModelError> {
    let (doc, mut loader) = Document::begin_load(Model::default(), false)?;
    doc.state()?.current.version.external = u64::MAX;
    let before = doc.snapshot()?;
    let mut chunk = Model::default();
    chunk.insert(atom("1"))?;
    assert_eq!(
        loader.append(&doc, chunk).err(),
        Some(ModelError::VersionExhausted)
    );
    let after = doc.snapshot()?;
    assert_eq!(after.version(), before.version());
    assert!(std::ptr::eq(after.model(), before.model()));
    assert!(after.model().order().is_empty());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn exhausted_external_version_keeps_cache_history_intact() -> Result<(), ModelError> {
    let mut model = Model::default();
    let key = model.record_external(None)?;
    let doc = Document::new(model)?;
    doc.state()?.current.version.external = u64::MAX - 1;
    let initial = doc.snapshot()?;
    let edit = doc.update_external(initial.version(), &key, Arc::from([1]))?;
    assert_eq!(edit.version().external, u64::MAX);
    assert_eq!(
        doc.update_external(edit.version(), &key, Arc::from([2]))
            .err(),
        Some(ModelError::VersionExhausted)
    );
    assert_eq!(
        doc.undo(edit.version()).err(),
        Some(ModelError::VersionExhausted)
    );
    let state = doc.state()?;
    assert_eq!(state.current.version, edit.version());
    assert!(std::ptr::eq(state.current.model(), edit.model()));
    assert_eq!(state.saved.id, initial.content_id());
    assert_eq!(state.undo.len(), 1);
    assert_eq!(state.undo[0].id, initial.content_id());
    assert!(state.redo.is_empty());
    Ok(())
}

#[test]
fn duplicate_external_keys_reject_the_entire_batch() -> Result<(), ModelError> {
    let mut model = Model::default();
    let key = model.record_external(None)?;
    let mut collision = model.fork();
    let skipped = collision.record_external(None)?;
    let (doc, mut loader) = Document::begin_load(model, false)?;
    let initial = doc.snapshot()?;
    assert_eq!(
        loader.append(&doc, collision).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(doc.snapshot()?.version(), initial.version());
    let baseline = loader.append(&doc, Model::default())?;
    assert_eq!(baseline.model().external(key.id())?, None);
    assert_eq!(
        baseline.model().external(skipped.id()),
        Err(ModelError::WrongDocument)
    );
    assert!(std::ptr::eq(doc.snapshot()?.model(), initial.model()));
    Ok(())
}

#[test]
fn restored_prefixes_share_ids_and_return_to_the_initial_save() -> Result<(), ModelError> {
    let doc = Document::new(Model::default())?;
    let initial = doc.snapshot()?;
    let objects = vec![atom("1"), atom("1"), atom("3"), atom("4")];
    let restored = doc.restore_insertions(10, 2, objects.clone())?;
    assert_eq!(restored.kind(), ChangeKind::Restore);
    assert_eq!(restored.previous_version(), initial.version());
    assert_eq!(restored.version().revision, 10);
    assert_eq!(restored.version().document, initial.version().document);
    let ids = restored.model().order();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(restored.changes().inserted, [ids[0], ids[1]].into());
    assert!(doc.is_modified()?);
    let first = doc.undo(restored.version())?;
    assert_eq!(first.model().order(), &ids[..1]);
    assert_eq!(first.changes().removed, [ids[1]].into());
    assert!(std::ptr::eq(
        first.model().object(ids[0])?,
        restored.model().object(ids[0])?
    ));
    let empty = doc.undo(first.version())?;
    assert_eq!(empty.content_id(), initial.content_id());
    assert_eq!(doc.saved_revision()?, 0);
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(empty.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let one = doc.redo(empty.version())?;
    assert_eq!(one.content_id(), first.content_id());
    let two = doc.redo(one.version())?;
    assert_eq!(two.content_id(), restored.content_id());
    assert!(std::ptr::eq(two.model(), restored.model()));
    let three = doc.redo(two.version())?;
    let four = doc.redo(three.version())?;
    assert_eq!(four.version().revision, 16);
    assert_eq!(&four.model().order()[..3], three.model().order());
    assert_eq!(&four.model().order()[..2], ids);
    for (&id, value) in four.model().order().iter().zip(&objects) {
        assert_eq!(four.model().object(id)?, value);
    }
    assert_eq!(
        doc.redo(four.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    let other = Document::new(Model::default())?.restore_insertions(10, 2, objects)?;
    assert_ne!(other.content_id(), restored.content_id());
    assert!(ids.iter().all(|id| !other.model().order().contains(id)));
    Ok(())
}

#[test]
fn an_invalid_redo_prefix_never_publishes_the_valid_prefix() -> Result<(), ModelError> {
    let mut foreign = Model::default();
    let style = foreign.insert_style(Style::default())?;
    let mut table = Table::new(1, 1).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                style: Some(style),
                ..Cell::default()
            },
        )
        .unwrap();
    let doc = Document::new(Model::default())?;
    let before = doc.snapshot()?;
    let failed = doc.restore_insertions(3, 1, vec![atom("1"), Object::Table(table)]);
    assert_eq!(failed.err(), Some(ModelError::MissingStyle(style)));
    let current = doc.snapshot()?;
    assert_eq!(current.version(), before.version());
    assert!(std::ptr::eq(current.model(), before.model()));
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(current.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    assert_eq!(
        doc.redo(current.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    let ready = doc.restore_insertions(2, 0, vec![atom("1")])?;
    assert_eq!(ready.content_id(), before.content_id());
    assert!(!doc.is_modified()?);
    assert_eq!(doc.redo(ready.version())?.model().order().len(), 1);
    Ok(())
}

#[test]
fn restoration_requires_a_fresh_empty_document() -> Result<(), ModelError> {
    let mut styled = Model::default();
    styled.insert_style(Style::default())?;
    let mut populated = Model::default();
    populated.insert(atom("0"))?;
    let calculating = Document::new(Model::default())?;
    let round = calculating.begin_calculation(calculating.snapshot()?.version())?;
    let edited = Document::new(Model::default())?;
    let inserted = edited.edit(edited.snapshot()?.version(), |draft| {
        draft.insert(atom("0"))?;
        Ok(())
    })?;
    let undone = edited.undo(inserted.version())?;
    let restored = Document::new(Model::default())?;
    restored.restore_insertions(0, 0, vec![])?;
    for doc in [
        &Document::new(styled)?,
        &Document::new(populated)?,
        &calculating,
        &edited,
        &restored,
    ] {
        let before = doc.snapshot()?;
        let result = doc.restore_insertions(1, 1, vec![atom("1")]);
        assert_eq!(result.err(), Some(ModelError::WrongDocument));
        let after = doc.snapshot()?;
        assert_eq!(after.version(), before.version());
        assert_eq!(after.content_id(), before.content_id());
    }
    calculating.publish_calculation(round, [])?;
    assert_eq!(
        edited.redo(undone.version())?.content_id(),
        inserted.content_id()
    );
    Ok(())
}

#[test]
fn a_locked_document_cannot_hold_another_document_queue() -> Result<(), ModelError> {
    let a = Document::new(Model::default())?;
    let b = Document::new(Model::default())?;
    let (send, receive) = mpsc::channel();
    let held = a.state()?;
    thread::scope(|s| {
        s.spawn(|| {
            let result = b.snapshot().and_then(|base| {
                b.edit(base.version(), |m| {
                    m.insert(atom("1"))?;
                    Ok(())
                })
            });
            send.send(result).unwrap();
        });
        let response = receive.recv_timeout(Duration::from_secs(10));
        drop(held);
        assert_eq!(response.unwrap()?.version().revision, 1);
        Ok::<_, ModelError>(())
    })?;
    assert_eq!(a.snapshot()?.version().revision, 0);
    Ok(())
}

#[test]
fn counters_never_wrap_or_consume_the_history_on_failure() -> Result<(), ModelError> {
    let doc = Document::new(Model::default())?;
    let base = doc.snapshot()?;
    let insert = doc.edit(base.version(), |m| {
        m.insert(atom("0"))?;
        Ok(())
    })?;
    doc.undo(insert.version())?;
    {
        let mut state = doc.state()?;
        state.current.version.revision = u64::MAX;
        state.current.version.external = u64::MAX;
        state.issued_calculation = u64::MAX;
    }
    let version = doc.snapshot()?.version();
    assert_eq!(
        doc.edit(version, |_| unreachable!()).err(),
        Some(ModelError::VersionExhausted)
    );
    assert_eq!(doc.redo(version).err(), Some(ModelError::VersionExhausted));
    assert_eq!(
        doc.begin_calculation(version).err(),
        Some(ModelError::VersionExhausted)
    );
    assert_eq!(
        doc.invalidate_external(version).err(),
        Some(ModelError::VersionExhausted)
    );
    let state = doc.state()?;
    assert_eq!(state.current.version, version);
    assert_eq!(state.current.content_id(), base.content_id());
    assert_eq!(state.redo.len(), 1);
    assert_eq!(state.redo[0].id, insert.content_id());
    assert!(state.undo.is_empty());
    Ok(())
}

#[test]
fn reversing_a_value_edit_recovers_the_saved_content_identity() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = model.insert(atom("1"))?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    assert_eq!(initial.kind(), ChangeKind::Initial);
    let saved = doc.edit(initial.version(), |m| m.replace(a, atom("2")))?;
    doc.mark_saved(&saved)?;
    let changed = doc.edit(saved.version(), |m| m.replace(a, atom("3")))?;
    assert!(doc.is_modified()?);
    let current = doc.edit(changed.version(), |m| m.replace(a, atom("2")))?;
    assert_eq!(current.kind(), ChangeKind::Edit);
    assert_eq!(current.content_id(), saved.content_id());
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.mark_saved(&initial),
        Err(ModelError::StaleRevision {
            expected: 0,
            actual: 1
        })
    );
    assert_eq!(doc.saved_revision()?, 1);
    let back = doc.undo(current.version())?;
    assert_eq!(back.kind(), ChangeKind::Undo);
    assert_eq!(back.content_id(), changed.content_id());
    let noop = doc.edit(back.version(), |m| {
        m.replace(a, atom("4"))?;
        m.replace(a, atom("3"))
    })?;
    assert!(noop.changes().is_empty());
    assert_eq!(noop.content_id(), back.content_id());
    assert_eq!(noop.version().revision, back.version().revision + 1);
    let forward = doc.redo(noop.version())?;
    assert_eq!(forward.kind(), ChangeKind::Redo);
    assert_eq!(forward.content_id(), saved.content_id());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn publishing_takes_the_changed_path_and_undo_restores_shared_roots() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut ids = Vec::new();
    for _ in 0..1024 {
        ids.push(model.insert(atom("a"))?);
    }
    let document = Document::new(model)?;
    let old = document.snapshot()?;
    let current = document.edit(old.version(), |draft| draft.replace(ids[500], atom("b")))?;
    for index in [1, 999] {
        assert!(std::ptr::eq(
            old.model().entry(ids[index])?,
            current.model().entry(ids[index])?
        ));
    }
    assert!(old.model().order.ptr_eq(&current.model().order));
    assert!(current.model().order_cache.get().is_none());
    assert_eq!(old.model().object(ids[500])?, &atom("a"));
    assert_eq!(current.model().object(ids[500])?, &atom("b"));
    let restored = document.undo(current.version())?;
    assert!(std::ptr::eq(old.model(), restored.model()));
    assert_eq!(restored.previous_version(), current.version());
    assert!(std::ptr::eq(
        current.model(),
        document.redo(restored.version())?.model()
    ));
    Ok(())
}

#[test]
fn a_sparse_cell_edit_shares_distant_blocks_and_reports_only_its_anchor() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let mut grid = Table::new(1_048_576, 16_384).unwrap();
    for row in (0..grid.rows()).step_by(256) {
        grid.set(
            row,
            1,
            Cell {
                text: row.to_string(),
                ..Cell::default()
            },
        )
        .unwrap();
    }
    let table = model.insert(Object::Table(grid))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let Object::Table(old) = before.model().object(table)? else {
        unreachable!()
    };
    let address = CellAddress {
        table,
        row: 524_288,
        column: 1,
    };
    let edited = doc.edit(before.version(), |draft| {
        let mut next = old.clone();
        next.set(address.row, address.column, Cell::default())
            .unwrap();
        draft.replace(table, Object::Table(next))
    })?;
    let Object::Table(new) = edited.model().object(table)? else {
        unreachable!()
    };
    assert_eq!(old.cell(address.row, 1).unwrap().text, "524288");
    assert_eq!(new.cell(address.row, 1), Some(&Cell::default()));
    for row in [0, 1_048_320] {
        assert!(std::ptr::eq(
            old.cell(row, 1).unwrap(),
            new.cell(row, 1).unwrap()
        ));
    }
    assert_eq!(edited.changes().cells, crate::CellSet::from([address]));
    assert_eq!(edited.changes().updated, [table].into());
    assert_eq!(edited.changes().invalidated, [table].into());
    let restored = doc.undo(edited.version())?;
    assert_eq!(restored.changes(), edited.changes());
    assert!(std::ptr::eq(restored.model(), before.model()));
    Ok(())
}

#[test]
fn new_and_replaced_cells_require_valid_styles_before_publication() -> Result<(), ModelError> {
    let mut model = Model::default();
    let removed = model.insert_style(Style::default())?;
    model.remove_style(removed)?;
    let mut grid = Table::new(2, 1).unwrap();
    grid.set(0, 0, Cell::default()).unwrap();
    let table = model.insert(Object::Table(grid.clone()))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    for row in 0..2 {
        let mut next = grid.clone();
        next.set(
            row,
            0,
            Cell {
                style: Some(removed),
                ..Cell::default()
            },
        )
        .unwrap();
        let result = doc.edit(before.version(), |m| m.replace(table, Object::Table(next)));
        assert_eq!(result.err(), Some(ModelError::MissingStyle(removed)));
        let current = doc.snapshot()?;
        assert_eq!(current.version(), before.version());
        assert!(std::ptr::eq(current.model(), before.model()));
        assert_eq!(
            doc.undo(current.version()).err(),
            Some(ModelError::NothingToUndo)
        );
    }
    Ok(())
}

#[test]
fn a_panicking_edit_never_exposes_a_draft_or_poisons_publication() -> Result<(), ModelError> {
    let doc = Document::new(Model::default())?;
    let old = doc.snapshot()?;
    let failure = std::panic::catch_unwind(|| {
        doc.edit(old.version(), |draft| {
            draft.insert(atom("x"))?;
            panic!()
        })
    });
    assert!(failure.is_err());
    let live = doc.snapshot()?;
    assert_eq!(old.version(), live.version());
    assert!(live.model().order().is_empty());
    assert_eq!(
        doc.undo(live.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let next = doc.edit(live.version(), |draft| {
        draft.insert(atom("y"))?;
        Ok(())
    })?;
    assert_eq!(next.version().revision, 1);
    Ok(())
}
