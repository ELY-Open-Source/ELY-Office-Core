use eoc::model::{CellAddress, Model, ModelError, Object, Table};
use eoc::{
    EditTarget, Layout, Position,
    SelectMode::{Add, Extend, Replace},
    Session,
};
use std::num::NonZeroU64;

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(914400).unwrap(),
    content_height_emu: NonZeroU64::new(685800).unwrap(),
};

#[test]
fn extending_an_added_area_keeps_the_first_rectangle_when_overlapped_and_shrunk()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(1, 8).unwrap()))?;
    let cell = |column| {
        EditTarget::Cell(CellAddress {
            table,
            row: 0,
            column,
        })
    };
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let v = session.document(id)?.snapshot()?.version();
    let mut view = session.attach_view(id, LAYOUT)?;
    session.select_target(&mut view, v, cell(0), Replace)?;
    session.select_target(&mut view, v, cell(2), Extend)?;
    session.select_target(&mut view, v, cell(6), Add)?;
    session.select_target(&mut view, v, cell(7), Extend)?;
    assert_eq!(view.selected_targets(), [0, 1, 2, 6, 7].map(cell));
    session.select_target(&mut view, v, cell(1), Extend)?;
    assert_eq!(view.selected_targets(), [0, 6, 5, 4, 3, 2, 1].map(cell));
    session.select_target(&mut view, v, cell(5), Extend)?;
    assert_eq!(view.selected_targets(), [0, 1, 2, 6, 5].map(cell));
    assert_eq!(session.document(id)?.snapshot()?.version(), v);
    Ok(())
}

#[test]
fn deleting_touching_ranges_leaves_one_caret_for_following_input() -> Result<(), ModelError> {
    let mut model = Model::default();
    let paragraph = EditTarget::Object(model.insert(Object::Paragraph("0123".into()))?);
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let document = session.document(id)?;
    let v = document.snapshot()?.version();
    let mut view = session.attach_view(id, LAYOUT)?;
    for (pos, mode) in [(1, Replace), (2, Extend), (3, Add), (2, Extend)] {
        session.select_text(&mut view, v, paragraph, Position::Grapheme(pos), mode)?;
    }
    let erased = session.paste_text(&mut view, v, &[""])?;
    assert_eq!(paragraph.text(erased.model())?, "03");
    let ranges = session.text_ranges(&view)?;
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].bytes(), 1..1);
    let typed = session.paste_text(&mut view, erased.version(), &["1"])?;
    assert_eq!(paragraph.text(typed.model())?, "013");
    let undone = document.undo(typed.version())?;
    assert_eq!(paragraph.text(undone.model())?, "03");
    assert_eq!(
        paragraph.text(document.undo(undone.version())?.model())?,
        "0123"
    );
    Ok(())
}

#[test]
fn redistributing_identical_text_moves_the_carets_without_a_new_revision() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph("aa".into()))?);
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let document = session.document(id)?;
    let v = document.snapshot()?.version();
    let mut view = session.attach_view(id, LAYOUT)?;
    for (pos, mode) in [(0, Replace), (1, Extend), (2, Add), (1, Extend)] {
        session.select_text(&mut view, v, target, Position::Grapheme(pos), mode)?;
    }
    let same = session.paste_text(&mut view, v, &["aa", ""])?;
    assert_eq!(same.version(), v);
    assert!(!document.is_modified()?);
    let ranges = session.text_ranges(&view)?;
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].bytes(), 2..2);
    let next = session.paste_text(&mut view, v, &["1"])?;
    assert_eq!(target.text(next.model())?, "aa1");
    Ok(())
}
