use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    Drawing, Fill, Format, ModelError, Object, Shape, SlideOverflowTarget, SlidePaint, SlideResize,
    SlideSetup, SlideSize, Snapshot,
};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::{Value, json};
use std::num::NonZeroU32;

const STAGE: &str = "show_design";

fn size(value: &Value) -> Result<SlideSize, Failure> {
    let [width_emu, height_emu]: [u64; 2] =
        serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    Ok(SlideSize {
        width_emu,
        height_emu,
    })
}

fn setup(value: &Value) -> Result<SlideSetup, Failure> {
    Ok(SlideSetup {
        first_number: serde_json::from_value(value["first"].clone()).map_err(|_| invalid())?,
        notes_size: Some(size(&value["paper"])?),
    })
}

fn inspect(snapshot: &Snapshot, case: &Case, frame: &Value, page: &Value) -> Outcome {
    let model = snapshot.model();
    let &[first, second] = model.slides() else {
        return Err(invalid());
    };
    let &[id] = model.order() else {
        return Err(invalid());
    };
    let paper = setup(page)?;
    check(
        model.slide_size() == Some(size(&page["size"])?)
            && model.slide_setup() == paper
            && model.slide_number(first)? == i64::from(paper.first_number)
            && model.slide_number(second)? == i64::from(paper.first_number) + 1
            && model.slide_of(id)? == Some(first)
            && model.slide_background(first)? == Some(Fill::Solid([4, 5, 6, 255])),
        STAGE,
        "paper",
    )?;
    let Object::Drawing(rect) = model.object(id)? else {
        return Err(invalid());
    };
    let text = model.effective_box(id)?;
    let [paragraph] = text.paragraphs.as_slice() else {
        return Err(invalid());
    };
    let font = paragraph
        .formats
        .iter()
        .find(|r| r.bytes.contains(&0))
        .and_then(|r| r.format.font_size_hundredths_pt)
        .or(paragraph.format.font_size_hundredths_pt)
        .ok_or_else(invalid)?;
    check(
        text.text() == case.before["text"].as_str().ok_or_else(invalid)?
            && *frame
                == json!([
                    rect.left_emu,
                    rect.top_emu,
                    rect.width_emu,
                    rect.height_emu,
                    font.get()
                ]),
        STAGE,
        "frame",
    )
}

fn screen(snapshot: &Snapshot, case: &Case) -> Outcome {
    let [width, height]: [u32; 2] =
        serde_json::from_value(case.input["screen"].clone()).map_err(|_| invalid())?;
    let size = snapshot.model().slide_size().ok_or_else(invalid)?;
    let view = size.fit_screen(width, height)?;
    let expected: [f64; 4] =
        serde_json::from_value(case.observe["screen"].clone()).map_err(|_| invalid())?;
    let edge = view.left_px + view.width_px;
    let middle = [f64::from(width) / 2., f64::from(height) / 2.];
    let center = [size.width_emu as f64 / 2., size.height_emu as f64 / 2.];
    check(
        expected == [view.left_px, view.top_px, view.width_px, view.height_px]
            && view.left_px > 0.
            && view.unproject([view.left_px - 1., middle[1]]).is_none()
            && view.unproject([edge, middle[1]]).is_none()
            && view.unproject([view.left_px, view.top_px]) == Some([0., 0.])
            && view.unproject(middle) == Some(center)
            && view.project(center) == Some(middle),
        STAGE,
        "viewport",
    )
}

fn exercise(format: FileFormat, case: &Case) -> Outcome {
    let text = case.before["text"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(invalid)?;
    let original = size(&case.before["size"])?;
    let paper = setup(&case.before)?;
    let target = size(&case.input["size"])?;
    let next = setup(&case.input)?;
    let [x, y, width, height, font]: [u32; 5] =
        serde_json::from_value(case.before["frame"].clone()).map_err(|_| invalid())?;
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let first = blank.model().slides()[0];
    let seed = doc.edit(blank.version(), |tx| {
        tx.set_slide_size(original)?;
        tx.set_slide_setup(paper)?;
        let mut local = tx.model().page_design(first)?.clone();
        local.layer.background = Some(SlidePaint::Fill(Fill::Solid([4, 5, 6, 255])));
        tx.set_page_design(first, local)?;
        let label = tx.insert_on_slide(
            first,
            Drawing {
                left_emu: x.into(),
                top_emu: y.into(),
                width_emu: width.into(),
                height_emu: height.into(),
                shape: Shape::TextBox(text.into()),
            },
        )?;
        tx.set_text_format(
            label,
            0..text.len(),
            Format {
                font_size_hundredths_pt: NonZeroU32::new(font),
                ..Format::default()
            },
        )?;
        tx.insert_slide(1)?;
        Ok(())
    })?;
    let bytes = session.encode(&seed, SaveTarget::NewFile)?;
    session.close(id)?;
    for (mode, key) in [(SlideResize::Fit, "fit"), (SlideResize::Fill, "fill")] {
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let saved = doc.saved_revision()?;
        inspect(&before, case, &case.before["frame"], &case.before)?;
        let preview = before.preview_slide_resize(target, mode)?;
        let layer = &case.observe[key];
        let mut preview_page = case.before.clone();
        preview_page["size"] = case.input["size"].clone();
        inspect(&preview.snapshot, case, layer, &preview_page)?;
        let outside = match mode {
            SlideResize::Fit => preview.overflow.is_empty(),
            SlideResize::Fill => matches!(preview.overflow.as_slice(), [item]
                if item.before.is_none()
                    && item.slide == before.model().slides()[0]
                    && item.target == SlideOverflowTarget::Object(before.model().order()[0])
                    && item.after.left_emu < 0),
        };
        check(
            outside
                && doc.snapshot()?.version() == before.version()
                && !doc.can_undo(before.version())?
                && !doc.needs_write(&before)?,
            STAGE,
            "preview",
        )?;
        let bad = doc.edit(before.version(), |tx| {
            tx.resize_slides(target, mode)?;
            tx.set_slide_setup(SlideSetup {
                notes_size: Some(SlideSize {
                    width_emu: 1,
                    height_emu: 0,
                }),
                ..next
            })
        });
        check(
            matches!(bad, Err(ModelError::InvalidLocation))
                && case.failure["reject"] == "InvalidLocation"
                && case.failure["keep"] == "snapshot_and_history"
                && doc.snapshot()?.version() == before.version()
                && doc.saved_revision()? == saved
                && !doc.can_undo(before.version())?,
            STAGE,
            "rollback",
        )?;
        let changed = doc.edit(before.version(), |tx| {
            tx.resize_slides(target, mode)?;
            tx.set_slide_setup(next)
        })?;
        inspect(&changed, case, layer, &case.input)?;
        screen(&changed, case)?;
        inspect(&before, case, &case.before["frame"], &case.before)?;
        check(
            changed.model().slides() == before.model().slides()
                && changed.model().order() == before.model().order()
                && changed.model().object(changed.model().order()[0])?
                    == preview.snapshot.model().object(before.model().order()[0])?
                && doc.snapshot()?.version() == changed.version(),
            STAGE,
            "apply",
        )?;
        let prior = doc.undo(changed.version())?;
        inspect(&prior, case, &case.before["frame"], &case.before)?;
        let redo = doc.redo(prior.version())?;
        let exported = session.encode(&redo, SaveTarget::NewFile)?;
        check(
            doc.saved_revision()? == saved && doc.needs_write(&redo)?,
            STAGE,
            "copy",
        )?;
        session.close(id)?;
        let reopened = session.open_bytes(&exported)?;
        let doc = session.document(reopened)?;
        let current = doc.snapshot()?;
        inspect(&current, case, layer, &case.input)?;
        let last = current.model().slides()[1];
        let annotated = doc.edit(current.version(), |tx| {
            tx.set_slide_notes(last, text.into())
        })?;
        let again = session.encode(&annotated, SaveTarget::NewFile)?;
        session.close(reopened)?;
        let final_id = session.open_bytes(&again)?;
        let result = session.document(final_id)?.snapshot()?;
        inspect(&result, case, layer, &case.input)?;
        let model = result.model();
        check(
            session.input(final_id)? == Input::Document(format)
                && model.slide_notes(model.slides()[1])? == text
                && case.observe["numbers"]
                    == json!([
                        model.slide_number(model.slides()[0])?,
                        model.slide_number(model.slides()[1])?
                    ]),
            STAGE,
            "reload",
        )?;
        session.close(final_id)?;
    }
    Ok(())
}

pub(super) fn run(case: &Case) -> Outcome {
    let formats = [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_3),
        FileFormat::Odp(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4Extended),
    ];
    check(case.observe["formats"] == formats.len(), STAGE, "formats")?;
    for format in formats {
        exercise(format, case).inspect_err(|failure| {
            eprintln!("stage={STAGE} format={format:?} error={failure:?}")
        })?;
    }
    Ok(())
}

#[test]
fn slide_geometry_is_derived_once_and_keeps_its_page_settings() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.show_design")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["fit"][4] = 1600.into();
    check(
        matches!(run(case), Err(f) if f.stage == STAGE && f.code == "frame"),
        STAGE,
        "font",
    )
}
