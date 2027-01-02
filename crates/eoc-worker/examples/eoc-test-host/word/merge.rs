use super::*;
use eoc::doc::{PrintOptions, compare};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{BodyField, EditTarget, ParagraphProperties, ReferenceKind, TextReference};
use eoc::text::Fonts;
use eoc::{MergeData, MergeError, RecordSelection};

const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: "mail_merge",
        code: format!("{error:?}"),
    }
}

fn field(name: &str, offset: usize) -> TextReference {
    TextReference {
        bytes: offset..offset + 1,
        kind: ReferenceKind::Field(BodyField {
            instruction: format!(r#"MERGEFIELD "{name}""#),
            locked: false,
            dirty: true,
        }),
    }
}

fn value(snapshot: &Snapshot) -> Result<&str, Failure> {
    let model = snapshot.model();
    let [id] = model.order() else {
        return Err(invalid());
    };
    check(
        model.paragraph_properties(*id)?.references.is_empty(),
        "mail_merge",
        "static",
    )?;
    Ok(EditTarget::Object(*id).text(model)?)
}

pub(crate) fn run(case: &Case) -> Outcome {
    if case.failure
        != json!({"input":"before_commit","reject":"Cancelled","keep":"snapshot_and_history"})
    {
        return Err(invalid());
    }
    let fields = case.before["fields"].as_array().ok_or_else(invalid)?;
    let [left, right] = fields.as_slice() else {
        return Err(invalid());
    };
    let (left, right) = (text(left)?, text(right)?);
    let csv = case.before["csv"].as_str().ok_or_else(invalid)?;
    let data = MergeData::csv(csv.as_bytes()).map_err(fail)?;
    let preview = number(&case.input["preview"])?;
    let start = number(&case.input["first"])?;
    let end = number(&case.input["last"])?;
    let mut session = Session::default();
    let owner = session.create(Docx(Strict))?;
    let doc = session.document(owner)?;
    let base = doc.snapshot()?;
    let id = base.model().order()[0];
    let original = doc.edit(base.version(), |tx| {
        tx.replace(id, Object::Paragraph("1/2".into()))?;
        tx.set_paragraph_properties(
            id,
            ParagraphProperties {
                references: vec![field(left, 0), field(right, 2)],
                ..ParagraphProperties::default()
            },
        )
    })?;
    let saved = doc.saved_revision()?;
    let merge = session
        .mail_merge(&original, data, &[(left, 0), (right, 1)])
        .map_err(fail)?;
    let shown = merge.preview(preview).map_err(fail)?;
    check(
        value(&shown)? == text(&case.observe["preview"])?,
        "mail_merge",
        "preview",
    )?;
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into())?;
    let options = PrintOptions::default();
    let output = DocumentOutput::new(&shown, &mut fonts, &options).map_err(fail)?;
    let print = output.select(&PageSelection::default()).map_err(fail)?;
    check(
        print.pages().len() == 1
            && std::ptr::eq(print.pages()[0], &output.preview()[0])
            && case.observe["pages"] == output.statistics()?.pages.ok_or_else(invalid)?,
        "mail_merge",
        "print",
    )?;
    let rendered = print.pdf(&mut || false).map_err(fail)?;
    let pdfs = merge
        .pdfs(
            RecordSelection::Current(preview),
            &mut fonts,
            &options,
            &Default::default(),
            &mut || false,
        )
        .map_err(fail)?;
    check(
        matches!(pdfs.as_slice(), [file] if file.record == preview && file.bytes == rendered && rendered.starts_with(b"%PDF-")),
        "mail_merge",
        "pdf",
    )?;
    let range = RecordSelection::Range(start..=end);
    let files = merge
        .documents(range.clone(), &mut || false)
        .map_err(fail)?;
    let mut records = Vec::new();
    for file in &files {
        let copy = session_copy(&file.bytes)?;
        if file.record == preview {
            check(
                compare(&shown, &copy).map_err(fail)?.is_empty(),
                "mail_merge",
                "compare",
            )?;
        }
        records.push(json!([file.record, value(&copy)?]));
    }
    check(
        json!(records) == case.observe["documents"],
        "mail_merge",
        "documents",
    )?;
    let mut checks = 0;
    let cancelled = merge.documents(range, &mut || {
        checks += 1;
        checks == files.len() + 1
    });
    check(
        matches!(cancelled, Err(MergeError::Cancelled)) && checks == files.len() + 1,
        "mail_merge",
        "cancel",
    )?;
    check(
        doc.snapshot()?.version() == original.version()
            && doc.saved_revision()? == saved
            && doc.is_modified()?
            && doc.undo(original.version())?.content_id() == base.content_id(),
        "mail_merge",
        "source",
    )
}

fn session_copy(bytes: &[u8]) -> Result<Snapshot, Failure> {
    let mut copy = Session::default();
    let id = copy.open_bytes(bytes)?;
    check(
        copy.input(id)? == Input::Document(Docx(Strict)),
        "mail_merge",
        "format",
    )?;
    Ok(copy.document(id)?.snapshot()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn record_range_and_pdf_follow_the_selected_source() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_merge")
            .ok_or_else(invalid)?;
        run(row)?;
        row.input["preview"] = json!(1);
        assert_eq!(run(row).unwrap_err().code, "preview");
        row.observe["preview"] = json!("A/25000");
        row.input["first"] = json!(1);
        row.observe["documents"]
            .as_array_mut()
            .ok_or_else(invalid)?
            .insert(0, json!([1, "A/25000"]));
        run(row)
    }
}
