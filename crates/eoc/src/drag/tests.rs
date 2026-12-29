use std::num::NonZeroU64;

use super::*;
use crate::Layout;
use crate::model::{CellAddress, DiagnosticKind, Document, Location, Model, Shape, Table, Version};
use crate::render::{
    Draw, EMU_PER_LOGICAL_PX as PX, MAX_EMU,
    RenderError::{InvalidGeometry, InvalidSelection, StaleFrame},
    Viewport,
};

const START: DevicePoint = DevicePoint { x: 2., y: 2. };
const END: DevicePoint = DevicePoint { x: 3., y: 4. };
const RGBA: [u8; 4] = [0, 0, 0, 255];

fn drawing(x: i64, y: i64, shape: Shape) -> Drawing {
    Drawing {
        left_emu: x * PX,
        top_emu: y * PX,
        width_emu: 8 * PX as u64,
        height_emu: 8 * PX as u64,
        shape,
    }
}

fn draw(id: ObjectId) -> Draw {
    Draw::Drawing {
        id,
        angle: 0,
        rgba: RGBA,
    }
}

fn open(model: Model, ids: &[ObjectId]) -> Result<(Session<'static>, View), RenderError> {
    let mut session = Session::default();
    let document = session.add_document(model, None)?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(914_400).unwrap(),
        content_height_emu: NonZeroU64::new(685_800).unwrap(),
    };
    let mut view = session.attach_view(document, layout)?;
    let version = session.document(document)?.snapshot()?.version();
    let targets: Vec<_> = ids.iter().copied().map(EditTarget::Object).collect();
    session.select_targets(&mut view, version, &targets)?;
    Ok((session, view))
}

fn unchanged(doc: &Document, version: Version) -> Result<(), RenderError> {
    assert_eq!(doc.snapshot()?.version(), version);
    assert!(!doc.is_modified()?);
    assert_eq!(doc.undo(version).err(), Some(ModelError::NothingToUndo));
    Ok(())
}

#[test]
fn multi_drag_uses_the_original_pointer_and_one_history_entry() -> Result<(), RenderError> {
    let mut model = Model::default();
    let first = model.insert(Object::Drawing(drawing(4, 10, Shape::Rectangle)))?;
    let fixed = model.insert(Object::Drawing(drawing(30, 9, Shape::Ellipse)))?;
    let second = model.insert(Object::Drawing(drawing(45, 30, Shape::Ellipse)))?;
    let connector = Shape::Connector {
        start: first,
        end: second,
    };
    let line = model.insert(Object::Drawing(drawing(12, 15, connector.clone())))?;
    let (session, mut view) = open(model, &[line, second, first])?;
    let selection = view.selected_targets();
    let doc = session.document(view.document())?;
    let base = doc.snapshot()?;
    let viewport = Viewport::new(256, 256, 1.25, 1.6)?
        .with_frozen(Point::from_logical_px(8., 0.)?)?
        .with_scroll(Point::from_logical_px(20., 5.)?)?
        .with_rtl(true)
        .with_rotation(90 * 60_000);
    let frame = session.frame(&mut view, viewport, &[draw(first), draw(second)])?;
    let start = DevicePoint { x: 242., y: 244. };
    let mid = DevicePoint { x: 234., y: 232. };
    let end = DevicePoint { x: 254., y: 238. };
    let drag = session.begin_drag(&view, &frame, start)?;
    let preview = session.drag_preview(&view, &drag, mid)?;
    assert_eq!(preview[0], (first, drawing(30, 14, Shape::Rectangle)));
    let expected = vec![
        (first, drawing(27, 4, Shape::Rectangle)),
        (second, drawing(68, 24, Shape::Ellipse)),
        (line, drawing(35, 9, connector)),
    ];
    assert_eq!(session.drag_preview(&view, &drag, end)?, expected);
    assert_eq!(session.drag_preview(&view, &drag, mid)?, preview);
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert!(!doc.is_modified()?);
    session.check_frame(&view, frame.key())?;

    let moved = session.drop_drawings(&mut view, drag, end)?;
    assert_eq!(view.frame, None);
    assert_eq!(view.selected_targets(), selection);
    assert_eq!(moved.version().revision, base.version().revision + 1);
    assert!(moved.changes().reordered.is_empty());
    assert_eq!(moved.changes().updated.len(), 3);
    assert_eq!(moved.model().order(), base.model().order());
    assert_eq!(moved.model().object(fixed)?, base.model().object(fixed)?);
    for (id, object) in expected {
        assert_eq!(moved.model().object(id)?, &Object::Drawing(object));
    }
    let undone = doc.undo(moved.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    unchanged(doc, undone.version())?;
    assert_eq!(doc.redo(undone.version())?.content_id(), moved.content_id());
    Ok(())
}

#[test]
fn dropping_the_handle_cancels_and_sub_emu_motion_has_no_history() -> Result<(), RenderError> {
    let mut model = Model::default();
    let shape = Shape::TextBox("text".into());
    let id = model.insert(Object::Drawing(drawing(10, 10, shape.clone())))?;
    let (session, mut view) = open(model, &[id])?;
    let doc = session.document(view.document())?;
    let viewport = Viewport::new(64, 64, 1., 1.)?;
    let handle = Draw::Overlay {
        id,
        role: Overlay::DragHandle(3),
        bounds: Rect::from_emu(PX, PX, 4 * PX as u64, 4 * PX as u64)?,
        rgba: RGBA,
    };
    let frame = session.frame(&mut view, viewport, &[handle])?;
    let drag = session.begin_drag(&view, &frame, START)?;
    assert_eq!(
        session.drag_preview(&view, &drag, END)?,
        [(id, drawing(11, 12, shape))]
    );
    drop(drag);
    session.check_frame(&view, frame.key())?;
    let at = |fraction: f64| DevicePoint {
        x: START.x + fraction / PX as f64,
        y: START.y,
    };
    let drag = session.begin_drag(&view, &frame, at(0.4))?;
    let dropped = session.drop_drawings(&mut view, drag, at(0.6))?;
    assert_eq!(dropped.version(), frame.key().version);
    unchanged(doc, frame.key().version)
}

#[test]
fn drag_needs_a_selected_drawing_and_an_unobstructed_hit() -> Result<(), RenderError> {
    let mut model = Model::default();
    let id = model.insert(Object::Drawing(drawing(0, 0, Shape::Rectangle)))?;
    let other = model.insert(Object::Drawing(drawing(0, 0, Shape::Ellipse)))?;
    let paragraph = model.insert(Object::Paragraph(String::new()))?;
    let table = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    let (session, mut view) = open(model, &[id])?;
    let viewport = Viewport::new(64, 64, 1., 1.)?;
    let overlay = Draw::Overlay {
        id,
        role: Overlay::Selection,
        bounds: Rect::from_emu(0, 0, 4 * PX as u64, 4 * PX as u64)?,
        rgba: RGBA,
    };
    for draws in [vec![], vec![draw(id), draw(other)], vec![draw(id), overlay]] {
        let frame = session.frame(&mut view, viewport, &draws)?;
        assert_eq!(
            session.begin_drag(&view, &frame, START).err(),
            Some(InvalidSelection)
        );
        session.check_frame(&view, frame.key())?;
    }
    let version = session.document(view.document())?.snapshot()?.version();
    let cell = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    for (extra, error) in [
        (
            EditTarget::Object(paragraph),
            RenderError::UnsupportedObject(paragraph),
        ),
        (EditTarget::Cell(cell), InvalidSelection),
    ] {
        session.select_targets(&mut view, version, &[EditTarget::Object(id), extra])?;
        let frame = session.frame(&mut view, viewport, &[draw(id)])?;
        assert_eq!(session.begin_drag(&view, &frame, START).err(), Some(error));
        session.check_frame(&view, frame.key())?;
    }
    Ok(())
}

#[test]
fn invalid_geometry_in_one_target_preserves_the_whole_group() -> Result<(), RenderError> {
    let mut model = Model::default();
    let first = model.insert(Object::Drawing(drawing(0, 0, Shape::Rectangle)))?;
    let limit = model.insert(Object::Drawing(Drawing {
        left_emu: MAX_EMU as i64 - 8 * PX,
        ..drawing(0, 0, Shape::Ellipse)
    }))?;
    let broken = model.insert(Object::Drawing(Drawing {
        width_emu: u64::MAX,
        ..drawing(0, 0, Shape::Rectangle)
    }))?;
    let (session, mut view) = open(model, &[first, limit])?;
    let doc = session.document(view.document())?;
    let viewport = Viewport::new(64, 64, 1., 1.)?;
    let frame = session.frame(&mut view, viewport, &[draw(first)])?;
    let selection = view.selected_targets();
    for point in [DevicePoint { x: f64::NAN, y: 3. }, END] {
        let drag = session.begin_drag(&view, &frame, START)?;
        assert_eq!(
            session.drag_preview(&view, &drag, point),
            Err(InvalidGeometry)
        );
        assert_eq!(
            session.drop_drawings(&mut view, drag, point).err(),
            Some(InvalidGeometry)
        );
        assert_eq!(view.selected_targets(), selection);
        session.check_frame(&view, frame.key())?;
    }
    session.select_targets(
        &mut view,
        frame.key().version,
        &[EditTarget::Object(first), EditTarget::Object(broken)],
    )?;
    let invalid = session.frame(&mut view, viewport, &[draw(first)])?;
    assert_eq!(
        session.begin_drag(&view, &invalid, START).err(),
        Some(InvalidGeometry)
    );
    unchanged(doc, frame.key().version)
}

#[test]
fn a_protected_member_prevents_the_entire_drag() -> Result<(), RenderError> {
    let mut model = Model::default();
    let first = model.insert(Object::Drawing(drawing(0, 0, Shape::Rectangle)))?;
    let second = model.insert(Object::Drawing(drawing(8, 8, Shape::Ellipse)))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(second))?;
    let (session, mut view) = open(model, &[first, second])?;
    let viewport = Viewport::new(64, 64, 1., 1.)?;
    let frame = session.frame(&mut view, viewport, &[draw(first), draw(second)])?;
    assert!(matches!(
        session.begin_drag(&view, &frame, START),
        Err(RenderError::Model(ModelError::Restricted {
            object: Some(id),
            reason: DiagnosticKind::ProtectedRegion,
            ..
        })) if id == second
    ));
    session.check_frame(&view, frame.key())?;
    unchanged(session.document(view.document())?, frame.key().version)
}

#[test]
fn a_structure_lock_rejects_the_transaction_and_keeps_the_frame() -> Result<(), RenderError> {
    let mut model = Model::default();
    let first = model.insert(Object::Drawing(drawing(0, 0, Shape::Rectangle)))?;
    let second = model.insert(Object::Drawing(drawing(8, 8, Shape::Ellipse)))?;
    model.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    let (session, mut view) = open(model, &[first, second])?;
    let doc = session.document(view.document())?;
    let viewport = Viewport::new(64, 64, 1., 1.)?;
    let frame = session.frame(&mut view, viewport, &[draw(first), draw(second)])?;
    let drag = session.begin_drag(&view, &frame, START)?;
    assert!(matches!(
        session.drop_drawings(&mut view, drag, END),
        Err(RenderError::Model(ModelError::Restricted {
            reason: DiagnosticKind::ProtectedStructure,
            ..
        }))
    ));
    session.check_frame(&view, frame.key())?;
    unchanged(doc, frame.key().version)
}

fn reject_stale(session: &Session<'_>, view: &mut View, drag: DrawingDrag) {
    let current = view.frame;
    let selection = view.selected_targets();
    assert_eq!(session.drag_preview(view, &drag, END), Err(StaleFrame));
    assert_eq!(
        session.drop_drawings(view, drag, END).err(),
        Some(StaleFrame)
    );
    assert_eq!(view.frame, current);
    assert_eq!(view.selected_targets(), selection);
}

#[test]
fn drags_cannot_cross_views_frames_or_concurrent_edits() -> Result<(), RenderError> {
    let mut model = Model::default();
    let id = model.insert(Object::Drawing(drawing(0, 0, Shape::Rectangle)))?;
    let (mut session, mut view) = open(model, &[id])?;
    let mut peer = session.attach_view(view.document(), view.layout())?;
    session.select(&mut peer, Some(id))?;
    let viewport = Viewport::new(64, 64, 1., 1.)?;
    let frame = session.frame(&mut view, viewport, &[draw(id)])?;
    let other = session.frame(&mut peer, viewport, &[draw(id)])?;
    assert_eq!(
        session.begin_drag(&view, &other, START).err(),
        Some(StaleFrame)
    );
    let drag = session.begin_drag(&view, &frame, START)?;
    reject_stale(&session, &mut peer, drag);
    session.check_frame(&peer, other.key())?;

    let drag = session.begin_drag(&view, &frame, START)?;
    let rebuilt = session.frame(&mut view, viewport, &[draw(id)])?;
    reject_stale(&session, &mut view, drag);
    let drag = session.begin_drag(&view, &rebuilt, START)?;
    session.select(&mut view, None)?;
    reject_stale(&session, &mut view, drag);
    session.select(&mut view, Some(id))?;
    let frame = session.frame(&mut view, viewport, &[draw(id)])?;
    let drag = session.begin_drag(&view, &frame, START)?;
    session.resources_changed()?;
    reject_stale(&session, &mut view, drag);

    let frame = session.frame(&mut view, viewport, &[draw(id)])?;
    let drag = session.begin_drag(&view, &frame, START)?;
    session.drag_preview(&view, &drag, END)?;
    let doc = session.document(view.document())?;
    let changed = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                doc.edit(frame.key().version, |draft| {
                    draft.replace(id, Object::Drawing(drawing(10, 7, Shape::Ellipse)))
                })
            })
            .join()
            .unwrap()
    })?;
    reject_stale(&session, &mut view, drag);
    assert_eq!(doc.snapshot()?.version(), changed.version());
    assert_eq!(
        doc.snapshot()?.model().object(id)?,
        &Object::Drawing(drawing(10, 7, Shape::Ellipse))
    );
    Ok(())
}
