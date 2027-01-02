use std::io::{Cursor, Read, Write};
use std::num::NonZeroU32;

use eoc::model::{
    Alignment, CharacterStyle, Format, LineSpacing, Model, ModelError, NamedStyle, Object,
    ParagraphProperties, Script, Snapshot, Style, StyleId, StyleKind, TextFormat,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    FileError, FileFormat, Input, Progress, SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const MAIN: &str = "word/document.xml";
const TYPES: &str = "[Content_Types].xml";
const LINKS: &str = "word/_rels/document.xml.rels";
const SHEET: &str = "x/1.xml";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml";
const PARENT: &str = r#"<w:style w:type="paragraph" w:styleId="P1" w:default="1" x:k='1'><w:name w:val="1" x:k='2'/><w:uiPriority w:val="3"/><w:qFormat/><w:rPr><w:b w:val="1" x:k='4'/><w:lang w:val="en-US"/></w:rPr></w:style>"#;
const CHILD: &str = r#"<w:style w:type="paragraph" w:styleId="P2"><w:name w:val="2"/><w:basedOn w:val="P1"/><w:rPr><w:i/></w:rPr></w:style>"#;
const CHARACTER: &str = r#"<w:style w:type="character" w:styleId="T1"><w:name w:val="3"/><w:rPr><w:color w:val="123456"/></w:rPr></w:style>"#;
const OTHER: &str =
    r#"<w:style w:type="table" w:styleId="T2" x:k="5"><w:name w:val="4"/></w:style>"#;
const FIRST: &str = r#"<w:p><w:pPr><w:pStyle w:val="P2"/></w:pPr><w:r><w:rPr><w:rStyle w:val="T1"/><w:b/><w:highlight w:val="yellow"/></w:rPr><w:t>1234</w:t></w:r></w:p>"#;
const LAST: &str = r#"<w:p><w:r><w:rPr><w:rStyle w:val="T1"/></w:rPr><w:t>&#53;</w:t></w:r></w:p>"#;

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn fixture(class: Conformance, definitions: &str, body: &str) -> Result<Vec<u8>> {
    let (w, rel) = namespaces(class);
    let mut session = Session::default();
    let id = session.create(FileFormat::Docx(class))?;
    let text =
        |part| std::str::from_utf8(session.part(id, part)?).map_err(|_| FileError::InvalidXml);
    let sheet = format!(r#"<w:styles xmlns:w="{w}" xmlns:x="urn:x">{definitions}</w:styles>"#);
    let document = text(MAIN)?.replace("<w:p/>", body);
    let types = text(TYPES)?.replace(
        "</Types>",
        &format!(r#"<Override PartName="/{SHEET}" ContentType="{TYPE}"/></Types>"#),
    );
    let links = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{rel}/styles" Target="/{SHEET}"/></Relationships>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |name: &str, data: &[u8]| -> Result<()> {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(data)?;
        Ok(())
    };
    for part in session.parts(id)? {
        match part.name {
            MAIN => add(MAIN, document.as_bytes())?,
            TYPES => add(TYPES, types.as_bytes())?,
            LINKS | "word/styles.xml" => {}
            name => add(name, session.part(id, name)?)?,
        }
    }
    add(SHEET, sheet.as_bytes())?;
    add(LINKS, links.as_bytes())?;
    Ok(zip.finish()?.into_inner())
}

fn sample(class: Conformance) -> Result<Vec<u8>> {
    fixture(
        class,
        &format!("{CHILD}<!--1-->{PARENT}{CHARACTER}{OTHER}"),
        &format!("{FIRST}{LAST}"),
    )
}

fn part(bytes: &[u8], name: &str) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut value = String::new();
    archive.by_name(name)?.read_to_string(&mut value)?;
    Ok(value)
}

fn style_part(bytes: &[u8], class: Conformance) -> Result<String> {
    let (w, rel) = namespaces(class);
    let links = part(bytes, LINKS)?;
    let tree = roxmltree::Document::parse(&links).map_err(|_| FileError::InvalidXml)?;
    let link = format!("{rel}/styles");
    let mut matching = tree
        .descendants()
        .filter(|n| n.attribute("Type") == Some(link.as_str()));
    let relationship = matching.next().ok_or(FileError::InvalidPackage)?;
    assert!(matching.next().is_none());
    assert_ne!(relationship.attribute("TargetMode"), Some("External"));
    let target = relationship
        .attribute("Target")
        .ok_or(FileError::InvalidPackage)?;
    let path = if target.starts_with('/') {
        target.to_owned()
    } else {
        format!("/word/{target}")
    };
    let types = part(bytes, TYPES)?;
    let tree = roxmltree::Document::parse(&types).map_err(|_| FileError::InvalidXml)?;
    assert_eq!(
        tree.descendants()
            .filter(|n| {
                n.attribute("PartName") == Some(path.as_str())
                    && n.attribute("ContentType") == Some(TYPE)
            })
            .count(),
        1
    );
    let xml = part(bytes, &path[1..])?;
    let tree = roxmltree::Document::parse(&xml).map_err(|_| FileError::InvalidXml)?;
    assert!(tree.root_element().has_tag_name((w, "styles")));
    Ok(xml)
}

fn key(model: &Model, id: Option<StyleId>) -> Result<Option<&str>> {
    id.map(|id| {
        model
            .named_style(id)?
            .map(|m| m.key.as_str())
            .ok_or(FileError::InvalidPackage)
    })
    .transpose()
}

fn reopen(bytes: &[u8], class: Conformance, expected: &Snapshot) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(FileFormat::Docx(class)));
    let opened = session.document(id)?.snapshot()?;
    let left = expected.model();
    let right = opened.model();
    assert_eq!(left.style_ids().count(), right.style_ids().count());
    for a in left.style_ids() {
        let name = left.named_style(a)?.unwrap();
        let b = right.style_by_key(&name.key).unwrap();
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
        assert_eq!(left.resolved_paragraph(a)?, right.resolved_paragraph(b)?);
        assert_eq!(left.text_formats(a)?, right.text_formats(b)?);
        let x = &left.paragraph_properties(a)?.characters;
        let y = &right.paragraph_properties(b)?.characters;
        assert_eq!(x.len(), y.len());
        for (old, new) in x.iter().zip(y) {
            assert_eq!(old.bytes, new.bytes);
            assert_eq!(key(left, Some(old.style))?, key(right, Some(new.style))?);
        }
    }
    Ok(())
}

#[test]
fn new_paragraph_and_character_styles_inherit_without_flattening_and_conflicts_roll_back()
-> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(FileFormat::Docx(class))?;
        let doc = session.document(id)?;
        let blank = doc.snapshot()?;
        let p = blank.model().order()[0];
        let changed = doc.edit(blank.version(), |tx| {
            let mut parent = NamedStyle::new("P1", StyleKind::Paragraph);
            parent.name = "1".into();
            parent.paragraph.alignment = Some(Alignment::Center);
            parent.flow.before = Some(120);
            parent.flow.line = Some(LineSpacing::Auto(360));
            let base = tx.insert_named_style(
                parent,
                Style {
                    parent: None,
                    format: Format {
                        bold: Some(true),
                        font_size_hundredths_pt: NonZeroU32::new(1250),
                        ..Default::default()
                    },
                },
            )?;
            let mut child = NamedStyle::new("P2", StyleKind::Paragraph);
            child.flow.keep_next = Some(true);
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
            let first = tx.insert_named_style(
                NamedStyle::new("T1", StyleKind::Character),
                Style {
                    parent: None,
                    format: Format {
                        color_rgb: Some([1, 2, 3]),
                        ..Default::default()
                    },
                },
            )?;
            let second = tx.insert_named_style(
                NamedStyle::new("T2", StyleKind::Character),
                Style {
                    parent: Some(first),
                    format: Format {
                        script: Some(Script::Subscript),
                        ..Default::default()
                    },
                },
            )?;
            tx.replace(p, Object::Paragraph("1234".into()))?;
            tx.set_style(p, Some(paragraph))?;
            tx.set_paragraph_properties(
                p,
                ParagraphProperties {
                    characters: vec![CharacterStyle {
                        bytes: 1..3,
                        style: second,
                    }],
                    ..Default::default()
                },
            )?;
            tx.set_text_format(
                p,
                2..3,
                Format {
                    highlight_rgb: Some([0xff, 0xff, 0]),
                    ..Default::default()
                },
            )
        })?;
        let model = changed.model();
        let parent = model.style_by_key("P1").unwrap();
        let child = model.style_by_key("P2").unwrap();
        let text = model.style_by_key("T2").unwrap();
        let (paragraph, flow) = model.resolved_paragraph(p)?;
        assert_eq!(paragraph.alignment, Some(Alignment::Center));
        assert_eq!((flow.before, flow.keep_next), (Some(120), Some(true)));
        assert_eq!(model.resolve_style(child)?.bold, Some(true));
        assert_eq!(model.resolve_style(child)?.italic, Some(true));
        assert_eq!(model.resolve_style(text)?.color_rgb, Some([1, 2, 3]));
        assert_eq!(model.resolve_style(text)?.script, Some(Script::Subscript));
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        let sheet = style_part(&bytes, class)?;
        let tree = roxmltree::Document::parse(&sheet).map_err(|_| FileError::InvalidXml)?;
        let w = namespaces(class).0;
        for (key, base) in [("P2", "P1"), ("T2", "T1")] {
            let style = tree
                .descendants()
                .find(|n| n.attribute((w, "styleId")) == Some(key))
                .unwrap();
            assert!(
                style.children().any(
                    |n| n.has_tag_name((w, "basedOn")) && n.attribute((w, "val")) == Some(base)
                )
            );
            assert!(
                !style
                    .descendants()
                    .any(|n| n.has_tag_name((w, "b")) || n.has_tag_name((w, "color")))
            );
        }
        reopen(&bytes, class, &changed)?;
        let duplicate = doc.edit(changed.version(), |tx| {
            tx.update_style(parent, Style::default())?;
            tx.insert_named_style(
                NamedStyle::new("P2", StyleKind::Paragraph),
                Style::default(),
            )
            .map(drop)
        });
        assert_eq!(duplicate.err(), Some(ModelError::StyleConflict(child)));
        for (base, error) in [
            (text, ModelError::InvalidLocation),
            (child, ModelError::StyleCycle(parent)),
        ] {
            let failed = doc.edit(changed.version(), |tx| {
                tx.replace(p, Object::Paragraph("9".into()))?;
                tx.update_style(
                    parent,
                    Style {
                        parent: Some(base),
                        ..Default::default()
                    },
                )
            });
            assert_eq!(failed.err(), Some(error));
        }
        let intact = doc.snapshot()?;
        assert_eq!(intact.version(), changed.version());
        assert_eq!(intact.model().object(p)?, &Object::Paragraph("1234".into()));
        assert_eq!(intact.model().style(parent)?, model.style(parent)?);
        let undone = doc.undo(intact.version())?;
        assert!(!undone.model().has_styles());
        assert_eq!(
            part(&session.encode(&undone, SaveTarget::NewFile)?, MAIN)?.as_bytes(),
            session.part(id, MAIN)?
        );
        let redo = doc.redo(undone.version())?;
        reopen(
            &session.encode(&redo, SaveTarget::NewFile)?,
            class,
            &changed,
        )?;
    }
    Ok(())
}

#[test]
fn batches_reuse_source_style_ids_and_direct_clear_keeps_character_style() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = sample(class)?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            session.load_progress(id)?.body,
            Progress {
                loaded: 1,
                total: 2
            }
        );
        let first = session.document(id)?.snapshot()?;
        let p = first.model().order()[0];
        let paragraph = first.model().style_by_key("P2").unwrap();
        let parent = first.model().style_by_key("P1").unwrap();
        let text = first.model().style_by_key("T1").unwrap();
        assert_eq!(first.model().style_ids().count(), 3);
        assert_eq!(first.model().object_style(p)?, Some(paragraph));
        assert_eq!(first.model().style(paragraph)?.parent, Some(parent));
        assert_eq!(
            first.model().paragraph_properties(p)?.characters,
            [CharacterStyle {
                bytes: 0..4,
                style: text
            }]
        );
        let bold = Format {
            bold: Some(true),
            highlight_rgb: Some([255, 255, 0]),
            ..Default::default()
        };
        assert_eq!(
            first.model().text_formats(p)?,
            &[TextFormat {
                bytes: 0..4,
                format: bold.clone()
            }]
        );
        let batch = session.prepare_load(id, 1)?.ok_or(FileError::Incomplete)?;
        session.publish_load(id, batch)?;
        let doc = session.document(id)?;
        let full = doc.snapshot()?;
        let &[a, b] = full.model().order() else {
            return Err(FileError::InvalidPackage);
        };
        assert_eq!(a, p);
        assert_eq!(full.model().style_ids().count(), 3);
        assert_eq!(full.model().object_style(a)?, Some(paragraph));
        assert_eq!(full.model().object_style(b)?, Some(parent));
        assert_eq!(
            full.model().paragraph_properties(b)?.characters,
            [CharacterStyle {
                bytes: 0..1,
                style: text
            }]
        );
        assert!(full.model().text_formats(b)?.is_empty());
        let cleared = doc.edit(full.version(), |tx| {
            tx.set_text_format(p, 1..3, Format::default())
        })?;
        assert_eq!(
            cleared.model().text_formats(p)?,
            &[
                TextFormat {
                    bytes: 0..1,
                    format: bold.clone()
                },
                TextFormat {
                    bytes: 3..4,
                    format: bold
                },
            ]
        );
        let output = session.encode(&cleared, SaveTarget::NewFile)?;
        assert_eq!(part(&output, SHEET)?, part(&bytes, SHEET)?);
        assert!(part(&output, MAIN)?.contains(LAST));
        let source = part(&output, MAIN)?;
        let tree = roxmltree::Document::parse(&source).map_err(|_| FileError::InvalidXml)?;
        let w = namespaces(class).0;
        let run = tree
            .descendants()
            .find(|n| n.has_tag_name((w, "t")) && n.text() == Some("23"))
            .unwrap()
            .parent_element()
            .unwrap();
        assert!(
            run.descendants()
                .any(|n| n.has_tag_name((w, "rStyle")) && n.attribute((w, "val")) == Some("T1"))
        );
        assert!(
            !run.descendants()
                .any(|n| n.has_tag_name((w, "b")) || n.has_tag_name((w, "highlight")))
        );
        reopen(&output, class, &cleared)?;
        let detached = doc.edit(cleared.version(), |tx| {
            tx.set_paragraph_properties(p, ParagraphProperties::default())
        })?;
        let output = session.encode(&detached, SaveTarget::NewFile)?;
        assert_eq!(part(&output, MAIN)?.matches("rStyle").count(), 1);
        reopen(&output, class, &detached)?;
        let restored = doc.undo(detached.version())?;
        reopen(
            &session.encode(&restored, SaveTarget::NewFile)?,
            class,
            &cleared,
        )?;
    }
    Ok(())
}

#[test]
fn editing_a_source_style_preserves_unknown_attributes_siblings_and_package_relationships()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = sample(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let parent = before.model().style_by_key("P1").unwrap();
        let child = before.model().style_by_key("P2").unwrap();
        let mut name = before.model().named_style(parent)?.unwrap().clone();
        name.name = "6".into();
        let mut style = before.model().style(parent)?.clone();
        style.format.bold = Some(false);
        let changed = doc.edit(before.version(), |tx| {
            tx.update_named_style(parent, name, style)
        })?;
        assert_eq!(changed.model().resolve_style(child)?.bold, Some(false));
        assert_eq!(before.model().resolve_style(child)?.bold, Some(true));
        let result = session.encode(&changed, SaveTarget::NewFile)?;
        for name in [MAIN, LINKS, TYPES] {
            assert_eq!(part(&result, name)?, part(&bytes, name)?);
        }
        let xml = style_part(&result, class)?;
        assert_eq!(xml, part(&result, SHEET)?);
        for exact in [
            CHILD,
            "<!--1-->",
            CHARACTER,
            OTHER,
            "x:k='1'",
            "x:k='2'",
            "x:k='4'",
            r#"<w:uiPriority w:val="3"/><w:qFormat/>"#,
            r#"<w:lang w:val="en-US"/>"#,
        ] {
            assert!(xml.contains(exact));
        }
        reopen(&result, class, &changed)?;
        let undo = doc.undo(changed.version())?;
        assert!(!doc.is_modified()?);
        assert_eq!(
            part(&session.encode(&undo, SaveTarget::NewFile)?, SHEET)?,
            part(&bytes, SHEET)?
        );
        let redo = doc.redo(undo.version())?;
        assert_eq!(
            style_part(&session.encode(&redo, SaveTarget::NewFile)?, class)?,
            xml
        );

        let invalid = doc.edit(redo.version(), |tx| {
            tx.update_style(parent, Style::default())
        })?;
        assert_eq!(
            session.encode(&invalid, SaveTarget::NewFile),
            Err(FileError::Unrepresentable)
        );
        let recovered = doc.undo(invalid.version())?;
        reopen(
            &session.encode(&recovered, SaveTarget::NewFile)?,
            class,
            &changed,
        )?;
    }
    Ok(())
}

#[test]
fn cycles_duplicate_keys_and_cross_family_parents_are_invalid_packages() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.create(FileFormat::Docx(class))?;
        let original = session.document(id)?.snapshot()?;
        let cycle = PARENT.replace("<w:uiPriority", r#"<w:basedOn w:val="P2"/><w:uiPriority"#);
        for definitions in [
            format!("{CHILD}{cycle}"),
            CHILD.replace(r#"w:val="P1""#, r#"w:val="P2""#),
            format!("{PARENT}{PARENT}"),
            format!(
                "{CHARACTER}{}",
                CHILD.replace(r#"w:val="P1""#, r#"w:val="T1""#)
            ),
        ] {
            let bytes = fixture(class, &definitions, "<w:p/>")?;
            assert_eq!(session.open_bytes(&bytes), Err(FileError::InvalidPackage));
            assert_eq!(
                session.open_first_bytes(&bytes, 1),
                Err(FileError::InvalidPackage)
            );
            assert_eq!(
                session.document(id)?.snapshot()?.version(),
                original.version()
            );
        }
    }
    Ok(())
}

#[test]
fn explicit_script_faces_override_styles_and_cleared_fonts_resume_inheritance() -> Result<()> {
    use eoc::model::EditTarget;
    let definitions = r#"<w:style w:type="paragraph" w:styleId="P1" w:default="1"><w:rPr><w:rFonts w:ascii="P" w:hAnsi="P" w:eastAsia="P" w:cs="P"/></w:rPr></w:style>
        <w:style w:type="character" w:styleId="T1"><w:rPr><w:rFonts w:ascii="T" w:hAnsi="T" w:eastAsia="T" w:cs="T"/></w:rPr></w:style>"#;
    let body = r#"<w:p><w:r><w:t>1</w:t></w:r>
        <w:r><w:rPr><w:rStyle w:val="T1"/><w:rFonts w:eastAsia="A"/></w:rPr><w:t>2初</w:t></w:r>
        <w:r><w:rPr><w:rStyle w:val="T1"/><w:rFonts w:ascii="D" w:hAnsi="D" w:eastAsia="D" w:cs="D"/></w:rPr><w:t>3</w:t></w:r>
        <w:r><w:rPr><w:rFonts w:eastAsia="F"/></w:rPr><w:t>4初</w:t></w:r></w:p>"#;
    fn faces(s: &Snapshot) -> Result<Vec<String>> {
        let model = s.model();
        let p = model.order()[0];
        Ok(model
            .layout_formats(EditTarget::Object(p))?
            .into_iter()
            .map(|run| run.format.font_family.unwrap())
            .collect())
    }
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&fixture(class, definitions, body)?)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let p = base.model().order()[0];
        assert_eq!(faces(&base)?, ["P", "T", "A", "D", "P", "F"]);
        let changed = doc.edit(base.version(), |tx| {
            for (key, name) in [("P1", "P3"), ("T1", "T3")] {
                let style = tx.model().style_by_key(key).unwrap();
                let mut value = tx.model().style(style)?.clone();
                value.format.font_family = Some(name.into());
                tx.update_style(style, value)?;
            }
            tx.set_text_format(p, 5..6, Format::default())
        })?;
        assert_eq!(faces(&changed)?, ["P3", "T3", "A", "T3", "P3", "F"]);
        let explicit = doc.edit(changed.version(), |tx| {
            tx.set_text_format(
                p,
                2..5,
                Format {
                    font_family: Some("X".into()),
                    ..Format::default()
                },
            )
        })?;
        assert_eq!(faces(&explicit)?, ["P3", "T3", "X", "T3", "P3", "F"]);
        assert_eq!(faces(&doc.undo(explicit.version())?)?, faces(&changed)?);
        for snapshot in [&changed, &explicit] {
            let bytes = session.encode(snapshot, SaveTarget::NewFile)?;
            let other = session.open_bytes(&bytes)?;
            let copy = session.document(other)?.snapshot()?;
            assert_eq!(faces(&copy)?, faces(snapshot)?);
        }
    }
    Ok(())
}
