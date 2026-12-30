use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{Cell, CustomShow, Drawing, ModelError, Object, Shape, SlideRect, Table};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::Value;

const STAGE: &str = "show_structure";

fn index(value: &Value) -> Result<usize, Failure> {
    value
        .as_u64()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(invalid)
}

fn exercise(format: FileFormat, case: &Case) -> Outcome {
    let text = case.before["text"].as_str().ok_or_else(invalid)?;
    let value = case.before["cell"].as_str().ok_or_else(invalid)?;
    let next = case.input["cell"].as_str().ok_or_else(invalid)?;
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let mut table = Table::new(1, 1)?;
    table.set(
        0,
        0,
        Cell {
            text: value.into(),
            ..Cell::default()
        },
    )?;
    let frame = SlideRect {
        left_emu: 360000,
        top_emu: 1080000,
        width_emu: 2160000,
        height_emu: 720000,
    };
    let first = doc.edit(base.version(), |tx| {
        let page = base.model().slides()[0];
        tx.insert_on_slide(
            page,
            Drawing {
                left_emu: 360000,
                top_emu: 360000,
                width_emu: 2160000,
                height_emu: 540000,
                shape: Shape::TextBox(text.into()),
            },
        )?;
        tx.insert_slide_structure(page, frame, Object::Table(table))?;
        Ok(())
    })?;
    let initial = session.encode(&first, SaveTarget::NewFile)?;
    session.close(id)?;
    let source = session.open_bytes(&initial)?;
    let doc = session.document(source)?;
    let start = doc.snapshot()?;
    let selected = *start
        .model()
        .slides()
        .get(index(&case.input["copy"])?)
        .ok_or_else(invalid)?;
    let at = index(&case.input["move"])?;
    let made = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate_slide(selected)?;
        tx.move_slide(copy, at)?;
        tx.set_slide_hidden(copy, true)?;
        tx.set_custom_shows(vec![CustomShow {
            name: "1".into(),
            slides: vec![copy, selected, copy],
        }])?;
        Ok(())
    })?;
    let copy = made.model().slides()[0];
    let groups = made.model().page_objects()?;
    let &[title, data] = groups[&copy].as_slice() else {
        return Err(invalid());
    };
    let Object::Table(original) = made.model().object(data)? else {
        return Err(invalid());
    };
    let mut table = original.clone();
    table.set(
        0,
        0,
        Cell {
            text: next.into(),
            ..Cell::default()
        },
    )?;
    let selection = made.model().select_objects(copy, &[title])?;
    let changed = doc.edit(made.version(), |tx| {
        tx.replace(data, Object::Table(table))?;
        tx.set_slide_link(title, Some(selected))?;
        tx.lock_objects(&selection, true, false)
    })?;
    let bad = doc.edit(changed.version(), |tx| {
        tx.move_objects(&selection, [360, 0])
    });
    check(
        case.failure["reject"] == "ReadOnly"
            && case.failure["keep"] == "version"
            && matches!(bad, Err(ModelError::ReadOnly))
            && doc.snapshot()?.version() == changed.version(),
        STAGE,
        "lock",
    )?;
    let undone = doc.undo(changed.version())?;
    check(
        undone.model().slides() == made.model().slides()
            && undone.model().slide_link(title)?.is_none(),
        STAGE,
        "undo",
    )?;
    let redone = doc.redo(undone.version())?;
    let bytes = session.encode(&redone, SaveTarget::NewFile)?;
    session.close(source)?;
    let target = session.open_first_bytes(&bytes, 1)?;
    let batch = session.prepare_load(target, 1)?.ok_or_else(invalid)?;
    session.publish_load(target, batch)?;
    let reopened = session.document(target)?.snapshot()?;
    let model = reopened.model();
    let pages = model.slides();
    let groups = model.page_objects()?;
    check(
        session.input(target)? == Input::Document(format) && pages.len() == 2,
        STAGE,
        "pages",
    )?;
    let shows = model.custom_shows();
    let order = case.observe["order"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|v| pages.get(index(v)?).copied().ok_or_else(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    check(shows.len() == 1 && shows[0].slides == order, STAGE, "show")?;
    for (i, &page) in pages.iter().enumerate() {
        let &[title, data] = groups[&page].as_slice() else {
            return Err(invalid());
        };
        let Object::Table(table) = model.object(data)? else {
            return Err(invalid());
        };
        check(
            model.slide_hidden(page)? == case.observe["hidden"][i].as_bool().ok_or_else(invalid)?
                && model.slide_link(title)? == (i == 0).then_some(pages[1])
                && model.slide_object_settings(title)?.lock_position == (i == 0),
            STAGE,
            "navigation",
        )?;
        check(
            matches!(model.object(title)?,Object::Drawing(Drawing{shape:Shape::TextBox(s),..}) if s==text)
                && model.slide_frame(data)? == Some(frame)
                && table
                    .cell(0, 0)
                    .is_some_and(|v| case.observe["cells"][i] == v.text),
            STAGE,
            "structure",
        )?;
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
fn copied_slide_keeps_independent_table_and_jump_after_reload() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.show_structure")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["cells"][0] = "27".into();
    check(run(case).is_err(), STAGE, "copied_value")
}
