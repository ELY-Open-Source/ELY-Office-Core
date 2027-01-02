//! Changing the case of selections in documents. The texts themselves are compared with Word in the unit tests.
use eoc_doc::{LetterCase, change_case};
use eoc_model::{Document, EditTarget, Format, Model, ModelError, Object, ObjectId};

fn text(model: &Model, id: ObjectId) -> String {
    let Object::Paragraph(text) = model.object(id).unwrap() else {
        panic!()
    };
    text.clone()
}

#[test]
fn formats_and_languages_of_the_runs_stay_in_place() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("ein stra\u{df}e x\u{e9}y".into()))?;
    let second = model.insert(Object::Paragraph("indigo".into()))?;
    let bold = Format {
        bold: Some(true),
        language: Some("de-DE".into()),
        ..Format::default()
    };
    let turkish = Format {
        language: Some("tr-TR".into()),
        ..Format::default()
    };
    model.set_text_format(first, 4..11, bold.clone())?;
    model.set_text_format(second, 0..1, turkish)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let chosen = [
        (EditTarget::Object(first), 4..16),
        (EditTarget::Object(second), 0..6),
    ];
    let next = change_case(&doc, &start, &chosen, LetterCase::Upper)?;
    assert_eq!(text(next.model(), first), "ein STRASSE X\u{c9}Y");
    assert_eq!(text(next.model(), second), "\u{130}NDIGO");
    let runs = next.model().text_formats(first)?;
    let bolded: Vec<_> = runs.iter().filter(|run| run.format == bold).collect();
    assert_eq!(bolded.len(), 1);
    assert_eq!(bolded[0].bytes, 4..11);
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.content_id(), start.content_id());

    // Without a changed letter there is no step.
    let same = change_case(&doc, &undone, &chosen, LetterCase::Lower)?;
    assert_eq!(same.version(), undone.version());
    for bytes in [0..99, 9..11] {
        let refused = change_case(
            &doc,
            &undone,
            &[(EditTarget::Object(first), bytes)],
            LetterCase::Upper,
        );
        assert!(refused.is_err());
    }
    let old = change_case(&doc, &start, &chosen, LetterCase::Upper);
    assert!(matches!(old, Err(ModelError::StaleRevision { .. })));
    Ok(())
}
