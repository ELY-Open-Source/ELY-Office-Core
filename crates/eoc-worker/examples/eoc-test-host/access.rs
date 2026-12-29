use std::num::NonZeroU64;

use eoc::model::{
    CalculatedValue, Cell, CellAddress, CellRange, Crop, Document, Drawing, Format, Model,
    ModelError, Object, ObjectId, Picture, PictureData, Shape, Snapshot, Table, TextFormat,
};
use eoc::render::{EMU_PER_LOGICAL_PX, Rect, RenderError, Viewport, picture_data};
use eoc::{
    CellValue, Conformance, Direction, EditTarget, FileError, FileFormat, FindError, FindScope,
    Input, Layout, OdfVersion, Position, Role, SaveTarget, Search, SearchError, SearchOptions,
    SemanticAction, SemanticId, Session,
};
use serde_json::{Value, json};

use super::{Case, Failure, Outcome, check, invalid};

fn nonempty(value: &Value) -> Result<&str, Failure> {
    value.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)
}

fn pair(value: &Value) -> Result<[u32; 2], Failure> {
    serde_json::from_value(value.clone()).map_err(|_| invalid())
}

fn runs(value: &Value) -> Result<(String, Vec<TextFormat>), Failure> {
    let parts: Vec<[String; 2]> = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    if parts.len() < 2 {
        return Err(invalid());
    }
    let mut text = String::new();
    let mut formats = Vec::new();
    for [font, part] in parts {
        if font.trim().is_empty() || part.is_empty() {
            return Err(invalid());
        }
        let start = text.len();
        text.push_str(&part);
        formats.push(TextFormat {
            bytes: start..text.len(),
            format: Format {
                font_family: Some(font),
                ..Format::default()
            },
        });
    }
    Ok((text, formats))
}

impl From<FindError> for Failure {
    fn from(error: FindError) -> Self {
        match error {
            FindError::Model(error) => error.into(),
            FindError::Search(error) => Self {
                stage: "search",
                code: format!("{error:?}"),
            },
        }
    }
}

pub fn regex_batch(case: &Case) -> Outcome {
    if case.failure["input"] != "last_checkpoint"
        || case.failure["reject"] != "Cancelled"
        || case.failure["keep"] != "text_formats_and_redo"
    {
        return Err(invalid());
    }
    let (text, formats) = runs(&case.before["runs"])?;
    let (expected, after) = runs(&case.observe["runs"])?;
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(text.clone()))?;
    let target = EditTarget::Object(id);
    let peer = model.insert(Object::Paragraph(nonempty(&case.before["peer"])?.into()))?;
    let ranges: Vec<_> = formats.iter().map(|run| run.bytes.clone()).collect();
    model.record_text_runs(id, &ranges)?;
    for run in &formats {
        model.set_text_format(id, run.bytes.clone(), run.format.clone())?;
    }
    let mut session = Session::default();
    let key = session.add_document(model, None)?;
    let doc = session.document(key)?;
    let original = doc.snapshot()?;
    let input = &case.input;
    let direction = if input["backward"].as_bool().ok_or_else(invalid)? {
        Direction::Backward
    } else {
        Direction::Forward
    };
    let search = Search::new(
        nonempty(&input["pattern"])?,
        SearchOptions {
            regex: true,
            direction,
            case_sensitive: input["case_sensitive"].as_bool().ok_or_else(invalid)?,
            whole_word: input["whole_word"].as_bool().ok_or_else(invalid)?,
        },
    )
    .map_err(|_| invalid())?;
    let hits = session.find_text(original.version(), &search, FindScope::Document, || false)?;
    let spans: Vec<_> = hits
        .iter()
        .map(|hit| [hit.bytes().start, hit.bytes().end])
        .collect();
    check(
        hits.len() > 1
            && hits.iter().all(|hit| hit.target == target)
            && hits.iter().any(|hit| {
                ranges
                    .iter()
                    .any(|run| hit.bytes().start < run.end && run.end < hit.bytes().end)
            })
            && case.observe["hits_utf8"] == json!(spans),
        "search",
        "cross_run_hits",
    )?;
    let replacement = nonempty(&input["replacement"])?;
    let mut checkpoints = 0;
    let (applied, count) = session.replace_all(
        original.version(),
        &search,
        FindScope::Document,
        replacement,
        || {
            checkpoints += 1;
            false
        },
    )?;
    let mapped: Vec<_> = ranges
        .into_iter()
        .zip(after.iter().map(|run| run.bytes.clone()))
        .collect();
    check(
        count == hits.len()
            && applied.previous_version() == original.version()
            && case.observe["edits"] == applied.version().revision
            && applied.changes().updated == [id].into()
            && applied.model().object(peer)? == original.model().object(peer)?
            && target.text(applied.model())? == expected
            && applied.model().text_formats(id)? == after
            && applied.model().text_edits(id) == Some(mapped.as_slice())
            && doc.is_modified()?,
        "replace",
        "text_or_formats",
    )?;
    let undone = doc.undo(applied.version())?;
    check(
        undone.content_id() == original.content_id()
            && !doc.is_modified()?
            && !doc.can_undo(undone.version())?
            && doc.can_redo(undone.version())?,
        "undo",
        "atomicity",
    )?;

    // Replay the identical operation and cancel at its last observed checkpoint.
    let mut calls = 0;
    let cancelled = session.replace_all(
        undone.version(),
        &search,
        FindScope::Document,
        replacement,
        || {
            calls += 1;
            calls == checkpoints
        },
    );
    let current = doc.snapshot()?;
    check(
        cancelled.err() == Some(FindError::Search(SearchError::Cancelled))
            && calls == checkpoints
            && checkpoints > count
            && current.version() == undone.version()
            && current.content_id() == original.content_id()
            && current.model().text_formats(id)? == formats
            && current.model().text_edits(id) == original.model().text_edits(id)
            && target.text(current.model())? == text
            && current.model().object(peer)? == original.model().object(peer)?
            && !doc.is_modified()?
            && !doc.can_undo(current.version())?
            && doc.can_redo(current.version())?,
        "cancel",
        "partial_write",
    )?;
    let redone = doc.redo(current.version())?;
    check(
        redone.content_id() == applied.content_id()
            && target.text(redone.model())? == expected
            && redone.model().text_formats(id)? == after,
        "redo",
        "text_or_formats",
    )?;
    let reset = doc.undo(redone.version())?;
    let [start, end]: [usize; 2] =
        serde_json::from_value(input["zero_range_utf8"].clone()).map_err(|_| invalid())?;
    let scope = FindScope::Range {
        target,
        positions: Position::Utf8(start)..Position::Utf8(end),
    };
    let empty = Search::new(
        "",
        SearchOptions {
            regex: true,
            ..SearchOptions::default()
        },
    )
    .map_err(|_| invalid())?;
    let (inserted, total) = session.replace_all(
        reset.version(),
        &empty,
        scope,
        nonempty(&input["zero_insert"])?,
        || false,
    )?;
    check(
        case.observe["zero_hits"] == total
            && case.observe["zero_text"] == target.text(inserted.model())?
            && inserted.model().object(peer)? == original.model().object(peer)?
            && doc.undo(inserted.version())?.content_id() == original.content_id(),
        "zero_length",
        "range_or_count",
    )
}

fn address(table: ObjectId, value: &Value) -> Result<CellAddress, Failure> {
    let [row, column] = pair(value)?;
    if row != 0 || column >= 2 {
        return Err(invalid());
    }
    Ok(CellAddress { table, row, column })
}

pub fn accessibility(case: &Case) -> Outcome {
    if case.failure["reject"] != "StaleFrame" || case.failure["keep"] != "focus_and_result" {
        return Err(invalid());
    }
    let text = nonempty(&case.before["text"])?;
    let error = nonempty(&case.input["error"])?;
    let mut grid = Table::new(1, 2)?;
    for column in 0..2 {
        grid.set(
            0,
            column,
            Cell {
                text: text.into(),
                ..Cell::default()
            },
        )?;
    }
    let mut model = Model::default();
    let table = model.insert(Object::Table(grid))?;
    let plain = address(table, &case.before["focus"])?;
    let formula = address(table, &case.input["focus"])?;
    let stale = address(table, &case.failure["input"]["stale_focus"])?;
    if plain == formula || stale != plain || error == text {
        return Err(invalid());
    }
    model.record_formula_cache(
        CellRange {
            table,
            first_row: formula.row,
            first_column: formula.column,
            row_count: 1,
            column_count: 1,
        },
        Some(CalculatedValue::Error(text.into())),
    )?;
    let [width, height] = pair(&case.before["cell_px"])?;
    let viewport = Viewport::new(width.checked_mul(2).ok_or_else(invalid)?, height, 1.0, 1.0)?;
    let w = u64::from(width) * EMU_PER_LOGICAL_PX as u64;
    let h = u64::from(height) * EMU_PER_LOGICAL_PX as u64;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(2 * w).ok_or_else(invalid)?,
        content_height_emu: NonZeroU64::new(h).ok_or_else(invalid)?,
    };
    let cell = |at: CellAddress| {
        let x = i64::from(at.column) * i64::from(width) * EMU_PER_LOGICAL_PX;
        Rect::from_emu(x, 0, w, h).map(|rect| (EditTarget::Cell(at), rect))
    };
    let bounds = [cell(formula)?, cell(plain)?];
    let mut session = Session::default();
    let document = session.add_document(model, None)?;
    let doc = session.document(document)?;
    let mut view = session.attach_view(document, layout)?;
    let initial = session.frame(&mut view, viewport, &[])?;
    session.focus_target(&mut view, initial.key(), EditTarget::Cell(plain))?;
    let first = session.frame(&mut view, viewport, &[])?;
    let cached = session.semantics(&view, &first, &bounds)?;
    let [root, parent, left, right] = cached.nodes.as_slice() else {
        return Err(Failure::assertion("semantics", "node_count"));
    };
    let target = EditTarget::Cell(formula);
    check(
        root.id == SemanticId::Document(document)
            && root.role == Role::Document
            && root.parent.is_none()
            && parent.id == SemanticId::Target(EditTarget::Object(table))
            && parent.parent == Some(root.id)
            && matches!(
                parent.role,
                Role::Table {
                    rows: 1,
                    columns: 2
                }
            )
            && left.parent == Some(parent.id)
            && right.parent == Some(parent.id)
            && left.id == SemanticId::Target(EditTarget::Cell(plain))
            && right.id == SemanticId::Target(target)
            && left.focused
            && left.selected
            && !right.focused
            && !right.selected
            && left.name == text
            && left.name == right.name
            && left.value.is_none()
            && left.actions.contains(&SemanticAction::ReplaceText)
            && matches!(&right.value, Some(CellValue::Cached(CalculatedValue::Error(value)))
                if case.observe["cached_error"] == value.as_str() && value == text),
        "semantics",
        "reading_order_or_cache",
    )?;

    session.focus_target(&mut view, first.key(), target)?;
    let focused = session.frame(&mut view, viewport, &[])?;
    let ticket = doc.begin_calculation(focused.key().version)?;
    let published =
        doc.publish_calculation(ticket, [(formula, CalculatedValue::Error(error.into()))])?;
    check(
        session.focus_target(&mut view, focused.key(), EditTarget::Cell(stale))
            == Err(RenderError::StaleFrame)
            && session.semantics(&view, &focused, &bounds).err() == Some(RenderError::StaleFrame)
            && view.selected_targets() == [target]
            && doc.snapshot()?.version() == published.version(),
        "stale_frame",
        "focus_or_revision",
    )?;
    let latest = session.frame(&mut view, viewport, &[])?;
    let tree = session.semantics(&view, &latest, &bounds)?;
    let [_, _, peer, node] = tree.nodes.as_slice() else {
        return Err(Failure::assertion("focus", "node_count"));
    };
    let [area] = node.bounds.as_slice() else {
        return Err(Failure::assertion("focus", "bounds"));
    };
    let actions: Vec<_> = node
        .actions
        .iter()
        .map(|action| match action {
            SemanticAction::Focus => "focus",
            SemanticAction::SelectText => "select_text",
            SemanticAction::ReplaceText => "replace_text",
        })
        .collect();
    check(
        tree.frame == latest.key()
            && tree.frame.version == published.version()
            && tree.frame.version.revision == initial.key().version.revision
            && tree.nodes.iter().filter(|n| n.focused).count() == 1
            && !peer.selected
            && peer.id == left.id
            && peer.value.is_none()
            && node.focused
            && node.selected
            && node.id == right.id
            && node.id
                == SemanticId::Target(EditTarget::Cell(address(table, &case.observe["focus"])?))
            && node.parent == Some(parent.id)
            && matches!(
                node.role,
                Role::Cell {
                    rows: 1,
                    columns: 1
                }
            )
            && case.observe["role"] == "cell"
            && case.observe["name"] == node.name
            && node
                .text
                .is_some_and(|r| r.target == target && r.bytes() == (0..text.len()))
            && case.observe["actions"] == json!(actions)
            && case.observe["bounds_px"] == json!([area.x, area.y, area.width, area.height])
            && matches!(&node.value, Some(CellValue::Calculated(CalculatedValue::Error(value)))
                if case.observe["calculated_error"] == value.as_str() && value == error)
            && !doc.is_modified()?
            && !doc.can_undo(published.version())?,
        "focus",
        "role_bounds_or_error",
    )
}

const SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="2160"><circle r="1"/></svg>"#;
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";

fn picture(snapshot: &Snapshot, id: ObjectId) -> Result<&Picture, Failure> {
    let Object::Drawing(Drawing {
        shape: Shape::Picture(picture),
        ..
    }) = snapshot.model().object(id)?
    else {
        return Err(Failure::assertion("picture", "missing_image"));
    };
    Ok(picture)
}

fn insets(value: &Value) -> Result<[u32; 4], Failure> {
    serde_json::from_value(value.clone()).map_err(|_| invalid())
}

fn picture_input(bytes: &[u8], dimensions: &Value) -> Result<PictureData, Failure> {
    let data = picture_data(bytes.into()).map_err(|error| Failure {
        stage: "picture_decode",
        code: format!("{error:?}"),
    })?;
    check(
        pair(dimensions)? == [data.width_px(), data.height_px()],
        "picture_decode",
        "dimensions",
    )?;
    Ok(data)
}

fn picture_files(start: &Snapshot, cropped: &Snapshot, replaced: &Snapshot) -> Outcome {
    let &[source, selected, peer] = start.model().order() else {
        return Err(Failure::assertion("picture", "layers"));
    };
    let crop = picture(cropped, selected)?.crop;
    let replacement = &picture(replaced, selected)?.data;
    for (format, stage) in [
        (FileFormat::Pptx(Conformance::Strict), "pptx"),
        (FileFormat::Odp(OdfVersion::V1_4), "odp"),
    ] {
        let failure = |error: FileError| Failure {
            stage,
            code: format!("{error:?}"),
        };
        let mut session = Session::default();
        let mut key = session.create(format).map_err(failure)?;
        for (step, expected) in [start, cropped, replaced].into_iter().enumerate() {
            let doc = session.document(key)?;
            let before = doc.snapshot()?;
            let edited = doc.edit(before.version(), |tx| {
                match (step, before.model().order()) {
                    (0, []) => {
                        let id = tx.insert(start.model().object(source)?.clone())?;
                        tx.duplicate(id)?;
                        tx.insert(start.model().object(peer)?.clone())?;
                        Ok(())
                    }
                    (1, [_, id, _]) => tx.crop_picture(*id, crop),
                    (2, [_, id, _]) => tx.replace_picture(*id, replacement.clone()),
                    _ => Err(ModelError::InvalidLocation),
                }
            })?;
            let bytes = session
                .encode(&edited, SaveTarget::NewFile)
                .map_err(failure)?;
            session = Session::default();
            key = session.open_bytes(&bytes).map_err(failure)?;
            let saved = session.document(key)?;
            let snapshot = saved.snapshot()?;
            let model = snapshot.model();
            let &[slide] = model.slides() else {
                return Err(Failure::assertion(stage, "slide_count"));
            };
            let &[first, target, last] = model.order() else {
                return Err(Failure::assertion(stage, "layer_count"));
            };
            check(
                session.input(key).map_err(failure)? == Input::Document(format)
                    && !saved.is_modified()?
                    && model.object(first)? == start.model().object(source)?
                    && model.object(last)? == start.model().object(peer)?
                    && model.slide_of(first)? == Some(slide)
                    && model.slide_of(target)? == Some(slide)
                    && model.slide_of(last)? == Some(slide),
                stage,
                "format_or_neighbors",
            )?;
            let actual = picture(&snapshot, target)?;
            let wanted = picture(expected, selected)?;
            check(
                actual.data.bytes() == if step == 2 { GIF } else { SVG }
                    && actual.data.width_px() == wanted.data.width_px()
                    && actual.data.height_px() == wanted.data.height_px()
                    && actual.alt_text == wanted.alt_text
                    && actual.crop == wanted.crop
                    && model.object(target)? == expected.model().object(selected)?,
                stage,
                ["insert", "crop", "replace"][step],
            )?;
        }
    }
    Ok(())
}

pub fn picture_crop(case: &Case) -> Outcome {
    let original = picture_input(SVG, &case.before["original_px"])?;
    let replacement = picture_input(GIF, &case.input["replacement_px"])?;
    if [original.width_px(), original.height_px()] != [4096, 2160]
        || [replacement.width_px(), replacement.height_px()] != [1, 1]
        || case.failure["reject"] != "InvalidLocation"
        || case.failure["keep"] != "picture_and_history"
    {
        return Err(invalid());
    }
    let [left, top, right, bottom] = insets(&case.input["crop"])?;
    let crop = Crop::new(left, top, right, bottom)?;
    check(crop != Crop::default(), "picture", "full_frame")?;
    let alt = nonempty(&case.before["alt"])?;
    let drawing = |shape| {
        Object::Drawing(Drawing {
            left_emu: -300,
            top_emu: 200,
            width_emu: 250_000,
            height_emu: 700_000,
            shape,
        })
    };
    let image = |data: &PictureData, crop| {
        drawing(Shape::Picture(Picture {
            data: data.clone(),
            crop,
            alt_text: alt.into(),
        }))
    };
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let source = model.insert(image(&original, Crop::default()))?;
    let selected = model.duplicate(source)?;
    let peer = model.insert(drawing(Shape::TextBox(
        nonempty(&case.before["peer"])?.into(),
    )))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let [l, t, r, b] = insets(&case.failure["input"]["crop"])?;
    let rejected = doc.edit(start.version(), |tx| {
        tx.replace_picture(selected, replacement.clone())?;
        tx.crop_picture(selected, Crop::new(l, t, r, b)?)
    });
    let unchanged = doc.snapshot()?;
    check(
        rejected.err() == Some(ModelError::InvalidLocation)
            && unchanged.version() == start.version()
            && unchanged.content_id() == start.content_id()
            && unchanged.model().object(selected)? == &image(&original, Crop::default())
            && !doc.is_modified()?
            && !doc.can_undo(unchanged.version())?
            && !doc.can_redo(unchanged.version())?,
        "invalid_crop",
        "partial_replacement",
    )?;

    let cropped = doc.edit(start.version(), |tx| tx.crop_picture(selected, crop))?;
    let replaced = doc.edit(cropped.version(), |tx| {
        tx.replace_picture(selected, replacement.clone())
    })?;
    for (snapshot, data, dimensions) in [
        (&cropped, &original, "cropped_px"),
        (&replaced, &replacement, "replaced_px"),
    ] {
        let model = snapshot.model();
        let stored = picture(snapshot, selected)?;
        let c = stored.crop;
        check(
            model.object(selected)? == &image(data, crop)
                && case.observe[dimensions]
                    == json!([stored.data.width_px(), stored.data.height_px()])
                && case.observe["crop"] == json!([c.left(), c.top(), c.right(), c.bottom()])
                && case.observe["alt"] == stored.alt_text
                && model.slide_of(selected)? == Some(slide)
                && model.copy_source(selected) == Some(source)
                && model.object(source)? == start.model().object(source)?
                && model.object(peer)? == start.model().object(peer)?
                && model.order() == [source, selected, peer]
                && case.observe["unchanged_order"] == (model.order() == start.model().order())
                && snapshot.changes().updated == [selected].into()
                && snapshot.changes().invalidated == [selected].into()
                && snapshot.changes().reordered.is_empty(),
            "picture",
            "crop_or_layers",
        )?;
    }
    let preserved = picture(&start, selected)?.data.bytes() == SVG
        && picture(&cropped, selected)?.data.bytes() == SVG
        && picture(&replaced, source)?.data.bytes() == SVG;
    check(
        case.observe["original_bytes"] == preserved
            && preserved
            && picture(&replaced, selected)?.data.bytes() == GIF
            && case.observe["edits"] == replaced.version().revision
            && replaced.previous_version() == cropped.version()
            && cropped.previous_version() == start.version()
            && doc.is_modified()?,
        "picture",
        "original_bytes_or_revision",
    )?;
    let undo_replace = doc.undo(replaced.version())?;
    let undo_crop = doc.undo(undo_replace.version())?;
    check(
        undo_replace.content_id() == cropped.content_id()
            && undo_replace.model().object(selected)? == &image(&original, crop)
            && undo_crop.content_id() == start.content_id()
            && undo_crop.model().object(selected)? == &image(&original, Crop::default())
            && !doc.can_undo(undo_crop.version())?
            && !doc.is_modified()?,
        "undo",
        "original_picture",
    )?;
    let redo_crop = doc.redo(undo_crop.version())?;
    let redo_replace = doc.redo(redo_crop.version())?;
    check(
        redo_crop.content_id() == cropped.content_id()
            && redo_replace.content_id() == replaced.content_id()
            && redo_replace.model().object(selected)? == &image(&replacement, crop)
            && !doc.can_redo(redo_replace.version())?,
        "redo",
        "replacement",
    )?;
    picture_files(&start, &cropped, &replaced)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn regex_replay_checks_direction_formats_cancellation_and_empty_matches() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.regex_batch")
            .ok_or_else(invalid)?;
        regex_batch(row)?;
        row.input["backward"] = json!(false);
        assert_eq!(regex_batch(row).unwrap_err().stage, "search");
        row.input["backward"] = json!(true);
        row.observe["runs"][2][0] = json!("F");
        assert_eq!(regex_batch(row).unwrap_err().stage, "replace");
        row.observe["runs"][2][0] = json!("C");
        row.observe["zero_hits"] = json!(2);
        assert_eq!(regex_batch(row).unwrap_err().stage, "zero_length");
        row.failure["reject"] = json!("InvalidRange");
        assert_eq!(regex_batch(row).unwrap_err().stage, "manifest");
        Ok(())
    }

    #[test]
    fn accessibility_replay_checks_cache_current_result_and_stale_focus() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.accessibility")
            .ok_or_else(invalid)?;
        accessibility(row)?;
        row.input["error"] = json!("#REF!");
        assert_eq!(accessibility(row).unwrap_err().stage, "focus");
        row.observe["cached_error"] = json!("#N/A");
        assert_eq!(accessibility(row).unwrap_err().stage, "semantics");
        row.failure["input"]["stale_focus"] = row.input["focus"].clone();
        assert_eq!(accessibility(row).unwrap_err().stage, "manifest");
        Ok(())
    }

    #[test]
    fn image_replay_checks_the_bytes_and_rejects_only_invalid_crops() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.picture_crop")
            .ok_or_else(invalid)?;
        picture_crop(row)?;
        row.observe["original_bytes"] = json!(false);
        assert_eq!(picture_crop(row).unwrap_err().stage, "picture");
        row.observe["original_bytes"] = json!(true);
        row.input["crop"][0] = json!(1);
        assert_eq!(picture_crop(row).unwrap_err().stage, "picture");
        row.failure["input"]["crop"] = row.input["crop"].clone();
        assert_eq!(picture_crop(row).unwrap_err().stage, "invalid_crop");
        Ok(())
    }

    #[test]
    fn picture_replay_rejects_truncated_input_wrong_dimensions_and_an_uncropped_frame() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.picture_crop")
            .ok_or_else(invalid)?;
        let invalid_gif = picture_input(&GIF[..10], &row.input["replacement_px"]).unwrap_err();
        assert_eq!(invalid_gif.stage, "picture_decode");
        assert_eq!(invalid_gif.code, "InvalidData");
        row.before["original_px"] = json!([4095, 2160]);
        assert_eq!(picture_crop(row).unwrap_err().code, "dimensions");
        row.before["original_px"] = json!([4096, 2160]);
        row.input["crop"] = json!([0, 0, 0, 0]);
        row.observe["crop"] = row.input["crop"].clone();
        assert_eq!(picture_crop(row).unwrap_err().code, "full_frame");
        Ok(())
    }

    #[test]
    fn both_slide_formats_reject_a_false_original_size_without_losing_undo() -> Outcome {
        for format in [
            FileFormat::Pptx(Conformance::Strict),
            FileFormat::Odp(OdfVersion::V1_4),
        ] {
            let mut session = Session::default();
            let key = session.create(format)?;
            let doc = session.document(key)?;
            let blank = doc.snapshot()?;
            let bad = doc.edit(blank.version(), |tx| {
                tx.insert(Object::Drawing(Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 250_000,
                    height_emu: 700_000,
                    shape: Shape::Picture(Picture {
                        data: PictureData::new(GIF.into(), 2, 1)?,
                        crop: Crop::new(50_000, 0, 0, 0)?,
                        alt_text: String::new(),
                    }),
                }))?;
                Ok(())
            })?;
            assert_eq!(
                session.encode(&bad, SaveTarget::NewFile),
                Err(FileError::Image(eoc::render::ImageError::DimensionMismatch))
            );
            assert_eq!(doc.snapshot()?.version(), bad.version());
            assert!(doc.is_modified()?);
            let undone = doc.undo(bad.version())?;
            assert_eq!(undone.content_id(), blank.content_id());
            assert!(doc.can_redo(undone.version())?);
            let mut copy = Session::default();
            let saved = copy.open_bytes(&session.encode(&undone, SaveTarget::NewFile)?)?;
            assert_eq!(copy.input(saved)?, Input::Document(format));
            assert!(copy.document(saved)?.snapshot()?.model().order().is_empty());
        }
        Ok(())
    }
}
