use std::io::{Cursor, Write};
use std::ops::Range;

use eoc::model::{
    ContentControl, EditTarget, Format, ModelError, Object, ParagraphProperties, Snapshot,
    TextFormat,
};
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use eoc_io::{Error, Package, Result};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Conformance::Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Conformance::Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn fixture(class: Conformance, body: &str) -> Result<Vec<u8>> {
    let (w, r) = namespaces(class);
    let types = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
        <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
        <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
    </Types>"#;
    let rels = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
        <Relationship Id="a" Type="{r}/officeDocument" Target="word/document.xml"/>
    </Relationships>"#
    );
    let document = format!(r#"<document xmlns="{w}" xmlns:d="{w}"><body>{body}</body></document>"#);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, part) in [
        ("[Content_Types].xml", types),
        ("_rels/.rels", &rels),
        ("word/document.xml", &document),
    ] {
        zip.start_file(path, SimpleFileOptions::default())?;
        zip.write_all(part.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn xml(package: &Package) -> Result<&str> {
    str::from_utf8(package.part("word/document.xml")?).map_err(|_| Error::InvalidXml)
}

fn control(tag: &str, bytes: Range<usize>) -> ContentControl {
    ContentControl {
        tag: tag.into(),
        alias: None,
        bytes,
        lock_control: false,
        lock_content: false,
    }
}

fn check(snapshot: &Snapshot, text: &str, expected: &[ContentControl]) -> Result<()> {
    let model = snapshot.model();
    let id = model.order()[0];
    assert_eq!(model.object(id)?, &Object::Paragraph(text.into()));
    assert_eq!(model.paragraph_properties(id)?.controls, expected);
    Ok(())
}

fn create(
    class: Conformance,
    text: &str,
    controls: &[ContentControl],
    style: Option<TextFormat>,
) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let handle = session.create(FileFormat::Docx(class))?;
    let doc = session.document(handle)?;
    let base = doc.snapshot()?;
    let id = base.model().order()[0];
    let changed = doc.edit(base.version(), |tx| {
        if !text.is_empty() {
            tx.replace(id, Object::Paragraph(text.into()))?;
        }
        if let Some(s) = style {
            tx.set_text_format(id, s.bytes, s.format)?;
        }
        tx.set_paragraph_properties(
            id,
            ParagraphProperties {
                controls: controls.to_vec(),
                ..ParagraphProperties::default()
            },
        )
    })?;
    session.encode(&changed, SaveTarget::NewFile)
}

#[test]
fn sdk_wraps_utf8_across_styles_tabs_and_breaks_then_unwraps_only_the_selected_control()
-> Result<()> {
    let text = "A中 &B\tCD\nE";
    let mut a = control("x&\"<", 1..9);
    a.alias = Some("A\tB\nC".into());
    let b = control("y", 9..11);
    let style = TextFormat {
        bytes: 4..7,
        format: Format {
            bold: Some(true),
            color_rgb: Some([22, 44, 88]),
            ..Format::default()
        },
    };
    for class in CLASSES {
        let controls = [a.clone(), b.clone()];
        let input = create(class, text, &controls, Some(style.clone()))?;
        let (package, doc) = Package::open(&input)?;
        let base = doc.snapshot()?;
        check(&base, text, &controls)?;
        let id = base.model().order()[0];
        assert_eq!(base.model().text_formats(id)?, std::slice::from_ref(&style));
        let w = namespaces(class).0;
        let source = xml(&package)?;
        let tree = roxmltree::Document::parse(source).unwrap();
        let raw: Vec<_> = tree
            .descendants()
            .filter(|n| n.has_tag_name((w, "sdt")))
            .collect();
        assert_eq!(raw.len(), 2);
        assert!(raw[0].descendants().any(|n| n.has_tag_name((w, "tab"))));
        assert!(raw[1].descendants().any(|n| n.has_tag_name((w, "br"))));
        let ids: Vec<_> = tree
            .descendants()
            .filter(|n| n.has_tag_name((w, "id")))
            .map(|n| n.attribute((w, "val")).unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        let original_second = &source[raw[1].range()];
        let changed = doc.edit(base.version(), |tx| {
            let mut props = tx.model().paragraph_properties(id)?.clone();
            props.controls.remove(0);
            tx.set_paragraph_properties(id, props)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        assert!(xml(&copy)?.contains(original_second));
        let result = reopened.snapshot()?;
        check(&result, text, std::slice::from_ref(&b))?;
        assert_eq!(
            result.model().text_formats(result.model().order()[0])?,
            std::slice::from_ref(&style)
        );
        check(&doc.undo(changed.version())?, text, &controls)?;
    }
    Ok(())
}

#[test]
fn inline_text_and_metadata_writes_preserve_id_placeholder_and_run_properties() -> Result<()> {
    let marker = r#"<id d:val="42"/>"#;
    let placeholder = r#"<placeholder><docPart d:val="A"/></placeholder>"#;
    let end = r#"<sdtEndPr><rPr><i/></rPr></sdtEndPr>"#;
    let tail = r#"<r><t>&#x44;</t></r>"#;
    let body = format!(
        r#"<p><r><t>A</t></r><sdt><sdtPr><tag d:val='x'/>{marker}{placeholder}<richText/></sdtPr>{end}<sdtContent><r><rPr><i/></rPr><t>BC</t></r></sdtContent></sdt>{tail}</p>"#
    );
    for class in CLASSES {
        let (package, doc) = Package::open(&fixture(class, &body)?)?;
        let base = doc.snapshot()?;
        check(&base, "ABCD", &[control("x", 1..3)])?;
        let id = base.model().order()[0];
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(1..2, "中")])?;
            tx.set_text_format(
                id,
                4..5,
                Format {
                    bold: Some(true),
                    ..Format::default()
                },
            )?;
            let mut props = tx.model().paragraph_properties(id)?.clone();
            props.controls[0].tag = "A'&".into();
            props.controls[0].alias = Some("Z".into());
            props.controls[0].lock_control = true;
            tx.set_paragraph_properties(id, props)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let mut expected = control("A'&", 1..5);
        expected.alias = Some("Z".into());
        expected.lock_control = true;
        let result = reopened.snapshot()?;
        check(&result, "A中CD", &[expected])?;
        let formats = result.model().text_formats(result.model().order()[0])?;
        assert!(formats.iter().any(|s| s.bytes == (4..5)
            && s.format.bold == Some(true)
            && s.format.italic == Some(true)));
        let source = xml(&copy)?;
        for fragment in [marker, placeholder, end, tail] {
            assert!(source.contains(fragment));
        }
        let w = namespaces(class).0;
        let tree = roxmltree::Document::parse(source).unwrap();
        let pr = tree
            .descendants()
            .find(|n| n.has_tag_name((w, "sdtPr")))
            .unwrap();
        let keys: Vec<_> = pr
            .children()
            .filter(|n| n.is_element())
            .map(|n| n.tag_name().name())
            .collect();
        assert_eq!(
            keys,
            ["alias", "tag", "id", "lock", "placeholder", "richText"]
        );
    }
    Ok(())
}

#[test]
fn a_new_empty_control_accepts_text_after_reopening() -> Result<()> {
    for class in CLASSES {
        let (package, doc) = Package::open(&create(class, "", &[control("x", 0..0)], None)?)?;
        let base = doc.snapshot()?;
        check(&base, "", &[control("x", 0..0)])?;
        let id = base.model().order()[0];
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..0, "中")])
        })?;
        check(&changed, "中", &[control("x", 0..3)])?;
        let (_, reopened) = Package::open(&package.encode(&changed)?)?;
        check(&reopened.snapshot()?, "中", &[control("x", 0..3)])?;
    }
    Ok(())
}

#[test]
fn content_and_wrapper_locks_apply_to_their_own_ranges() -> Result<()> {
    let mut a = control("x", 1..2);
    a.lock_content = true;
    let mut b = control("y", 2..3);
    b.lock_control = true;
    let mut c = control("z", 3..4);
    c.lock_control = true;
    c.lock_content = true;
    for class in CLASSES {
        let original = [a.clone(), b.clone(), c.clone()];
        let input = create(class, "ABCDE", &original, None)?;
        let (package, doc) = Package::open(&input)?;
        let base = doc.snapshot()?;
        check(&base, "ABCDE", &original)?;
        let id = base.model().order()[0];
        for protected in [1..2, 3..4] {
            let result = doc.edit(base.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(protected, "Q")])
            });
            assert!(matches!(result, Err(ModelError::Restricted { .. })));
        }
        let remove = doc.edit(base.version(), |tx| {
            let mut props = tx.model().paragraph_properties(id)?.clone();
            props.controls.remove(1);
            tx.set_paragraph_properties(id, props)
        });
        assert!(matches!(remove, Err(ModelError::Restricted { .. })));
        let edited = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(2..3, "中"), (4..5, "Z")])?;
            tx.set_text_format(
                id,
                6..7,
                Format {
                    italic: Some(true),
                    ..Format::default()
                },
            )
        })?;
        let mut expected = original;
        expected[1].bytes = 2..5;
        expected[2].bytes = 5..6;
        check(&edited, "AB中DZ", &expected)?;
        let (_, reopened) = Package::open(&package.encode(&edited)?)?;
        let result = reopened.snapshot()?;
        check(&result, "AB中DZ", &expected)?;
        assert!(
            result
                .model()
                .text_formats(result.model().order()[0])?
                .iter()
                .any(|s| s.bytes == (6..7) && s.format.italic == Some(true))
        );
    }
    Ok(())
}

#[test]
fn splitting_an_existing_run_retains_entities_spaces_and_unmodeled_style() -> Result<()> {
    let style = r#"<rPr><b/><u d:val="single"/></rPr>"#;
    let body = format!(r#"<p><r>{style}<t> A&#x26; B </t></r></p>"#);
    for class in CLASSES {
        let (package, doc) = Package::open(&fixture(class, &body)?)?;
        let base = doc.snapshot()?;
        check(&base, "A& B", &[])?;
        let id = base.model().order()[0];
        let selected = [control("a", 1..3), control("b", 3..3)];
        let edited = doc.edit(base.version(), |tx| {
            let mut props = tx.model().paragraph_properties(id)?.clone();
            props.controls = selected.to_vec();
            tx.set_paragraph_properties(id, props)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let source = xml(&copy)?;
        assert_eq!(source.matches(style).count(), 3);
        assert!(source.contains("&#x26; "));
        check(&reopened.snapshot()?, "A& B", &selected)?;
    }
    Ok(())
}

#[test]
fn bound_controls_are_kept_opaque_and_cannot_be_rewritten_through_their_display_text() -> Result<()>
{
    let binding =
        r#"<dataBinding d:xpath="/a" d:storeItemID="{10000000-0000-0000-0000-000000000000}"/>"#;
    let inline = format!(
        r#"<sdt><sdtPr><tag d:val="x"/>{binding}<text/></sdtPr><sdtContent><r><t>B</t></r></sdtContent></sdt>"#
    );
    let block = format!(
        r#"<sdt><sdtPr>{binding}</sdtPr><sdtContent><p><r><t>D</t></r></p></sdtContent></sdt>"#
    );
    let body = format!(r#"<p><r><t>A</t></r>{inline}<r><t>C</t></r></p>{block}"#);
    for class in CLASSES {
        let (package, doc) = Package::open(&fixture(class, &body)?)?;
        let base = doc.snapshot()?;
        check(&base, "ABC", &[])?;
        let a = base.model().order()[0];
        let b = base.model().order()[1];
        assert!(matches!(
            doc.edit(base.version(), |tx| tx
                .replace_utf8(EditTarget::Object(b), &[(0..1, "Q")])),
            Err(ModelError::Restricted { .. })
        ));
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(a), &[(2..3, "Z")])
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let source = xml(&copy)?;
        assert!(source.contains(&inline));
        assert!(source.contains(&block));
        check(&reopened.snapshot()?, "ABZ", &[])?;
        assert!(matches!(
            doc.edit(changed.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(a), &[(1..2, "Q")])
            }),
            Err(ModelError::Restricted { .. })
        ));
    }
    Ok(())
}

#[test]
fn ambiguous_metadata_and_wrapping_across_bookmarks_are_rejected() -> Result<()> {
    let duplicate = r#"<p><sdt><sdtPr><tag d:val="a"/><tag d:val="b"/></sdtPr><sdtContent><r><t>A</t></r></sdtContent></sdt></p>"#;
    let marked = r#"<p><r><t>A</t></r><bookmarkStart d:id="1" d:name="x"/><r><t>B</t></r><bookmarkEnd d:id="1"/></p>"#;
    for class in CLASSES {
        assert!(matches!(
            Package::open(&fixture(class, duplicate)?),
            Err(Error::InvalidPackage)
        ));
        let (package, doc) = Package::open(&fixture(class, marked)?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let edit = doc.edit(base.version(), |tx| {
            tx.set_paragraph_properties(
                id,
                ParagraphProperties {
                    controls: vec![control("a", 0..2)],
                    ..base.model().paragraph_properties(id)?.clone()
                },
            )
        })?;
        assert_eq!(package.encode(&edit), Err(Error::Unrepresentable));
    }
    Ok(())
}

#[test]
fn locked_breaks_are_imported_before_control_locks_apply() -> Result<()> {
    use eoc_model::Break;
    let body = r#"<p><sdt><sdtPr><tag d:val="x"/><lock d:val="contentLocked"/></sdtPr><sdtContent><r><t>A</t><br d:type="page"/><t>B</t><br d:type="column"/></r></sdtContent></sdt></p><p><r><t>1</t></r></p>"#;
    for class in CLASSES {
        let (package, doc) = Package::open(&fixture(class, body)?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let second = base.model().order()[1];
        let mut locked = control("x", 0..4);
        locked.lock_content = true;
        let expected = [locked];
        check(&base, "A\nB\n", &expected)?;
        let properties = base.model().paragraph_properties(id)?;
        assert_eq!(properties.breaks, [(1, Break::Page), (3, Break::Column)]);
        for (position, kind) in [(1, Break::Column), (3, Break::Page)] {
            let mut changed = properties.clone();
            changed.breaks.retain(|entry| entry.0 != position);
            changed.breaks.push((position, kind));
            changed.breaks.sort_by_key(|entry| entry.0);
            assert!(
                doc.edit(base.version(), |tx| tx
                    .set_paragraph_properties(id, changed))
                    .is_err()
            );
            assert_eq!(doc.snapshot()?.version(), base.version());
        }
        let changed = doc.edit(base.version(), |tx| {
            tx.replace(second, Object::Paragraph("2".into()))
        })?;
        let (_, again) = Package::open(&package.encode(&changed)?)?;
        let copy = again.snapshot()?;
        check(&copy, "A\nB\n", &expected)?;
        assert_eq!(
            copy.model().paragraph_properties(copy.model().order()[0])?,
            properties
        );
    }
    Ok(())
}

#[test]
fn a_bookmark_around_a_locked_control_is_imported_before_its_lock_applies() -> Result<()> {
    use eoc_model::ReferenceKind;
    let source = include_bytes!("../../../tests/fixtures/entries/locked.docx");
    let mark = r#"<p><r><t>1</t></r><bookmarkStart d:id="2" d:name="Approved"/><sdt><sdtPr><tag d:val="x"/><lock d:val="contentLocked"/></sdtPr><sdtContent><r><t>1250</t></r></sdtContent></sdt><bookmarkEnd d:id="2"/></p><p><r><t>1</t></r></p>"#;
    for (bytes, locked, free, start) in [
        (source.to_vec(), 1, 0, 0),
        (fixture(Conformance::Strict, mark)?, 0, 1, 1),
        (fixture(Conformance::Transitional, mark)?, 0, 1, 1),
    ] {
        let (package, doc) = Package::open(&bytes)?;
        let base = doc.snapshot()?;
        let [locked, free] = [locked, free].map(|i| base.model().order()[i]);
        let properties = base.model().paragraph_properties(locked)?.clone();
        assert!(properties.controls[0].lock_content);
        let [reference] = properties.references.as_slice() else {
            panic!("{:?}", properties.references);
        };
        assert_eq!(reference.kind, ReferenceKind::Bookmark("Approved".into()));
        assert_eq!(reference.bytes, start..start + 4);

        let mut moved = properties.clone();
        moved.references.clear();
        for result in [
            doc.edit(base.version(), |tx| {
                tx.set_paragraph_properties(locked, moved)
            }),
            doc.edit(base.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(locked), &[(start..start + 1, "2")])
            }),
        ] {
            assert!(matches!(result.err(), Some(ModelError::Restricted { .. })));
        }
        let edited = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(free), &[(0..1, "3")])
        })?;
        let (_, again) = Package::open(&package.encode(&edited)?)?;
        let copy = again.snapshot()?;
        let position = base.model().order().iter().position(|&id| id == locked);
        let id = copy.model().order()[position.unwrap()];
        assert_eq!(copy.model().paragraph_properties(id)?, &properties);
    }
    Ok(())
}
