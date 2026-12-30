use std::io::{Cursor, Write};
use std::num::NonZeroU32;

use eoc::model::{
    Alignment, CharacterStyle, Format, LineSpacing, Model, ModelError, NamedStyle, Object,
    ParagraphFormat, ParagraphProperties, Script, Snapshot, Style, StyleId, StyleKind,
};
use eoc::{
    FileError, FileFormat, Input,
    OdfVersion::{self, V1_2, V1_3, V1_4, V1_4Extended},
    Progress, SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const CONTENT: &str = "content.xml";
const STYLES: &str = "styles.xml";
const INDEX: &str = "META-INF/manifest.xml";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

fn sample(common: &str, automatic: &str, body: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(V1_3))?;
    let part =
        |name| std::str::from_utf8(session.part(id, name)?).map_err(|_| FileError::InvalidXml);
    let xml = part(CONTENT)?.replace("<office:body>", &format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{automatic}</office:automatic-styles><office:body>"#
    )).replace("<text:p/>", body);
    let sheet = format!(
        r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:f="{FO}" o:version="1.3"><o:styles>{common}</o:styles></o:document-styles>"#
    );
    let index = part(INDEX)?.replace("</manifest:manifest>",
        r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("mimetype", part("mimetype")?),
        (CONTENT, &xml),
        (INDEX, &index),
        (STYLES, &sheet),
    ] {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(data.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn key(model: &Model, id: Option<StyleId>) -> Result<Option<&str>> {
    id.map(|id| {
        model
            .named_style(id)?
            .map(|n| n.key.as_str())
            .ok_or(FileError::InvalidPackage)
    })
    .transpose()
}

fn compare(expected: &Snapshot, actual: &Snapshot) -> Result<()> {
    let left = expected.model();
    let right = actual.model();
    assert_eq!(left.style_ids().count(), right.style_ids().count());
    for a in left.style_ids() {
        let name = left.named_style(a)?.ok_or(FileError::InvalidPackage)?;
        let b = right
            .style_by_key(&name.key)
            .ok_or(FileError::InvalidPackage)?;
        assert_eq!(right.named_style(b)?, Some(name));
        assert_eq!(left.style(a)?.format, right.style(b)?.format);
        assert_eq!(
            key(left, left.style(a)?.parent)?,
            key(right, right.style(b)?.parent)?
        );
        assert_eq!(left.resolve_style(a)?, right.resolve_style(b)?);
    }
    assert_eq!(left.order().len(), right.order().len());
    for (&a, &b) in left.order().iter().zip(right.order()) {
        assert_eq!(left.object(a)?, right.object(b)?);
        assert_eq!(
            key(left, left.object_style(a)?)?,
            key(right, right.object_style(b)?)?
        );
        assert_eq!(left.text_formats(a)?, right.text_formats(b)?);
        assert_eq!(left.resolved_paragraph(a)?, right.resolved_paragraph(b)?);
        let old = &left.paragraph_properties(a)?.characters;
        let new = &right.paragraph_properties(b)?.characters;
        assert_eq!(old.len(), new.len());
        for (x, y) in old.iter().zip(new) {
            assert_eq!(x.bytes, y.bytes);
            assert_eq!(key(left, Some(x.style))?, key(right, Some(y.style))?);
        }
    }
    Ok(())
}

fn reopen(bytes: &[u8], profile: OdfVersion, expected: &Snapshot) -> Result<(String, String)> {
    let mut copy = Session::default();
    let id = copy.open_bytes(bytes)?;
    assert_eq!(copy.input(id)?, Input::Document(FileFormat::Odt(profile)));
    compare(expected, &copy.document(id)?.snapshot()?)?;
    let part =
        |name| String::from_utf8(copy.part(id, name)?.to_vec()).map_err(|_| FileError::InvalidXml);
    assert_eq!(part(INDEX)?.matches(r#"full-path="styles.xml""#).count(), 1);
    Ok((part(CONTENT)?, part(STYLES)?))
}

#[test]
fn named_and_direct_styles_compose_and_keep_their_ids_across_batches() -> Result<()> {
    for profile in [V1_2, V1_3, V1_4, V1_4Extended] {
        let mut session = Session::default();
        let id = session.create(FileFormat::Odt(profile))?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let first = blank.model().order()[0];
        let styled = doc.edit(blank.version(), |tx| {
            let mut parent = NamedStyle::new("EOC1", StyleKind::Paragraph);
            parent.name = "形式".into();
            parent.paragraph.alignment = Some(Alignment::End);
            parent.flow.start = Some(360);
            parent.flow.line = Some(LineSpacing::Auto(360));
            let base = tx.insert_named_style(
                parent,
                Style {
                    parent: None,
                    format: Format {
                        bold: Some(true),
                        ..Default::default()
                    },
                },
            )?;
            let mut child = NamedStyle::new("EOC2", StyleKind::Paragraph);
            child.flow.keep_next = Some(true);
            child.paragraph.heading_level = NonZeroU32::new(2);
            let paragraph = tx.insert_named_style(
                child,
                Style {
                    parent: Some(base),
                    format: Format {
                        italic: Some(true),
                        ..Default::default()
                    },
                },
            )?;
            let text = tx.insert_named_style(
                NamedStyle::new("EOC3", StyleKind::Character),
                Style {
                    parent: None,
                    format: Format {
                        font_family: Some("EOC".into()),
                        color_rgb: Some([1, 2, 3]),
                        ..Default::default()
                    },
                },
            )?;
            let emphasis = tx.insert_named_style(
                NamedStyle::new("EOC4", StyleKind::Character),
                Style {
                    parent: Some(text),
                    format: Format {
                        script: Some(Script::Superscript),
                        ..Default::default()
                    },
                },
            )?;
            tx.replace(first, Object::Paragraph("形式EOC".into()))?;
            tx.set_style(first, Some(paragraph))?;
            tx.set_paragraph_format(
                first,
                ParagraphFormat {
                    alignment: Some(Alignment::Center),
                    ..Default::default()
                },
            )?;
            tx.set_paragraph_properties(
                first,
                ParagraphProperties {
                    characters: vec![CharacterStyle {
                        bytes: "形式".len().."形式EOC".len(),
                        style: emphasis,
                    }],
                    ..Default::default()
                },
            )?;
            tx.set_text_format(
                first,
                "形式".len().."形式E".len(),
                Format {
                    bold: Some(false),
                    ..Default::default()
                },
            )?;
            let second = tx.insert(Object::Paragraph("形势".into()))?;
            tx.set_style(second, Some(base))?;
            tx.set_paragraph_properties(
                second,
                ParagraphProperties {
                    characters: vec![CharacterStyle {
                        bytes: 0.."形势".len(),
                        style: text,
                    }],
                    ..Default::default()
                },
            )
        })?;
        let bytes = session.encode(&styled, SaveTarget::NewFile)?;
        let (xml, sheet) = reopen(&bytes, profile, &styled)?;
        assert!(sheet.contains(r#"style:parent-style-name="EOC1""#));
        assert!(sheet.contains(r#"style:parent-style-name="EOC3""#));
        assert!(xml.contains(r#"style:parent-style-name="EOC2""#));
        let opened = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            session.load_progress(opened)?.body,
            Progress {
                loaded: 1,
                total: 2
            }
        );
        let partial = session.document(opened)?.snapshot()?;
        let ids = partial.model().style_ids().collect::<Vec<_>>();
        assert_eq!(ids.len(), 4);
        let batch = session
            .prepare_load(opened, 1)?
            .ok_or(FileError::Incomplete)?;
        session.publish_load(opened, batch)?;
        let doc = session.document(opened)?;
        let full = doc.snapshot()?;
        let model = full.model();
        compare(&styled, &full)?;
        assert_eq!(model.style_ids().collect::<Vec<_>>(), ids);
        let first = model.order()[0];
        let (paragraph, flow) = model.resolved_paragraph(first)?;
        assert_eq!(paragraph.alignment, Some(Alignment::Center));
        assert_eq!(paragraph.heading_level, NonZeroU32::new(2));
        assert_eq!((flow.start, flow.keep_next), (Some(360), Some(true)));
        let parent = model.style_by_key("EOC1").unwrap();
        let child = model.style_by_key("EOC2").unwrap();
        let mut cycle = model.style(parent)?.clone();
        cycle.parent = Some(child);
        let failed = doc.edit(full.version(), |tx| tx.update_style(parent, cycle));
        assert_eq!(failed.err(), Some(ModelError::StyleCycle(parent)));
        assert_eq!(doc.snapshot()?.version(), full.version());
        let mut updated = model.named_style(parent)?.unwrap().clone();
        updated.name = "形势".into();
        updated.flow.start = Some(720);
        let mut format = model.style(parent)?.clone();
        format.format.bold = Some(false);
        let changed = doc.edit(full.version(), |tx| {
            tx.update_named_style(parent, updated, format)
        })?;
        let output = session.encode(&changed, SaveTarget::NewFile)?;
        let (same, patched) = reopen(&output, profile, &changed)?;
        assert_eq!(same, xml);
        assert_ne!(patched, sheet);
        assert_eq!(changed.model().resolve_style(child)?.bold, Some(false));
        let original = doc.undo(changed.version())?;
        assert_eq!(
            reopen(
                &session.encode(&original, SaveTarget::NewFile)?,
                profile,
                &full
            )?,
            (xml, sheet)
        );
        let redo = doc.redo(original.version())?;
        reopen(
            &session.encode(&redo, SaveTarget::NewFile)?,
            profile,
            &changed,
        )?;
    }
    Ok(())
}

#[test]
fn common_and_automatic_names_can_overlap_without_creating_a_parent_cycle() -> Result<()> {
    let common = r##"<s:style s:name="EOC" s:family="paragraph"><s:paragraph-properties f:margin-left="1in"/><s:text-properties f:font-family="EOC" f:font-weight="bold"/></s:style><s:style s:name="EOC" s:family="text"><s:text-properties f:color="#1200AB" f:font-family="EOC"/></s:style>"##;
    let automatic = r##"<s:style s:name="EOC" s:family="paragraph" s:parent-style-name="EOC"><s:paragraph-properties f:margin-right="0.5in"/></s:style><s:style s:name="EOC" s:family="text" s:parent-style-name="EOC"><s:text-properties f:background-color="#FF0000"/></s:style>"##;
    let p = r#"<text:p text:style-name="EOC"><text:span text:style-name="EOC">&#49;2</text:span></text:p>"#;
    let bytes = sample(common, automatic, &format!("{p}<text:p>EOC</text:p>"))?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let model = base.model();
    let &[first, second] = model.order() else {
        return Err(FileError::InvalidPackage);
    };
    let paragraph = model.object_style(first)?.unwrap();
    let character = model.paragraph_properties(first)?.characters[0].style;
    assert_ne!(paragraph, character);
    assert_eq!(
        model.named_style(paragraph)?.unwrap().kind,
        StyleKind::Paragraph
    );
    assert_eq!(
        model.named_style(character)?.unwrap().kind,
        StyleKind::Character
    );
    let (_, flow) = model.resolved_paragraph(first)?;
    assert_eq!((flow.start, flow.end), (Some(1440), Some(720)));
    assert_eq!(
        model.resolve_style(character)?.color_rgb,
        Some([0x12, 0, 0xab])
    );
    assert_eq!(
        model.text_formats(first)?[0].format.highlight_rgb,
        Some([255, 0, 0])
    );
    let changed = doc.edit(base.version(), |tx| {
        tx.set_style(second, Some(paragraph))?;
        tx.set_paragraph_properties(
            second,
            ParagraphProperties {
                characters: vec![CharacterStyle {
                    bytes: 1..3,
                    style: character,
                }],
                ..Default::default()
            },
        )
    })?;
    let output = session.encode(&changed, SaveTarget::NewFile)?;
    let (xml, sheet) = reopen(&output, V1_3, &changed)?;
    assert!(xml.contains(p));
    assert!(xml.contains(automatic));
    assert_eq!(sheet.as_bytes(), session.part(id, STYLES)?);
    let mut cleared = model.paragraph_properties(first)?.clone();
    cleared.characters.clear();
    let detached = doc.edit(changed.version(), |tx| {
        tx.set_style(first, None)?;
        tx.set_paragraph_properties(first, cleared)
    })?;
    let (xml, original_sheet) = reopen(
        &session.encode(&detached, SaveTarget::NewFile)?,
        V1_3,
        &detached,
    )?;
    assert!(xml.contains("&#49;2"));
    assert!(xml.contains(automatic));
    assert_eq!(original_sheet, sheet);
    Ok(())
}

#[test]
fn a_character_reference_edit_leaves_unrelated_fields_and_sibling_xml_alone() -> Result<()> {
    let original = r#"<s:style s:family="text" s:name="EOC1"><s:text-properties f:font-weight="bold"/></s:style>"#;
    let sibling = r#"<s:style s:family="text" s:name="EOC2" s:parent-style-name="EOC1"><s:text-properties f:font-style="italic"/></s:style>"#;
    let common = format!("{sibling}<!--1-->{original}");
    let untouched = r#"<text:span text:style-name='EOC2'>&#51;</text:span>"#;
    let body = format!(
        r#"<text:p><text:span text:style-name="EOC1">&#49;2</text:span>{untouched}</text:p>"#
    );
    let source = sample(&common, "", &body)?;
    let mut session = Session::default();
    let id = session.open_bytes(&source)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let first = base.model().order()[0];
    let parent = base.model().style_by_key("EOC1").unwrap();
    let child = base.model().style_by_key("EOC2").unwrap();
    let mut style = base.model().style(parent)?.clone();
    style.format.highlight_rgb = Some([1, 2, 3]);
    let changed = doc.edit(base.version(), |tx| {
        tx.update_style(parent, style)?;
        tx.set_paragraph_properties(
            first,
            ParagraphProperties {
                characters: vec![
                    CharacterStyle {
                        bytes: 0..1,
                        style: parent,
                    },
                    CharacterStyle {
                        bytes: 1..3,
                        style: child,
                    },
                ],
                ..Default::default()
            },
        )
    })?;
    let (xml, sheet) = reopen(
        &session.encode(&changed, SaveTarget::NewFile)?,
        V1_3,
        &changed,
    )?;
    assert!(xml.contains(untouched));
    assert!(xml.contains("&#49;"));
    assert!(sheet.contains(&format!("{sibling}<!--1-->")));
    assert!(sheet.contains(r##"f:background-color="#010203""##));
    Ok(())
}

#[test]
fn even_unused_parent_cycles_are_rejected_before_a_document_is_published() -> Result<()> {
    let common = r#"<s:style s:family="paragraph" s:name="EOC1" s:parent-style-name="EOC2"/><s:style s:family="paragraph" s:name="EOC2" s:parent-style-name="EOC1"/>"#;
    let bytes = sample(common, "", "<text:p>1</text:p>")?;
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(V1_3))?;
    let previous = session.document(id)?.snapshot()?;
    assert_eq!(session.open_bytes(&bytes), Err(FileError::InvalidXml));
    assert_eq!(
        session.document(id)?.snapshot()?.version(),
        previous.version()
    );
    Ok(())
}
