use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::*;
use crate::{Cell, Equation, Object, Style, Table};

fn atom(s: &str) -> Object {
    Object::Equation(Equation::Atom(s.to_owned()))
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
    assert_eq!(edited.changes().cells, [address].into());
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
