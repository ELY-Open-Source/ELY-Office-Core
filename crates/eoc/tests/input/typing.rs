use std::num::NonZeroU64;

use eoc::SelectMode::{Add, Extend, Replace};
use eoc::model::{CellAddress, ChangeKind, Document, Model, ModelError, Object, Snapshot, Table};
use eoc::{DeleteDirection, EditTarget, Layout, Movement, Position, Session, View};

type Result<T> = std::result::Result<T, ModelError>;

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(100_000).unwrap(),
    content_height_emu: NonZeroU64::new(200_000).unwrap(),
};

fn editor() -> Result<(Session<'static>, View, Snapshot, EditTarget)> {
    let mut model = Model::default();
    let p = EditTarget::Object(model.insert(Object::Paragraph("abc".into()))?);
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let before = session.document(id)?.snapshot()?;
    let mut view = session.attach_view(id, LAYOUT)?;
    view.set_focused(true);
    session.select_text(
        &mut view,
        before.version(),
        p,
        Position::Grapheme(1),
        Replace,
    )?;
    Ok((session, view, before, p))
}

fn check_history(doc: &Document, target: EditTarget, states: &[&str]) -> Result<()> {
    let (&last, previous) = states.split_last().unwrap();
    let mut current = doc.snapshot()?;
    assert_eq!(target.text(current.model())?, last);
    for &text in previous.iter().rev() {
        current = doc.undo(current.version())?;
        assert_eq!(target.text(current.model())?, text);
    }
    assert_eq!(
        doc.undo(current.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    for &text in &states[1..] {
        current = doc.redo(current.version())?;
        assert_eq!(target.text(current.model())?, text);
    }
    assert_eq!(
        doc.redo(current.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    Ok(())
}

#[test]
fn mixed_typing_publishes_each_revision_and_rebases_both_views_in_one_undo() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    let v = before.version();
    let doc = s.document(v.document)?;
    let mut other = s.attach_view(v.document, LAYOUT)?;
    s.select_text(&mut other, v, p, Position::Utf8(2), Replace)?;
    s.select_text(&mut other, v, p, Position::Utf8(3), Extend)?;

    let mut prefix = String::from("a");
    let mut current = before.clone();
    for (value, grapheme) in [
        ("b", 2),
        ("中", 3),
        ("e", 4),
        ("\u{301}", 4),
        ("👩", 5),
        ("\u{200d}", 5),
        ("🔬", 5),
        ("ع\u{64e}", 6),
    ] {
        let next = s.type_text(&mut view, current.version(), value)?;
        prefix.push_str(value);
        assert_eq!(next.kind(), ChangeKind::Edit);
        assert_eq!(next.previous_version(), current.version());
        assert_eq!(next.version().revision, current.version().revision + 1);
        assert_eq!(doc.snapshot()?.version(), next.version());
        assert_ne!(next.content_id(), current.content_id());
        assert_eq!(p.text(next.model())?, format!("{prefix}bc"));
        let ranges = s.text_ranges(&view)?;
        assert_eq!(ranges.len(), 1);
        assert_eq!(ranges[0].anchor, ranges[0].focus);
        assert_eq!(ranges[0].focus.utf8, prefix.len());
        assert_eq!(ranges[0].focus.utf16, prefix.encode_utf16().count());
        assert_eq!(ranges[0].focus.grapheme, grapheme);
        assert_eq!(s.selected_text(&other)?, ["c"]);
        assert_eq!(s.text_ranges(&other)?[0].anchor.utf8, prefix.len() + 1);
        current = next;
    }
    assert_eq!(p.text(before.model())?, "abc");
    let restored = doc.undo(current.version())?;
    assert_eq!(restored.content_id(), before.content_id());
    assert_eq!(s.text_ranges(&view)?[0].bytes(), 1..1);
    assert_eq!(s.text_ranges(&other)?[0].bytes(), 2..3);
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(restored.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let redone = doc.redo(restored.version())?;
    assert_eq!(redone.content_id(), current.content_id());
    assert_eq!(s.text_ranges(&view)?[0].bytes(), prefix.len()..prefix.len());
    assert_eq!(s.selected_text(&other)?, ["c"]);
    Ok(())
}

#[test]
fn saving_splits_typing_and_a_new_branch_discards_the_previous_redo() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    let doc = s.document(view.document())?;
    let first = s.type_text(&mut view, before.version(), "1")?;
    let saved = s.type_text(&mut view, first.version(), "2")?;
    doc.mark_saved(&saved)?;
    assert!(!doc.is_modified()?);
    let third = s.type_text(&mut view, saved.version(), "3")?;
    let fourth = s.type_text(&mut view, third.version(), "4")?;
    assert_eq!(p.text(fourth.model())?, "a1234bc");
    assert!(doc.is_modified()?);

    let restored = doc.undo(fourth.version())?;
    assert_eq!(restored.version().revision, fourth.version().revision + 1);
    assert_eq!(restored.content_id(), saved.content_id());
    assert_eq!(p.text(restored.model())?, "a12bc");
    assert_eq!(doc.saved_revision()?, saved.version().revision);
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&restored)?);
    let redone = doc.redo(restored.version())?;
    assert_eq!(redone.content_id(), fourth.content_id());
    assert!(doc.is_modified()?);
    assert!(doc.needs_write(&redone)?);

    let back = doc.undo(redone.version())?;
    let branch = s.type_text(&mut view, back.version(), "!")?;
    assert_eq!(p.text(branch.model())?, "a12!bc");
    assert_eq!(
        doc.redo(branch.version()).err(),
        Some(ModelError::NothingToRedo)
    );
    check_history(doc, p, &["abc", "a12bc", "a12!bc"])
}

#[test]
fn reselecting_moving_back_and_refocusing_split_input_at_the_same_position() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    let first = s.type_text(&mut view, before.version(), "1")?;
    s.select_text(&mut view, first.version(), p, Position::Utf8(2), Replace)?;
    let second = s.type_text(&mut view, first.version(), "2")?;
    s.move_caret(&mut view, second.version(), Movement::Previous, false)?;
    s.move_caret(&mut view, second.version(), Movement::Next, false)?;
    let third = s.type_text(&mut view, second.version(), "3")?;
    view.set_focused(false);
    view.set_focused(true);
    let fourth = s.type_text(&mut view, third.version(), "4")?;
    s.type_text(&mut view, fourth.version(), "5")?;
    check_history(
        s.document(view.document())?,
        p,
        &["abc", "a1bc", "a12bc", "a123bc", "a12345bc"],
    )
}

#[test]
fn another_view_and_a_direct_edit_split_typing_even_at_adjacent_offsets() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    let doc = s.document(view.document())?;
    let mut other = s.attach_view(view.document(), LAYOUT)?;
    other.set_focused(true);
    s.select_text(&mut other, before.version(), p, Position::Utf8(1), Replace)?;
    let first = s.type_text(&mut view, before.version(), "1")?;
    let second = s.type_text(&mut other, first.version(), "2")?;
    let third = s.type_text(&mut view, second.version(), "3")?;
    let direct = doc.edit(third.version(), |tx| tx.replace_utf8(p, &[(4..4, "4")]))?;
    s.type_text(&mut view, direct.version(), "5")?;
    assert_eq!(s.text_ranges(&other)?[0].bytes(), 6..6);
    check_history(
        doc,
        p,
        &["abc", "a1bc", "a12bc", "a123bc", "a1234bc", "a12345bc"],
    )
}

#[test]
fn paste_composition_and_deletion_each_stay_separate_from_typing() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    let first = s.type_text(&mut view, before.version(), "1")?;
    let pasted = s.paste_text(&mut view, first.version(), &["!"])?;
    let second = s.type_text(&mut view, pasted.version(), "2")?;
    let id = s.begin_composition(&mut view, second.version())?;
    s.update_composition(&mut view, id, "形式")?;
    assert_eq!(
        s.type_text(&mut view, second.version(), "?").err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(view.preedit(), Some("形式"));
    let committed = s.commit_composition(&mut view, id, "形势")?;
    let third = s.type_text(&mut view, committed.version(), "3")?;
    let deleted = s.delete_text(&mut view, third.version(), DeleteDirection::Backward)?;
    s.type_text(&mut view, deleted.version(), "4")?;
    check_history(
        s.document(view.document())?,
        p,
        &[
            "abc",
            "a1bc",
            "a1!bc",
            "a1!2bc",
            "a1!2形势bc",
            "a1!2形势3bc",
            "a1!2形势bc",
            "a1!2形势4bc",
        ],
    )
}

#[test]
fn selection_replacement_and_each_multi_caret_keystroke_stand_alone() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    s.move_caret(&mut view, before.version(), Movement::Previous, true)?;
    assert_eq!(s.selected_text(&view)?, ["a"]);
    let replaced = s.type_text(&mut view, before.version(), "1")?;
    let second = s.type_text(&mut view, replaced.version(), "2")?;
    let third = s.type_text(&mut view, second.version(), "3")?;
    s.select_text(&mut view, third.version(), p, Position::Utf8(0), Add)?;
    let both = s.type_text(&mut view, third.version(), "!")?;
    s.type_text(&mut view, both.version(), "?")?;
    let ranges = s.text_ranges(&view)?;
    assert_eq!(ranges.len(), 2);
    assert_eq!(ranges[0].bytes(), 7..7);
    assert_eq!(ranges[1].bytes(), 2..2);
    check_history(
        s.document(view.document())?,
        p,
        &["abc", "1bc", "123bc", "!123!bc", "!?123!?bc"],
    )
}

#[test]
fn separate_cells_in_one_table_have_distinct_typing_groups() -> Result<()> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(1, 2).unwrap()))?;
    let cell = |column| {
        EditTarget::Cell(CellAddress {
            table,
            row: 0,
            column,
        })
    };
    let mut s = Session::default();
    let id = s.add_document(model, None)?;
    let doc = s.document(id)?;
    let mut view = s.attach_view(id, LAYOUT)?;
    view.set_focused(true);
    let mut current = doc.snapshot()?;
    for (column, values) in [(0, ["1", "2"]), (1, ["3", "4"])] {
        s.select_text(
            &mut view,
            current.version(),
            cell(column),
            Position::Utf8(0),
            Replace,
        )?;
        for value in values {
            current = s.type_text(&mut view, current.version(), value)?;
        }
    }
    assert_eq!(cell(0).text(current.model())?, "12");
    assert_eq!(cell(1).text(current.model())?, "34");
    let left = doc.undo(current.version())?;
    assert_eq!(cell(0).text(left.model())?, "12");
    assert_eq!(cell(1).text(left.model())?, "");
    let restored = doc.undo(left.version())?;
    assert_eq!(cell(0).text(restored.model())?, "");
    assert_eq!(cell(1).text(restored.model())?, "");
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn rejected_input_keeps_the_selection_document_and_redo_chain() -> Result<()> {
    let (s, mut view, before, p) = editor()?;
    let doc = s.document(view.document())?;
    let changed = s.type_text(&mut view, before.version(), "1")?;
    let restored = doc.undo(changed.version())?;
    let v = restored.version();
    s.select_target(&mut view, v, p, Replace)?;
    assert_eq!(
        s.type_text(&mut view, v, "!").err(),
        Some(ModelError::InvalidLocation)
    );
    s.select_text(&mut view, v, p, Position::Utf8(1), Replace)?;
    s.select_text(&mut view, v, p, Position::Utf8(2), Extend)?;
    let selection = s.text_ranges(&view)?;
    assert_eq!(
        s.type_text(&mut view, v, "").err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(
        s.type_text(&mut view, before.version(), "?").err(),
        Some(ModelError::StaleRevision {
            expected: before.version().revision,
            actual: v.revision,
        })
    );
    assert_eq!(s.text_ranges(&view)?, selection);
    assert_eq!(s.selected_text(&view)?, ["b"]);
    assert_eq!(doc.snapshot()?.version(), v);
    assert!(!doc.is_modified()?);
    assert_eq!(doc.redo(v)?.content_id(), changed.content_id());
    Ok(())
}

#[test]
fn a_joiner_consuming_the_next_cluster_keeps_typing_contiguous() -> Result<()> {
    let (session, mut view, initial, p) = editor()?;
    let doc = session.document(view.document())?;
    let base = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(p, &[(0..p.text(initial.model())?.len(), "👩👧")])
    })?;
    session.select_text(
        &mut view,
        base.version(),
        p,
        Position::Grapheme(1),
        eoc::SelectMode::Replace,
    )?;
    let joined = session.type_text(&mut view, base.version(), "\u{200d}")?;
    assert_eq!(session.text_ranges(&view)?[0].focus.grapheme, 1);
    let extended = session.type_text(&mut view, joined.version(), "!")?;
    assert_eq!(p.text(extended.model())?, "👩‍👧!");
    assert_eq!(
        doc.undo(extended.version())?.content_id(),
        base.content_id()
    );
    Ok(())
}
