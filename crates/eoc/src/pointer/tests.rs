use std::num::NonZeroU64;

use super::*;
use crate::SelectMode::{Add, Extend, Replace};
use crate::model::{CellAddress, Model, ModelError, Object, Table};
use crate::render::{
    DeviceRect, Draw, Flow, Overlay, Point, Rect,
    RenderError::{InvalidGeometry, InvalidSelection, StaleFrame},
    Target, Viewport,
};
use crate::{Boundary, Layout};

const PX: i64 = EMU_PER_LOGICAL_PX;
const MIXED: &str = "中e\u{301}👩\u{200d}💻ع\u{64e}بZ";

fn open() -> Result<(Session<'static>, View, EditTarget, EditTarget), RenderError> {
    let mut model = Model::default();
    let paragraph = model.insert(Object::Paragraph(MIXED.into()))?;
    let cell = CellAddress {
        table: model.insert(Object::Table(Table::new(1, 1).unwrap()))?,
        row: 0,
        column: 0,
    };
    let mut session = Session::default();
    let doc = session.add_document(model, None)?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(160 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(160 * PX as u64).unwrap(),
    };
    let mut view = session.attach_view(doc, layout)?;
    view.set_focused(true);
    Ok((
        session,
        view,
        EditTarget::Object(paragraph),
        EditTarget::Cell(cell),
    ))
}

fn row(top: i64, flow: Flow) -> Result<CaretLine, RenderError> {
    let bounds = Rect::from_emu(20 * PX, top * PX, 40 * PX as u64, 16 * PX as u64)?;
    CaretLine::new(bounds, flow, &[0., 5., 17., 40.].map(|x| x * PX as f64))
}

fn transformed() -> Result<Viewport, RenderError> {
    // (x, y) in logical pixels maps to (160 - 2(y - 10), 160 - 2(x - 8)).
    Ok(Viewport::new(160, 160, 1.25, 1.6)?
        .with_frozen(Point::from_logical_px(4., 4.)?)?
        .with_scroll(Point::from_logical_px(8., 10.)?)?
        .with_rtl(true)
        .with_rotation(90 * 60_000))
}

fn device(x: f64, y: f64) -> DevicePoint {
    DevicePoint { x, y }
}

fn boundary(grapheme: usize) -> Boundary {
    Boundary {
        grapheme,
        utf8: [0, 3, 6, 17, 21, 23, 24][grapheme],
        utf16: [0, 1, 3, 8, 10, 11, 12][grapheme],
    }
}

#[test]
fn drag_across_rows_and_add_an_independent_range() -> Result<(), RenderError> {
    let (session, mut view, target, _) = open()?;
    let doc = session.document(view.document())?;
    let version = doc.snapshot()?.version();
    let first = TextLine {
        target,
        first: 0,
        line: &row(20, Flow::Right)?,
    };
    let second = TextLine {
        target,
        first: 3,
        line: &row(40, Flow::Left)?,
    };
    let viewport = transformed()?;
    for (mode, line, at, anchor, focus) in [
        (Replace, first, device(124., 104.), 2, 2),
        (Extend, first, device(124., 134.), 2, 0),
        (Extend, second, device(92., 60.), 2, 3),
        (Add, second, device(92., 88.), 5, 5),
        (Extend, second, device(92., 136.), 5, 6),
    ] {
        let frame = session.frame(&mut view, viewport, &[])?;
        session.point_text(&mut view, &frame, line, at, mode)?;
        assert_eq!(session.check_frame(&view, frame.key()), Err(StaleFrame));
        let ranges = session.text_ranges(&view)?;
        let active = ranges.last().unwrap();
        assert_eq!(active.target, target);
        assert_eq!(active.anchor, boundary(anchor));
        assert_eq!(active.focus, boundary(focus));
        if anchor == 5 {
            assert_eq!(ranges.len(), 2);
            assert_eq!(ranges[0].anchor, boundary(2));
            assert_eq!(ranges[0].focus, boundary(3));
        } else {
            assert_eq!(ranges.len(), 1);
        }
    }
    assert_eq!(session.selected_text(&view)?, ["👩\u{200d}💻", "Z"]);
    assert_eq!(doc.snapshot()?.version(), version);
    assert_eq!(doc.undo(version).err(), Some(ModelError::NothingToUndo));
    Ok(())
}

#[test]
fn pointer_edges_and_invalid_line_extents_preserve_the_last_selection() -> Result<(), RenderError> {
    let (session, mut view, target, _) = open()?;
    let line = TextLine {
        target,
        first: 0,
        line: &row(20, Flow::Right)?,
    };
    let viewport = Viewport::new(80, 64, 1., 1.)?;
    for (x, expected) in [(20., 0), (30.99, 1), (31., 2), (59.99, 3)] {
        let frame = session.frame(&mut view, viewport, &[])?;
        session.point_text(&mut view, &frame, line, device(x, 20.), Replace)?;
        assert_eq!(session.text_ranges(&view)?[0].focus, boundary(expected));
    }
    let frame = session.frame(&mut view, viewport, &[])?;
    for (point, first, error) in [
        (device(60., 20.), 0, InvalidSelection),
        (device(20., 36.), 0, InvalidSelection),
        (device(f64::NAN, 20.), 0, InvalidGeometry),
        (device(20., f64::INFINITY), 0, InvalidGeometry),
        // The first stop fits in the target, yet the last would be past its end.
        (device(20., 20.), 4, InvalidGeometry),
        (device(20., 20.), usize::MAX, InvalidGeometry),
    ] {
        let bad = TextLine { first, ..line };
        assert_eq!(
            session.point_text(&mut view, &frame, bad, point, Replace),
            Err(error)
        );
        session.check_frame(&view, frame.key())?;
    }
    let clipped = session.frame(&mut view, Viewport::new(32, 32, 1., 1.)?, &[])?;
    for point in [device(32., 20.), device(20., 32.)] {
        assert_eq!(
            session.point_text(&mut view, &clipped, line, point, Extend),
            Err(InvalidSelection)
        );
    }
    let ranges = session.text_ranges(&view)?;
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].anchor, boundary(3));
    assert_eq!(ranges[0].focus, boundary(3));
    session.check_frame(&view, clipped.key())?;
    Ok(())
}

#[test]
fn candidate_follows_the_painted_rtl_caret_on_its_own_line() -> Result<(), RenderError> {
    let (session, mut view, target, cell) = open()?;
    let id = target.object();
    let line = TextLine {
        target,
        first: 3,
        line: &row(40, Flow::Left)?,
    };
    let viewport = transformed()?;
    let frame = session.frame(&mut view, viewport, &[])?;
    session.point_text(&mut view, &frame, line, device(92., 66.), Replace)?;
    assert_eq!(session.text_ranges(&view)?[0].focus, boundary(4));
    let pressed = session.frame(&mut view, viewport, &[])?;
    session.point_text(&mut view, &pressed, line, device(92., 88.), Extend)?;
    assert_eq!(session.text_ranges(&view)?[0].focus, boundary(5));
    let selected = session.frame(&mut view, viewport, &[])?;
    let ime = session.begin_composition(&mut view, selected.key().version)?;
    assert_eq!(
        session.candidate_rect(&view, &selected, line, ime),
        Err(StaleFrame)
    );

    let rgba = [10, 20, 30, 255];
    let caret = Draw::Overlay {
        id,
        role: Overlay::Caret(4),
        bounds: line.line.caret(1, PX as f64)?,
        rgba,
    };
    let frame = session.frame(&mut view, viewport, &[caret])?;
    let expected = [
        device(100., 67.),
        device(100., 65.),
        device(68., 65.),
        device(68., 67.),
    ];
    assert_eq!(
        session.candidate_rect(&view, &frame, line, ime)?,
        Some(expected)
    );
    let pixel = DeviceRect {
        x: 92,
        y: 66,
        width: 1,
        height: 1,
    };
    assert_eq!(frame.paint(pixel, 4)?.pixels(), rgba);
    assert_eq!(
        session.hit_test(&view, &frame, device(92.5, 66.5))?,
        Some(Target::Overlay(id, Overlay::Caret(4)))
    );
    let empty = CaretLine::new(Rect::from_emu(0, 0, 1, 1)?, Flow::Right, &[0.])?;
    for bad in [
        TextLine {
            target: cell,
            ..line
        },
        TextLine { first: 0, ..line },
        TextLine {
            first: 5,
            line: &empty,
            ..line
        },
    ] {
        assert_eq!(
            session.candidate_rect(&view, &frame, bad, ime),
            Err(InvalidSelection)
        );
    }
    let overlong = TextLine { first: 4, ..line };
    assert_eq!(
        session.candidate_rect(&view, &frame, overlong, ime),
        Err(InvalidGeometry)
    );
    session.check_frame(&view, frame.key())?;
    session.update_composition(&mut view, ime, "形式")?;
    assert_eq!(
        session.candidate_rect(&view, &frame, line, ime),
        Err(StaleFrame)
    );
    let updated = session.frame(&mut view, viewport, &[caret])?;
    assert_eq!(
        session.candidate_rect(&view, &updated, line, ime)?,
        Some(expected)
    );
    session.cancel_composition(&mut view, ime)?;
    assert_eq!(
        session.candidate_rect(&view, &updated, line, ime),
        Err(StaleFrame)
    );
    let cancelled = session.frame(&mut view, viewport, &[])?;
    assert_eq!(
        session.candidate_rect(&view, &cancelled, line, ime),
        Err(RenderError::Model(ModelError::StaleComposition))
    );
    Ok(())
}

#[test]
fn empty_vertical_cell_has_one_stop_and_a_hideable_candidate() -> Result<(), RenderError> {
    let (session, mut view, _, cell) = open()?;
    let bounds = Rect::from_emu(20 * PX, 40 * PX, 40 * PX as u64, 16 * PX as u64)?;
    let line = TextLine {
        target: cell,
        first: 0,
        line: &CaretLine::new(bounds, Flow::Up, &[0.])?,
    };
    let viewport = Viewport::new(80, 80, 1., 1.)?;
    let frame = session.frame(&mut view, viewport, &[])?;
    session.point_text(&mut view, &frame, line, device(51., 41.), Replace)?;
    let selection = session.text_ranges(&view)?;
    assert_eq!(selection[0].target, cell);
    assert_eq!(selection[0].focus, boundary(0));
    let ime = session.begin_composition(&mut view, frame.key().version)?;
    let frame = session.frame(&mut view, viewport, &[])?;
    assert_eq!(
        session.candidate_rect(&view, &frame, line, ime)?,
        Some([
            device(20., 55.5),
            device(60., 55.5),
            device(60., 56.5),
            device(20., 56.5),
        ])
    );
    let scrolled = viewport
        .with_frozen(Point::from_logical_px(0., 42.)?)?
        .with_scroll(Point::from_logical_px(0., 20.)?)?;
    let next = session.frame(&mut view, scrolled, &[])?;
    assert_eq!(session.candidate_rect(&view, &next, line, ime)?, None);
    assert_eq!(
        session.candidate_rect(&view, &frame, line, ime),
        Err(StaleFrame)
    );
    Ok(())
}

#[test]
fn stale_callbacks_cannot_retarget_a_view_or_cancel_its_composition() -> Result<(), RenderError> {
    let (mut session, mut view, target, _) = open()?;
    let mut peer = session.attach_view(view.document(), view.layout())?;
    let line = TextLine {
        target,
        first: 0,
        line: &row(20, Flow::Right)?,
    };
    let viewport = Viewport::new(80, 64, 1., 1.)?;
    let initial = session.frame(&mut view, viewport, &[])?;
    session.point_text(&mut view, &initial, line, device(25., 24.), Replace)?;
    let ime = session.begin_composition(&mut view, initial.key().version)?;
    let other_view = session.frame(&mut peer, viewport, &[])?;
    let previous = session.frame(&mut view, viewport, &[])?;
    let current = session.frame(&mut view, viewport, &[])?;
    let reject = |session: &Session<'_>, view: &mut View, frame: &DisplayList| {
        assert_eq!(
            session.point_text(view, frame, line, device(37., 24.), Replace),
            Err(StaleFrame)
        );
        assert_eq!(
            session.candidate_rect(view, frame, line, ime),
            Err(StaleFrame)
        );
    };
    for old in [&initial, &other_view, &previous] {
        reject(&session, &mut view, old);
        assert_eq!(session.text_ranges(&view)?[0].focus, boundary(1));
        assert!(
            session
                .candidate_rect(&view, &current, line, ime)?
                .is_some()
        );
    }
    reject(&session, &mut peer, &current);
    assert!(session.text_ranges(&peer)?.is_empty());
    session.check_frame(&peer, other_view.key())?;
    session.resources_changed()?;
    reject(&session, &mut view, &current);
    let refreshed = session.frame(&mut view, viewport, &[])?;
    let doc = session.document(view.document())?;
    let changed = doc.edit(refreshed.key().version, |draft| {
        draft.replace(target.object(), Object::Paragraph("新".into()))
    })?;
    reject(&session, &mut view, &refreshed);
    assert_eq!(doc.snapshot()?.version(), changed.version());
    Ok(())
}
