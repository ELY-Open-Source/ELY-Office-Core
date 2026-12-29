use std::num::NonZeroU64;

use eoc::model::{Format, Object, ObjectId, Snapshot};
use eoc::render::{
    DevicePoint, DisplayList, EMU_PER_LOGICAL_PX as PX, Point, RenderError, Viewport,
};
use eoc::text::{FontId, FontIssueKind, Fonts, LayoutError, Paragraph, TextLayout, TextStyle};
use eoc::{
    Conformance, EditTarget, FileError, FileFormat, Input, Layout, SaveTarget, SelectMode, Session,
    Typeset, TypesetError, View,
};
use serde_json::{Value, json};

use super::{Case, Failure, Outcome, check, editing, invalid};

const HANS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Hans/font.ttf"
));

impl From<LayoutError> for Failure {
    fn from(error: LayoutError) -> Self {
        Self {
            stage: "layout",
            code: format!("{error:?}"),
        }
    }
}

impl From<TypesetError> for Failure {
    fn from(error: TypesetError) -> Self {
        match error {
            TypesetError::Model(error) => error.into(),
            TypesetError::Layout(error) => error.into(),
            TypesetError::File(error) => error.into(),
            TypesetError::Render(error) => error.into(),
        }
    }
}

impl From<FileError> for Failure {
    fn from(error: FileError) -> Self {
        Self {
            stage: "docx",
            code: format!("{error:?}"),
        }
    }
}

fn embedded() -> Result<(Fonts, FontId), Failure> {
    let mut fonts = Fonts::default();
    let ids = fonts.add_embedded(HANS.into())?;
    let &[id] = ids.as_slice() else {
        return Err(Failure::assertion("font", "face_count"));
    };
    check(id.embedded, "font", "source")?;
    Ok((fonts, id))
}

fn shaped(layout: &TextLayout, font: FontId) -> bool {
    layout.issues.is_empty()
        && !layout.lines.is_empty()
        && layout.lines.iter().all(|line| {
            !line.clusters.is_empty()
                && line.clusters.iter().all(|cluster| {
                    cluster.font == font
                        && cluster.advance > 0
                        && !cluster.glyphs.is_empty()
                        && cluster.glyphs.iter().all(|glyph| glyph.id != 0)
                })
        })
}

fn paragraph_id(snapshot: &Snapshot) -> Result<ObjectId, Failure> {
    let &[id] = snapshot.model().order() else {
        return Err(Failure::assertion("docx", "paragraph_count"));
    };
    Ok(id)
}

fn declaration(snapshot: &Snapshot, text: &str, family: &str) -> Result<bool, Failure> {
    let target = EditTarget::Object(paragraph_id(snapshot)?);
    let formats = snapshot.model().layout_formats(target)?;
    Ok(target.text(snapshot.model())? == text
        && matches!(formats.as_slice(), [run] if run.bytes == (0..text.len())
            && run.format.font_family.as_deref() == Some(family)))
}

fn pick(input: &Value) -> Result<[&str; 2], Failure> {
    let [from, to] = input["set_pick"].as_array().ok_or_else(invalid)?.as_slice() else {
        return Err(invalid());
    };
    Ok([
        from.as_str().ok_or_else(invalid)?,
        to.as_str().ok_or_else(invalid)?,
    ])
}

pub fn font_pick(case: &Case) -> Outcome {
    let text = case.before["text"].as_str().ok_or_else(invalid)?;
    let [from, to] = pick(&case.input)?;
    let [bad_from, bad_to] = pick(&case.failure["input"])?;
    if text.is_empty()
        || case.before["declaration"] != from
        || from != bad_from
        || !bad_to.contains('\t')
        || case.failure["reject"] != "InvalidStyle"
        || case.failure["keep"] != "mapping_declaration_and_history"
    {
        return Err(invalid());
    }

    let mut session = Session::default();
    let format = FileFormat::Docx(Conformance::Transitional);
    let key = session.create(format)?;
    let doc = session.document(key)?;
    let blank = doc.snapshot()?;
    let id = paragraph_id(&blank)?;
    let initial = doc.edit(blank.version(), |tx| {
        tx.replace(id, Object::Paragraph(text.into()))?;
        tx.set_text_format(
            id,
            0..text.len(),
            Format {
                font_family: Some(from.into()),
                ..Format::default()
            },
        )
    })?;
    check(
        case.before["revision"] == initial.version().revision
            && case.before["modified"] == doc.is_modified()?
            && doc.can_undo(initial.version())?
            && !doc.can_redo(initial.version())?
            && declaration(&initial, text, from)?,
        "docx",
        "initial_declaration_or_history",
    )?;

    let (mut fonts, font) = embedded()?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(914_400).unwrap(),
        content_height_emu: NonZeroU64::new(685_800).unwrap(),
    };
    let mut view = session.attach_view(key, layout)?;
    let viewport = Viewport::new(96, 72, 1., 1.)?;
    let typeset = |session: &Session<'_>, frame: &DisplayList, fonts: &mut Fonts| {
        session.typeset(
            frame,
            EditTarget::Object(id),
            fonts,
            &TextStyle::default(),
            &Paragraph::new(96 * PX, 20 * PX),
            Point::default(),
        )
    };
    // With a single face the glyphs alone cannot distinguish a fallback from a matched alias.
    let old = session.frame(&mut view, viewport, &[])?;
    let fallback = typeset(&session, &old, &mut fonts)?;
    check(
        case.observe["before_pick"] == "MissingFont"
            && matches!(fallback.layout().issues.as_slice(), [issue]
                if issue.kind == FontIssueKind::MissingFont && issue.used == font
                    && issue.requested.as_deref() == Some(from) && issue.bytes == (0..text.len())),
        "font_pick",
        "missing_declaration",
    )?;
    fonts.alias(from, to)?;
    session.resources_changed()?;
    check(
        fallback.bounds(&session, &view, &old) == Err(RenderError::StaleFrame),
        "font_pick",
        "obsolete_resources",
    )?;
    let frame = session.frame(&mut view, viewport, &[])?;
    let picked = typeset(&session, &frame, &mut fonts)?;
    check(
        shaped(picked.layout(), font)
            && fonts.info(font)?.names.iter().any(|name| name == to)
            && case.observe["resolved"] == to,
        "font_pick",
        "resolved_face",
    )?;
    check(
        fonts.alias(bad_from, bad_to) == Err(LayoutError::InvalidStyle)
            && typeset(&session, &frame, &mut fonts)?.layout() == picked.layout(),
        "invalid_pick",
        "mapping_changed",
    )?;

    let doc = session.document(key)?;
    let current = doc.snapshot()?;
    check(
        current.version() == initial.version()
            && current.content_id() == initial.content_id()
            && declaration(&current, text, from)?
            && case.observe["revision"] == current.version().revision
            && case.observe["modified"] == doc.is_modified()?
            && doc.is_modified()?
            && doc.can_undo(current.version())?
            && !doc.can_redo(current.version())?,
        "font_pick",
        "declaration_or_history",
    )?;
    let bytes = session.encode(&current, SaveTarget::NewFile)?;
    let mut copy = Session::default();
    let reopened = copy.open_bytes(&bytes)?;
    let saved = copy.document(reopened)?;
    check(
        copy.input(reopened)? == Input::Document(format)
            && case.observe["reopened_declaration"] == from
            && declaration(&saved.snapshot()?, text, from)?
            && !saved.is_modified()?,
        "reopen",
        "source_font",
    )?;
    let undone = doc.undo(current.version())?;
    check(
        case.observe["undo_steps"] == 1
            && undone.content_id() == blank.content_id()
            && !doc.is_modified()?
            && !doc.can_undo(undone.version())?
            && doc.can_redo(undone.version())?,
        "undo",
        "extra_edit",
    )?;
    let redone = doc.redo(undone.version())?;
    check(
        redone.content_id() == initial.content_id()
            && doc.is_modified()?
            && !doc.can_redo(redone.version())?
            && declaration(&redone, text, from)?,
        "redo",
        "source_font",
    )
}

fn points(value: &Value) -> Result<[DevicePoint; 2], Failure> {
    let pair: [[f64; 2]; 2] = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    Ok(pair.map(|[x, y]| DevicePoint { x, y }))
}

fn close(a: DevicePoint, b: DevicePoint) -> bool {
    (a.x - b.x).hypot(a.y - b.y) <= 1.0
}

pub fn vertical_hit(case: &Case) -> Outcome {
    if case.failure["input"] != "repeat_drag_start"
        || case.failure["reject"] != "StaleFrame"
        || case.failure["keep"] != "selection_and_revision"
    {
        return Err(invalid());
    }
    let (session, mut view, target) = editing::paragraph(case)?;
    let doc = session.document(view.document())?;
    let initial = doc.snapshot()?;
    let (mut fonts, font) = embedded()?;
    let style = TextStyle {
        families: vec![case.before["font"].as_str().ok_or_else(invalid)?.into()],
        size_emu: 16 * PX,
        ..TextStyle::default()
    };
    let [x, y]: [f64; 2] =
        serde_json::from_value(case.before["origin_px"].clone()).map_err(|_| invalid())?;
    let origin = Point::from_logical_px(x, y)?;
    let [limit, height]: [u32; 2] =
        serde_json::from_value(case.before["line_px"].clone()).map_err(|_| invalid())?;
    let mut paragraph = Paragraph::new(i64::from(limit) * PX, i64::from(height) * PX);
    paragraph.vertical = true;
    let zoom = case.input["zoom_percent"].as_f64().ok_or_else(invalid)? / 100.;
    let scale = case.input["system_percent"].as_f64().ok_or_else(invalid)? / 100.;
    let viewport = Viewport::new(180, 135, zoom, scale)?;
    let drag = points(&case.input["drag_px"])?;
    let seam = points(&case.input["seam_px"])?;
    let centers = points(&case.observe["caret_center_px"])?;
    let mut typeset = |frame: &DisplayList| {
        session.typeset(frame, target, &mut fonts, &style, &paragraph, origin)
    };
    let first = session.frame(&mut view, viewport, &[])?;
    let down = typeset(&first)?;
    let layout = down.layout();
    check(
        layout.vertical
            && shaped(layout, font)
            && layout.lines.len() == 2
            && case.observe["columns"] == layout.lines.len()
            && layout
                .lines
                .iter()
                .flat_map(|line| &line.clusters)
                .all(|c| {
                    !c.sideways && c.glyphs.iter().all(|g| g.x_advance == 0 && g.y_advance < 0)
                }),
        "vertical",
        "shaped_columns",
    )?;
    // The column boundary belongs to the column on its right. Both probes bisect a glyph.
    for (index, at) in seam.into_iter().enumerate() {
        let hit = down.hit(&session, &view, &first, at)?;
        check(
            hit.is_some_and(|p| case.observe["seam_graphemes"][index] == p.grapheme),
            "vertical",
            "column_edge",
        )?;
    }
    let select = |view: &mut View, frame: &DisplayList, run: &Typeset, index: usize, mode| {
        let at = drag[index];
        let hit = run
            .hit(&session, view, frame, at)?
            .ok_or_else(|| Failure::assertion("vertical", "miss"))?;
        let rect = run.caret(&session, view, frame, hit.grapheme)?;
        let center = Point {
            x: (rect.left + rect.right) / 2.,
            y: (rect.top + rect.bottom) / 2.,
        };
        check(
            case.observe["hit_utf8_utf16_grapheme"][index]
                == json!([hit.utf8, hit.utf16, hit.grapheme])
                && viewport
                    .project(center)?
                    .is_some_and(|p| close(p, centers[index]))
                && viewport
                    .project(viewport.unproject(at)?)?
                    .is_some_and(|p| close(p, at)),
            "vertical",
            "hit_or_caret",
        )?;
        run.select(&session, view, frame, at, mode)?;
        Ok::<_, Failure>(hit)
    };
    let anchor = select(&mut view, &first, &down, 0, SelectMode::Replace)?;
    let second = session.frame(&mut view, viewport, &[])?;
    let up = typeset(&second)?;
    let focus = select(&mut view, &second, &up, 1, SelectMode::Extend)?;
    let selection = session.text_ranges(&view)?;
    let selected = case.observe["selected"].as_str().ok_or_else(invalid)?;
    check(
        matches!(selection.as_slice(), [range] if range.target == target
            && range.anchor == anchor && range.focus == focus && anchor.grapheme > focus.grapheme)
            && session.selected_text(&view)? == [selected],
        "select",
        "backward_range",
    )?;
    check(
        up.hit(&session, &view, &second, drag[0]) == Err(RenderError::StaleFrame)
            && up.select(&session, &mut view, &second, drag[0], SelectMode::Replace)
                == Err(RenderError::StaleFrame)
            && session.text_ranges(&view)? == selection,
        "stale",
        "selection_changed",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == initial.version()
            && current.content_id() == initial.content_id()
            && case.observe["revision"] == current.version().revision
            && !doc.is_modified()?
            && !doc.can_undo(current.version())?,
        "vertical",
        "document_changed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    fn row(id: &str) -> Result<Case<'static>, Failure> {
        catalog(ACTIVE, &[])
            .ok_or_else(invalid)?
            .into_iter()
            .find(|case| case.id == id)
            .ok_or_else(invalid)
    }

    #[test]
    fn font_pick_distinguishes_fallback_and_checks_docx_history() -> Outcome {
        let mut case = row("sdk.font_pick")?;
        font_pick(&case)?;
        case.input["set_pick"][1] = json!("EOC-Hant");
        assert_eq!(font_pick(&case).unwrap_err().stage, "font_pick");
        case.input["set_pick"][1] = json!("EOC-Hans");
        case.observe["reopened_declaration"] = json!("EOC-Hans");
        assert_eq!(font_pick(&case).unwrap_err().stage, "reopen");
        case.observe["reopened_declaration"] = case.before["declaration"].clone();
        case.observe["undo_steps"] = json!(2);
        assert_eq!(font_pick(&case).unwrap_err().stage, "undo");
        case.failure["input"] = case.input.clone();
        assert_eq!(font_pick(&case).unwrap_err().stage, "manifest");
        Ok(())
    }

    #[test]
    fn vertical_hit_checks_scaled_columns_carets_and_selection() -> Outcome {
        let mut case = row("sdk.vertical_hit")?;
        vertical_hit(&case)?;
        case.input["drag_px"][0][0] = json!(101);
        assert_eq!(vertical_hit(&case).unwrap_err().stage, "vertical");
        case.input["drag_px"][0][0] = json!(64);
        case.observe["caret_center_px"][0][1] = json!(120);
        assert_eq!(vertical_hit(&case).unwrap_err().stage, "vertical");
        case.observe["caret_center_px"][0][1] = json!(127.5);
        case.observe["selected"] = json!("形势");
        assert_eq!(vertical_hit(&case).unwrap_err().stage, "select");
        case.failure["reject"] = json!("InvalidSelection");
        assert_eq!(vertical_hit(&case).unwrap_err().stage, "manifest");
        Ok(())
    }
}
