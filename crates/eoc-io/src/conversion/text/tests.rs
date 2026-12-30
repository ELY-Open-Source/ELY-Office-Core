use eoc_model::{Capability, Style, Table};

use super::*;
use crate::{Conformance, Input, OdfVersion, Package};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];
const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";
const SPECIAL: &str = "  <&>\"'  \t\n\n]]>  ";
const SPACE: &str = "\n  \t \t\n";

fn paragraph(text: &str) -> Object {
    Object::Paragraph(text.into())
}

fn check(model: &Model, expected: &[&str]) -> Result<()> {
    assert_eq!(model.order().len(), expected.len());
    for (&id, &value) in model.order().iter().zip(expected) {
        assert_eq!(model.object(id)?, &paragraph(value));
        assert_eq!(model.capability(id)?, Capability::Editable);
    }
    Ok(())
}

#[test]
fn reordered_and_copied_paragraphs_reopen_editably_across_all_profiles() -> Result<()> {
    for source in FORMATS {
        let (blank, document) = Package::create(source)?;
        let filled = document.edit(document.snapshot()?.version(), |tx| {
            for text in [SPECIAL, OLD, SPACE, ""] {
                tx.insert(paragraph(text))?;
            }
            Ok(())
        })?;
        let (package, document) = Package::open(&blank.encode(&filled)?)?;
        let before = document.snapshot()?;
        check(before.model(), &["", SPECIAL, OLD, SPACE, ""])?;
        let original = before.model().order()[2];
        let edited = document.edit(before.version(), |tx| {
            tx.move_to(original, 1)?;
            let copy = tx.duplicate(original)?;
            tx.replace(copy, paragraph(NEW))?;
            tx.move_to(copy, 4)
        })?;
        for target in FORMATS.into_iter().filter(|&format| format != source) {
            let plan = package.plan_conversion(&edited, target)?;
            let (converted, reopened) = Package::open(&plan.encode()?)?;
            assert_eq!(converted.input(), Input::Document(target));
            assert!(!reopened.is_read_only());
            let snapshot = reopened.snapshot()?;
            check(snapshot.model(), &["", OLD, SPECIAL, SPACE, NEW, ""])?;
            let id = snapshot.model().order()[1];
            let changed = reopened.edit(snapshot.version(), |tx| tx.replace(id, paragraph(NEW)))?;
            let saved = Package::open(&converted.encode(&changed)?)?.1.snapshot()?;
            check(saved.model(), &["", NEW, SPECIAL, SPACE, NEW, ""])?;
        }
    }
    Ok(())
}

#[test]
fn empty_body_does_not_inherit_a_blank_paragraph() -> Result<()> {
    for format in FORMATS {
        let bytes = build(&Model::default(), format)?.encode()?;
        let (package, document) = Package::open(&bytes)?;
        assert_eq!(package.input(), Input::Document(format));
        check(document.snapshot()?.model(), &[])?;
    }
    Ok(())
}

#[test]
fn carriage_returns_are_preserved_or_explicitly_rejected() -> Result<()> {
    let mut model = Model::default();
    model.insert(paragraph("\r\n\r"))?;
    for format in FORMATS {
        if matches!(format, FileFormat::Odt(_)) {
            assert!(matches!(build(&model, format), Err(Error::Unrepresentable)));
        } else {
            let bytes = build(&model, format)?.encode()?;
            check(Package::open(&bytes)?.1.snapshot()?.model(), &["\r\n\r"])?;
        }
    }
    Ok(())
}

#[test]
fn unsupported_content_never_produces_a_partial_document() -> Result<()> {
    let mut mixed = Model::default();
    mixed.insert(paragraph(OLD))?;
    let mut grid = Table::new(1, 1)?;
    let cell_style = mixed.insert_style(Style::default())?;
    grid.set(
        0,
        0,
        eoc_model::Cell {
            style: Some(cell_style),
            ..Default::default()
        },
    )?;
    mixed.insert(Object::Table(grid))?;
    let mut styled = Model::default();
    let id = styled.insert(paragraph(NEW))?;
    let style = styled.insert_style(Style::default())?;
    styled.set_style(id, Some(style))?;
    let mut deck = Model::default();
    deck.begin_slide()?;
    let mut invalid = Model::default();
    invalid.insert(paragraph("\0"))?;
    for format in FORMATS {
        for model in [&mixed, &styled, &deck, &invalid] {
            assert!(matches!(build(model, format), Err(Error::Unrepresentable)));
        }
    }
    assert!(matches!(
        build(&Model::default(), FileFormat::Ods(OdfVersion::V1_4)),
        Err(Error::Unsupported)
    ));
    Ok(())
}
