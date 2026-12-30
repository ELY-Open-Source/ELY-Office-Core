use super::*;

fn repeated(version: OdfVersion) -> bool {
    matches!(version, OdfVersion::V1_4 | OdfVersion::V1_4Extended)
}

#[test]
fn numeric_fields_emit_native_formats_and_roundtrip_all_four_profiles() -> Result<()> {
    let mut references = vec![];
    for code in ["PAGE", "NUMPAGES", "SEQ EOC"] {
        for switch in ["Arabic", "ROMAN", "roman", "ALPHABETIC", "alphabetic"] {
            let at = references.len();
            references.push(reference(
                at..at + 1,
                field(&format!(r"{code} \* {switch}")),
            ));
        }
    }
    let mut expected = references.clone();
    expected[10].kind = field("SEQ EOC");
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odt(version))?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let changed = doc.edit(base.version(), |tx| {
            tx.replace(id, Object::Paragraph("1IiAa1IiAa1IiAa".into()))?;
            tx.set_paragraph_properties(
                id,
                ParagraphProperties {
                    references: references.clone(),
                    ..Default::default()
                },
            )
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let after = reopened.snapshot()?;
        assert_eq!(
            after
                .model()
                .paragraph_properties(after.model().order()[0])?
                .references,
            expected
        );
        let tree = parse(copy.parts.text(CONTENT)?)?;
        let sync = if repeated(version) { "true" } else { "false" };
        for tag in ["page-number", "page-count", "sequence"] {
            let nodes = tree
                .descendants()
                .filter(|n| n.has_tag_name((TEXT, tag)))
                .collect::<Vec<_>>();
            assert_eq!(nodes.len(), 5);
            for (node, format) in nodes.into_iter().zip(["1", "I", "i", "A", "a"]) {
                assert_eq!(node.attribute((STYLE, "num-format")), Some(format));
                assert_eq!(
                    node.attribute((STYLE, "num-letter-sync")),
                    matches!(format, "A" | "a").then_some(sync)
                );
            }
        }
        let undone = doc.undo(changed.version())?;
        let (restored, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(restored.part(CONTENT)?, package.part(CONTENT)?);
    }
    Ok(())
}

#[test]
fn changes_to_format_and_cache_leave_the_source_formula_and_caption_identity_intact() -> Result<()>
{
    let body = format!(
        r#"<text:sequence-decls><text:sequence-decl text:name="EOC" text:display-outline-level="0"/></text:sequence-decls><text:p xmlns:s="{STYLE}" xmlns:f="urn:oasis:names:tc:opendocument:xmlns:of:1.2"><text:page-number text:select-page="current" text:page-adjust="0">1</text:page-number><text:page-count s:num-format='I'>I</text:page-count><text:sequence text:ref-name="A" text:name="EOC" text:formula="f:=EOC + 1" s:num-format="i">i</text:sequence></text:p>"#
    );
    for version in VERSIONS {
        let input = parts(version, &body)?;
        let (pkg, doc) = Package::open(&input.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut props = base.model().paragraph_properties(id)?.clone();
        assert_eq!(
            props.references,
            [
                reference(0..1, field("PAGE")),
                reference(1..2, field(r"NUMPAGES \* ROMAN")),
                reference(2..3, ReferenceKind::Bookmark("A".into())),
                reference(2..3, field(r"SEQ EOC \* roman")),
            ]
        );
        props.references[0].kind = field(r"PAGE \* Arabic");
        props.references[1].kind = field("NUMPAGES");
        props.references[3].kind = field(r"SEQ EOC \* ALPHABETIC");
        let changed = doc.edit(base.version(), |tx| {
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (copy, reopened) = Package::open(&pkg.encode(&changed)?)?;
        let after = reopened.snapshot()?;
        let id = after.model().order()[0];
        assert_eq!(
            after.model().paragraph_properties(id)?.references,
            props.references
        );
        let saved = copy.parts.text(CONTENT)?;
        assert!(saved.contains(
            r#"text:ref-name="A" text:name="EOC" text:formula="f:=EOC + 1" s:num-format="A""#
        ));
        assert!(saved.contains(r#"text:select-page="current" text:page-adjust="0""#));
        assert!(saved.contains("<text:page-count>I</text:page-count>"));
        let tree = parse(saved)?;
        let seq = tree
            .descendants()
            .find(|n| n.has_tag_name((TEXT, "sequence")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(
            seq.attribute((STYLE, "num-letter-sync")),
            Some(if repeated(version) { "true" } else { "false" })
        );
        props.references[2].bytes = 2..4;
        props.references[3].bytes = 2..4;
        let cached = reopened.edit(after.version(), |tx| {
            tx.replace(id, Object::Paragraph("1IAA".into()))?;
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (advanced, again) = Package::open(&copy.encode(&cached)?)?;
        assert_eq!(
            advanced.parts.text(CONTENT)?,
            saved.replace(">i</text:sequence", ">AA</text:sequence")
        );
        let before = again.snapshot()?;
        let id = before.model().order()[0];
        assert_eq!(
            before.model().paragraph_properties(id)?.references,
            props.references
        );
        props.references[3].kind = field(r"SEQ EOC \* ROMAN");
        let roman = again.edit(before.version(), |tx| {
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (result, loaded) = Package::open(&advanced.encode(&roman)?)?;
        assert!(!result.parts.text(CONTENT)?.contains("num-letter-sync"));
        let last = loaded.snapshot()?;
        assert_eq!(
            last.model()
                .paragraph_properties(last.model().order()[0])?
                .references,
            props.references
        );
    }
    Ok(())
}

#[test]
fn unsupported_numbering_and_nested_sources_stay_verbatim_and_cannot_be_created_lossily()
-> Result<()> {
    for version in VERSIONS {
        let other = !repeated(version);
        let body = format!(
            r#"<text:p xmlns:s="{STYLE}"><text:page-number s:num-format="A" s:num-letter-sync="{other}">AB</text:page-number></text:p><text:p xmlns:s="{STYLE}"><text:page-count s:num-format="01">01</text:page-count></text:p><text:p><text:page-number><text:page-count>1</text:page-count></text:page-number></text:p><text:p><text:bookmark text:name="B"/>5</text:p>"#
        );
        let input = parts(version, &body)?;
        let (package, doc) = Package::open(&input.encode()?)?;
        let start = doc.snapshot()?;
        for &id in &start.model().order()[..3] {
            assert_eq!(start.model().capability(id)?, Capability::Preserve);
        }
        let id = start.model().order()[3];
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph("6".into()))
        })?;
        let (copy, _) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(
            copy.parts.text(CONTENT)?,
            input.text(CONTENT)?.replace(">5<", ">6<")
        );
        for fields in [
            vec![reference(0..1, field(r"PAGEREF B \* ROMAN"))],
            vec![
                reference(0..1, field("PAGE")),
                reference(0..1, field("NUMPAGES")),
            ],
        ] {
            let base = doc.snapshot()?;
            let mut props = base.model().paragraph_properties(id)?.clone();
            props.references.extend(fields);
            let unsupported =
                doc.edit(base.version(), |tx| tx.set_paragraph_properties(id, props))?;
            assert_eq!(package.encode(&unsupported), Err(Error::Unrepresentable));
            doc.undo(unsupported.version())?;
        }
        assert_eq!(package.part(CONTENT)?, input.bytes(CONTENT)?);
    }
    Ok(())
}
