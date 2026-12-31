use std::sync::Arc;

use eoc::model::{ChangeKind, Model, ModelError, Object};
use eoc::render::{
    DevicePoint, DeviceRect, Draw, EMU_PER_LOGICAL_PX, Layer, Overlay, Point, Rect, RenderError,
    Target, Viewport,
};
use eoc::text::{Fonts, Paragraph, TextStyle};
use eoc::{
    Action, ActionState, ColorSpace, DeleteDirection, DisabledReason, EditCommand, EditTarget,
    FindScope, Frame, PixelFormat, Position, Queue, RenderArea, RenderRequest, RepaintReason,
    Search, SearchOptions, SelectMode, Session, TaskError,
};

use super::{PX, engine, latin, layout, rectangle};

const UNIT: f64 = EMU_PER_LOGICAL_PX as f64;

fn at(x: f64, y: f64) -> DevicePoint {
    DevicePoint { x, y }
}

fn draw(id: eoc::model::ObjectId) -> Draw {
    Draw::Drawing {
        id,
        angle: 0,
        rgba: [255, 0, 0, 255],
    }
}

#[test]
fn view_state_returns_caret_selection_geometry_and_invalidation() {
    let mut model = Model::default();
    let text = model.insert(Object::Paragraph("EOC EOC".into())).unwrap();
    let shape = model.insert(rectangle(400, 300)).unwrap();
    let mut session = Session::default();
    let id = session.add_document(model, None).unwrap();
    let mut view = session.attach_view(id, layout(1000, 1000)).unwrap();
    let other = session.attach_view(id, layout(1000, 1000)).unwrap();
    let mut fonts = Fonts::default();
    fonts.load_file(&latin()).unwrap();
    assert!(matches!(
        session.view_frame(&mut view, &[], &mut fonts),
        Err(RenderError::InvalidGeometry)
    ));

    let start = Viewport::new(200, 100, 1.0, 1.0)
        .unwrap()
        .with_scroll(Point {
            x: 300. * UNIT,
            y: 250. * UNIT,
        })
        .unwrap();
    assert!(view.set_viewport(start));
    assert!(!view.set_viewport(start));
    let anchor = at(120., 60.);
    assert!(view.zoom_at(2.0, anchor).unwrap());
    let zoomed = view.viewport().unwrap();
    let (before, after) = (
        start.unproject(anchor).unwrap(),
        zoomed.unproject(anchor).unwrap(),
    );
    assert!((before.x - after.x).abs() < 1. && (before.y - after.y).abs() < 1.);
    assert_eq!(zoomed.zoom(), 2.0);
    for turned in [start.with_rtl(true), start.with_rotation(90 * 60_000)] {
        view.set_viewport(turned);
        view.zoom_at(0.5, anchor).unwrap();
        let after = view.viewport().unwrap().unproject(anchor).unwrap();
        let before = turned.unproject(anchor).unwrap();
        assert!((before.x - after.x).abs() < 1. && (before.y - after.y).abs() < 1.);
    }
    let frozen = Point {
        x: 100. * UNIT,
        y: 0.,
    };
    view.set_viewport(start.with_frozen(frozen).unwrap());
    view.zoom_at(2.0, anchor).unwrap();
    // The point at 420 px stops at the edge of the pane that now covers the anchor.
    let scroll = view.viewport().unwrap().scroll();
    assert!((scroll.x / UNIT - 320.).abs() < 0.01, "{scroll:?}");
    view.set_viewport(start);
    let hidden = Rect {
        left: 600. * UNIT,
        top: 260. * UNIT,
        right: 610. * UNIT,
        bottom: 270. * UNIT,
    };
    assert!(view.reveal(hidden).unwrap());
    let scroll = view.viewport().unwrap().scroll();
    assert_eq!((scroll.x / UNIT, scroll.y / UNIT), (410., 250.));
    assert!(!view.reveal(hidden).unwrap());

    view.set_viewport(start);
    let frame = session
        .view_frame(&mut view, &[draw(shape)], &mut fonts)
        .unwrap();
    assert_eq!(session.view_state(&view).unwrap().frame, Some(frame.key()));
    let hit = session
        .hit_test(&view, frame.list(), at(105., 55.))
        .unwrap();
    assert_eq!(hit, Some(Target::Drawing(shape)));

    view.set_focused(true);
    let version = session.document(id).unwrap().snapshot().unwrap().version();
    let target = EditTarget::Object(text);
    for (byte, mode) in [(4, SelectMode::Replace), (7, SelectMode::Extend)] {
        session
            .select_text(&mut view, version, target, Position::Utf8(byte), mode)
            .unwrap();
    }
    assert_eq!(session.view_state(&view).unwrap().frame, None);
    let frame = session.view_frame(&mut view, &[], &mut fonts).unwrap();
    let origin = Point::from_logical_px(310., 260.).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let typeset = session
        .typeset(
            frame.list(),
            target,
            &mut fonts,
            &style,
            &Paragraph::new(100_000_000, 228_600),
            origin,
        )
        .unwrap();
    let geometry = session
        .selection_geometry(&view, frame.list(), std::slice::from_ref(&typeset))
        .unwrap();
    assert_eq!(geometry.frame, frame.key());
    let [(_, caret)] = geometry.carets[..] else {
        panic!("{:?}", geometry.carets)
    };
    let [(_, selected)] = geometry.selected[..] else {
        panic!("{:?}", geometry.selected)
    };
    assert!(selected.left > origin.x && selected.right > selected.left);
    assert!(((caret.left + caret.right) / 2. - selected.right).abs() < 1.);

    let composition = session.begin_composition(&mut view, version).unwrap();
    session
        .update_composition(&mut view, composition, "形")
        .unwrap();
    let state = session.view_state(&view).unwrap();
    let active = state.composition.unwrap();
    assert_eq!((active.id, active.preedit.as_str()), (composition, "形"));
    assert_eq!((state.version, state.focused), (version, true));
    assert_eq!(state.ranges[0].bytes(), 4..7);
    assert!(session.view_state(&other).unwrap().ranges.is_empty());
    assert!(matches!(
        session.selection_geometry(&view, frame.list(), &[typeset]),
        Err(RenderError::StaleFrame)
    ));
}

#[test]
fn edits_return_the_revision_affected_objects_and_available_actions() {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("EOC".into())).unwrap();
    let second = model.insert(Object::Paragraph("EOC".into())).unwrap();
    let mut session = Session::default();
    let id = session.add_document(model, None).unwrap();
    let mut view = session.attach_view(id, layout(100, 100)).unwrap();
    let start = session.document(id).unwrap().snapshot().unwrap().version();
    let state = |view: &_, version, action| session.action_state(view, version, action);
    use ActionState::{Available, Disabled, Failed, Mixed, ReadOnly};
    assert_eq!(
        state(&view, start, Action::Undo),
        Disabled(DisabledReason::NothingToUndo)
    );
    assert_eq!(
        state(&view, start, Action::Paste),
        Disabled(DisabledReason::NoSelection)
    );
    let target = EditTarget::Object(first);
    session
        .select_text(
            &mut view,
            start,
            target,
            Position::Utf8(0),
            SelectMode::Replace,
        )
        .unwrap();
    assert_eq!(
        state(&view, start, Action::Copy),
        Disabled(DisabledReason::EmptySelection)
    );
    assert_eq!(
        state(&view, start, Action::DeleteBackward),
        Disabled(DisabledReason::AtBoundary)
    );
    let typed = session
        .execute(&mut view, start, EditCommand::Type("1"))
        .unwrap();
    assert_eq!(typed.version().revision, start.revision + 1);
    assert!(typed.affected().updated.contains(&first));
    assert!(!typed.affected().updated.contains(&second));
    assert_eq!(typed.action(Action::Undo), Some(Available));
    assert_eq!(typed.action(Action::DeleteBackward), Some(Available));
    assert!(matches!(
        state(&view, start, Action::Undo),
        Failed(ModelError::StaleRevision { .. })
    ));
    let search = Search::new("EOC", SearchOptions::default()).unwrap();
    let found = session
        .find_text(typed.version(), &search, FindScope::Document, || false)
        .unwrap();
    assert_eq!(found.len(), 2);

    let deleted = session
        .execute(
            &mut view,
            typed.version(),
            EditCommand::Delete(DeleteDirection::Backward),
        )
        .unwrap();
    let undone = session
        .execute(&mut view, deleted.version(), EditCommand::Undo)
        .unwrap();
    assert_eq!(undone.snapshot.kind(), ChangeKind::Undo);
    assert_eq!(undone.action(Action::Redo), Some(Available));

    let failed = session.transact(&view, undone.version(), |tx| {
        tx.remove(second)?;
        tx.remove(second).map(drop)
    });
    assert_eq!(failed.err(), Some(ModelError::MissingObject(second)));
    let bold = eoc::model::Style {
        format: eoc::model::Format {
            bold: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    let styled = session
        .transact(&view, undone.version(), |tx| {
            // Queries answer from the last commit while an edit is being prepared.
            assert_eq!(session.document_info(id).unwrap().version, undone.version());
            assert_eq!(state(&view, undone.version(), Action::Redo), Available);
            let style = tx.insert_style(bold)?;
            tx.set_style(second, Some(style))
        })
        .unwrap();
    assert_eq!(styled.version().revision, undone.version().revision + 1);
    session
        .select_targets(
            &mut view,
            styled.version(),
            &[target, EditTarget::Object(second)],
        )
        .unwrap();
    assert_eq!(state(&view, styled.version(), Action::Bold), Mixed);
    assert_eq!(state(&view, styled.version(), Action::Italic), Available);

    let mut protected = Model::default();
    let locked = protected.insert(Object::Paragraph("EOC".into())).unwrap();
    protected
        .report(
            eoc::model::DiagnosticKind::ProtectedRegion,
            eoc::model::Location::Object(locked),
        )
        .unwrap();
    let mut other = Session::default();
    let id = other.add_document(protected, None).unwrap();
    let version = other.document(id).unwrap().snapshot().unwrap().version();
    let mut view = other.attach_view(id, layout(100, 100)).unwrap();
    other
        .select_text(
            &mut view,
            version,
            EditTarget::Object(locked),
            Position::Utf8(1),
            SelectMode::Replace,
        )
        .unwrap();
    assert_eq!(other.action_state(&view, version, Action::Paste), ReadOnly);
}

fn paint(engine: &eoc::Engine, request: RenderRequest) -> eoc::Rendered {
    engine
        .render(Queue::Interactive, request)
        .unwrap()
        .wait()
        .unwrap()
}

fn request(frame: &Arc<Frame>, base: Option<&Arc<Frame>>, area: RenderArea) -> RenderRequest {
    RenderRequest {
        frame: frame.clone(),
        base: base.cloned(),
        area,
        layer: Layer::All,
    }
}

#[test]
fn rendering_returns_changed_tiles_pixel_metadata_and_release_tokens() {
    let engine = engine(2);
    let mut model = Model::default();
    let moved = model.insert(rectangle(10, 10)).unwrap();
    let still = model.insert(rectangle(300, 200)).unwrap();
    let mut session = Session::default();
    let id = session.add_document(model, None).unwrap();
    let page = layout(400, 300);
    let mut view = session.attach_view(id, page).unwrap();
    view.set_viewport(Viewport::new(400, 300, 1.0, 1.0).unwrap());
    let mut fonts = Fonts::default();
    let draws = [
        draw(moved),
        draw(still),
        Draw::Overlay {
            id: still,
            role: Overlay::Selection,
            bounds: Rect {
                left: 300. * UNIT,
                top: 200. * UNIT,
                right: 320. * UNIT,
                bottom: 210. * UNIT,
            },
            rgba: [0, 0, 255, 255],
        },
    ];
    let first = Arc::new(session.view_frame(&mut view, &draws, &mut fonts).unwrap());
    let whole = paint(&engine, request(&first, None, RenderArea::Viewport));
    assert_eq!((whole.base, whole.frame), (None, first.key()));
    let covered: u64 = whole
        .tiles
        .iter()
        .map(|tile| u64::from(tile.info().valid.width) * u64::from(tile.info().valid.height))
        .sum();
    assert_eq!(covered, 400 * 300);
    let info = whole.tiles[0].info();
    assert_eq!(info.stride, info.valid.width as usize * 4);
    assert_eq!(
        (info.format, info.color_space, info.premultiplied),
        (PixelFormat::Rgba8, ColorSpace::Srgb, true)
    );
    assert_eq!(engine.usage().memory_bytes, covered * 4);
    let ids: std::collections::BTreeSet<_> = whole.tiles.iter().map(|t| t.token.id()).collect();
    assert_eq!(ids.len(), whole.tiles.len());
    drop(whole);
    assert_eq!(engine.usage().memory_bytes, 0);

    let document = session.document(id).unwrap();
    let edited = document
        .edit(first.key().version, |tx| {
            tx.replace(moved, rectangle(50, 10))
        })
        .unwrap();
    assert!(session.check_frame(&view, first.key()).is_err());
    let second = Arc::new(session.view_frame(&mut view, &draws, &mut fonts).unwrap());
    let delta = paint(
        &engine,
        request(&second, Some(&first), RenderArea::Viewport),
    );
    let changed = delta.invalidation.as_ref().unwrap();
    assert_eq!((changed.base, changed.frame), (first.key(), second.key()));
    assert_eq!(changed.full, None);
    let rect = |x, y, width, height| DeviceRect {
        x,
        y,
        width,
        height,
    };
    assert_eq!(
        changed.regions,
        [rect(10, 10, 20, 10), rect(50, 10, 20, 10)]
    );
    assert_eq!(delta.tiles.len(), 2);
    assert_eq!(delta.tiles[0].pixels.pixels()[..4], [0; 4]);
    assert_eq!(delta.tiles[1].pixels.pixels()[..4], [255, 0, 0, 255]);
    session.check_frame(&view, delta.frame).unwrap();

    let region = rect(305, 202, 4, 4);
    for (layer, color) in [
        (Layer::Content, [255, 0, 0, 255]),
        (Layer::Overlay, [0, 0, 255, 255]),
    ] {
        let painted = paint(
            &engine,
            RenderRequest {
                layer,
                ..request(&second, None, RenderArea::Region(region))
            },
        );
        assert_eq!(painted.tiles.len(), 1);
        assert_eq!(painted.tiles[0].pixels.pixels()[..4], color);
    }
    let outside = engine
        .render(
            Queue::Standard,
            request(&second, None, RenderArea::Tiles(vec![(9, 9)])),
        )
        .unwrap();
    assert_eq!(
        outside.wait().err(),
        Some(TaskError::Failed(RenderError::InvalidTile))
    );
    view.set_viewport(Viewport::new(400, 300, 1.5, 1.0).unwrap());
    let zoomed = session.view_frame(&mut view, &draws, &mut fonts).unwrap();
    assert_eq!(
        zoomed.changes_since(&second).unwrap().full,
        Some(RepaintReason::Viewport)
    );

    let small = session
        .thumbnail(id, page, &draws[..2], (100, 100), &mut fonts)
        .unwrap();
    let key = small.key();
    assert_eq!((key.viewport.width(), key.viewport.height()), (100, 75));
    assert_eq!(key.version, edited.version());
    assert_eq!(page.content_width_emu.get(), 400 * PX);
}
