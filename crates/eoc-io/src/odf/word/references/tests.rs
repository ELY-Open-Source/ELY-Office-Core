mod numbers;

use eoc_model::{Capability, EditTarget, Object, ParagraphProperties};

use super::*;
use crate::{FileFormat, OdfVersion, Package};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn field(instruction: &str) -> ReferenceKind {
    ReferenceKind::Field(BodyField {
        instruction: instruction.to_owned(),
        dirty: false,
        locked: false,
    })
}

fn reference(bytes: std::ops::Range<usize>, kind: ReferenceKind) -> TextReference {
    TextReference { bytes, kind }
}

fn parts(version: OdfVersion, xml: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Doc, version)?;
    let source = parts.text(CONTENT)?.replace("<text:p/>", xml);
    parts.set(CONTENT, source)?;
    Ok(parts)
}

#[test]
fn four_profiles_add_native_references_and_preserve_the_original_after_undo() -> Result<()> {
    let value = "形式123456";
    let refs = vec![
        reference(0..6, ReferenceKind::Bookmark("EOC".into())),
        reference(0..6, ReferenceKind::Hyperlink("#EOC".into())),
        reference(6..6, ReferenceKind::IndexEntry("形式".into())),
        reference(
            6..6,
            ReferenceKind::Footnote(Note {
                citation: Some("1".into()),
                body: "形式\n1\t2".into(),
                format: Default::default(),
            }),
        ),
        reference(6..7, field("SEQ EOC")),
        reference(7..8, field("REF EOC")),
        reference(8..9, field("PAGEREF EOC")),
        reference(9..10, field("PAGE")),
        reference(10..11, field("NUMPAGES")),
        reference(
            11..12,
            ReferenceKind::Hyperlink("https://example.invalid/1?a=1&b=2".into()),
        ),
        reference(
            12..12,
            ReferenceKind::Endnote(Note {
                citation: None,
                body: "形势".into(),
                format: Default::default(),
            }),
        ),
    ];
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odt(version))?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let changed = doc.edit(original.version(), |tx| {
            tx.replace(id, Object::Paragraph(value.into()))?;
            tx.set_paragraph_properties(
                id,
                ParagraphProperties {
                    references: refs.clone(),
                    ..Default::default()
                },
            )
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let after = reopened.snapshot()?;
        let saved = after.model().order()[0];
        assert_eq!(paragraph(after.model(), saved)?, value);
        assert_eq!(after.model().paragraph_properties(saved)?.references, refs);
        let tree = parse(copy.parts.text(CONTENT)?)?;
        for (tag, count) in [
            ("bookmark-start", 1),
            ("bookmark-end", 1),
            ("a", 2),
            ("alphabetical-index-mark", 1),
            ("note", 2),
            ("sequence-decl", 1),
            ("sequence", 1),
            ("bookmark-ref", 2),
            ("page-number", 1),
            ("page-count", 1),
        ] {
            assert_eq!(
                tree.descendants()
                    .filter(|n| n.has_tag_name((TEXT, tag)))
                    .count(),
                count
            );
        }
        let seq = tree
            .descendants()
            .find(|n| n.has_tag_name((TEXT, "sequence")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(seq.attribute((TEXT, "formula")), Some("of:=EOC+1"));
        assert!(!seq.has_attribute((TEXT, "ref-name")));
        assert_eq!(copy.part(odf::INDEX)?, package.part(odf::INDEX)?);
        let undo = doc.undo(changed.version())?;
        let (restored, _) = Package::open(&package.encode(&undo)?)?;
        assert_eq!(restored.part(CONTENT)?, package.part(CONTENT)?);
        let redo = doc.redo(undo.version())?;
        let (_, saved) = Package::open(&package.encode(&redo)?)?;
        let again = saved.snapshot()?;
        assert_eq!(
            again
                .model()
                .paragraph_properties(again.model().order()[0])?
                .references,
            refs
        );
    }
    Ok(())
}

#[test]
fn an_imported_caption_and_its_reference_keep_their_native_identity_across_batches() -> Result<()> {
    let body = format!(
        r#"<text:sequence-decls><text:sequence-decl text:name="EOC" text:display-outline-level="0"/></text:sequence-decls><text:p>形式<text:sequence xmlns:f="urn:oasis:names:tc:opendocument:xmlns:of:1.2" xmlns:s="{STYLE}" text:ref-name="A" text:name="EOC" text:formula="f:=EOC + 1" s:num-format="1">1</text:sequence></text:p><text:p><text:span>&#x32;</text:span><text:sequence-ref text:reference-format="value" text:ref-name="A">1</text:sequence-ref><text:sequence-ref text:ref-name="A">3</text:sequence-ref></text:p>"#
    );
    for version in VERSIONS {
        let input = parts(version, &body)?;
        let (mut pkg, doc) = Package::open_first_bytes(&input.encode()?, 1)?;
        let first = doc.snapshot()?;
        let seq = first.model().order()[0];
        let expected = vec![
            reference(6..7, ReferenceKind::Bookmark("A".into())),
            reference(6..7, field("SEQ EOC")),
        ];
        assert_eq!(
            first.model().paragraph_properties(seq)?.references,
            expected
        );
        let batch = pkg.prepare_load(1)?.ok_or(Error::Incomplete)?;
        pkg.publish_load(&doc, batch)?;
        let full = doc.snapshot()?;
        let link = full.model().order()[1];
        assert_eq!(
            full.model().paragraph_properties(link)?.references,
            vec![
                reference(1..2, field("REF A")),
                reference(2..3, field("PAGEREF A"))
            ]
        );
        let changed = doc.edit(full.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(seq), &[(6..7, "12")])?;
            tx.replace_utf8(EditTarget::Object(link), &[(1..2, "12")])
        })?;
        let (copy, reopened) = Package::open(&pkg.encode(&changed)?)?;
        let after = reopened.snapshot()?;
        for (&before, &id) in changed.model().order().iter().zip(after.model().order()) {
            assert_eq!(
                paragraph(after.model(), id)?,
                paragraph(changed.model(), before)?
            );
            assert_eq!(
                after.model().paragraph_properties(id)?.references,
                changed.model().paragraph_properties(before)?.references
            );
        }
        assert_eq!(
            copy.parts.text(CONTENT)?,
            input
                .text(CONTENT)?
                .replace(">1</text:sequence", ">12</text:sequence")
        );
        assert_eq!(
            after
                .model()
                .paragraph_properties(after.model().order()[0])?
                .references
                .len(),
            2
        );
    }
    Ok(())
}

#[test]
fn modifying_a_note_and_a_link_preserves_styling_identifiers_and_other_paragraphs() -> Result<()> {
    let original = format!(
        r#"<text:p>1<text:span><text:a xmlns:x="{XLINK}" x:type="simple" x:href="https://example.invalid/1" x:actuate="onRequest">&#x32;</text:a></text:span><text:note text:id="A" text:note-class="footnote"><text:note-citation>1</text:note-citation><text:note-body><text:p><text:span>形式</text:span></text:p></text:note-body></text:note>3</text:p><text:p><text:bookmark text:name="B"/>0</text:p>"#
    );
    let input = parts(OdfVersion::V1_4Extended, &original)?;
    let (pkg, doc) = Package::open(&input.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    assert_eq!(paragraph(start.model(), id)?, "123");
    let mut props = start.model().paragraph_properties(id)?.clone();
    assert_eq!(
        props.references[1],
        reference(
            2..2,
            ReferenceKind::Footnote(Note {
                citation: Some("1".into()),
                body: "形式".into(),
                format: Default::default(),
            })
        )
    );
    props.references[0].kind = ReferenceKind::Hyperlink("https://example.invalid/2".into());
    props.references[1].kind = ReferenceKind::Footnote(Note {
        citation: Some("1".into()),
        body: "形势".into(),
        format: Default::default(),
    });
    let edited = doc.edit(start.version(), |tx| {
        tx.set_paragraph_properties(id, props.clone())
    })?;
    let (copy, reopened) = Package::open(&pkg.encode(&edited)?)?;
    let after = reopened.snapshot()?;
    assert_eq!(
        copy.parts.text(CONTENT)?,
        input
            .text(CONTENT)?
            .replace("/1\"", "/2\"")
            .replace("形式", "形势")
    );
    assert_eq!(
        after
            .model()
            .paragraph_properties(after.model().order()[0])?
            .references,
        props.references
    );
    let longer = doc.edit(edited.version(), |tx| {
        tx.replace(id, Object::Paragraph("0123".into()))
    })?;
    let (longer_copy, reopened) = Package::open(&pkg.encode(&longer)?)?;
    let saved = reopened.snapshot()?;
    assert_eq!(
        saved
            .model()
            .paragraph_properties(saved.model().order()[0])?
            .references,
        longer.model().paragraph_properties(id)?.references
    );
    assert!(longer_copy.parts.text(CONTENT)?.contains(r#"text:id="A""#));
    Ok(())
}

#[test]
fn remove_an_anchor_only_together_with_the_dependent_link_and_field() -> Result<()> {
    let xml = format!(
        r##"<text:p><text:bookmark text:name="A"/>1</text:p><text:p><text:a xmlns:x="{XLINK}" x:type="simple" x:href="#A">2</text:a><text:bookmark-ref text:ref-name="A" text:reference-format="text">1</text:bookmark-ref></text:p>"##
    );
    let input = parts(OdfVersion::V1_3, &xml)?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let start = doc.snapshot()?;
    let ids = start.model().order();
    let changed = doc.edit(start.version(), |tx| {
        tx.set_paragraph_properties(ids[0], Default::default())
    })?;
    assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
    assert_eq!(input.bytes(CONTENT)?, package.part(CONTENT)?);
    let removed = doc.edit(changed.version(), |tx| {
        tx.set_paragraph_properties(ids[1], Default::default())
    })?;
    let (copy, reopened) = Package::open(&package.encode(&removed)?)?;
    let after = reopened.snapshot()?;
    assert!(
        copy.parts
            .text(CONTENT)?
            .contains("<text:p>1</text:p><text:p>21</text:p>")
    );
    for &id in after.model().order() {
        assert!(
            after
                .model()
                .paragraph_properties(id)?
                .references
                .is_empty()
        );
    }
    Ok(())
}

#[test]
fn unsupported_reference_sources_are_preserved_and_new_unsupported_fields_refuse_output()
-> Result<()> {
    let xml = r#"<text:p><text:page-number text:select-page="next">2</text:page-number></text:p><text:p><text:sequence text:name="EOC" text:formula="=EOC*2">4</text:sequence></text:p><text:p><text:alphabetical-index-mark text:key1="1" text:string-value="2"/>3</text:p><text:p>5</text:p>"#;
    let input = parts(OdfVersion::V1_2, xml)?;
    let (pkg, doc) = Package::open(&input.encode()?)?;
    let start = doc.snapshot()?;
    for &id in &start.model().order()[..3] {
        assert_eq!(start.model().capability(id)?, Capability::Preserve);
    }
    let last = start.model().order()[3];
    let edited = doc.edit(start.version(), |tx| {
        tx.replace(last, Object::Paragraph("6".into()))
    })?;
    let (copy, _) = Package::open(&pkg.encode(&edited)?)?;
    assert_eq!(
        copy.parts.text(CONTENT)?,
        input.text(CONTENT)?.replace(">5<", ">6<")
    );
    for (instruction, locked, dirty) in [
        ("TOC", false, false),
        ("INDEX", false, false),
        ("SECTIONPAGES", false, false),
        (r"SEQ EOC \s 1", false, false),
        ("PAGE", true, false),
        ("PAGE", false, true),
    ] {
        let mut props = ParagraphProperties::default();
        props.references.push(reference(
            0..1,
            ReferenceKind::Field(BodyField {
                instruction: instruction.into(),
                locked,
                dirty,
            }),
        ));
        let changed = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.set_paragraph_properties(last, props)
        })?;
        assert_eq!(pkg.encode(&changed), Err(Error::Unrepresentable));
        doc.undo(changed.version())?;
    }
    assert_eq!(pkg.part(CONTENT)?, input.bytes(CONTENT)?);
    Ok(())
}

#[test]
fn reuse_a_native_reference_mark_and_one_declaration_for_reset_and_current_fields() -> Result<()> {
    let source = r#"<text:p><text:reference-mark-start text:name="A"/>形式<text:reference-mark-end text:name="A"/></text:p><text:p>77形式</text:p>"#;
    let input = parts(OdfVersion::V1_4, source)?;
    let (package, doc) = Package::open(&input.encode()?)?;
    let original = doc.snapshot()?;
    let ids = original.model().order();
    assert_eq!(
        original.model().paragraph_properties(ids[0])?.references,
        vec![reference(0..6, ReferenceKind::Bookmark("A".into()))]
    );
    let fields = vec![
        reference(0..1, field(r"SEQ EOC \r 7")),
        reference(1..2, field(r"SEQ EOC \c")),
        reference(2..8, field("REF A")),
    ];
    let changed = doc.edit(original.version(), |tx| {
        tx.set_paragraph_properties(
            ids[1],
            ParagraphProperties {
                references: fields.clone(),
                ..Default::default()
            },
        )
    })?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    let xml = parse(copy.parts.text(CONTENT)?)?;
    assert_eq!(
        xml.descendants()
            .filter(|n| n.has_tag_name((TEXT, "sequence-decl")))
            .count(),
        1
    );
    assert_eq!(
        xml.descendants()
            .filter(|n| n.has_tag_name((TEXT, "reference-ref")))
            .count(),
        1
    );
    assert!(
        xml.descendants()
            .any(|n| n.attribute((TEXT, "formula")) == Some("of:=7"))
    );
    assert!(
        xml.descendants()
            .any(|n| n.attribute((TEXT, "formula")) == Some("of:=EOC"))
    );
    let snapshot = reopened.snapshot()?;
    assert_eq!(
        snapshot
            .model()
            .paragraph_properties(snapshot.model().order()[1])?
            .references,
        fields
    );
    Ok(())
}

#[test]
fn text_typed_beside_a_mark_stays_out_of_it_in_every_profile() -> Result<()> {
    let link = format!(
        r##"<text:a xmlns:x="{XLINK}" x:type="simple" x:href="#K"><text:span>B</text:span></text:a>"##
    );
    let page = r#"<text:page-number text:select-page="current">1</text:page-number>"#;
    let (open, close) = (
        r#"<text:bookmark-start text:name="K"/>"#,
        r#"<text:bookmark-end text:name="K"/>"#,
    );
    let wrapped = "<text:span>x</text:span>";
    for version in VERSIONS {
        for (left, typed, right, at) in [
            (format!("A{link}"), "x", String::new(), 2),
            (format!("A{link}"), "x", "C".into(), 2),
            (String::new(), "x", format!("{link}C"), 0),
            (format!("A{page}"), "x", "C".into(), 2),
            (format!("A{open}"), "x", format!("B{close}C"), 1),
            (format!("A{open}B{close}"), "x", "C".into(), 2),
            (
                format!("<text:span>A{open}B</text:span>{close}"),
                wrapped,
                "C".into(),
                2,
            ),
            (format!("A{open}{link}{close}"), "x", "C".into(), 2),
        ] {
            let body = format!("<text:p>{left}{right}</text:p>");
            let input = parts(version, &body)?;
            let (package, doc) = Package::open(&input.encode()?)?;
            let base = doc.snapshot()?;
            let id = base.model().order()[0];
            let edited = doc.edit(base.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(at..at, "x")])
            })?;
            let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
            let expected = format!("<text:p>{left}{typed}{right}</text:p>");
            assert_eq!(
                copy.parts.text(CONTENT)?,
                input.text(CONTENT)?.replace(&body, &expected)
            );
            let again = reopened.snapshot()?;
            let new = again.model().order()[0];
            assert_eq!(
                paragraph(again.model(), new)?,
                paragraph(edited.model(), id)?
            );
            assert_eq!(
                again.model().paragraph_properties(new)?.references,
                edited.model().paragraph_properties(id)?.references
            );
            let undone = doc.undo(edited.version())?;
            let (restored, _) = Package::open(&package.encode(&undone)?)?;
            assert_eq!(restored.parts.text(CONTENT)?, input.text(CONTENT)?);
        }
    }
    Ok(())
}
