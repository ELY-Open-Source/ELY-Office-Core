use std::num::NonZeroU64;

use super::DeleteDirection::{Backward, Forward};
use super::*;
use crate::Layout;
use crate::Position::Grapheme;
use crate::SelectMode::{Add, Extend, Replace};
use crate::model::{Cell, CellAddress, DiagnosticKind, Document, Location, Model, Object, Table};

const COPY_ONLY: TextActions = TextActions {
    copy: true,
    cut: false,
    paste: false,
    delete_backward: false,
    delete_forward: false,
};

fn open(document: Document) -> Result<(Session<'static>, View, Version), ModelError> {
    let mut session = Session::default();
    let version = document.snapshot()?.version();
    let account = session.ledger().document();
    let id = session.attach(account, document, None, None)?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(914_400).unwrap(),
        content_height_emu: NonZeroU64::new(685_800).unwrap(),
    };
    let view = session.attach_view(id, layout)?;
    Ok((session, view, version))
}

fn paragraph(value: &str) -> Result<(Session<'static>, View, Version, EditTarget), ModelError> {
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph(value.into()))?);
    let (session, view, v) = open(Document::new(model)?)?;
    Ok((session, view, v, target))
}

fn unchanged(doc: &Document, v: Version) -> Result<(), ModelError> {
    assert_eq!(doc.snapshot()?.version(), v);
    assert!(!doc.is_modified()?);
    assert_eq!(doc.undo(v).err(), Some(ModelError::NothingToUndo));
    Ok(())
}

#[test]
fn extending_by_key_enables_copy_and_cut_without_a_revision() -> Result<(), ModelError> {
    let (session, mut view, v, target) = paragraph("R-17")?;
    let doc = session.document(v.document)?;
    session.select_targets(&mut view, v, &[target])?;
    assert_eq!(session.text_actions(&view, v)?, TextActions::default());
    assert_eq!(
        session.delete_text(&mut view, v, Forward).err(),
        Some(ModelError::InvalidLocation)
    );
    session.select_text(&mut view, v, target, Grapheme(1), Replace)?;
    session.move_caret(&mut view, v, Movement::Next, true)?;
    session.move_caret(&mut view, v, Movement::Next, true)?;
    let selected = session.text_ranges(&view)?;
    assert_eq!(selected[0].anchor.grapheme, 1);
    assert_eq!(selected[0].focus.grapheme, 3);
    assert_eq!(session.selected_text(&view)?, ["-1"]);
    assert_eq!(
        session.text_actions(&view, v)?,
        TextActions {
            copy: true,
            cut: true,
            paste: true,
            delete_backward: true,
            delete_forward: true,
        }
    );
    let (mut closed, mut other, old, at) = paragraph("R-17")?;
    closed.select_text(&mut other, old, at, Grapheme(1), Replace)?;
    closed.close(old.document)?;
    assert_eq!(
        closed.text_actions(&other, old),
        Err(ModelError::WrongDocument)
    );
    assert_eq!(
        closed.delete_text(&mut other, old, Forward).err(),
        Some(ModelError::WrongDocument)
    );
    assert_eq!(session.text_ranges(&view)?, selected);
    unchanged(doc, v)?;

    let deleted = session.delete_text(&mut view, v, Forward)?;
    assert_eq!(target.text(deleted.model())?, "R7");
    let caret = session.text_ranges(&view)?;
    assert_eq!(caret[0].bytes(), 1..1);
    let stale = ModelError::StaleRevision {
        expected: v.revision,
        actual: deleted.version().revision,
    };
    assert_eq!(session.text_actions(&view, v), Err(stale));
    assert_eq!(
        session.delete_text(&mut view, v, Backward).err(),
        Some(stale)
    );
    assert_eq!(session.text_ranges(&view)?, caret);
    let undone = doc.undo(deleted.version())?;
    assert_eq!(target.text(undone.model())?, "R-17");
    unchanged(doc, undone.version())
}

#[test]
fn a_key_removes_one_whole_grapheme_on_either_side() -> Result<(), ModelError> {
    let (session, mut view, v, target) = paragraph("界e\u{301}👩🏽‍💻ن\u{64e}!")?;
    session.select_text(&mut view, v, target, Grapheme(2), Replace)?;
    let mut version = v;
    for (direction, value) in [
        (Backward, "界👩🏽‍💻ن\u{64e}!"),
        (Forward, "界ن\u{64e}!"),
        (Forward, "界!"),
    ] {
        let next = session.delete_text(&mut view, version, direction)?;
        assert_eq!(target.text(next.model())?, value);
        assert_eq!(next.version().revision, version.revision + 1);
        version = next.version();
        let caret = session.text_ranges(&view)?[0];
        assert_eq!(caret.anchor, caret.focus);
        assert_eq!(caret.focus.grapheme, 1);
        assert_eq!(caret.focus.utf8, "界".len());
    }
    Ok(())
}

#[test]
fn edge_keys_keep_the_frame_history_and_redo() -> Result<(), crate::render::RenderError> {
    let (session, mut view, v, target) = paragraph("甲")?;
    let doc = session.document(v.document)?;
    session.select_text(&mut view, v, target, Grapheme(0), Replace)?;
    let removed = session.delete_text(&mut view, v, Forward)?;
    assert_eq!(target.text(removed.model())?, "");
    let empty = removed.version();
    assert_eq!(
        session.text_actions(&view, empty)?,
        TextActions {
            paste: true,
            ..TextActions::default()
        }
    );
    for direction in [Forward, Backward] {
        let same = session.delete_text(&mut view, empty, direction)?;
        assert_eq!(same.version(), empty);
    }
    let restored = doc.undo(empty)?;
    let version = restored.version();
    for (position, direction) in [(0, Backward), (1, Forward)] {
        session.select_text(&mut view, version, target, Grapheme(position), Replace)?;
        let viewport = crate::render::Viewport::new(64, 64, 1., 1.)?;
        let frame = session.frame(&mut view, viewport, &[])?;
        assert_eq!(
            session.text_actions(&view, version)?,
            TextActions {
                paste: true,
                delete_backward: position == 1,
                delete_forward: position == 0,
                ..TextActions::default()
            }
        );
        let same = session.delete_text(&mut view, version, direction)?;
        assert_eq!(same.version(), version);
        session.check_frame(&view, frame.key())?;
        unchanged(doc, version)?;
    }
    assert_eq!(doc.redo(version)?.content_id(), removed.content_id());
    Ok(())
}

#[test]
fn touching_carets_merge_across_selection_order_in_one_undo_step() -> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = EditTarget::Object(model.insert(Object::Paragraph("abcdefg".into()))?);
    let mut table = Table::new(1, 1).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                text: "甲🇺🇳".into(),
                ..Cell::default()
            },
        )
        .unwrap();
    let cell = EditTarget::Cell(CellAddress {
        table: model.insert(Object::Table(table))?,
        row: 0,
        column: 0,
    });
    let (session, mut view, v) = open(Document::new(model)?)?;
    let doc = session.document(v.document)?;
    let base = doc.snapshot()?;
    for (target, at, mode) in [
        (paragraph, 2, Replace),
        (paragraph, 7, Add),
        (paragraph, 5, Extend),
        (paragraph, 0, Add),
        (paragraph, 3, Add),
        (cell, 2, Add),
        (paragraph, 1, Add),
    ] {
        session.select_text(&mut view, v, target, Grapheme(at), mode)?;
    }
    assert!(session.text_actions(&view, v)?.cut);
    let next = session.delete_text(&mut view, v, Backward)?;
    assert_eq!(next.version().revision, v.revision + 1);
    assert_eq!(paragraph.text(next.model())?, "de");
    assert_eq!(cell.text(next.model())?, "甲");
    let carets = session.text_ranges(&view)?;
    assert_eq!(carets.len(), 3);
    for (range, (target, at)) in carets
        .iter()
        .zip([(paragraph, 2), (cell, 1), (paragraph, 0)])
    {
        assert_eq!(range.target, target);
        assert_eq!(range.anchor, range.focus);
        assert_eq!(range.focus.grapheme, at);
    }
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    unchanged(doc, undone.version())?;
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), next.content_id());
    let pasted = session.paste_text(&mut view, redone.version(), &["X", "Y", "Z"])?;
    assert_eq!(paragraph.text(pasted.model())?, "ZdeX");
    assert_eq!(cell.text(pasted.model())?, "甲Y");
    Ok(())
}

#[test]
fn an_edge_caret_is_retained_when_only_another_caret_can_delete() -> Result<(), ModelError> {
    let (session, mut view, v, target) = paragraph("abc")?;
    session.select_text(&mut view, v, target, Grapheme(0), Replace)?;
    session.select_text(&mut view, v, target, Grapheme(3), Add)?;
    let actions = session.text_actions(&view, v)?;
    assert!(actions.delete_forward && actions.delete_backward && actions.paste);
    assert!(!actions.copy && !actions.cut);
    let next = session.delete_text(&mut view, v, Forward)?;
    assert_eq!(target.text(next.model())?, "bc");
    let carets = session.text_ranges(&view)?;
    assert_eq!(carets.len(), 2);
    assert_eq!(carets[0].bytes(), 0..0);
    assert_eq!(carets[1].bytes(), 2..2);
    Ok(())
}

#[test]
fn one_protected_range_blocks_the_whole_edit_but_allows_copy() -> Result<(), ModelError> {
    let mut model = Model::default();
    let plain = EditTarget::Object(model.insert(Object::Paragraph("ab".into()))?);
    let locked = model.insert(Object::Paragraph("cd".into()))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(locked))?;
    let (session, mut view, v) = open(Document::new(model)?)?;
    session.select_text(&mut view, v, plain, Grapheme(1), Replace)?;
    session.select_text(&mut view, v, EditTarget::Object(locked), Grapheme(2), Add)?;
    session.move_caret(&mut view, v, Movement::Start, true)?;
    let before = session.text_ranges(&view)?;
    assert_eq!(session.text_actions(&view, v)?, COPY_ONLY);
    assert!(matches!(
        session.delete_text(&mut view, v, Backward),
        Err(ModelError::Restricted {
            object: Some(id),
            reason: DiagnosticKind::ProtectedRegion,
            ..
        }) if id == locked
    ));
    assert_eq!(session.text_ranges(&view)?, before);
    assert_eq!(session.selected_text(&view)?, ["", "cd"]);
    let doc = session.document(v.document)?;
    assert_eq!(plain.text(doc.snapshot()?.model())?, "ab");
    unchanged(doc, v)
}

#[test]
fn a_read_only_document_allows_copying_committed_text() -> Result<(), ModelError> {
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph("甲乙".into()))?);
    let (session, mut view, v) = open(Document::new_read_only(model)?)?;
    session.select_text(&mut view, v, target, Grapheme(1), Replace)?;
    assert_eq!(session.text_actions(&view, v)?, TextActions::default());
    session.move_caret(&mut view, v, Movement::End, true)?;
    assert_eq!(session.text_actions(&view, v)?, COPY_ONLY);
    assert_eq!(
        session.delete_text(&mut view, v, Forward).err(),
        Some(ModelError::ReadOnly)
    );
    assert_eq!(session.selected_text(&view)?, ["乙"]);
    let doc = session.document(v.document)?;
    assert_eq!(doc.snapshot()?.version(), v);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn rejected_keys_keep_the_composition_ready_to_commit() -> Result<(), ModelError> {
    let (session, mut view, v, target) = paragraph("甲乙")?;
    let doc = session.document(v.document)?;
    view.set_focused(true);
    session.select_text(&mut view, v, target, Grapheme(1), Replace)?;
    session.move_caret(&mut view, v, Movement::End, true)?;
    let before = session.text_ranges(&view)?;
    let id = session.begin_composition(&mut view, v)?;
    session.update_composition(&mut view, id, "bing")?;
    assert_eq!(session.text_actions(&view, v)?, COPY_ONLY);
    for direction in [Backward, Forward] {
        assert_eq!(
            session.delete_text(&mut view, v, direction).err(),
            Some(ModelError::InvalidLocation)
        );
        assert_eq!(view.preedit(), Some("bing"));
        assert_eq!(session.text_ranges(&view)?, before);
        assert_eq!(session.selected_text(&view)?, ["乙"]);
        unchanged(doc, v)?;
    }
    let committed = session.commit_composition(&mut view, id, "丙")?;
    assert_eq!(target.text(committed.model())?, "甲丙");
    let undone = doc.undo(committed.version())?;
    assert_eq!(target.text(undone.model())?, "甲乙");
    unchanged(doc, undone.version())
}

#[test]
fn resolving_a_removed_target_is_an_error_even_for_an_action_query() -> Result<(), ModelError> {
    let (session, mut view, v, target) = paragraph("abc")?;
    let doc = session.document(v.document)?;
    session.select_text(&mut view, v, target, Grapheme(1), Replace)?;
    let removed = doc.edit(v, |tx| tx.remove(target.object()).map(|_| ()))?;
    let missing = ModelError::MissingObject(target.object());
    assert_eq!(session.text_actions(&view, removed.version()), Err(missing));
    assert_eq!(
        session
            .delete_text(&mut view, removed.version(), Forward)
            .err(),
        Some(missing)
    );
    let restored = doc.undo(removed.version())?;
    assert_eq!(session.text_ranges(&view)?[0].bytes(), 1..1);
    unchanged(doc, restored.version())
}
