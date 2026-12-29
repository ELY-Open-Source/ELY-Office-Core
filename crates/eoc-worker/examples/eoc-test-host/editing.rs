use std::num::NonZeroU64;

use eoc::SelectMode::{Add, Extend, Replace};
use eoc::model::{Document, Drawing, Format, Model, ModelError, Object, Shape, Snapshot, Style};
use eoc::render::{
    CaretLine, DevicePoint, Draw, EMU_PER_LOGICAL_PX as PX, Flow, Rect, RenderError, Target,
    Viewport,
};
use eoc::{EditTarget, Layout, Mixed, Movement, Position, Session, TextLine, View};
use serde_json::{Value, json};

use super::{Case, Failure, Outcome, check, invalid};

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(914_400).unwrap(),
    content_height_emu: NonZeroU64::new(685_800).unwrap(),
};

pub(super) fn paragraph(case: &Case) -> Result<(Session<'static>, View, EditTarget), Failure> {
    let text = case.before["text"].as_str().ok_or_else(invalid)?;
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph(text.into()))?);
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let mut view = session.attach_view(key, LAYOUT)?;
    view.set_focused(true);
    Ok((session, view, target))
}

fn pair(value: &Value) -> Result<[&str; 2], Failure> {
    let [a, b] = value.as_array().ok_or_else(invalid)?.as_slice() else {
        return Err(invalid());
    };
    Ok([
        a.as_str().ok_or_else(invalid)?,
        b.as_str().ok_or_else(invalid)?,
    ])
}

fn restored(doc: &Document, initial: &Snapshot, current: &Snapshot) -> Outcome {
    let undo = doc.undo(current.version())?;
    check(
        undo.content_id() == initial.content_id()
            && !doc.is_modified()?
            && doc.undo(undo.version()).err() == Some(ModelError::NothingToUndo),
        "undo",
        "original",
    )
}

pub fn grapheme_paste(case: &Case) -> Outcome {
    if case.failure["reject"] != "StaleRevision" || case.failure["keep"] != "text_and_carets" {
        return Err(invalid());
    }
    let (session, mut view, target) = paragraph(case)?;
    let doc = session.document(view.document())?;
    let initial = doc.snapshot()?;
    let version = initial.version();
    let start = serde_json::from_value(case.input["start_utf8"].clone()).map_err(|_| invalid())?;
    let end = serde_json::from_value(case.input["end_utf16"].clone()).map_err(|_| invalid())?;
    session.select_text(&mut view, version, target, Position::Utf8(start), Replace)?;
    session.move_caret(&mut view, version, Movement::Next, true)?;
    session.move_caret(&mut view, version, Movement::Next, true)?;
    session.select_text(&mut view, version, target, Position::Utf16(end), Add)?;
    session.move_caret(&mut view, version, Movement::Previous, true)?;
    check(
        session.selected_text(&view)? == pair(&case.observe["selected"])?,
        "keyboard",
        "grapheme_ranges",
    )?;

    let values = pair(&case.input["paste"])?;
    let pasted = session.paste_text(&mut view, version, &values)?;
    let carets = session.text_ranges(&view)?;
    let positions: Vec<_> = carets
        .iter()
        .map(|r| [r.focus.utf8, r.focus.utf16, r.focus.grapheme])
        .collect();
    check(
        case.observe["text"] == target.text(pasted.model())?
            && case.observe["edits"] == pasted.version().revision
            && case.observe["carets_utf8_utf16_grapheme"] == json!(positions)
            && carets
                .iter()
                .all(|r| r.target == target && r.anchor == r.focus),
        "paste",
        "text_or_carets",
    )?;

    let expected = case.failure["input"]["expected_revision"]
        .as_u64()
        .ok_or_else(invalid)?;
    check(
        expected == version.revision
            && session.paste_text(&mut view, version, &values).err()
                == Some(ModelError::StaleRevision {
                    expected,
                    actual: pasted.version().revision,
                }),
        "stale_paste",
        "revision",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == pasted.version()
            && current.content_id() == pasted.content_id()
            && session.text_ranges(&view)? == carets,
        "stale_paste",
        "mutated_on_error",
    )?;
    restored(doc, &initial, &current)
}

fn point([x, y]: [f64; 2]) -> DevicePoint {
    DevicePoint { x, y }
}

fn drag(case: &Case) -> Result<[DevicePoint; 2], Failure> {
    let points: [[f64; 2]; 2] =
        serde_json::from_value(case.input["drag_px"].clone()).map_err(|_| invalid())?;
    Ok(points.map(point))
}

pub fn pointer_ime(case: &Case) -> Outcome {
    if pair(&case.failure["input"])? != ["cancelled_commit", "duplicate_commit"]
        || case.failure["reject"] != "StaleComposition"
        || case.failure["keep"] != "active_preedit_then_committed_text"
    {
        return Err(invalid());
    }
    let (session, mut view, target) = paragraph(case)?;
    let peer = session.attach_view(view.document(), LAYOUT)?;
    let doc = session.document(view.document())?;
    let initial = doc.snapshot()?;
    let version = initial.version();
    let viewport = Viewport::new(192, 144, 2., 1.)?;
    let bounds = Rect::from_emu(8 * PX, 10 * PX, 40 * PX as u64, 16 * PX as u64)?;
    let stops = [0., 8., 20., 32., 40.].map(|x| x * PX as f64);
    let line = TextLine {
        target,
        first: 0,
        line: &CaretLine::new(bounds, Flow::Right, &stops)?,
    };
    let [down, up] = drag(case)?;
    for (mode, at) in [(Replace, down), (Extend, up)] {
        let frame = session.frame(&mut view, viewport, &[])?;
        session.point_text(&mut view, &frame, line, at, mode)?;
    }
    let selected = case.observe["selected"].as_str().ok_or_else(invalid)?;
    let ranges = session.text_ranges(&view)?;
    check(
        session.selected_text(&view)? == [selected],
        "pointer",
        "selection",
    )?;

    let [first, second] = pair(&case.input["candidates"])?;
    let cancelled = session.begin_composition(&mut view, version)?;
    session.update_composition(&mut view, cancelled, first)?;
    session.cancel_composition(&mut view, cancelled)?;
    check(
        view.preedit().is_none()
            && session.text_ranges(&view)? == ranges
            && doc.snapshot()?.version() == version
            && doc.undo(version).err() == Some(ModelError::NothingToUndo),
        "cancel",
        "selection_or_history",
    )?;

    let active = session.begin_composition(&mut view, version)?;
    session.update_composition(&mut view, active, first)?;
    let old = session.frame(&mut view, viewport, &[])?;
    session.update_composition(&mut view, active, second)?;
    check(
        session.candidate_rect(&view, &old, line, active) == Err(RenderError::StaleFrame),
        "candidate",
        "obsolete_frame",
    )?;
    let frame = session.frame(&mut view, viewport, &[])?;
    let corners: [[f64; 2]; 4] =
        serde_json::from_value(case.observe["candidate_px"].clone()).map_err(|_| invalid())?;
    check(
        session.candidate_rect(&view, &frame, line, active)? == Some(corners.map(point)),
        "candidate",
        "device_rect",
    )?;
    check(
        session
            .commit_composition(&mut view, cancelled, first)
            .err()
            == Some(ModelError::StaleComposition)
            && view.preedit() == Some(second)
            && peer.preedit().is_none()
            && doc.snapshot()?.version() == version
            && session.text_ranges(&view)? == ranges,
        "late_commit",
        "active_preedit",
    )?;
    session.check_frame(&view, frame.key())?;

    let committed = session.commit_composition(&mut view, active, second)?;
    check(
        case.observe["text"] == target.text(committed.model())?
            && case.observe["edits"] == committed.version().revision
            && view.preedit().is_none(),
        "commit",
        "replacement",
    )?;
    let caret = session.text_ranges(&view)?;
    check(
        session.commit_composition(&mut view, active, second).err()
            == Some(ModelError::StaleComposition)
            && doc.snapshot()?.version() == committed.version()
            && session.text_ranges(&view)? == caret,
        "duplicate_commit",
        "mutated_on_error",
    )?;
    restored(doc, &initial, &committed)
}

fn rectangle([x, y]: [i32; 2]) -> Drawing {
    Drawing {
        left_emu: i64::from(x) * PX,
        top_emu: i64::from(y) * PX,
        width_emu: 8 * PX as u64,
        height_emu: 8 * PX as u64,
        shape: Shape::Rectangle,
    }
}

pub fn paint_drag(case: &Case) -> Outcome {
    if case.failure["reject"] != "InvalidSelection"
        || case.failure["keep"] != "selection_style_and_geometry"
    {
        return Err(invalid());
    }
    let mut model = Model::default();
    let bold = case.before["source_bold"].as_bool().ok_or_else(invalid)?;
    let style = |value| Style {
        parent: None,
        format: Format {
            bold: Some(value),
            ..Format::default()
        },
    };
    let brush = model.insert_style(style(bold))?;
    let old = model.insert_style(style(!bold))?;
    let source = model.insert(Object::Drawing(rectangle([64, 4])))?;
    let [a, b]: [[i32; 2]; 2] =
        serde_json::from_value(case.before["targets_px"].clone()).map_err(|_| invalid())?;
    let first = model.insert(Object::Drawing(rectangle(a)))?;
    let second = model.insert(Object::Drawing(rectangle(b)))?;
    model.set_style(source, Some(brush))?;
    model.set_style(first, Some(old))?;

    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let mut view = session.attach_view(key, LAYOUT)?;
    let doc = session.document(key)?;
    let initial = doc.snapshot()?;
    let version = initial.version();
    session.select_target(&mut view, version, EditTarget::Object(second), Replace)?;
    session.select_target(&mut view, version, EditTarget::Object(first), Add)?;
    let targets = view.selected_targets();
    check(
        targets == [EditTarget::Object(second), EditTarget::Object(first)]
            && session.selection_format(version, &targets)?.bold == Mixed::Mixed,
        "select",
        "mixed_bold",
    )?;

    let painted = session.paint_format(version, EditTarget::Object(source), &targets)?;
    let format = session.selection_format(painted.version(), &targets)?;
    let expected_bold = case.observe["bold"].as_bool().ok_or_else(invalid)?;
    check(
        painted.version().revision == version.revision + 1
            && format.bold == Mixed::Uniform(Some(expected_bold))
            && painted.model().object_style(first)? == Some(brush)
            && painted.model().object_style(second)? == Some(brush)
            && painted.model().object(first)? == initial.model().object(first)?
            && painted.model().object(second)? == initial.model().object(second)?,
        "paint",
        "style_or_geometry",
    )?;

    let draws = [source, first, second].map(|id| Draw::Drawing {
        id,
        angle: 0,
        rgba: [0, 0, 0, 255],
    });
    let frame = session.frame(&mut view, Viewport::new(96, 72, 1., 1.)?, &draws)?;
    let outside = point(
        serde_json::from_value(case.failure["input"]["unselected_px"].clone())
            .map_err(|_| invalid())?,
    );
    check(
        session.hit_test(&view, &frame, outside)? == Some(Target::Drawing(source))
            && session.begin_drag(&view, &frame, outside).err()
                == Some(RenderError::InvalidSelection)
            && doc.snapshot()?.version() == painted.version()
            && view.selected_targets() == targets,
        "unselected_drag",
        "selection_or_revision",
    )?;

    let [start, end] = drag(case)?;
    let handle = session.begin_drag(&view, &frame, start)?;
    let [a, b]: [[i32; 2]; 2] =
        serde_json::from_value(case.observe["targets_px"].clone()).map_err(|_| invalid())?;
    let expected = [(first, rectangle(a)), (second, rectangle(b))];
    check(
        session.drag_preview(&view, &handle, end)? == expected
            && doc.snapshot()?.version() == painted.version(),
        "preview",
        "layer_order_or_revision",
    )?;
    let moved = session.drop_drawings(&mut view, handle, end)?;
    check(
        case.observe["edits"] == moved.version().revision
            && moved.model().order() == initial.model().order()
            && moved.model().object(source)? == initial.model().object(source)?
            && moved.model().object_style(source)? == Some(brush)
            && view.selected_targets() == targets,
        "drop",
        "unselected_or_order",
    )?;
    for (id, drawing) in expected {
        check(
            moved.model().object(id)? == &Object::Drawing(drawing)
                && moved.model().object_style(id)? == Some(brush),
            "drop",
            "style_or_geometry",
        )?;
    }
    let undo = doc.undo(moved.version())?;
    check(
        undo.content_id() == painted.content_id() && doc.is_modified()?,
        "undo_drop",
        "lost_style",
    )?;
    restored(doc, &initial, &undo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    fn sample(id: &str) -> Result<Case<'static>, Failure> {
        catalog(ACTIVE, &[])
            .ok_or_else(invalid)?
            .into_iter()
            .find(|case| case.id == id)
            .ok_or_else(invalid)
    }

    #[test]
    fn editing_replays_measure_offsets_candidate_corners_and_drop_positions() -> Outcome {
        let mut paste = sample("sdk.grapheme_paste")?;
        grapheme_paste(&paste)?;
        paste.observe["carets_utf8_utf16_grapheme"][1][1] = json!(9);
        assert_eq!(grapheme_paste(&paste).unwrap_err().stage, "paste");

        let mut ime = sample("sdk.pointer_ime")?;
        pointer_ime(&ime)?;
        ime.observe["candidate_px"][0][0] = json!(32);
        assert_eq!(pointer_ime(&ime).unwrap_err().stage, "candidate");

        let mut drag = sample("sdk.paint_drag")?;
        paint_drag(&drag)?;
        drag.input["drag_px"][1][0] = json!(13);
        assert_eq!(paint_drag(&drag).unwrap_err().stage, "preview");
        drag.failure["reject"] = json!("StaleFrame");
        assert_eq!(paint_drag(&drag).unwrap_err().stage, "manifest");
        Ok(())
    }
}
