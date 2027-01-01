//! Acceptance flow A02: one composition across a window switch, zoom, cancel, commit and undo.

use std::num::NonZeroU64;

use eoc::SelectMode::Replace;
use eoc::model::{Model, ModelError, Object};
use eoc::render::{DevicePoint, EMU_PER_LOGICAL_PX, Point, RenderError, Viewport};
use eoc::text::{Fonts, Paragraph, TextStyle};
use eoc::{EditTarget, Layout, Position, Session, TypesetError, View};

type Result<T = ()> = std::result::Result<T, TypesetError>;

const PX: i64 = EMU_PER_LOGICAL_PX;
const ORIGIN: Point = Point {
    x: (40 * PX) as f64,
    y: (30 * PX) as f64,
};
const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(8_000_000).unwrap(),
    content_height_emu: NonZeroU64::new(6_000_000).unwrap(),
};

fn fonts() -> Result<Fonts> {
    let mut fonts = Fonts::default();
    for face in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(face.into())?;
    }
    Ok(fonts)
}

/// The caret and the candidate box of one view, both in device pixels.
fn anchors(
    session: &Session<'_>,
    view: &mut View,
    at: EditTarget,
    zoom: f64,
    ime: eoc::CompositionId,
) -> Result<([DevicePoint; 4], [DevicePoint; 4])> {
    let style = TextStyle {
        families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
        size_emu: 20 * PX,
        ..TextStyle::default()
    };
    let viewport = Viewport::new(4096, 2048, zoom, 1.5)?;
    let frame = session.frame(view, viewport, &[])?;
    let text = session.typeset(
        &frame,
        at,
        &mut fonts()?,
        &style,
        &Paragraph::new(400 * PX, 24 * PX),
        ORIGIN,
    )?;
    let stop = session.ime_anchor(view, ime)?.1.grapheme;
    let caret = text.caret(session, view, &frame, stop)?;
    Ok((
        viewport.project_rect(caret)?.unwrap(),
        text.candidate_rect(session, view, &frame, ime)?.unwrap(),
    ))
}

#[test]
fn a02_switching_zooming_cancelling_and_committing_write_the_text_once() -> Result {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("17".into()))?;
    let at = EditTarget::Object(id);
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let doc = session.document(key)?;
    let before = doc.snapshot()?;
    let v = before.version();
    let mut view = session.attach_view(key, LAYOUT)?;
    let mut other = session.attach_view(key, LAYOUT)?;
    for view in [&mut view, &mut other] {
        session.select_text(view, v, at, Position::Utf16(2), Replace)?;
    }

    // The candidate box stays on the caret at every zoom and scales with it.
    view.set_focused(true);
    let ime = session.begin_composition(&mut view, v)?;
    session.update_composition(&mut view, ime, "形式")?;
    let (caret, base) = anchors(&session, &mut view, at, 1., ime)?;
    assert_eq!(caret, base);
    assert!(base[0].x > ORIGIN.x / PX as f64 * 1.5);
    for zoom in [0.25, 1.25, 4.] {
        let (caret, moved) = anchors(&session, &mut view, at, zoom, ime)?;
        assert_eq!(caret, moved);
        assert_eq!(view.preedit(), Some("形式"));
        assert!((moved[0].x - base[0].x * zoom).abs() < 0.001);
        assert!((moved[0].y - base[0].y * zoom).abs() < 0.001);
    }

    // Another window takes the focus. The old composition is gone and cannot write late.
    view.set_focused(false);
    other.set_focused(true);
    assert_eq!(view.preedit(), None);
    assert_eq!(
        session.commit_composition(&mut view, ime, "形势").err(),
        Some(ModelError::StaleComposition)
    );
    let second = session.begin_composition(&mut other, v)?;
    session.update_composition(&mut other, second, "形势")?;
    session.cancel_composition(&mut other, second)?;
    assert_eq!(
        session.commit_composition(&mut other, second, "形势").err(),
        Some(ModelError::StaleComposition)
    );
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), v);
    assert_eq!(unchanged.content_id(), before.content_id());
    assert!(!doc.is_modified()? && !doc.can_undo(v)? && !doc.can_redo(v)?);

    // Back in the first window the commit lands once, even if the system reports it twice.
    other.set_focused(false);
    view.set_focused(true);
    let ime = session.begin_composition(&mut view, v)?;
    session.update_composition(&mut view, ime, "形势")?;
    let (caret, candidate) = anchors(&session, &mut view, at, 1.25, ime)?;
    assert_eq!(caret, candidate);
    let done = session.commit_composition(&mut view, ime, "形势")?;
    assert_eq!(
        session.commit_composition(&mut view, ime, "形势").err(),
        Some(ModelError::StaleComposition)
    );
    assert_eq!(at.text(done.model())?, "17形势");
    assert_eq!(done.version().revision, v.revision + 1);
    assert_eq!(session.text_ranges(&view)?[0].focus.utf16, 4);

    // One undo removes the whole commit and nothing else.
    let undone = doc.undo(done.version())?;
    assert_eq!(undone.content_id(), before.content_id());
    assert_eq!(at.text(undone.model())?, "17");
    assert!(!doc.can_undo(undone.version())? && doc.can_redo(undone.version())?);
    Ok(())
}

#[test]
fn a02_a_frame_from_before_the_zoom_places_no_candidate_box() -> Result {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("17".into()))?;
    let at = EditTarget::Object(id);
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let v = session.document(key)?.snapshot()?.version();
    let mut view = session.attach_view(key, LAYOUT)?;
    view.set_focused(true);
    session.select_text(&mut view, v, at, Position::Utf16(1), Replace)?;
    let ime = session.begin_composition(&mut view, v)?;
    let old = session.frame(&mut view, Viewport::new(800, 600, 1., 1.)?, &[])?;
    let text = session.typeset(
        &old,
        at,
        &mut fonts()?,
        &TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        &Paragraph::new(400 * PX, 24 * PX),
        ORIGIN,
    )?;
    assert!(text.candidate_rect(&session, &view, &old, ime)?.is_some());
    session.frame(&mut view, Viewport::new(800, 600, 2., 1.)?, &[])?;
    assert_eq!(
        text.candidate_rect(&session, &view, &old, ime),
        Err(RenderError::StaleFrame)
    );
    Ok(())
}
