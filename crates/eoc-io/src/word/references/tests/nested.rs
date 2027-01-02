use super::*;
use eoc_model::EditTarget;

fn cache(bytes: Range<usize>, instruction: &str, locked: bool, dirty: bool) -> TextReference {
    entry(
        bytes,
        ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked,
            dirty,
        }),
    )
}

fn code_mut(reference: &mut TextReference) -> &mut BodyField {
    let ReferenceKind::Field(value) = &mut reference.kind else {
        unreachable!()
    };
    value
}

#[test]
fn toc_with_locked_simple_and_styled_complex_page_numbers_changes_only_the_updated_result()
-> Result<()> {
    let body = r#"<w:p><w:r><w:t>A</w:t></w:r>
        <w:r><w:fldChar w:fldCharType="begin" w:dirty="true" x:k="3"/></w:r>
        <w:r><w:instrText xml:space="preserve"> TO</w:instrText></w:r>
        <w:r><w:instrText xml:space="preserve">C \o "1-3" \h </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
        <w:r><w:t>形式</w:t><w:tab/></w:r>
        <w:fldSimple w:instr=" PAGEREF B \h " w:fldLock='on' w:dirty='true'><w:r><w:t>7</w:t></w:r></w:fldSimple>
        <w:r><w:br/><w:t>形势</w:t><w:tab/></w:r>
        <w:r><w:fldChar w:fldCharType="begin" w:dirty="1"/></w:r>
        <w:r><w:instrText xml:space="preserve"> PAGE</w:instrText></w:r><w:r><w:instrText xml:space="preserve">REF A \h </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
        <w:r x:k="7"><w:rPr><w:b/></w:rPr><w:t>9</w:t></w:r>
        <w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        <w:r><w:t>B</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut refs = [
            cache(1..18, r#" TOC \o "1-3" \h "#, false, true),
            cache(8..9, r" PAGEREF B \h ", true, true),
            cache(17..18, r" PAGEREF A \h ", false, true),
        ];
        assert_refs(base.model(), 0, "A形式\t7\n形势\t9B", &refs)?;
        assert_eq!(base.model().capability(id)?, Capability::Editable);
        let changed = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(17..18, "123")])?;
            let mut props = tx.model().paragraph_properties(id)?.clone();
            code_mut(&mut props.references[0]).dirty = false;
            code_mut(&mut props.references[2]).dirty = false;
            tx.set_paragraph_properties(id, props)
        })?;
        for i in [0, 2] {
            refs[i].bytes.end = 20;
            code_mut(&mut refs[i]).dirty = false;
        }
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        let expected = parts
            .text(MAIN)?
            .replace(r#"w:dirty="true""#, r#"w:dirty="0""#)
            .replace(r#"w:dirty="1""#, r#"w:dirty="0""#)
            .replace(">9<", ">123<");
        assert_eq!(markup(&saved, MAIN)?, expected);
        let after = copy.snapshot()?;
        assert_refs(after.model(), 0, "A形式\t7\n形势\t123B", &refs)?;
        assert_eq!(
            after.model().text_formats(after.model().order()[0])?,
            changed.model().text_formats(id)?
        );
        let undo = doc.undo(changed.version())?;
        let (reverted, _) = Package::open(&package.encode(&undo)?)?;
        assert_eq!(reverted.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn coincident_ranges_retain_parent_first_order_and_split_instruction_spelling() -> Result<()> {
    let body = r#"<w:p><w:fldSimple w:instr="TOC \h">
        <w:r><w:fldChar w:fldCharType='begin' w:fldLock='on'/></w:r>
        <w:r><w:instrText>NUM</w:instrText></w:r><w:r><w:instrText>PAG&#69;S</w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
        <w:fldSimple w:instr='PAGEREF A \h' w:dirty="1"><w:r><w:t>1</w:t></w:r></w:fldSimple>
        <w:r><w:fldChar w:fldCharType="end"/></w:r></w:fldSimple></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        assert_refs(
            start.model(),
            0,
            "1",
            &[
                entry(0..1, field(r"TOC \h")),
                cache(0..1, "NUMPAGES", true, false),
                cache(0..1, r"PAGEREF A \h", false, true),
            ],
        )?;
        let mut props = start.model().paragraph_properties(id)?.clone();
        props.references[0] = cache(0..1, r"TOC \h", false, true);
        props.references[1] = cache(0..1, "SECTIONPAGES", false, false);
        props.references[2] = cache(0..1, r"PAGEREF B \h", true, false);
        let changed = doc.edit(start.version(), |tx| {
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        let xml = markup(&saved, MAIN)?;
        assert!(xml.contains("<w:instrText>SECTION</w:instrText>"));
        assert!(xml.contains("<w:instrText>PAG&#69;S</w:instrText>"));
        assert_eq!(xml.matches("<w:fldSimple").count(), 2);
        assert_eq!(xml.matches("<w:fldChar").count(), 3);
        assert_refs(copy.snapshot()?.model(), 0, "1", &props.references)?;
    }
    Ok(())
}

#[test]
fn inserting_and_removing_a_toc_entry_keeps_the_original_forms_and_locked_page() -> Result<()> {
    let split =
        r#"<w:r><w:instrText>TO</w:instrText></w:r><w:r><w:instrText>C \h</w:instrText></w:r>"#;
    let body = format!(
        r#"<w:p><w:r><w:fldChar w:fldCharType="begin" w:dirty="1"/></w:r>{split}
        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
        <w:r><w:t>形式</w:t><w:tab/></w:r>
        <w:fldSimple w:instr="PAGEREF A \h" w:fldLock="1"><w:r><w:t>7</w:t></w:r></w:fldSimple>
        <w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#
    );
    let first = "形式\t7";
    let both = "形式\t7\n形势\t123";
    for class in [Strict, Transitional] {
        let parts = fixture(class, &body)?;
        let (mut package, mut doc) = Package::open(&parts.encode()?)?;
        for (text, add) in [(both, true), (first, false)] {
            let base = doc.snapshot()?;
            let id = base.model().order()[0];
            let mut props = base.model().paragraph_properties(id)?.clone();
            props.references = vec![
                entry(0..text.len(), field(r"TOC \h")),
                cache(7..8, r"PAGEREF A \h", true, false),
            ];
            if add {
                props.references.push(entry(16..19, field(r"PAGEREF B \h")));
            }
            let changed = doc.edit(base.version(), |tx| {
                tx.replace(id, Object::Paragraph(text.into()))?;
                tx.set_paragraph_properties(id, props.clone())
            })?;
            (package, doc) = Package::open(&package.encode(&changed)?)?;
            assert_refs(doc.snapshot()?.model(), 0, text, &props.references)?;
            let xml = markup(&package, MAIN)?;
            assert!(xml.contains(split));
            assert_eq!(xml.matches("<w:fldSimple").count(), 1);
            assert_eq!(
                xml.matches(r#"w:fldCharType="begin""#).count(),
                1 + usize::from(add)
            );
            assert_eq!(xml.matches("<w:br/>").count(), usize::from(add));
            assert_eq!(xml.matches("<w:tab/>").count(), 1 + usize::from(add));
        }
    }
    Ok(())
}

#[test]
fn changing_a_multi_run_toc_cache_preserves_unknown_run_metadata_and_all_control_nodes()
-> Result<()> {
    let body = r#"<w:p><w:fldSimple w:instr="TOC" x:k="3"><w:r x:k="7">
        <w:t>1</w:t><w:tab/><w:t>7</w:t><w:br/><w:t>2</w:t><w:tab/><w:t>8</w:t>
        </w:r></w:fldSimple></w:p>"#;
    for class in [Strict, Transitional] {
        let (mut package, mut doc) = Package::open(&fixture(class, body)?.encode()?)?;
        for text in ["3\t13", "3\t13\n4\t57"] {
            let start = doc.snapshot()?;
            let id = start.model().order()[0];
            let end = model_text(start.model(), id)?.len();
            let changed = doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(0..end, text)])
            })?;
            (package, doc) = Package::open(&package.encode(&changed)?)?;
            assert_refs(
                doc.snapshot()?.model(),
                0,
                text,
                &[entry(0..text.len(), field("TOC"))],
            )?;
            let xml = markup(&package, MAIN)?;
            assert!(xml.contains(r#"<w:fldSimple w:instr="TOC" x:k="3"><w:r x:k="7">"#));
            assert_eq!(xml.matches("<w:tab/>").count(), text.matches('\t').count());
            assert_eq!(xml.matches("<w:br/>").count(), text.matches('\n').count());
        }
    }
    Ok(())
}

#[test]
fn instruction_operands_crossing_fields_and_external_codes_are_only_kept() -> Result<()> {
    let begin = r#"<w:r><w:fldChar w:fldCharType="begin"/><w:instrText>REF </w:instrText></w:r>"#;
    let separate = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
    let end = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    let operand = r#"<w:fldSimple w:instr="PAGE"><w:r><w:t>7</w:t></w:r></w:fldSimple>"#;
    let complex = format!(
        r#"<w:r><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText></w:r>{separate}<w:r><w:t>7</w:t></w:r>{end}"#
    );
    let suffix =
        format!(r#"<w:r><w:instrText>A</w:instrText></w:r>{separate}<w:r><w:t>1</w:t></w:r>{end}"#);
    let crossing = format!(
        r#"<w:fldSimple w:instr="TOC">{begin}<w:r><w:instrText>A</w:instrText></w:r>{separate}<w:r><w:t>1</w:t></w:r></w:fldSimple>{end}"#
    );
    let external = format!(
        r#"<w:fldSimple w:instr="INCLUDETEXT &quot;{}&quot;"><w:r><w:t>1</w:t></w:r></w:fldSimple>"#,
        attribute(TARGET)?
    );
    for class in [Strict, Transitional] {
        let whole = || {
            vec![entry(
                0..1,
                ReferenceKind::Kept(eoc_model::KeptMarkup::Field),
            )]
        };
        for (payload, kept) in [
            (format!("{begin}{operand}{suffix}"), whole()),
            (format!("{begin}{complex}{suffix}"), whole()),
            (crossing.clone(), whole()),
            (
                external.clone(),
                vec![entry(0..1, field(&format!("INCLUDETEXT \"{TARGET}\"")))],
            ),
            (
                r#"<w:fldSimple w:instr="INCLUDETEXT A"/><w:r><w:t>1</w:t></w:r>"#.to_owned(),
                vec![entry(0..0, field("INCLUDETEXT A"))],
            ),
        ] {
            let parts = fixture(class, &format!("<w:p>{payload}</w:p><w:p/>"))?;
            let (package, doc) = Package::open(&parts.encode()?)?;
            let start = doc.snapshot()?;
            let ids = start.model().order();
            assert_eq!(start.model().capability(ids[0])?, Capability::Editable);
            assert_refs(start.model(), 0, "1", &kept)?;
            let locked = kept == whole();
            let rewritten = doc.edit(start.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(ids[0]), &[(0..1, "2")])
            });
            assert_eq!(rewritten.is_err(), locked, "{payload}");
            let start = match rewritten {
                Ok(edited) => doc.undo(edited.version())?,
                Err(_) => start.clone(),
            };
            let changed = doc.edit(start.version(), |tx| {
                tx.replace(ids[1], Object::Paragraph("2".into()))
            })?;
            let (saved, copy) = Package::open(&package.encode(&changed)?)?;
            assert!(markup(&saved, MAIN)?.contains(&payload));
            assert_refs(copy.snapshot()?.model(), 0, "1", &kept)?;
        }
    }
    Ok(())
}

#[test]
fn nested_hyperlink_and_pagination_result_share_a_cache_without_rewriting_the_link() -> Result<()> {
    let body = r#"<w:p><w:bookmarkStart w:id="1" w:name="A"/><w:r><w:t>A</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
        <w:p><w:fldSimple w:instr="TOC \h"><w:hyperlink w:anchor="A" w:history="1">
        <w:r><w:t>形式</w:t><w:tab/></w:r>
        <w:r><w:fldChar w:fldCharType="begin"/><w:instrText>PAGEREF A \h</w:instrText><w:fldChar w:fldCharType="separate"/></w:r>
        <w:r><w:t>1</w:t><w:t>2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>
        </w:hyperlink></w:fldSimple></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[1];
        let expected = |end| {
            [
                entry(0..end, field(r"TOC \h")),
                entry(0..end, ReferenceKind::Hyperlink("#A".into())),
                entry(7..end, field(r"PAGEREF A \h")),
            ]
        };
        assert_refs(start.model(), 1, "形式\t12", &expected(9))?;
        let changed = doc.edit(start.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(7..9, "3")])
        })?;
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        assert_refs(copy.snapshot()?.model(), 1, "形式\t3", &expected(8))?;
        assert_eq!(
            markup(&saved, MAIN)?,
            parts
                .text(MAIN)?
                .replace("<w:t>1</w:t><w:t>2</w:t>", "<w:t>3</w:t><w:t></w:t>")
        );
    }
    Ok(())
}

#[test]
fn nested_simple_and_complex_fields_share_one_depth_budget() -> Result<()> {
    let simple = r#"<w:fldSimple w:instr="PAGE">"#;
    let complex = r#"<w:r><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="separate"/></w:r>"#;
    let close = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
    for class in [Strict, Transitional] {
        for levels in [32, 33] {
            let payload = format!(
                "<w:p>{}{}<w:r><w:t>1</w:t></w:r>{}{}</w:p>",
                simple.repeat(32),
                complex.repeat(levels),
                close.repeat(levels),
                "</w:fldSimple>".repeat(32)
            );
            let bytes = fixture(class, &payload)?.encode()?;
            if levels == 33 {
                assert!(matches!(Package::open(&bytes), Err(Error::Limit)));
            } else {
                let (_, doc) = Package::open(&bytes)?;
                assert_refs(
                    doc.snapshot()?.model(),
                    0,
                    "1",
                    &vec![entry(0..1, field("PAGE")); 64],
                )?;
            }
        }
    }
    Ok(())
}
