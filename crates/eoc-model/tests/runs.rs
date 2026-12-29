#[path = "runs/properties.rs"]
mod properties;

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use eoc_model::{
    Alignment, DiagnosticKind, Document, Drawing, EditTarget, Format, Location, Model, ModelError,
    Object, ParagraphFormat, Shape, TextFormat,
};

fn face(value: &str) -> Format {
    Format {
        font_family: Some(value.into()),
        ..Format::default()
    }
}

#[test]
fn ranges_cover_the_source_even_if_a_run_ends_inside_a_grapheme() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("e\u{301}1".into()))?;
    for invalid in [
        vec![],
        vec![0..0, 0..4],
        vec![0..1, 1..3],
        vec![1..3, 3..4],
        vec![0..2, 2..4],
        vec![0..3, 1..4],
    ] {
        assert_eq!(
            model.record_text_runs(id, &invalid),
            Err(ModelError::InvalidLocation)
        );
        assert!(model.text_edits(id).is_none());
    }
    model.record_text_runs(id, &[0..1, 1..3, 3..4])?;
    assert_eq!(
        model.record_text_runs(id, &[0..1, 1..4]),
        Err(ModelError::InvalidLocation)
    );
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let next = doc.edit(original.version(), |tx| {
        assert_eq!(
            tx.set_text_format(id, 0..1, face("A")),
            Err(ModelError::InvalidLocation)
        );
        tx.replace_utf8(EditTarget::Object(id), &[(0..3, "形"), (3..3, "2")])
    })?;
    assert_eq!(
        next.model().text_edits(id),
        Some([(0..1, 0..3), (1..3, 3..4), (3..4, 4..5)].as_slice())
    );
    assert_eq!(EditTarget::Object(id).text(next.model())?, "形21");
    let deleted = doc.edit(next.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..5, "")])
    })?;
    assert!(
        deleted
            .model()
            .text_edits(id)
            .unwrap()
            .iter()
            .all(|(_, r)| r.is_empty())
    );
    let written = doc.edit(deleted.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..0, "4")])
    })?;
    assert_eq!(
        written.model().text_edits(id),
        Some([(0..1, 0..1), (1..3, 1..1), (3..4, 1..1)].as_slice())
    );
    Ok(())
}

#[test]
fn same_characters_in_different_runs_still_change_the_document() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("11".into()))?;
    model.record_text_runs(id, &[0..1, 1..2])?;
    model.record_font(id, 0..1, "A")?;
    model.record_font(id, 1..2, "B")?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let next = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..1, ""), (2..2, "1")])
    })?;
    assert_eq!(initial.model().object(id)?, next.model().object(id)?);
    assert_ne!(initial.content_id(), next.content_id());
    assert!(doc.is_modified()?);
    assert_eq!(
        next.model().text_edits(id),
        Some([(0..1, 0..0), (1..2, 0..2)].as_slice())
    );
    let missing = next.diagnostics(&BTreeMap::new())?;
    assert_eq!(missing.len(), 1);
    assert_eq!(
        missing[0].location,
        Location::Text {
            object: id,
            bytes: 0..2,
            family: "B".into()
        }
    );
    let undone = doc.undo(next.version())?;
    assert_eq!(undone.content_id(), initial.content_id());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn partial_formats_override_only_requested_properties_and_follow_splices() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("0123456789".into()))?;
    model.record_font(id, 0..10, "A")?;
    let other = model.duplicate(id)?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let paragraph = ParagraphFormat {
        alignment: Some(Alignment::Center),
        heading_level: NonZeroU32::new(2),
    };
    let bold = Format {
        bold: Some(true),
        ..Format::default()
    };
    let both = Format {
        bold: Some(true),
        ..face("B")
    };
    let style = doc.edit(original.version(), |tx| {
        tx.set_text_format(id, 1..6, bold.clone())?;
        tx.set_text_format(id, 3..8, face("B"))?;
        tx.set_text_format(id, 5..7, Format::default())?;
        tx.set_paragraph_format(id, paragraph)
    })?;
    assert_eq!(
        style.model().text_formats(id)?,
        &[
            TextFormat {
                bytes: 1..3,
                format: bold.clone()
            },
            TextFormat {
                bytes: 3..5,
                format: both
            },
            TextFormat {
                bytes: 7..8,
                format: face("B")
            },
        ]
    );
    assert_eq!(style.model().paragraph_format(id)?, paragraph);
    assert_eq!(
        style.model().paragraph_format(other)?,
        ParagraphFormat::default()
    );
    assert!(style.model().text_formats(other)?.is_empty());
    let next = doc.edit(style.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(2..5, "初"), (6..7, "")])
    })?;
    assert_eq!(
        next.model().text_formats(id)?,
        &[
            TextFormat {
                bytes: 1..5,
                format: bold
            },
            TextFormat {
                bytes: 6..7,
                format: face("B")
            },
        ]
    );
    let missing = next.diagnostics(&BTreeMap::new())?;
    let locations: Vec<_> = missing
        .iter()
        .filter_map(|d| match &d.location {
            Location::Text {
                object,
                bytes,
                family,
            } if *object == id => Some((bytes.clone(), family.as_ref())),
            _ => None,
        })
        .collect();
    assert_eq!(locations, [(0..6, "A"), (6..7, "B"), (7..9, "A")]);
    let back = doc.undo(next.version())?;
    assert_eq!(back.content_id(), style.content_id());
    assert_eq!(
        doc.undo(back.version())?.content_id(),
        original.content_id()
    );
    Ok(())
}

#[test]
fn invalid_formats_and_protection_discard_the_entire_transaction() -> Result<(), ModelError> {
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("123".into()))?;
    let q = model.insert(Object::Drawing(Drawing {
        left_emu: 1,
        top_emu: 1,
        width_emu: 2,
        height_emu: 2,
        shape: Shape::TextBox("1".into()),
    }))?;
    let lock = model.duplicate(p)?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(lock))?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    for fail in 0..5 {
        let changed = doc.edit(original.version(), |tx| {
            tx.set_text_format(q, 0..1, face("A"))?;
            match fail {
                0 => tx.set_text_format(p, 0..4, face("B")),
                1 => tx.set_text_format(p, 1..1, face("B")),
                2 => tx.set_text_format(p, 0..1, face(" ")),
                3 => tx.set_paragraph_format(q, ParagraphFormat::default()),
                _ => tx.set_text_format(lock, 0..1, face("B")),
            }
        });
        assert!(matches!(
            changed,
            Err(ModelError::InvalidLocation | ModelError::Restricted { .. })
        ));
        assert_eq!(doc.snapshot()?.version(), original.version());
        assert!(doc.snapshot()?.model().text_formats(q)?.is_empty());
    }
    Ok(())
}
