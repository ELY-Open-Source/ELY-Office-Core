use super::*;
use eoc::doc::{OutputPage, Pagination, PaginationError, PrintOptions, TextPosition, paginate};
use eoc::model::{Model, ModelError, Page, ParagraphProperties, Section};
use eoc::text::{Fonts, TextStyle};
use eoc::{Affinity, EditTarget, Layout, SelectMode::Replace};
use std::num::NonZeroU64;

const STAGE: &str = "word_incremental";
const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));

impl From<PaginationError> for Failure {
    fn from(error: PaginationError) -> Self {
        Self {
            stage: STAGE,
            code: format!("{error:?}"),
        }
    }
}

fn fonts(family: &str) -> Result<Fonts, Failure> {
    let mut fonts = Fonts::default();
    let ids = fonts.add_embedded(FONT.into())?;
    let &[id] = ids.as_slice() else {
        return Err(Failure::assertion(STAGE, "face_count"));
    };
    check(
        id.embedded && fonts.info(id)?.names.iter().any(|s| s == family),
        STAGE,
        "font",
    )?;
    Ok(fonts)
}

fn document(case: &Case) -> Result<(Session<'static>, Snapshot), Failure> {
    let [width, height]: [u16; 2] =
        serde_json::from_value(case.input["body_twips"].clone()).map_err(|_| invalid())?;
    let count = number(&case.before["paragraphs"])?;
    let value = text(&case.before["text"])?;
    if width == 0 || height == 0 || count > 256 || !value.is_ascii() {
        return Err(invalid());
    }
    let page = Page {
        width: 1440 + u32::from(width),
        height: 1440 + u32::from(height),
        top: 720,
        bottom: 720,
        left: 720,
        right: 720,
        header: 240,
        footer: 240,
        ..Page::default()
    };
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph(value.into()))?;
    model.set_paragraph_properties(
        first,
        ParagraphProperties {
            section: Some(Box::new(Section {
                page,
                ..Section::default()
            })),
            ..ParagraphProperties::default()
        },
    )?;
    for _ in 1..count {
        model.insert(Object::Paragraph(value.into()))?;
    }
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok((session, snapshot))
}

// Use the leading edge of a cluster on the independently measured page.
fn caret(page: &OutputPage, line: usize, byte: usize) -> Result<TextPosition, Failure> {
    let row = page.lines.get(line).ok_or_else(invalid)?;
    let glyph = row
        .line
        .clusters
        .iter()
        .find(|c| c.bytes.start == byte && c.advance > 0 && !c.rtl)
        .ok_or_else(invalid)?;
    check(row.source == Some(0..row.text.len()), STAGE, "source")?;
    Ok(TextPosition {
        page: page.physical,
        line,
        target: EditTarget::Object(row.object),
        byte,
        affinity: Affinity::After,
        x: row.x + glyph.start,
        y: row.baseline - row.line.ascent,
    })
}

fn compare(cache: &Pagination, snapshot: &Snapshot, cold: &[OutputPage]) -> Outcome {
    let progress = cache.progress();
    let pages = cold
        .get(..progress.confirmed as usize)
        .ok_or_else(|| Failure::assertion(STAGE, "confirmed"))?;
    for page in pages {
        check(cache.page(snapshot, page.physical)? == page, STAGE, "page")?;
        for (index, line) in page.lines.iter().enumerate() {
            for glyph in &line.line.clusters {
                let pos = caret(page, index, glyph.bytes.start)?;
                check(
                    cache.hit(snapshot, page.physical, pos.x, pos.y)? == Some(pos),
                    STAGE,
                    "hit",
                )?;
            }
        }
    }
    Ok(())
}

pub(crate) fn run(case: &Case) -> Outcome {
    let through = number(&case.input["through"])?;
    let jump = number(&case.input["jump"])?;
    let line = number(&case.input["line"])? as usize;
    let byte = number(&case.input["byte"])? as usize;
    let insert = text(&case.input["type"])?;
    let family = text(&case.before["font"])?;
    let pages = number(&case.observe["pages"])?;
    let [prefix, suffix]: [u32; 2] =
        serde_json::from_value(case.observe["min_reused"].clone()).map_err(|_| invalid())?;
    let limit = number(&case.observe["max_reflowed"])? as usize;
    if through >= jump
        || jump >= pages
        || !insert.is_ascii()
        || prefix == 0
        || suffix == 0
        || case.failure
            != json!({
                "input": ["jump_before_through", "old_layout", "old_revision"],
                "reject": ["UnconfirmedPage", "StaleLayout", "StaleRevision"],
                "keep": "snapshot_history_selection_progress"
            })
    {
        return Err(invalid());
    }
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec![family.into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let (session, original) = document(case)?;
    let version = original.version();
    let doc = session.document(version.document)?;
    let saved = doc.saved_revision()?;
    let cold = |snapshot: &Snapshot| -> Result<Vec<OutputPage>, Failure> {
        let pages = paginate(snapshot, &mut fonts(family)?, &options)?;
        check(case.observe["pages"] == pages.len(), STAGE, "pages")?;
        Ok(pages)
    };
    let full = cold(&original)?;
    let first = &full[through as usize - 1];
    let start = caret(first, 0, 0)?;
    let target = caret(&full[jump as usize - 1], line, byte)?;
    let mut view = session.attach_view(
        version.document,
        Layout {
            content_width_emu: NonZeroU64::new(first.width as u64).ok_or_else(invalid)?,
            content_height_emu: NonZeroU64::new(first.height as u64).ok_or_else(invalid)?,
        },
    )?;
    view.set_focused(true);
    let mut cache = Pagination::default();
    let mut faces = fonts(family)?;
    let first_step = cache.through(&original, &mut faces, &options, through)?;
    check(
        (through..jump).contains(&first_step.confirmed)
            && first_step.total.is_none()
            && first_step.reflowed_objects < original.model().order().len()
            && cache.complete(&original, &faces, &options)
                == Err(PaginationError::IncompleteLayout)
            && session.point_page(
                &mut view,
                version,
                &cache,
                through,
                (start.x, start.y),
                Replace,
            )? == Some(start),
        STAGE,
        "through",
    )?;
    compare(&cache, &original, &full)?;
    let click = (target.x, target.y);
    let ranges = session.text_ranges(&view)?;
    check(
        session.point_page(&mut view, version, &cache, jump, click, Replace)
            == Err(PaginationError::UnconfirmedPage(jump))
            && cache.progress() == first_step
            && session.text_ranges(&view)? == ranges
            && doc.checked_snapshot(version)?.content_id() == original.content_id()
            && doc.saved_revision()? == saved
            && !doc.is_modified()?
            && !doc.can_undo(version)?
            && !doc.can_redo(version)?,
        STAGE,
        "UnconfirmedPage",
    )?;
    let jumped = cache.through(&original, &mut faces, &options, jump)?;
    check(
        json!([first_step.confirmed, jumped.confirmed]) == case.observe["confirmed"]
            && (jump..pages).contains(&jumped.confirmed)
            && jumped.total.is_none()
            && (first_step.reflowed_objects + 1..original.model().order().len())
                .contains(&jumped.reflowed_objects)
            && cache.through(&original, &mut faces, &options, through)? == jumped,
        STAGE,
        "confirmed",
    )?;
    compare(&cache, &original, &full)?;
    let index = original
        .model()
        .order()
        .iter()
        .position(|&id| EditTarget::Object(id) == target.target)
        .ok_or_else(invalid)?;
    check(
        session.point_page(&mut view, version, &cache, jump, click, Replace)? == Some(target)
            && session.selection_positions(&view, version, &cache)? == [[Some(target); 2]]
            && json!([index, target.byte]) == case.observe["hit"],
        STAGE,
        "jump",
    )?;
    check(
        cache.finish(&original, &mut faces, &options)? == full,
        STAGE,
        "cold",
    )?;
    compare(&cache, &original, &full)?;
    let complete = cache.progress();
    check(
        complete.total == Some(pages) && complete.confirmed == pages,
        STAGE,
        "complete",
    )?;
    let changed = session.type_text(&mut view, version, insert)?;
    let now = changed.version();
    let ranges = session.text_ranges(&view)?;
    check(
        session.point_page(&mut view, now, &cache, through, (start.x, start.y), Replace)
            == Err(PaginationError::StaleLayout)
            && session.selection_positions(&view, now, &cache) == Err(PaginationError::StaleLayout)
            && session.text_ranges(&view)? == ranges
            && cache.progress() == complete,
        STAGE,
        "StaleLayout",
    )?;
    check(
        session.point_page(
            &mut view,
            version,
            &cache,
            through,
            (start.x, start.y),
            Replace,
        ) == Err(PaginationError::Model(ModelError::StaleRevision {
            expected: version.revision,
            actual: now.revision,
        })) && cache.progress() == complete
            && session.text_ranges(&view)? == ranges
            && doc.checked_snapshot(now)?.content_id() == changed.content_id()
            && doc.saved_revision()? == saved
            && doc.is_modified()?
            && doc.can_undo(now)?
            && !doc.can_redo(now)?,
        STAGE,
        "StaleRevision",
    )?;
    let mut verify =
        |snapshot: &Snapshot, step: usize, key: &'static str| -> Result<Vec<OutputPage>, Failure> {
            let fresh = cold(snapshot)?;
            check(
                cache.finish(snapshot, &mut faces, &options)? == fresh,
                STAGE,
                "cold",
            )?;
            compare(&cache, snapshot, &fresh)?;
            let info = cache.progress();
            check(
                info.total == Some(pages)
                    && info.previous_total == Some(pages)
                    && (prefix..jump).contains(&info.reused_prefix)
                    && (suffix..=pages - jump).contains(&info.reused_suffix)
                    && cache.page(&original, jump) == Err(PaginationError::StaleLayout)
                    && (1..=limit).contains(&info.reflowed_objects)
                    && info.reflowed_objects < snapshot.model().order().len(),
                STAGE,
                "reuse",
            )?;
            let expected = number(&case.observe["caret_utf8"][step])? as usize;
            let position = caret(&fresh[jump as usize - 1], line, expected)?;
            check(
                target.target == position.target
                    && target.target.text(snapshot.model())? == text(&case.observe[key])?
                    && session.selection_positions(&view, snapshot.version(), &cache)?
                        == [[Some(position); 2]],
                STAGE,
                key,
            )?;
            Ok(fresh)
        };
    let revised = verify(&changed, 0, "text")?;
    let undo = doc.undo(now)?;
    check(
        undo.content_id() == original.content_id()
            && !doc.is_modified()?
            && !doc.can_undo(undo.version())?
            && doc.can_redo(undo.version())?
            && verify(&undo, 1, "undo")? == full,
        STAGE,
        "undo",
    )?;
    let redo = doc.redo(undo.version())?;
    check(
        redo.content_id() == changed.content_id()
            && doc.is_modified()?
            && doc.can_undo(redo.version())?
            && !doc.can_redo(redo.version())?
            && verify(&redo, 2, "redo")? == revised,
        STAGE,
        "redo",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn the_recording_checks_the_click_reuse_history_and_rejected_navigation() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_incremental")
            .ok_or_else(invalid)?;
        run(row)?;
        row.input["line"] = json!(2);
        assert_eq!(run(row).unwrap_err().code, "jump");
        row.input["line"] = json!(1);
        row.observe["min_reused"] = json!([2, 12]);
        assert_eq!(run(row).unwrap_err().code, "reuse");
        row.observe["min_reused"] = json!([2, 2]);
        row.observe["undo"] = json!("021");
        assert_eq!(run(row).unwrap_err().code, "undo");
        row.failure["reject"][0] = json!("StaleLayout");
        assert_eq!(run(row).unwrap_err().stage, "manifest");
        Ok(())
    }
}
