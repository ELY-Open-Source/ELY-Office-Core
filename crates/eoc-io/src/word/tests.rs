use eoc_model::{DiagnosticKind, Document, Location, ModelError, Transaction};

use super::*;
use Conformance::{Strict, Transitional};

const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";

fn load(source: &str, class: Conformance) -> Result<Model> {
    let mut model = Model::default();
    let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
    parts.set("word/document.xml", source.to_owned())?;
    let mut budget = MAX_EXPANDED_BYTES;
    read(&Opc::open(&parts)?, 0..usize::MAX, &mut model, &mut budget)?;
    Ok(model)
}

fn rewrite(
    source: &str,
    class: Conformance,
    apply: impl FnOnce(&mut Transaction<'_>, &[ObjectId]) -> std::result::Result<(), ModelError>,
) -> Result<String> {
    let doc = Document::new(load(source, class)?)?;
    let before = doc.snapshot()?;
    let after = doc.edit(before.version(), |tx| apply(tx, before.model().order()))?;
    let mut parts = crate::opc::blank(crate::DocumentApp::Doc, class)?;
    parts.set("word/document.xml", source.to_owned())?;
    encode(
        &Opc::open(&parts)?,
        before.model(),
        after.model(),
        &mut parts.clone(),
    )
    .map(|(text, _)| text)
}

fn check(source: &str, class: Conformance, values: &[&str]) -> Result<()> {
    let model = load(source, class)?;
    let actual = model
        .order()
        .iter()
        .map(|&id| model_text(&model, id))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(actual, values);
    Ok(())
}

#[test]
fn paragraph_identity_keeps_extensions_and_clones_only_the_source_style() -> Result<()> {
    let marked = r#"<w:p x:k='A'><x:z x:k="B"/><w:r><w:t x:q="C">1</w:t></w:r></w:p>"#;
    let bold = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>1</w:t></w:r></w:p>"#;
    let deleted = "<w:p><w:r><w:t>0</w:t></w:r></w:p>";
    for class in [Strict, Transitional] {
        let w = class.word();
        let original = format!("{marked}{bold}{deleted}");
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>{original}<w:sectPr/></w:body></w:document>"#
        );
        let output = rewrite(&source, class, |tx, ids| {
            tx.move_to(ids[1], 0)?;
            tx.replace(ids[0], Object::Paragraph("2".into()))?;
            let copy = tx.duplicate(ids[1])?;
            tx.replace(copy, Object::Paragraph("3".into()))?;
            tx.remove(ids[2])?;
            Ok(())
        })?;
        let expected = [bold, &marked.replace('1', "2"), &bold.replace('1', "3")].concat();
        assert_eq!(output, source.replace(&original, &expected));
        check(&output, class, &["1", "2", "3"])?;
    }
    Ok(())
}

#[test]
fn a_copy_never_loses_an_unknown_attribute_or_repeats_a_bookmark() -> Result<()> {
    let w = Strict.word();
    let source = format!(
        r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>
            <w:p x:k="A"><w:r><w:t>0</w:t></w:r></w:p>
            <w:p><w:bookmarkStart w:id="1" w:name="A"/><w:r><w:t>1</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
            <w:p><w:hyperlink w:anchor="A"><w:r><w:t>2</w:t></w:r></w:hyperlink></w:p>
            </w:body></w:document>"#
    );
    for index in 0..3 {
        assert_eq!(
            rewrite(&source, Strict, |tx, ids| tx
                .duplicate(ids[index])
                .map(drop)),
            Err(Error::Unrepresentable)
        );
        // Deleting a paragraph takes all of it, as in Word.
        let left = rewrite(&source, Strict, |tx, ids| tx.remove(ids[index]).map(drop))?;
        let mut values = vec!["0", "1", "2"];
        values.remove(index);
        check(&left, Strict, &values)?;
    }
    assert_eq!(
        rewrite(&source, Strict, |tx, ids| tx.move_to(ids[2], 0)),
        Err(Error::Unrepresentable)
    );
    check(&source, Strict, &["0", "1", "2"])
}

#[test]
fn range_across_paragraphs_guards_plain_middle_slots() -> Result<()> {
    let w = Strict.word();
    let source = format!(
        r#"<w:document xmlns:w="{w}"><w:body>
            <w:p><w:bookmarkStart w:id="1" w:name="A"/></w:p>
            <w:p><w:r><w:t>1</w:t></w:r></w:p>
            <w:p><w:bookmarkEnd w:id="1"/></w:p>
            <w:p><w:r><w:t>2</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    // The start of the bookmark outlives the paragraph around it, as in Word.
    let result = rewrite(&source, Strict, |tx, ids| tx.remove(ids[0]).map(drop))?;
    assert_eq!(result.matches("<w:bookmarkStart").count(), 1);
    check(&result, Strict, &["1", "", "2"])?;
    // A paragraph between both ends of the bookmark goes alone, as in Word.
    let result = rewrite(&source, Strict, |tx, ids| tx.remove(ids[1]).map(drop))?;
    check(&result, Strict, &["", "", "2"])?;
    let result = rewrite(&source, Strict, |tx, ids| tx.remove(ids[3]).map(drop))?;
    check(&result, Strict, &["", "1", ""])
}

#[test]
fn only_selected_mc_paragraphs_runs_and_text_are_read_and_patched() -> Result<()> {
    for class in [Strict, Transitional] {
        let w = class.word();
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:m="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x="urn:x"><w:body>
                <m:AlternateContent><m:Choice Requires="w"><w:p><w:r><w:t>1</w:t></w:r></w:p></m:Choice>
                <m:Fallback><w:p><w:hyperlink w:anchor="Q"><w:r><w:t>7</w:t></w:r></w:hyperlink></w:p></m:Fallback></m:AlternateContent>
                <w:p><m:AlternateContent><m:Choice Requires="x"><w:r><w:fldChar w:fldCharType="begin"/><w:t>8</w:t></w:r></m:Choice>
                <m:Fallback><w:r><w:t>2</w:t></w:r></m:Fallback></m:AlternateContent></w:p>
                <w:p><w:r><m:AlternateContent><m:Choice Requires="w"><w:t>3</w:t></m:Choice>
                <m:Fallback><w:t>9</w:t></m:Fallback></m:AlternateContent></w:r></w:p>
                </w:body></w:document>"#
        );
        check(&source, class, &["1", "2", "3"])?;
        assert_eq!(load(&source, class)?.diagnostics().count(), 0);
        let output = rewrite(&source, class, |tx, ids| {
            for (&id, value) in ids.iter().zip(["4", "5", "6"]) {
                tx.replace(id, Object::Paragraph(value.into()))?;
            }
            Ok(())
        })?;
        let expected = source
            .replace(">1<", ">4<")
            .replace(">2<", ">5<")
            .replace(">3<", ">6<");
        assert_eq!(output, expected);
        check(&output, class, &["4", "5", "6"])?;
        assert_eq!(
            rewrite(&source, class, |tx, ids| tx.remove(ids[0]).map(drop)),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn localized_edit_leaves_other_runs_unknown_xml_and_tables_intact() -> Result<()> {
    for class in [Strict, Transitional] {
        let ns = class.word();
        let source = format!(
            r#"<x:document xmlns:x="{ns}" xmlns:w="urn:x"><x:body>
                <x:p><x:pPr><x:jc x:val="center"/></x:pPr><w:t>{OLD}</w:t>
                <x:r><x:t>{OLD}</x:t><x:tab/></x:r><x:bookmarkStart x:name="x" x:id="1"/>
                <x:r><x:rPr><x:b/></x:rPr><x:t w:a='>'>{OLD}</x:t></x:r>
                <x:bookmarkEnd x:id="1"/><!--1--></x:p>
                <x:tbl><x:tr><x:tc><x:p><x:r><x:t>{OLD}</x:t></x:r></x:p></x:tc></x:tr></x:tbl>
                <x:p/><x:sectPr/></x:body></x:document>"#
        );
        let model = load(&source, class)?;
        let [first, table, last] = *model.order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(model_text(&model, first)?, format!("{OLD}\t{OLD}"));
        assert_eq!(model_text(&model, last)?, "");
        let Object::Table(grid) = model.object(table)? else {
            return Err(Error::InvalidPackage);
        };
        let cell = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        let &[line] = model.story(cell)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(grid.cells().count(), 0);
        assert_eq!(model_text(&model, line)?, OLD);
        let result = rewrite(&source, class, |tx, ids| {
            tx.replace(ids[0], Object::Paragraph(format!("{OLD}\t{NEW}")))
        })?;
        assert_eq!(
            result,
            source.replace(&format!("'>'>{OLD}"), &format!("'>'>{NEW}"))
        );
        let loaded = load(&result, class)?;
        assert_eq!(
            model_text(&loaded, loaded.order()[0])?,
            format!("{OLD}\t{NEW}")
        );
        assert_eq!(
            loaded.plain_table(loaded.order()[1])?,
            model.plain_table(table)?
        );
        assert_eq!(model_text(&loaded, loaded.order()[2])?, "");
    }
    Ok(())
}

#[test]
fn empty_elements_preserve_spaces_unicode_and_xml_characters() -> Result<()> {
    let ns = Strict.word();
    let source = format!(
        r#"<document xmlns="{ns}"><body><p/><p><r/></p><p><r><rPr><i/></rPr><t/></r></p>
            <p><r><t xml:space="default"> {OLD} </t></r></p><sectPr/></body></document>"#
    );
    check(&source, Strict, &["", "", "", OLD])?;
    let text = format!(" {NEW} <&>\"'\t\n\r ");
    let result = rewrite(&source, Strict, |tx, ids| {
        for &id in ids {
            tx.replace(id, Object::Paragraph(text.clone()))?;
        }
        Ok(())
    })?;
    assert!(result.contains("<rPr><i/></rPr>"));
    assert!(result.contains("&lt;&amp;&gt;&quot;&apos;</t><tab/><br/>"));
    assert!(!result.contains("xml:space=\"default\""));
    check(&result, Strict, &[text.as_str(); 4])?;
    let next = rewrite(&result, Strict, |tx, ids| {
        tx.replace(ids[2], Object::Paragraph(OLD.into()))
    })?;
    check(&next, Strict, &[&text, &text, OLD, &text])
}

#[test]
fn insert_between_and_after_paragraphs_before_the_final_section() -> Result<()> {
    let w = Transitional.word();
    let source = format!(r#"<document xmlns="{w}"><body><p/><p/><sectPr/></body></document>"#);
    let result = rewrite(&source, Transitional, |tx, ids| {
        let id = tx.insert(Object::Paragraph(NEW.into()))?;
        tx.move_to(id, 1)?;
        tx.replace(ids[1], Object::Paragraph(OLD.into()))?;
        tx.insert(Object::Paragraph(String::new()))?;
        Ok(())
    })?;
    assert!(result.ends_with("<p/><sectPr/></body></document>"));
    check(&result, Transitional, &["", NEW, OLD, ""])?;
    let next = rewrite(&result, Transitional, |tx, ids| {
        tx.remove(ids[1])?;
        Ok(())
    })?;
    check(&next, Transitional, &["", OLD, ""])?;
    let empty = format!(r#"<a:document xmlns:a="{w}"><a:body/></a:document>"#);
    let added = rewrite(&empty, Transitional, |tx, ids| {
        assert!(ids.is_empty());
        tx.insert(Object::Paragraph(OLD.into()))?;
        Ok(())
    })?;
    check(&added, Transitional, &[OLD])
}

#[test]
fn unsupported_blocks_fields_and_objects_leave_link_text_editable() -> Result<()> {
    use eoc_model::Capability::{Editable, Preserve};
    for class in [Strict, Transitional] {
        let w = class.word();
        let source = format!(
            r#"<w:document xmlns:w="{w}"><w:body>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:pict/></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:tbl><w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p/></w:tc></w:tr>
                <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:fldChar w:fldCharType="begin"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:p><w:r><w:pict/></w:r></w:p>
                <w:p><w:hyperlink w:anchor="Q"><w:r><w:t>{OLD}</w:t></w:r></w:hyperlink></w:p>
                </w:body></w:document>"#
        );
        let model = load(&source, class)?;
        let (table, ids) = model.order().split_first().unwrap();
        let cell = CellAddress {
            table: *table,
            row: 0,
            column: 0,
        };
        let &[line] = model.story(cell)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(model.capability(line)?, Preserve);
        assert!(model.diagnostics().any(|d| {
            d.kind == DiagnosticKind::UnsupportedObject && d.location.object() == Some(line)
        }));
        assert_eq!(ids.len(), 3);
        // A field that is not understood is kept, and the text beside it stays open.
        assert_eq!(model.capability(ids[0])?, Editable);
        let field = &model.paragraph_properties(ids[0])?.references;
        assert!(matches!(field.as_slice(), [whole] if whole.is_opaque() && whole.bytes == (0..1)));
        assert_eq!(model.capability(ids[1])?, Preserve);
        assert_eq!(model.capability(ids[2])?, Editable);
        assert!(model.diagnostics().any(|d|d.kind==DiagnosticKind::UnsupportedObject &&
                matches!(&d.location, Location::Source { object:None, bytes,.. } if source[bytes.clone()].starts_with("<w:tbl>"))));
        assert!(
            model.diagnostics().any(
                |d| d.kind == DiagnosticKind::BrokenLink && d.location.object() == Some(ids[2])
            )
        );
        let updated = rewrite(&source, class, |tx, ids| {
            tx.replace(ids[3], Object::Paragraph(NEW.into()))
        })?;
        assert_eq!(updated, source.replace(OLD, NEW));
        let loaded = load(&updated, class)?;
        let values: Result<Vec<_>> = loaded.order()[1..]
            .iter()
            .map(|&id| model_text(&loaded, id))
            .collect();
        assert_eq!(values?, ["1", "", NEW]);
    }
    Ok(())
}

#[test]
fn ambiguous_style_revision_and_field_edits_are_rejected() -> Result<()> {
    let w = Strict.word();
    for inner in [
        format!("<r><rPr><b/></rPr><t>{OLD}</t></r><r><t>{OLD}</t></r>"),
        format!("<del><r><delText>{NEW}</delText></r></del><ins><r><t>{OLD}</t></r></ins>"),
        format!(r#"<r><fldChar xmlns:w="{w}" w:fldCharType="begin"/><t>{OLD}</t></r>"#),
        format!("<r><t><!--1-->{OLD}</t></r>"),
    ] {
        let source = format!(r#"<document xmlns="{w}"><body><p>{inner}</p></body></document>"#);
        assert_eq!(rewrite(&source, Strict, |_, _| Ok(()))?, source);
        let result = rewrite(&source, Strict, |tx, ids| {
            tx.replace(ids[0], Object::Paragraph(String::new()))
        });
        if inner.contains("<fldChar") || inner.contains("<ins>") {
            assert!(matches!(
                result,
                Err(Error::Model(ModelError::Restricted {
                    reason: DiagnosticKind::UnsupportedObject,
                    ..
                }))
            ));
        } else {
            assert_eq!(result, Err(Error::Unrepresentable));
        }
    }
    Ok(())
}

#[test]
fn namespace_class_and_body_must_agree() {
    let w = Strict.word();
    for source in [
        format!(r#"<s:document xmlns:s="{w}" s:conformance="transitional"><s:body/></s:document>"#),
        format!(r#"<document xmlns="{w}"><body/><body/></document>"#),
        format!(r#"<document xmlns="{w}"><body xmlns="urn:x"/></document>"#),
        format!(
            r#"<document xmlns="{}"><body/></document>"#,
            Transitional.word()
        ),
    ] {
        assert!(matches!(load(&source, Strict), Err(Error::InvalidPackage)));
    }
}

#[test]
fn late_locked_content_keeps_five_diagnostics_and_utf8_offsets() -> Result<()> {
    use DiagnosticKind::{
        BrokenLink, MissingFont, MissingGlyph, ProtectedRegion, UnsupportedObject,
    };
    for class in [Strict, Transitional] {
        let w = class.word();
        let r = class.rel();
        let source = format!(
            r#"<w:document xmlns:w="{w}" xmlns:r="{r}" xmlns:x="urn:x"><w:body>
                <w:p><w:hyperlink w:anchor="A"><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>
                <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>
                <w:p><w:bookmarkStart w:id="0" w:name="A"/><w:r><w:rPr>
                <w:rFonts w:ascii="EOCMissingFontFixture" w:eastAsia="B"/></w:rPr>
                <w:t>A初</w:t><x:z/></w:r><w:bookmarkEnd w:id="0"/>
                <w:hyperlink r:id="missing"><w:r><w:t>2</w:t></w:r></w:hyperlink></w:p>
                </w:sdtContent></w:sdt></w:body></w:document>"#
        );
        let mut parts = crate::opc::unstyled(class)?;
        parts.set("word/document.xml", source.clone())?;
        let (mut package, doc) = crate::Package::open_first_bytes(&parts.encode()?, 1)?;
        let first = doc.snapshot()?;
        assert_eq!(first.model().order().len(), 1);
        assert!(
            first
                .model()
                .diagnostics()
                .all(|d| d.kind == DiagnosticKind::Loading)
        );
        let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
        package.publish_load(&doc, batch)?;
        let snapshot = doc.snapshot()?;
        let id = snapshot.model().order()[1];
        assert_eq!(model_text(snapshot.model(), id)?, "A初2");
        let fonts = BTreeMap::from([("B".to_owned(), BTreeSet::from(['1']))]);
        let issues = snapshot.diagnostics(&fonts)?;
        assert_eq!(issues.len(), 5);
        for (kind, start) in [
            (BrokenLink, r#"<w:hyperlink r:id="missing""#),
            (ProtectedRegion, "<w:p><w:bookmarkStart"),
            (UnsupportedObject, "<x:z/>"),
        ] {
            let issue = issues.iter().find(|d| d.kind == kind).unwrap();
            let Location::Source {
                part,
                bytes,
                object,
            } = &issue.location
            else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(part.as_ref(), "word/document.xml");
            assert_eq!(*object, Some(id));
            assert!(source[bytes.clone()].starts_with(start));
        }
        for (kind, family, bytes) in [
            (MissingFont, "EOCMissingFontFixture", 0..1),
            (MissingGlyph, "B", 1..4),
        ] {
            assert!(issues.iter().any(|d| d.kind == kind
                && d.location
                    == Location::Text {
                        object: id,
                        bytes: bytes.clone(),
                        family: family.into()
                    }));
        }
        assert!(matches!(
            doc.edit(snapshot.version(), |tx| tx
                .replace(id, Object::Paragraph(NEW.into()))),
            Err(ModelError::Restricted { .. })
        ));
        assert!(
            first
                .model()
                .diagnostics()
                .all(|d| d.kind == DiagnosticKind::Loading)
        );
    }
    Ok(())
}

#[test]
fn relationship_precedes_anchor_and_deletion_lock_allows_content() -> Result<()> {
    let w = Strict.word();
    let r = Strict.rel();
    let mut parts = crate::opc::unstyled(Strict)?;
    parts.add("word/_rels/document.xml.rels", format!(
            r##"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/hyperlink" TargetMode="External" Target="https://example.invalid"/>
            <Relationship Id="b" Type="{r}/hyperlink" Target="#%41"/>
            <Relationship Id="c" Type="{r}/hyperlink" Target="#C"/>
            </Relationships>"##
        ))?;
    let source = format!(
        r#"<w:document xmlns:w="{w}" xmlns:r="{r}"><w:body><w:p>
            <w:bookmarkStart w:id="1" w:name="A"/><w:bookmarkEnd w:id="1"/>
            <w:hyperlink r:id="a" w:anchor="B"><w:r><w:t>0</w:t></w:r></w:hyperlink>
            <w:hyperlink r:id="b"><w:r><w:t>2</w:t></w:r></w:hyperlink>
            <w:hyperlink r:id="c"><w:r><w:t>3</w:t></w:r></w:hyperlink>
            <w:hyperlink w:anchor="B"><w:r><w:t>1</w:t></w:r></w:hyperlink></w:p>
            <w:sdt><w:sdtPr><w:lock w:val="sdtLocked"/></w:sdtPr><w:sdtContent>
            <w:p><w:r><w:t>{OLD}</w:t></w:r></w:p></w:sdtContent></w:sdt></w:body></w:document>"#
    );
    parts.set("word/document.xml", source.clone())?;
    let (package, doc) = crate::Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let issues = before.diagnostics(&BTreeMap::new())?;
    assert_eq!(issues.len(), 2);
    for start in [r#"<w:hyperlink r:id="c""#, "<w:hyperlink w:anchor"] {
        assert!(issues.iter().any(|issue| {
            issue.kind == DiagnosticKind::BrokenLink
                && matches!(&issue.location, Location::Source { bytes, .. }
                        if source[bytes.clone()].starts_with(start))
        }));
    }
    let after = doc.edit(before.version(), |tx| {
        tx.replace(before.model().order()[1], Object::Paragraph(NEW.into()))
    })?;
    let (copy, _) = crate::Package::open(&package.encode(&after)?)?;
    assert_eq!(
        copy.part("word/document.xml")?,
        source.replace(OLD, NEW).as_bytes()
    );
    Ok(())
}

#[test]
fn settings_enforcement_and_permission_ranges_follow_their_relationships() -> Result<()> {
    let w = Transitional.word();
    let r = Transitional.rel();
    let mut parts = crate::opc::unstyled(Transitional)?;
    parts.add(
        "word/_rels/document.xml.rels",
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/settings" Target="/z.xml"/></Relationships>"#
        ),
    )?;
    parts.set(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="{w}"><w:body><w:p/>
            <w:permStart w:id="0" w:edGrp="everyone"/><w:p/><w:permEnd w:id="0"/>
            <w:p/></w:body></w:document>"#
        ),
    )?;
    let settings = format!(
        r#"<w:settings xmlns:w="{w}"><w:documentProtection w:edit="readOnly" w:enforcement="true"/></w:settings>"#
    );
    parts.add("z.xml", settings.clone())?;
    let mut model = Model::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    read(&Opc::open(&parts)?, 0..3, &mut model, &mut remaining)?;
    let locked = model
        .diagnostics()
        .filter(|d| d.kind != DiagnosticKind::ProtectedStructure)
        .map(|d| {
            assert_eq!(d.kind, DiagnosticKind::ProtectedRegion);
            d.location.object().unwrap()
        })
        .collect::<BTreeSet<_>>();
    assert_eq!(locked, BTreeSet::from([model.order()[0], model.order()[2]]));
    parts.set("z.xml", settings.replace("true", "false"))?;
    let mut model = Model::default();
    read(&Opc::open(&parts)?, 0..3, &mut model, &mut remaining)?;
    assert_eq!(model.diagnostics().count(), 0);
    Ok(())
}

#[test]
fn direct_fonts_override_character_and_paragraph_styles_by_script() -> Result<()> {
    let w = Strict.word();
    let r = Strict.rel();
    let mut parts = crate::opc::unstyled(Strict)?;
    parts.add(
        "word/_rels/document.xml.rels",
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="a" Type="{r}/styles" Target="/y.xml"/></Relationships>"#
        ),
    )?;
    parts.add("y.xml", format!(
            r#"<w:styles xmlns:w="{w}">
            <w:style w:styleId="P" w:type="paragraph" w:default="1">
            <w:rPr><w:rFonts w:ascii="D" w:eastAsia="B"/></w:rPr></w:style>
            <w:style w:styleId="T" w:type="character"><w:rPr><w:rFonts w:ascii="A"/></w:rPr></w:style>
            <w:style w:styleId="U" w:type="character"><w:basedOn w:val="T"/></w:style></w:styles>"#
        ))?;
    parts.set(
        "word/document.xml",
        format!(
            r#"<w:document xmlns:w="{w}"><w:body><w:p>
            <w:r><w:rPr><w:rStyle w:val="U"/></w:rPr><w:t>0初</w:t></w:r>
            <w:r><w:rPr><w:rStyle w:val="U"/><w:rFonts w:ascii="C"/></w:rPr><w:t>1</w:t></w:r>
            <w:r><w:rPr><w:rFonts w:asciiTheme="majorAscii" w:ascii="X"/></w:rPr><w:t>2</w:t></w:r>
            <w:r><w:t>3</w:t></w:r></w:p></w:body></w:document>"#
        ),
    )?;
    let mut model = Model::default();
    let mut remaining = MAX_EXPANDED_BYTES;
    read(&Opc::open(&parts)?, 0..1, &mut model, &mut remaining)?;
    let id = model.order()[0];
    let issues = Document::new(model)?
        .snapshot()?
        .diagnostics(&BTreeMap::new())?;
    assert_eq!(issues.len(), 4);
    for (issue, (family, bytes)) in
        issues
            .iter()
            .zip([("A", 0..1), ("B", 1..4), ("C", 4..5), ("D", 6..7)])
    {
        assert_eq!(issue.kind, DiagnosticKind::MissingFont);
        assert_eq!(
            issue.location,
            Location::Text {
                object: id,
                bytes,
                family: family.into()
            }
        );
    }
    Ok(())
}

#[test]
fn text_finds_its_place_beside_content_that_is_no_text() -> Result<()> {
    let math = r#"<m:oMathPara xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><m:oMath><m:r><m:t>x</m:t></m:r></m:oMath></m:oMathPara>"#;
    let ruby = "<w:r><w:ruby><w:rubyPr/><w:rt><w:r><w:t>a</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>b</w:t></w:r></w:rubyBase></w:ruby></w:r>";
    let typed = r#"<w:r><w:t xml:space="preserve">1</w:t></w:r>"#;
    let w = Transitional.word();
    for (inner, expected) in [
        (math, format!("{typed}{math}")),
        (ruby, format!("{ruby}{typed}")),
    ] {
        let source = format!(
            r#"<w:document xmlns:w="{w}"><w:body><w:p w:rsidR="00000001">{inner}</w:p></w:body></w:document>"#
        );
        let output = rewrite(&source, Transitional, |tx, ids| {
            tx.replace_utf8(eoc_model::EditTarget::Object(ids[0]), &[(0..0, "1")])
        })?;
        assert_eq!(output, source.replace(inner, &expected));
        let again = load(&output, Transitional)?;
        assert_eq!(model_text(&again, again.order()[0])?, "1");
    }
    Ok(())
}

#[test]
fn text_with_an_effect_of_another_namespace_can_be_edited_and_keeps_it() -> Result<()> {
    let w = Transitional.word();
    let effect = r#"<x:glow x:rad="63500"><x:srgbClr x:val="FF0000"/></x:glow>"#;
    let source = format!(
        r#"<w:document xmlns:w="{w}" xmlns:x="http://schemas.microsoft.com/office/word/2010/wordml"><w:body><w:p><w:r><w:rPr>{effect}</w:rPr><w:t>abc</w:t></w:r></w:p></w:body></w:document>"#
    );
    let model = load(&source, Transitional)?;
    let id = model.order()[0];
    assert_eq!(model.capability(id)?, eoc_model::Capability::Editable);
    let named = model
        .diagnostics()
        .filter(|issue| issue.kind == DiagnosticKind::UnsupportedObject);
    assert_eq!(named.count(), 1);
    let target = eoc_model::EditTarget::Object;
    let typed = rewrite(&source, Transitional, |tx, ids| {
        tx.replace_utf8(target(ids[0]), &[(3..3, "d")])
    })?;
    assert!(typed.contains(effect) && typed.contains("abcd"));
    let bold = rewrite(&source, Transitional, |tx, ids| {
        let bold = eoc_model::Format {
            bold: Some(true),
            ..Default::default()
        };
        tx.set_text_format(ids[0], 1..2, bold)
    })?;
    assert_eq!(bold.matches(effect).count(), 3);
    assert_eq!(bold.matches("<w:bCs").count(), 1);
    Ok(())
}
