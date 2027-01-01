use super::*;
use eoc_model::{Document, Format, Note, ReferenceKind, TextReference};

fn note(at: usize, body: &str) -> TextReference {
    TextReference {
        bytes: at..at,
        kind: ReferenceKind::Footnote(Note {
            citation: None,
            body: body.into(),
            format: Default::default(),
        }),
    }
}

fn end(at: usize, body: &str, citation: &str) -> TextReference {
    TextReference {
        bytes: at..at,
        kind: ReferenceKind::Endnote(Note {
            citation: Some(citation.into()),
            body: body.into(),
            format: Default::default(),
        }),
    }
}

/// Saves the document with these notes in its first paragraph and reads it again.
fn save(package: &Package, doc: &Document, notes: &[TextReference]) -> Result<(Package, Document)> {
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let edited = doc.edit(start.version(), |tx| {
        let mut props = tx.model().paragraph_properties(id)?.clone();
        props.references = notes.to_vec();
        tx.set_paragraph_properties(id, props)
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let found = reopened.snapshot()?;
    let model = found.model();
    let first = model.order()[0];
    assert_eq!(model.object(first)?, &Object::Paragraph("ABCD".into()));
    assert_eq!(model.paragraph_properties(first)?.references, notes);
    assert_eq!(model.order().len(), 2);
    assert_eq!(model.picture_anchor(model.order()[1])?, Some((first, 2)));
    assert_eq!(image(model, 1)?.data.bytes(), GIF);
    let bold = model.text_formats(first)?;
    assert!(!bold.is_empty() && bold.iter().all(|run| run.format.bold == Some(true)));
    assert_eq!(bold.iter().map(|run| run.bytes.len()).sum::<usize>(), 4);
    Ok((copy, reopened))
}

#[test]
fn notes_come_and_go_around_a_picture_that_keeps_its_markup() -> Result<()> {
    for class in [Strict, Transitional] {
        let drawing = frame(class, 1);
        let body = format!(
            r#"<w:p><w:r w:rsidR="00A1"><w:rPr><w:b/></w:rPr><w:t>AB</w:t>{drawing}<w:t>CD</w:t></w:r></w:p>"#
        );
        let parts = fixture(class, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let all = [
            note(0, "zero"),
            note(1, "one"),
            end(2, "two", "*"),
            note(3, "three"),
            note(3, "again"),
            note(4, "four"),
        ];
        // Alone at every place: before the text, inside it, at the picture and at the end.
        for one in &all {
            save(&package, &doc, std::slice::from_ref(one))?;
        }
        let (package, doc) = Package::open(&parts.encode()?)?;
        let (first, doc_one) = save(&package, &doc, &all[3..4])?;
        let (second, doc_two) = save(&first, &doc_one, &all)?;
        let main = std::str::from_utf8(second.part(MAIN)?).unwrap();
        assert_eq!(main.matches(&drawing).count(), 1);
        let (third, doc_three) = save(&second, &doc_two, &[all[1].clone(), all[3].clone()])?;
        let stored = std::str::from_utf8(third.part("word/footnotes1.xml")?).unwrap();
        assert!(stored.contains("one") && stored.contains("three"));
        assert!(!stored.contains("zero") && !stored.contains("again") && !stored.contains("four"));
        let (last, _) = save(&third, &doc_three, &[])?;
        let main = std::str::from_utf8(last.part(MAIN)?).unwrap();
        assert_eq!(main.matches(&drawing).count(), 1);
        assert!(!main.contains("footnoteReference") && !main.contains("endnoteReference"));
    }
    Ok(())
}

#[test]
fn a_new_picture_and_a_new_note_are_saved_together() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let edited = doc.edit(blank.version(), |tx| {
            tx.replace(id, Object::Paragraph("ABCD".into()))?;
            let bold = Format {
                bold: Some(true),
                ..Format::default()
            };
            tx.set_text_format(id, 0..4, bold)?;
            let Ok(drawing) = picture(GIF, 0, Crop::default()) else {
                return Err(ModelError::InvalidLocation);
            };
            let shape = tx.insert(drawing)?;
            tx.set_picture_anchor(shape, id, 2)?;
            tx.set_picture_layout(
                shape,
                PictureLayout {
                    wrap: WrapMode::Square,
                    ..PictureLayout::default()
                },
            )
        })?;
        assert_eq!(edited.model().order().len(), 2);
        save(&package, &doc, &[note(1, "one")])?;
        save(&package, &doc, &[note(2, "two"), note(4, "four")])?;
    }
    Ok(())
}
