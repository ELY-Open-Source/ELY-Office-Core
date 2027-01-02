use std::io::{Cursor, Write};
use std::sync::Arc;

use eoc::doc::{list_labels, paste_paragraphs};
use eoc::model::{
    Alignment, Break, CharacterStyle, DiagnosticKind, Format, ListLevel, ListSuffix, Marker, Model,
    ModelError, NamedStyle, NumberFormat, Numbering, Object, ParagraphFlow, ParagraphProperties,
    Script, Snapshot, Style, StyleId, StyleKind, TextFormat, Theme, ThemeColor, ThemeFont,
    Transaction,
};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError, FileFormat,
    FileFormat::{Docx, Odt},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;

const DOCX: [FileFormat; 2] = [Docx(Strict), Docx(Transitional)];
const ODT: [FileFormat; 4] = [Odt(V1_2), Odt(V1_3), Odt(V1_4), Odt(V1_4Extended)];
const INK: [u8; 3] = [17, 34, 51];
const LOCAL: [u8; 3] = [68, 85, 102];

fn key(model: &Model, name: &str) -> StyleId {
    model.style_by_key(name).unwrap()
}

fn names(
    tx: &mut Transaction<'_>,
    source: bool,
    themed: bool,
) -> std::result::Result<(StyleId, StyleId, StyleId), ModelError> {
    let color = if source { INK } else { LOCAL };
    if themed {
        tx.set_theme(Theme {
            major: "F1".into(),
            minor: if source { "F2" } else { "F3" }.into(),
            colors: [(ThemeColor::Accent1, color)].into(),
        })?;
    }
    let mut root = NamedStyle::new("P0", StyleKind::Paragraph);
    root.theme_font = themed.then_some(ThemeFont::Major);
    root.paragraph.alignment = Some(if source {
        Alignment::Center
    } else {
        Alignment::End
    });
    root.flow.before = Some(if source { 120 } else { 240 });
    let parent = tx.insert_named_style(
        root,
        Style {
            parent: None,
            format: Format {
                bold: Some(source),
                font_family: (!themed).then(|| "F1".into()),
                ..Format::default()
            },
        },
    )?;
    let paragraph = tx.insert_named_style(
        NamedStyle::new("P1", StyleKind::Paragraph),
        Style {
            parent: Some(parent),
            format: Format {
                italic: Some(true),
                ..Format::default()
            },
        },
    )?;
    let mut base = NamedStyle::new("R0", StyleKind::Character);
    base.theme_color = themed.then_some(ThemeColor::Accent1);
    let text = tx.insert_named_style(
        base,
        Style {
            parent: None,
            format: Format {
                color_rgb: (!themed).then_some(color),
                ..Format::default()
            },
        },
    )?;
    let character = tx.insert_named_style(
        NamedStyle::new("R1", StyleKind::Character),
        Style {
            parent: Some(text),
            format: Format {
                script: Some(Script::Superscript),
                ..Format::default()
            },
        },
    )?;
    let shared =
        tx.insert_named_style(NamedStyle::new("S", StyleKind::Paragraph), Style::default())?;
    if source {
        tx.insert_named_style(
            NamedStyle::new("X0", StyleKind::Paragraph),
            Style::default(),
        )?;
    }
    Ok((paragraph, character, shared))
}

fn list(instance: &str, level: u8, restart: Option<u32>) -> Numbering {
    Numbering {
        instance: instance.into(),
        levels: Arc::from([
            ListLevel {
                tab: None,
                alignment: None,
                format: Default::default(),
                marker: Marker::Number(NumberFormat::Decimal),
                pattern: "%1.".into(),
                start: 1,
                restart_after: None,
                suffix: ListSuffix::Tab,
                indent: Some(720),
                first_line: Some(-360),
            },
            ListLevel {
                tab: None,
                alignment: None,
                format: Default::default(),
                marker: Marker::Number(NumberFormat::LowerLetter),
                pattern: "%1.%2)".into(),
                start: 1,
                restart_after: None,
                suffix: ListSuffix::Space,
                indent: Some(1440),
                first_line: Some(-360),
            },
        ]),
        level,
        restart,
    }
}

fn direct() -> Format {
    Format {
        highlight_rgb: Some([255, 255, 0]),
        ..Format::default()
    }
}

fn fixture(format: FileFormat, source: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let first = blank.model().order()[0];
    let edited = doc.edit(blank.version(), |tx| {
        let (paragraph, character, shared) = names(tx, source, matches!(format, Docx(_)))?;
        let texts: &[&str] = if source {
            &["中12", "3", "4", "5"]
        } else {
            &["8", "0", "9"]
        };
        for (index, &text) in texts.iter().enumerate() {
            let value = Object::Paragraph(text.into());
            let p = if index == 0 {
                tx.replace(first, value)?;
                first
            } else {
                tx.insert(value)?
            };
            let style = if text == "5" || text == "0" {
                shared
            } else {
                paragraph
            };
            tx.set_style(p, Some(style))?;
            let mut props = ParagraphProperties::default();
            if text != "0" {
                let level = u8::from(text == "3");
                props.flow.numbering = Some(list("N", level, (text == "4").then_some(7)));
            }
            if index == 0 {
                let end = if source { "中1".len() } else { 1 };
                props.characters.push(CharacterStyle {
                    bytes: 0..end,
                    style: character,
                });
            }
            tx.set_paragraph_properties(p, props)?;
        }
        if source {
            tx.set_text_format(first, 3..4, direct())?;
        }
        Ok(())
    })?;
    session.encode(&edited, SaveTarget::NewFile)
}

fn labels(model: &Model) -> Result<Vec<String>> {
    Ok(list_labels(model)?
        .into_iter()
        .map(|label| label.text)
        .collect())
}

fn check_styles(model: &Model, linked_font: bool) -> Result<()> {
    assert_eq!(model.style_ids().count(), 9);
    assert!(model.style_by_key("X0").is_none());
    for (parent, child) in [
        ("P0", "P1"),
        ("P0_2", "P1_2"),
        ("R0", "R1"),
        ("R0_2", "R1_2"),
    ] {
        let id = key(model, child);
        assert_eq!(model.style(id)?.parent, Some(key(model, parent)));
        assert_eq!(model.named_style(id)?.unwrap().name, child);
    }
    let here = model.resolve_style(key(model, "P1"))?;
    let incoming = model.resolve_style(key(model, "P1_2"))?;
    assert_eq!(here.bold, Some(false));
    assert_eq!((incoming.bold, incoming.italic), (Some(true), Some(true)));
    assert_eq!(incoming.font_family.as_deref(), Some("F1"));
    let parent = model.named_style(key(model, "P0_2"))?.unwrap();
    assert_eq!(parent.theme_font, linked_font.then_some(ThemeFont::Major));
    assert_eq!(
        model.resolve_style(key(model, "R1"))?.color_rgb,
        Some(LOCAL)
    );
    let emphasis = model.resolve_style(key(model, "R1_2"))?;
    assert_eq!(emphasis.color_rgb, Some(INK));
    assert_eq!(emphasis.script, Some(Script::Superscript));
    assert_eq!(
        model.named_style(key(model, "R0_2"))?.unwrap().theme_color,
        None
    );
    Ok(())
}

fn check(model: &Model, linked_font: bool) -> Result<()> {
    check_styles(model, linked_font)?;
    let texts = ["8", "中12", "3", "4", "5", "0", "9"];
    let keys = ["P1", "P1_2", "P1_2", "P1_2", "S", "S", "P1"];
    assert_eq!(model.order().len(), texts.len());
    assert_eq!(labels(model)?, ["1.", "1.", "1.a)", "7.", "8.", "2."]);
    for (i, &id) in model.order().iter().enumerate() {
        assert_eq!(model.object(id)?, &Object::Paragraph(texts[i].into()));
        assert_eq!(model.object_style(id)?, Some(key(model, keys[i])));
        let props = model.paragraph_properties(id)?;
        let expected = match i {
            0 | 6 => Some(list("N", 0, None)),
            1..=4 => Some(list("N_2", u8::from(i == 2), (i == 3).then_some(7))),
            _ => None,
        };
        assert_eq!(props.flow.numbering, expected);
        match i {
            0 => assert_eq!(
                props.characters,
                [CharacterStyle {
                    bytes: 0..1,
                    style: key(model, "R1")
                }]
            ),
            1 => assert_eq!(
                props.characters,
                [CharacterStyle {
                    bytes: 0..4,
                    style: key(model, "R1_2")
                }]
            ),
            _ => assert!(props.characters.is_empty()),
        }
        if i == 1 {
            assert_eq!(
                model.text_formats(id)?,
                [TextFormat {
                    bytes: 3..4,
                    format: direct()
                }]
            );
        } else {
            assert!(model.text_formats(id)?.is_empty());
        }
    }
    let (local, local_flow) = model.resolved_paragraph(model.order()[0])?;
    let (incoming, incoming_flow) = model.resolved_paragraph(model.order()[1])?;
    assert_eq!(
        (local.alignment, local_flow.before),
        (Some(Alignment::End), Some(240))
    );
    assert_eq!(
        (incoming.alignment, incoming_flow.before),
        (Some(Alignment::Center), Some(120))
    );
    Ok(())
}

fn reopen(bytes: &[u8], format: FileFormat, linked_font: bool, expected: &Snapshot) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_first_bytes(bytes, 2)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let first = session.document(id)?.snapshot()?;
    let early = first.model().order();
    assert_eq!(early.len(), 2);
    let imported = key(first.model(), "P1_2");
    assert_eq!(first.model().object_style(early[1])?, Some(imported));
    while let Some(batch) = session.prepare_load(id, 2)? {
        session.publish_load(id, batch)?;
    }
    let complete = session.document(id)?.snapshot()?;
    assert_eq!(&complete.model().order()[..2], early);
    assert_eq!(key(complete.model(), "P1_2"), imported);
    assert_eq!(complete.model().theme(), expected.model().theme());
    check(complete.model(), linked_font)
}

fn transfer(from: FileFormat, into: FileFormat) -> Result<()> {
    let mut session = Session::default();
    let source = session.open_bytes(&fixture(from, true)?)?;
    let destination = session.open_bytes(&fixture(into, false)?)?;
    let original = session.document(source)?.snapshot()?;
    let selected = original.model().order();
    assert_eq!(labels(original.model())?, ["1.", "1.a)", "7.", "8."]);
    let doc = session.document(destination)?;
    let base = doc.snapshot()?;
    assert_eq!(labels(base.model())?, ["1.", "2."]);
    assert_eq!(base.model().style_ids().count(), 5);
    let shared = key(base.model(), "S");
    let linked = matches!((from, into), (Docx(_), Docx(_)));
    let pasted = paste_paragraphs(doc, base.version(), 1, &original, selected)?;
    let model = pasted.model();
    assert_eq!(model.theme(), base.model().theme());
    assert_eq!(key(model, "S"), shared);
    assert_eq!(model.order()[0], base.model().order()[0]);
    assert_eq!(&model.order()[5..], &base.model().order()[1..]);
    assert!(
        model.order()[1..5]
            .iter()
            .all(|key| !selected.contains(key))
    );
    check(model, linked)?;
    let output = session.encode(&pasted, SaveTarget::NewFile)?;
    reopen(&output, into, linked, &pasted)?;
    let undone = doc.undo(pasted.version())?;
    assert_eq!(undone.content_id(), base.content_id());
    assert_eq!(undone.model().order(), base.model().order());
    assert_eq!(labels(undone.model())?, ["1.", "2."]);
    assert_eq!(undone.model().style_ids().count(), 5);
    let mut restored = Session::default();
    let id = restored.open_bytes(&session.encode(&undone, SaveTarget::NewFile)?)?;
    assert_eq!(session.parts(destination)?.len(), restored.parts(id)?.len());
    for part in session.parts(destination)? {
        assert_eq!(
            session.part(destination, part.name)?,
            restored.part(id, part.name)?
        );
    }
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), pasted.content_id());
    check(redone.model(), linked)?;
    reopen(
        &session.encode(&redone, SaveTarget::NewFile)?,
        into,
        linked,
        &pasted,
    )?;
    assert_eq!(
        session.document(source)?.snapshot()?.version(),
        original.version()
    );
    assert_eq!(labels(original.model())?, ["1.", "1.a)", "7.", "8."]);
    assert!(original.model().style_by_key("P0_2").is_none());
    Ok(())
}

#[test]
fn docx_paste_preserves_compatible_theme_slots_between_conformance_classes() -> Result<()> {
    for from in DOCX {
        for into in DOCX {
            transfer(from, into)?;
        }
    }
    Ok(())
}

#[test]
fn odt_paste_preserves_style_chains_and_interrupted_lists_across_profiles() -> Result<()> {
    for profile in ODT {
        transfer(profile, profile)?;
    }
    transfer(Odt(V1_2), Odt(V1_4Extended))?;
    transfer(Odt(V1_4), Odt(V1_3))
}

#[test]
fn docx_and_odt_exchange_materializes_only_unavailable_theme_values() -> Result<()> {
    for (i, odt) in ODT.into_iter().enumerate() {
        let word = DOCX[i % 2];
        transfer(word, odt)?;
        transfer(odt, word)?;
    }
    Ok(())
}

const EXTENSION: &str = r#"<x:z xmlns:x="urn:x" x:n='1'/>"#;

fn opaque(format: FileFormat) -> Result<(&'static str, Vec<u8>)> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let (part, blank, content) = match format {
        Docx(_) => (
            "word/document.xml",
            "<w:p/>",
            format!(
                "<w:p><w:r><w:t>1</w:t></w:r></w:p><w:p><w:r><w:t>2</w:t>{EXTENSION}</w:r></w:p>"
            ),
        ),
        Odt(_) => (
            "content.xml",
            "<text:p/>",
            format!("<text:p>1</text:p><text:p><text:span>2{EXTENSION}</text:span></text:p>"),
        ),
        _ => return Err(FileError::Unsupported),
    };
    let xml = std::str::from_utf8(session.part(id, part)?)
        .map_err(|_| FileError::InvalidXml)?
        .replace(blank, &content);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut entries = session.parts(id)?.collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.name != "mimetype");
    for entry in entries {
        zip.start_file(entry.name, options)?;
        zip.write_all(if entry.name == part {
            xml.as_bytes()
        } else {
            session.part(id, entry.name)?
        })?;
    }
    Ok((part, zip.finish()?.into_inner()))
}

#[test]
fn unknown_inline_content_blocks_the_selection_and_other_pastes_leave_its_xml_intact() -> Result<()>
{
    for format in DOCX.into_iter().chain(ODT) {
        let (part, bytes) = opaque(format)?;
        let mut session = Session::default();
        let source = session.open_bytes(&bytes)?;
        let destination = session.open_bytes(&bytes)?;
        let from = session.document(source)?.snapshot()?;
        let &[plain, unknown] = from.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        let doc = session.document(destination)?;
        let base = doc.snapshot()?;
        assert!(matches!(
            paste_paragraphs(doc, base.version(), 2, &from, &[plain, unknown]),
            Err(ModelError::Restricted { object: Some(id), reason: DiagnosticKind::UnsupportedObject, .. })
                if id == unknown
        ));
        assert_eq!(doc.snapshot()?.version(), base.version());
        assert!(!doc.can_undo(base.version())?);
        let accepted = paste_paragraphs(doc, base.version(), 2, &from, &[plain])?;
        let saved = session.encode(&accepted, SaveTarget::NewFile)?;
        let mut reopened = Session::default();
        let copy = reopened.open_bytes(&saved)?;
        let xml =
            std::str::from_utf8(reopened.part(copy, part)?).map_err(|_| FileError::InvalidXml)?;
        assert_eq!(xml.matches(EXTENSION).count(), 1);
        let after = reopened.document(copy)?.snapshot()?;
        let model = after.model();
        assert_eq!(model.order().len(), 3);
        assert_eq!(
            model.object(model.order()[2])?,
            &Object::Paragraph("1".into())
        );
        assert!(model.diagnostics().any(|d| {
            d.kind == DiagnosticKind::UnsupportedObject
                && d.location.object() == Some(model.order()[1])
        }));
        let restored = doc.undo(accepted.version())?;
        assert_eq!(restored.content_id(), base.content_id());
        assert_eq!(
            session.part(destination, part)?,
            session.part(source, part)?
        );
    }
    Ok(())
}

fn incompatible_break(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let first = base.model().order()[0];
    let edited = doc.edit(base.version(), |tx| {
        let style =
            tx.insert_named_style(NamedStyle::new("B", StyleKind::Paragraph), Style::default())?;
        tx.set_style(first, Some(style))?;
        tx.replace(first, Object::Paragraph("1\n2".into()))?;
        let props = if matches!(format, Docx(_)) {
            ParagraphProperties {
                breaks: vec![(1, Break::Page)],
                ..ParagraphProperties::default()
            }
        } else {
            ParagraphProperties {
                flow: ParagraphFlow {
                    column_break_before: Some(true),
                    ..ParagraphFlow::default()
                },
                ..ParagraphProperties::default()
            }
        };
        tx.set_paragraph_properties(first, props)
    })?;
    session.encode(&edited, SaveTarget::NewFile)
}

#[test]
fn a_cross_format_break_that_cannot_be_encoded_is_undoable_without_losing_it() -> Result<()> {
    for (source, destination) in [(Docx(Strict), Odt(V1_4)), (Odt(V1_3), Docx(Transitional))] {
        let mut session = Session::default();
        let owner = session.open_bytes(&incompatible_break(source)?)?;
        let target = session.open_bytes(&fixture(destination, false)?)?;
        let from = session.document(owner)?.snapshot()?;
        let original = from.model().order()[0];
        let expected = from.model().paragraph_properties(original)?;
        if matches!(source, Docx(_)) {
            assert_eq!(expected.breaks, [(1, Break::Page)]);
        } else {
            assert_eq!(expected.flow.column_break_before, Some(true));
        }
        let doc = session.document(target)?;
        let blank = doc.snapshot()?;
        let pasted = paste_paragraphs(doc, blank.version(), 1, &from, &[original])?;
        let copy = pasted.model().order()[1];
        assert_eq!(pasted.model().paragraph_properties(copy)?, expected);
        assert!(pasted.model().style_by_key("B").is_some());
        assert_eq!(
            session.encode(&pasted, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
        assert_eq!(doc.snapshot()?.version(), pasted.version());
        assert_eq!(from.model().paragraph_properties(original)?, expected);
        let restored = doc.undo(pasted.version())?;
        assert_eq!(restored.content_id(), blank.content_id());
        assert!(restored.model().style_by_key("B").is_none());
        let bytes = session.encode(&restored, SaveTarget::NewFile)?;
        let mut copy_session = Session::default();
        let id = copy_session.open_bytes(&bytes)?;
        let unchanged = copy_session.document(id)?.snapshot()?;
        assert!(unchanged.model().style_by_key("B").is_none());
        assert_eq!(labels(unchanged.model())?, ["1.", "2."]);
    }
    Ok(())
}

#[test]
fn pasting_again_into_a_reopened_document_reuses_styles_but_starts_a_fresh_list() -> Result<()> {
    for (from, into) in [(Docx(Strict), Odt(V1_4)), (Odt(V1_3), Docx(Transitional))] {
        let mut session = Session::default();
        let source = session.open_bytes(&fixture(from, true)?)?;
        let target = session.open_bytes(&fixture(into, false)?)?;
        let selection = session.document(source)?.snapshot()?;
        let ids = selection.model().order();
        let destination = session.document(target)?;
        let current = destination.snapshot()?;
        let pasted = paste_paragraphs(destination, current.version(), 1, &selection, ids)?;
        let mut next = Session::default();
        let reopened = next.open_bytes(&session.encode(&pasted, SaveTarget::NewFile)?)?;
        let doc = next.document(reopened)?;
        let first = doc.snapshot()?;
        let paragraph = key(first.model(), "P1_2");
        let character = key(first.model(), "R1_2");
        let at = first.model().order().len();
        let again = paste_paragraphs(doc, first.version(), at, &selection, &ids[..2])?;
        let model = again.model();
        assert_eq!(model.style_ids().count(), first.model().style_ids().count());
        assert_eq!(model.object_style(model.order()[at])?, Some(paragraph));
        assert_eq!(
            model.paragraph_properties(model.order()[at])?.characters[0].style,
            character
        );
        let bytes = next.encode(&again, SaveTarget::NewFile)?;
        let mut reader = Session::default();
        let file = reader.open_bytes(&bytes)?;
        let final_copy = reader.document(file)?.snapshot()?;
        for state in [&again, &final_copy] {
            let model = state.model();
            check_styles(model, false)?;
            assert_eq!(
                labels(model)?,
                ["1.", "1.", "1.a)", "7.", "8.", "2.", "1.", "1.a)"]
            );
            for (i, &p) in model.order()[at..].iter().enumerate() {
                assert_eq!(model.object_style(p)?, Some(key(model, "P1_2")));
                assert_eq!(
                    model.paragraph_properties(p)?.flow.numbering,
                    Some(list("N_3", i as u8, None))
                );
            }
        }
    }
    Ok(())
}
