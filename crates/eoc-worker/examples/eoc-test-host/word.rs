pub(super) mod fields;
pub(super) mod incremental;
pub(super) mod layout;
pub(super) mod merge;
pub(super) mod pagination;
pub(super) mod review;
pub(super) mod spelling;

use std::num::NonZeroU32;

use eoc::doc::{PageContext, Template, page_text};
use eoc::model::{Alignment, Field, HeaderRun, Object, ObjectId, Snapshot};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError, FileFormat,
    FileFormat::{Docx, Odt},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SavePlan, SaveTarget, Session,
};
use serde_json::{Value, json};

use super::{Case, Failure, Outcome, check, invalid};

const FORMATS: [FileFormat; 6] = [
    Docx(Strict),
    Docx(Transitional),
    Odt(V1_2),
    Odt(V1_3),
    Odt(V1_4),
    Odt(V1_4Extended),
];

fn text(value: &Value) -> Result<&str, Failure> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains(['\r', '\n']))
        .ok_or_else(invalid)
}

fn number(value: &Value) -> Result<u32, Failure> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(invalid)
}

fn verify(
    snapshot: &Snapshot,
    paragraphs: [&str; 4],
    page: &PageContext<'_>,
    observe: &Value,
) -> Result<ObjectId, Failure> {
    let model = snapshot.model();
    let ids = model.order();
    let &[title, author, chapter, body] = ids else {
        return Err(Failure::assertion("report", "paragraph_count"));
    };
    check(
        observe["paragraphs"] == ids.len(),
        "report",
        "paragraph_count",
    )?;
    for (&id, expected) in ids.iter().zip(paragraphs) {
        check(
            matches!(model.object(id)?, Object::Paragraph(s) if s == expected),
            "report",
            "paragraph_text",
        )?;
    }
    check(
        model.paragraph_format(title)?.alignment == Some(Alignment::Center)
            && model.paragraph_format(author)?.alignment == Some(Alignment::Center)
            && model.paragraph_format(chapter)?.heading_level
                == NonZeroU32::new(number(&observe["heading"])?),
        "report",
        "heading",
    )?;
    for (id, label, size) in [(title, paragraphs[0], 2200), (chapter, paragraphs[2], 1600)] {
        check(
            matches!(model.text_formats(id)?, [run] if run.bytes == (0..label.len())
                && run.format.bold == Some(true)
                && run.format.font_size_hundredths_pt == NonZeroU32::new(size)),
            "report",
            "title_format",
        )?;
    }
    let footer = model
        .paragraph_properties(title)?
        .section
        .as_deref()
        .and_then(|s| s.footer.odd.as_deref());
    check(
        matches!(footer, Some([HeaderRun::Field(Field::Page)])),
        "report",
        "page_field",
    )?;
    let evaluated = page_text(model, body, page).map_err(|error| Failure {
        stage: "page_text",
        code: format!("{error:?}"),
    })?;
    check(
        evaluated.footer == text(&observe["footer"])? && evaluated.displayed == evaluated.footer,
        "report",
        "footer",
    )?;
    Ok(body)
}

pub(super) fn report(case: &Case) -> Outcome {
    let title = text(&case.before["title"])?;
    let author = text(&case.before["author"])?;
    let chapter = text(&case.before["chapter"])?;
    let body = text(&case.before["body"])?;
    let replace = text(&case.input["replace"])?;
    let page = PageContext {
        physical: number(&case.input["physical"])?,
        total: number(&case.input["total"])?,
        starts: &Default::default(),
        date: "",
        references: &Default::default(),
    };
    if body == replace
        || page.physical > page.total
        || case.failure
            != json!({
                "input": "Original", "reject": "NeedsNewFile", "keep": "snapshot_and_history"
            })
    {
        return Err(invalid());
    }
    let inspect = |snapshot: &Snapshot, expected: &str| {
        verify(
            snapshot,
            [title, author, chapter, expected],
            &page,
            &case.observe,
        )
    };
    for format in FORMATS {
        let mut session = Session::default();
        let key = session.create_from_template(
            format,
            Template::Report {
                title,
                author,
                chapters: &[(chapter, body)],
            },
        )?;
        let doc = session.document(key)?;
        let initial = doc.snapshot()?;
        let id = inspect(&initial, body)?;
        check(
            session.input(key)? == Input::Document(format)
                && session.source(key)?.is_none()
                && !doc.is_modified()?
                && doc.saved_revision()? == initial.version().revision
                && !doc.can_undo(initial.version())?
                && !doc.can_redo(initial.version())?,
            "template",
            "initial_history",
        )?;
        let changed = doc.edit(initial.version(), |tx| {
            tx.replace(id, Object::Paragraph(replace.into()))
        })?;
        inspect(&changed, replace)?;
        check(
            session.prepare_save(&changed, SaveTarget::Original) == Err(FileError::NeedsNewFile),
            "original",
            "rejection",
        )?;
        let current = doc.snapshot()?;
        check(
            current.version() == changed.version()
                && current.content_id() == changed.content_id()
                && doc.saved_revision()? == initial.version().revision
                && doc.is_modified()?
                && doc.can_undo(current.version())?
                && !doc.can_redo(current.version())?,
            "original",
            "snapshot_and_history",
        )?;
        let SavePlan::Write(bytes) = session.prepare_save(&current, SaveTarget::NewFile)? else {
            return Err(Failure::assertion("report", "missing_output"));
        };
        let mut copy = Session::default();
        let reopened = copy.open_bytes(&bytes)?;
        let saved = copy.document(reopened)?;
        check(
            copy.input(reopened)? == Input::Document(format) && !saved.is_modified()?,
            "reopen",
            "report_format",
        )?;
        inspect(&saved.snapshot()?, text(&case.observe["body"])?)?;
        let undo = doc.undo(current.version())?;
        inspect(&undo, text(&case.observe["undo"])?)?;
        check(
            undo.content_id() == initial.content_id()
                && !doc.is_modified()?
                && !doc.can_undo(undo.version())?
                && doc.can_redo(undo.version())?,
            "undo",
            "snapshot_and_history",
        )?;
    }
    check(
        case.observe["formats"] == FORMATS.len(),
        "report",
        "format_count",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn report_uses_the_recorded_page_body_and_undo_expectations() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_report")
            .ok_or_else(invalid)?;
        report(row)?;
        row.input["physical"] = json!(1);
        assert_eq!(report(row).unwrap_err().code, "footer");
        row.observe["footer"] = json!("1");
        row.input["replace"] = row.before["chapter"].clone();
        assert_eq!(report(row).unwrap_err().code, "paragraph_text");
        row.observe["body"] = row.input["replace"].clone();
        report(row)?;
        row.observe["undo"] = row.input["replace"].clone();
        assert_eq!(report(row).unwrap_err().code, "paragraph_text");
        row.input["total"] = json!(0);
        assert_eq!(report(row).unwrap_err().stage, "manifest");
        Ok(())
    }
}
