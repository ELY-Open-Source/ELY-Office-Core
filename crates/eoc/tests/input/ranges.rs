use std::num::NonZeroU64;

use eoc::SelectMode::{Add, Extend, Replace};
use eoc::model::{
    Capability, Cell, CellAddress, CellRange, DiagnosticKind, Location, Model, ModelError, Object,
    Snapshot, Table, Version,
};
use eoc::{DropAction, EditTarget, Layout, Movement, Position, SelectMode, Session, View};

fn open(model: Model) -> Result<(Session<'static>, View, Snapshot), ModelError> {
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(100_000).unwrap(),
        content_height_emu: NonZeroU64::new(200_000).unwrap(),
    };
    let view = session.attach_view(id, layout)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok((session, view, snapshot))
}

fn paragraph(model: &mut Model, value: &str) -> Result<EditTarget, ModelError> {
    let id = model.insert(Object::Paragraph(value.into()))?;
    Ok(EditTarget::Object(id))
}

fn select(
    session: &Session<'_>,
    view: &mut View,
    version: Version,
    target: EditTarget,
    mode: SelectMode,
    [anchor, focus]: [usize; 2],
) -> Result<(), ModelError> {
    session.select_text(view, version, target, Position::Grapheme(anchor), mode)?;
    session.select_text(view, version, target, Position::Grapheme(focus), Extend)
}

fn check_carets(
    session: &Session<'_>,
    view: &View,
    expected: &[(EditTarget, &str)],
) -> Result<(), ModelError> {
    let ranges = session.text_ranges(view)?;
    assert_eq!(ranges.len(), expected.len());
    for (range, &(target, prefix)) in ranges.iter().zip(expected) {
        assert_eq!(range.target, target);
        assert_eq!(range.anchor, range.focus);
        assert_eq!(range.focus.utf8, prefix.len());
        assert_eq!(range.focus.utf16, prefix.encode_utf16().count());
    }
    Ok(())
}

fn check_one_edit(
    session: &Session<'_>,
    before: &Snapshot,
    after: &Snapshot,
) -> Result<(), ModelError> {
    let doc = session.document(before.version().document)?;
    assert_eq!(after.previous_version(), before.version());
    assert_eq!(after.version().revision, before.version().revision + 1);
    let restored = doc.undo(after.version())?;
    assert_eq!(restored.content_id(), before.content_id());
    assert_eq!(
        doc.undo(restored.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    assert_eq!(
        doc.redo(restored.version())?.content_id(),
        after.content_id()
    );
    Ok(())
}

#[test]
fn keyboard_extension_shrinks_reverses_and_collapses_at_grapheme_edges() -> Result<(), ModelError> {
    use Movement::{End, Next, Previous, Start};
    let mut model = Model::default();
    let text = "中e\u{301}👩\u{200d}🔬ع\u{64e}z";
    let p = paragraph(&mut model, text)?;
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    s.select_text(&mut view, v, p, Position::Utf16(3), Replace)?;
    let stops = [(0, 0), (3, 1), (6, 3), (17, 8), (21, 10), (22, 11)];
    for (movement, extend, anchor, focus) in [
        (Next, true, 2, 3),
        (Next, true, 2, 4),
        (Previous, true, 2, 3),
        (Previous, true, 2, 2),
        (Previous, true, 2, 1),
        (Start, true, 2, 0),
        (End, true, 2, 5),
        (Previous, false, 2, 2),
        (End, false, 5, 5),
        (Start, true, 5, 0),
        (Next, false, 5, 5),
    ] {
        s.move_caret(&mut view, v, movement, extend)?;
        let ranges = s.text_ranges(&view)?;
        assert_eq!(ranges.len(), 1);
        let range = ranges[0];
        for (point, index) in [(range.anchor, anchor), (range.focus, focus)] {
            assert_eq!(point.grapheme, index);
            assert_eq!((point.utf8, point.utf16), stops[index]);
        }
        let bytes = stops[anchor.min(focus)].0..stops[anchor.max(focus)].0;
        assert_eq!(s.selected_text(&view)?, [&text[bytes]]);
    }
    assert_eq!(s.document(v.document)?.snapshot()?.version(), v);
    Ok(())
}

#[test]
fn paste_broadcasts_or_pairs_in_selection_order() -> Result<(), ModelError> {
    for (values, first, second, late, middle) in [
        (&["中"][..], "甲中-🙂-中尾", "x中z", "甲中-🙂-中", "x中"),
        (
            &["e\u{301}🙂", "AB", "中"][..],
            "甲中-🙂-e\u{301}🙂尾",
            "xABz",
            "甲中-🙂-e\u{301}🙂",
            "xAB",
        ),
    ] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "甲bc-🙂-de尾")?;
        let q = paragraph(&mut model, "x文z")?;
        let (s, mut view, before) = open(model)?;
        let v = before.version();
        let mut observer = s.attach_view(v.document, view.layout())?;
        select(&s, &mut observer, v, p, Replace, [4, 5])?;
        select(&s, &mut view, v, p, Replace, [8, 6])?;
        select(&s, &mut view, v, q, Add, [1, 2])?;
        select(&s, &mut view, v, p, Add, [1, 3])?;
        assert_eq!(s.selected_text(&view)?, ["de", "文", "bc"]);
        assert_eq!(view.selected_targets(), [p, q]);
        let after = s.paste_text(&mut view, v, values)?;
        assert_eq!(p.text(after.model())?, first);
        assert_eq!(q.text(after.model())?, second);
        assert_eq!(p.text(before.model())?, "甲bc-🙂-de尾");
        let carets = [(p, late), (q, middle), (p, "甲中")];
        check_carets(&s, &view, &carets)?;
        assert_eq!(s.selected_text(&observer)?, ["🙂"]);
        assert_eq!(s.text_ranges(&observer)?[0].anchor.grapheme, 3);
        check_one_edit(&s, &before, &after)?;
        check_carets(&s, &view, &carets)?;
        assert_eq!(s.selected_text(&observer)?, ["🙂"]);
    }
    Ok(())
}

#[test]
fn repeated_prefix_insertion_rebases_each_view_at_the_insertions() -> Result<(), ModelError> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "aaaaa")?;
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    let mut other = s.attach_view(v.document, view.layout())?;
    s.select_text(&mut other, v, p, Position::Utf8(2), Replace)?;
    s.select_text(&mut view, v, p, Position::Utf8(3), Replace)?;
    s.select_text(&mut view, v, p, Position::Utf8(1), Add)?;
    let after = s.paste_text(&mut view, v, &["a", "aa"])?;
    assert_eq!(p.text(after.model())?, "aaaaaaaa");
    check_carets(&s, &view, &[(p, "aaaaaa"), (p, "aaa")])?;
    check_carets(&s, &other, &[(p, "aaaa")])?;
    let doc = s.document(v.document)?;
    let restored = doc.undo(after.version())?;
    assert_eq!(restored.content_id(), before.content_id());
    check_carets(&s, &other, &[(p, "aa")])?;
    doc.redo(restored.version())?;
    check_carets(&s, &other, &[(p, "aaaa")])
}

#[test]
fn touching_ranges_keep_separate_carets_at_their_own_replacement_ends() -> Result<(), ModelError> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "ab尾")?;
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    select(&s, &mut view, v, p, Replace, [0, 1])?;
    select(&s, &mut view, v, p, Add, [2, 1])?;
    assert_eq!(s.selected_text(&view)?, ["a", "b"]);
    let after = s.paste_text(&mut view, v, &["中🙂", "e\u{301}"])?;
    assert_eq!(p.text(after.model())?, "中🙂e\u{301}尾");
    check_carets(&s, &view, &[(p, "中🙂"), (p, "中🙂e\u{301}")])?;
    check_one_edit(&s, &before, &after)
}

#[test]
fn drop_moves_or_copies_before_after_and_across_paragraphs_in_one_step() -> Result<(), ModelError> {
    use DropAction::{Copy, Move};
    for (action, across, at, first, second, prefix) in [
        (Move, false, 0, "🙂a中b尾", "e\u{301}!", "🙂a"),
        (Copy, false, 0, "🙂a中🙂ab尾", "e\u{301}!", "🙂a"),
        (Move, false, 5, "中b尾🙂a", "e\u{301}!", "中b尾🙂a"),
        (Copy, false, 5, "中🙂ab尾🙂a", "e\u{301}!", "中🙂ab尾🙂a"),
        (Move, true, 1, "中b尾", "e\u{301}🙂a!", "e\u{301}🙂a"),
        (Copy, true, 1, "中🙂ab尾", "e\u{301}🙂a!", "e\u{301}🙂a"),
    ] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "中🙂ab尾")?;
        let q = paragraph(&mut model, "e\u{301}!")?;
        let (s, mut view, before) = open(model)?;
        let v = before.version();
        let to = if across { q } else { p };
        select(&s, &mut view, v, p, Replace, [3, 1])?;
        assert_eq!(s.selected_text(&view)?, ["🙂a"]);
        let after = s.drop_text(&mut view, v, to, Position::Grapheme(at), action)?;
        assert_eq!(p.text(after.model())?, first);
        assert_eq!(q.text(after.model())?, second);
        assert_eq!(after.changes().updated.contains(&q.object()), across);
        assert_eq!(
            after.changes().updated.contains(&p.object()),
            !across || action == Move
        );
        check_carets(&s, &view, &[(to, prefix)])?;
        check_one_edit(&s, &before, &after)?;
        check_carets(&s, &view, &[(to, prefix)])?;
    }
    Ok(())
}

#[test]
fn invalid_boundaries_overlaps_and_wrong_paste_counts_leave_selection_intact()
-> Result<(), ModelError> {
    use Position::{Grapheme, Utf8, Utf16};
    let mut model = Model::default();
    let p = paragraph(&mut model, "A🙂e\u{301}bc")?;
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    let invalid = Some(ModelError::InvalidLocation);
    select(&s, &mut view, v, p, Replace, [1, 3])?;
    let original = s.text_ranges(&view)?;
    for at in [Utf8(2), Utf16(2), Utf8(6), Grapheme(6), Grapheme(2)] {
        assert_eq!(s.select_text(&mut view, v, p, at, Add).err(), invalid);
        assert_eq!(
            s.drop_text(&mut view, v, p, at, DropAction::Move).err(),
            invalid
        );
        assert_eq!(s.text_ranges(&view)?, original);
    }
    s.select_text(&mut view, v, p, Grapheme(4), Add)?;
    let both = s.text_ranges(&view)?;
    assert_eq!(
        s.select_text(&mut view, v, p, Grapheme(2), Extend).err(),
        invalid
    );
    assert_eq!(
        s.drop_text(&mut view, v, p, Grapheme(0), DropAction::Copy)
            .err(),
        invalid
    );
    assert_eq!(s.paste_text(&mut view, v, &[]).err(), invalid);
    assert_eq!(s.paste_text(&mut view, v, &["a", "b", "c"]).err(), invalid);
    assert_eq!(s.text_ranges(&view)?, both);
    let same = s.paste_text(&mut view, v, &["🙂e\u{301}", ""])?;
    assert_eq!(same.version(), v);
    assert_eq!(same.content_id(), before.content_id());
    assert_eq!(
        s.document(v.document)?.undo(v).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

#[test]
fn a_protected_cell_rejects_the_entire_paste_or_drop_but_not_its_neighbor() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let p = paragraph(&mut model, "abc")?;
    let mut grid = Table::new(1, 2).unwrap();
    grid.set(
        0,
        1,
        Cell {
            text: "x".into(),
            ..Cell::default()
        },
    )
    .unwrap();
    let table = model.insert(Object::Table(grid))?;
    model.report(
        DiagnosticKind::ProtectedRegion,
        Location::Cells(CellRange {
            table,
            first_row: 0,
            first_column: 1,
            row_count: 1,
            column_count: 1,
        }),
    )?;
    let cell = |column| {
        EditTarget::Cell(CellAddress {
            table,
            row: 0,
            column,
        })
    };
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    let denied = Some(ModelError::Restricted {
        object: Some(table),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    });
    select(&s, &mut view, v, p, Replace, [0, 2])?;
    for action in [DropAction::Copy, DropAction::Move] {
        let result = s.drop_text(&mut view, v, cell(1), Position::Utf8(0), action);
        assert_eq!(result.err(), denied);
        assert_eq!(s.selected_text(&view)?, ["ab"]);
    }
    s.select_text(&mut view, v, cell(0), Position::Utf8(0), Add)?;
    select(&s, &mut view, v, cell(1), Add, [1, 0])?;
    let ranges = s.text_ranges(&view)?;
    assert_eq!(s.paste_text(&mut view, v, &["1", "2", "3"]).err(), denied);
    assert_eq!(s.text_ranges(&view)?, ranges);
    assert_eq!(s.selected_text(&view)?, ["ab", "", "x"]);
    let doc = s.document(v.document)?;
    assert_eq!(doc.snapshot()?.version(), v);
    assert_eq!(doc.undo(v).err(), Some(ModelError::NothingToUndo));

    select(&s, &mut view, v, p, Replace, [0, 2])?;
    s.select_text(&mut view, v, cell(0), Position::Utf8(0), Add)?;
    let after = s.paste_text(&mut view, v, &["1", "2"])?;
    assert_eq!(p.text(after.model())?, "1c");
    assert_eq!(cell(0).text(after.model())?, "2");
    assert_eq!(cell(1).text(after.model())?, "x");
    check_one_edit(&s, &before, &after)
}

#[test]
fn object_extension_uses_document_order_and_add_toggles_membership() -> Result<(), ModelError> {
    let mut model = Model::default();
    let a = paragraph(&mut model, "A")?;
    let b = paragraph(&mut model, "B")?;
    let c = paragraph(&mut model, "C")?;
    let d = paragraph(&mut model, "D")?;
    model.move_to(c.object(), 1)?;
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    let other = s.attach_view(v.document, view.layout())?;
    s.select_target(&mut view, v, a, Replace)?;
    s.select_target(&mut view, v, d, Extend)?;
    assert_eq!(view.selected_targets(), [a, c, b, d]);
    s.select_target(&mut view, v, c, Extend)?;
    assert_eq!(view.selected_targets(), [a, c]);
    s.select_target(&mut view, v, d, Replace)?;
    s.select_target(&mut view, v, a, Extend)?;
    assert_eq!(view.selected_targets(), [d, b, c, a]);
    s.select_target(&mut view, v, c, Add)?;
    assert_eq!(view.selected_targets(), [d, b, a]);
    s.select_target(&mut view, v, c, Add)?;
    assert_eq!(view.selected_targets(), [d, b, a, c]);
    assert_eq!(view.selection(), Some(c.object()));
    assert_eq!(
        s.select_targets(&mut view, v, &[a, b, a]),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(view.selected_targets(), [d, b, a, c]);
    for target in [c, a, b, d] {
        s.select_target(&mut view, v, target, Add)?;
    }
    assert_eq!(view.selection(), None);
    assert!(view.selected_targets().is_empty());
    assert_eq!(
        s.select_target(&mut view, v, a, Extend),
        Err(ModelError::InvalidLocation)
    );
    assert!(other.selected_targets().is_empty());
    assert_eq!(s.document(v.document)?.snapshot()?.version(), v);
    Ok(())
}

#[test]
fn rectangle_visits_merged_anchors_once_and_rejects_invalid_endpoints() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut grid = Table::new(3, 3).unwrap();
    grid.set(
        0,
        1,
        Cell {
            row_span: 2,
            column_span: 2,
            ..Cell::default()
        },
    )
    .unwrap();
    let table = model.insert(Object::Table(grid))?;
    let other = model.insert(Object::Table(Table::new(1025, 1024).unwrap()))?;
    let address = |row, column| CellAddress { table, row, column };
    let at = |row, column| EditTarget::Cell(address(row, column));
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    let mut anchors = [at(0, 0), at(0, 1), at(1, 0), at(2, 0), at(2, 1), at(2, 2)];
    s.select_target(&mut view, v, at(0, 0), Replace)?;
    s.select_target(&mut view, v, at(2, 2), Extend)?;
    assert_eq!(view.selected_targets(), anchors);
    s.select_target(&mut view, v, at(2, 2), Replace)?;
    s.select_target(&mut view, v, at(0, 0), Extend)?;
    anchors.reverse();
    assert_eq!(view.selected_targets(), anchors);
    for cell in [
        address(0, 2),
        address(1, 1),
        address(1, 2),
        address(3, 0),
        address(0, 3),
    ] {
        assert_eq!(
            s.select_target(&mut view, v, EditTarget::Cell(cell), Extend),
            Err(ModelError::InvalidCell(cell))
        );
    }
    let distant = |row, column| {
        EditTarget::Cell(CellAddress {
            table: other,
            row,
            column,
        })
    };
    for target in [EditTarget::Object(table), distant(0, 0)] {
        assert_eq!(
            s.select_target(&mut view, v, target, Extend),
            Err(ModelError::InvalidLocation)
        );
    }
    assert_eq!(view.selected_targets(), anchors);
    s.select_target(&mut view, v, distant(0, 0), Replace)?;
    assert_eq!(
        s.select_target(&mut view, v, distant(1024, 1023), Extend),
        Err(ModelError::ResourceLimit)
    );
    assert_eq!(view.selected_targets(), [distant(0, 0)]);
    Ok(())
}

#[test]
fn stale_commands_cannot_replace_another_views_edit_or_the_current_selection()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "abc")?;
    let (s, mut view, before) = open(model)?;
    let v = before.version();
    let mut writer = s.attach_view(v.document, view.layout())?;
    select(&s, &mut view, v, p, Replace, [0, 1])?;
    s.select_text(&mut writer, v, p, Position::Utf8(3), Replace)?;
    let after = s.paste_text(&mut writer, v, &["!"])?;
    let stale = ModelError::StaleRevision {
        expected: v.revision,
        actual: after.version().revision,
    };
    let at = Position::Grapheme(2);
    assert_eq!(s.select_target(&mut view, v, p, Replace), Err(stale));
    assert_eq!(s.select_text(&mut view, v, p, at, Extend), Err(stale));
    assert_eq!(s.move_caret(&mut view, v, Movement::Next, true), Err(stale));
    assert_eq!(s.paste_text(&mut view, v, &["?"]).err(), Some(stale));
    assert_eq!(
        s.drop_text(&mut view, v, p, at, DropAction::Move).err(),
        Some(stale)
    );
    assert_eq!(s.selected_text(&view)?, ["a"]);
    check_carets(&s, &writer, &[(p, "abc!")])?;
    let current = s.document(v.document)?.snapshot()?;
    assert_eq!(current.version(), after.version());
    assert_eq!(p.text(current.model())?, "abc!");
    check_one_edit(&s, &before, &after)
}
