use std::num::NonZeroU64;

use eoc::model::{
    CalculatedValue::Number, CellAddress, Drawing, Model, ModelError, Object, ObjectId, Shape,
    Table, Version,
};
use eoc::render::{
    DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Overlay, Point, Rect,
    RenderError::{self, InvalidGeometry, StaleFrame},
    Target, Viewport,
};
use eoc::{Layout, Session, View};

const HIT: DevicePoint = DevicePoint { x: 1.5, y: 1.5 };
const PIXEL: DeviceRect = DeviceRect {
    x: 1,
    y: 1,
    width: 1,
    height: 1,
};
const RGBA: [u8; 4] = [17, 53, 109, 255];

fn drawing(left: i64, shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: left * EMU_PER_LOGICAL_PX,
        top_emu: 0,
        width_emu: 4 * EMU_PER_LOGICAL_PX as u64,
        height_emu: 4 * EMU_PER_LOGICAL_PX as u64,
        shape,
    })
}

fn draw(id: ObjectId) -> Draw {
    Draw::Drawing {
        id,
        angle: 0,
        rgba: RGBA,
    }
}

fn open(mut model: Model) -> Result<(Session<'static>, View, ObjectId), RenderError> {
    let object = model.insert(drawing(0, Shape::Rectangle))?;
    let mut session = Session::default();
    let document = session.add_document(model, None)?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(914_400).unwrap(),
        content_height_emu: NonZeroU64::new(685_800).unwrap(),
    };
    let view = session.attach_view(document, layout)?;
    Ok((session, view, object))
}

fn visible(
    session: &Session<'_>,
    view: &mut View,
    id: ObjectId,
) -> Result<DisplayList, RenderError> {
    let frame = session.frame(view, Viewport::new(32, 24, 1.0, 1.0)?, &[draw(id)])?;
    session.check_frame(view, frame.key())?;
    assert_eq!(
        session.hit_test(view, &frame, HIT)?,
        Some(Target::Drawing(id))
    );
    Ok(frame)
}

fn rejected(session: &Session<'_>, view: &View, frame: &DisplayList, error: RenderError) {
    assert_eq!(session.check_frame(view, frame.key()), Err(error));
    assert_eq!(session.hit_test(view, frame, HIT), Err(error));
}

#[test]
fn equal_layout_views_and_rebuilt_frames_have_unique_generations() -> Result<(), RenderError> {
    let (session, mut first, id) = open(Model::default())?;
    let mut second = session.attach_view(first.document(), first.layout())?;
    let a = visible(&session, &mut first, id)?;
    let b = visible(&session, &mut second, id)?;
    assert_eq!(a.key().version, b.key().version);
    assert_eq!(a.key().viewport, b.key().viewport);
    assert_eq!(a.commands(), b.commands());
    assert_ne!(a.key().generation(), b.key().generation());
    rejected(&session, &second, &a, StaleFrame);
    rejected(&session, &first, &b, StaleFrame);
    session.check_frame(&first, a.key())?;
    let rebuilt = visible(&session, &mut first, id)?;
    assert_ne!(rebuilt.key().generation(), a.key().generation());
    rejected(&session, &first, &a, StaleFrame);
    session.check_frame(&second, b.key())?;
    Ok(())
}

#[test]
fn zoom_scroll_and_screen_round_trips_do_not_reactivate_old_tiles() -> Result<(), RenderError> {
    let (session, mut view, id) = open(Model::default())?;
    let mut current = visible(&session, &mut view, id)?;
    let base = current.key().viewport;
    for changed in [
        Viewport::new(32, 24, 1.25, 1.0)?,
        base.with_scroll(Point::from_logical_px(1.0, 1.0)?)?,
        Viewport::new(32, 24, 1.0, 1.5)?,
        Viewport::new(64, 48, 1.0, 2.0)?,
    ] {
        let old = current.paint(PIXEL, 4)?;
        session.check_frame(&view, old.key())?;
        let next = session.frame(&mut view, changed, &[draw(id)])?;
        assert_eq!(next.key().viewport, changed);
        assert_eq!(
            session.hit_test(&view, &next, HIT)?,
            Some(Target::Drawing(id))
        );
        rejected(&session, &view, &current, StaleFrame);
        current = visible(&session, &mut view, id)?;
        assert_eq!(current.key().viewport, base);
        assert_ne!(current.key().generation(), old.key().generation());
        assert_eq!(session.check_frame(&view, old.key()), Err(StaleFrame));
        rejected(&session, &view, &next, StaleFrame);
    }
    Ok(())
}

#[test]
fn layout_selection_focus_and_preedit_invalidate_one_view() -> Result<(), RenderError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph(String::new()))?;
    let (session, mut view, id) = open(model)?;
    let layout = view.layout();
    let mut second = session.attach_view(view.document(), layout)?;
    let peer = visible(&session, &mut second, id)?;
    let initial = visible(&session, &mut view, id)?;
    view.set_layout(layout);
    session.select(&mut view, None)?;
    view.set_focused(false);
    session.check_frame(&view, initial.key())?;

    let resized = Layout {
        content_width_emu: layout.content_height_emu,
        ..layout
    };
    view.set_layout(resized);
    rejected(&session, &view, &initial, StaleFrame);
    view.set_layout(layout);
    rejected(&session, &view, &initial, StaleFrame);

    let plain = visible(&session, &mut view, id)?;
    session.select(&mut view, Some(id))?;
    rejected(&session, &view, &plain, StaleFrame);
    session.select(&mut view, None)?;
    rejected(&session, &view, &plain, StaleFrame);

    let blurred = visible(&session, &mut view, id)?;
    view.set_focused(true);
    rejected(&session, &view, &blurred, StaleFrame);
    let focused = visible(&session, &mut view, id)?;
    session.select_text(
        &mut view,
        focused.key().version,
        eoc::EditTarget::Object(paragraph),
        eoc::Position::Utf8(0),
        eoc::SelectMode::Replace,
    )?;
    let selected = visible(&session, &mut view, id)?;
    let composition = session.begin_composition(&mut view, selected.key().version)?;
    rejected(&session, &view, &selected, StaleFrame);
    session.update_composition(&mut view, composition, "x")?;
    rejected(&session, &view, &focused, StaleFrame);
    let composing = visible(&session, &mut view, id)?;
    session.update_composition(&mut view, composition, "y")?;
    rejected(&session, &view, &composing, StaleFrame);
    let updated = visible(&session, &mut view, id)?;
    session.cancel_composition(&mut view, composition)?;
    rejected(&session, &view, &updated, StaleFrame);
    let cleared = visible(&session, &mut view, id)?;
    view.set_focused(false);
    rejected(&session, &view, &cleared, StaleFrame);
    session.check_frame(&second, peer.key())?;
    Ok(())
}

#[test]
fn editing_and_history_keep_old_pixels_readable_but_stale() -> Result<(), RenderError> {
    let (session, mut view, id) = open(Model::default())?;
    let doc = session.document(view.document())?;
    let original = visible(&session, &mut view, id)?;
    let command = original.commands()[0];
    let old = original.paint(PIXEL, 4)?;
    assert_eq!(old.pixels(), RGBA);
    assert_eq!(old.key(), original.key());
    let viewport = old.key().viewport;
    let moved = doc.edit(old.key().version, |draft| {
        draft.replace(id, drawing(8, Shape::Rectangle))
    })?;
    rejected(&session, &view, &original, StaleFrame);
    let shifted = session.frame(&mut view, viewport, &[draw(id)])?;
    assert_eq!(shifted.key().version, moved.version());
    assert_eq!(session.hit_test(&view, &shifted, HIT)?, None);
    assert_eq!(shifted.paint(PIXEL, 4)?.pixels(), [0; 4]);
    let undone = doc.undo(moved.version())?;
    rejected(&session, &view, &shifted, StaleFrame);
    let restored = visible(&session, &mut view, id)?;
    assert_eq!(restored.commands(), original.commands());
    assert_eq!(restored.key().version, undone.version());
    assert_ne!(restored.key().version.revision, old.key().version.revision);
    assert_eq!(session.check_frame(&view, old.key()), Err(StaleFrame));

    let redone = doc.redo(undone.version())?;
    rejected(&session, &view, &restored, StaleFrame);
    let latest = session.frame(&mut view, viewport, &[draw(id)])?;
    assert_eq!(latest.key().version, redone.version());
    assert_eq!(latest.commands(), shifted.commands());
    rejected(&session, &view, &shifted, StaleFrame);
    assert_eq!(original.commands(), &[command]);
    assert_eq!(original.hit(HIT)?, Some(Target::Drawing(id)));
    assert_eq!(old.pixels(), RGBA);
    assert_eq!(original.paint(PIXEL, 4)?.pixels(), old.pixels());
    Ok(())
}

#[test]
fn calculation_and_external_changes_invalidate_without_editing() -> Result<(), RenderError> {
    let mut model = Model::default();
    let table = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let cell = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let (session, mut view, id) = open(model)?;
    let doc = session.document(view.document())?;
    let mut calculated = visible(&session, &mut view, id)?;
    let base = calculated.key().version;
    for previous in [None, Some(Number(42.0))] {
        let ticket = doc.begin_calculation(calculated.key().version)?;
        assert_eq!(ticket.snapshot().result(cell), previous.as_ref());
        session.check_frame(&view, calculated.key())?;
        let round = ticket.round();
        assert!(round > calculated.key().version.calculation);
        let result = doc.publish_calculation(ticket, [(cell, Number(42.0))])?;
        assert_eq!(
            result.version(),
            Version {
                calculation: round,
                ..base
            }
        );
        assert_eq!(result.result(cell), Some(&Number(42.0)));
        rejected(&session, &view, &calculated, StaleFrame);
        calculated = visible(&session, &mut view, id)?;
        assert_eq!(calculated.key().version, result.version());
    }
    let invalidated = doc.invalidate_external(calculated.key().version)?;
    assert_eq!(
        invalidated.version(),
        Version {
            external: base.external + 1,
            ..calculated.key().version
        }
    );
    assert_eq!(invalidated.result(cell), None);
    rejected(&session, &view, &calculated, StaleFrame);
    let refreshed = visible(&session, &mut view, id)?;
    assert_eq!(refreshed.key().version, invalidated.version());
    Ok(())
}

#[test]
fn resource_change_and_document_close_reject_late_results() -> Result<(), RenderError> {
    let (mut session, mut view, id) = open(Model::default())?;
    let old = visible(&session, &mut view, id)?;
    let resources = session.resources_changed()?;
    rejected(&session, &view, &old, StaleFrame);
    let current = visible(&session, &mut view, id)?;
    assert_eq!(current.key().version, old.key().version);
    assert_eq!(current.key().resources, resources);
    assert_ne!(current.key().resources, old.key().resources);
    session.close(view.document())?;
    rejected(
        &session,
        &view,
        &current,
        RenderError::Model(ModelError::WrongDocument),
    );
    assert_eq!(current.paint(PIXEL, 4)?.pixels(), RGBA);
    Ok(())
}

#[test]
fn invalid_draws_cannot_replace_the_current_frame() -> Result<(), RenderError> {
    let mut model = Model::default();
    let text = model.insert(drawing(0, Shape::TextBox("x".into())))?;
    let paragraph = model.insert(Object::Paragraph("x".into()))?;
    let (mut session, mut view, id) = open(model)?;
    let mut other = Model::default();
    let foreign = other.insert(drawing(0, Shape::Rectangle))?;
    session.add_document(other, None)?;
    let frame = visible(&session, &mut view, id)?;
    let invalid = Draw::Overlay {
        id,
        role: Overlay::Selection,
        bounds: Rect {
            top: f64::NAN,
            ..frame.commands()[0].bounds
        },
        rgba: RGBA,
    };
    for (last, error) in [
        (invalid, InvalidGeometry),
        (
            draw(foreign),
            RenderError::Model(ModelError::MissingObject(foreign)),
        ),
        (
            draw(text),
            RenderError::Layout(eoc::text::LayoutError::MissingFont),
        ),
        (draw(paragraph), RenderError::UnsupportedObject(paragraph)),
    ] {
        let attempted = session.frame(&mut view, frame.key().viewport, &[draw(id), last]);
        assert_eq!(attempted.err(), Some(error));
        session.check_frame(&view, frame.key())?;
        assert_eq!(
            session.hit_test(&view, &frame, HIT)?,
            Some(Target::Drawing(id))
        );
    }
    Ok(())
}
