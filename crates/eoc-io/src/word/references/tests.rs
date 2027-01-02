mod across;
mod beside;
mod nested;

use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::{Conformance, DocumentApp, FileFormat, Package};
use eoc_model::{Capability, FieldCode, Object, SequenceAction};

const MAIN: &str = "word/document.xml";
const RELS: &str = "word/_rels/document.xml.rels";
const TARGET: &str = "https://example.invalid/a?x=1&y=2#A";
const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";

fn fixture(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Doc, class)?;
    let source = parts.text(MAIN)?.replace("<w:p/>", body).replace(
        "<w:document ",
        &format!(
            r#"<w:document xmlns:x="urn:test" xmlns:r="{}" "#,
            class.rel()
        ),
    );
    parts.set(MAIN, source)?;
    Ok(parts)
}

fn entry(bytes: Range<usize>, kind: ReferenceKind) -> TextReference {
    TextReference { bytes, kind }
}

fn field(instruction: &str) -> ReferenceKind {
    ReferenceKind::Field(BodyField {
        instruction: instruction.into(),
        locked: false,
        dirty: false,
    })
}

fn markup<'a>(book: &'a Package, path: &str) -> Result<&'a str> {
    std::str::from_utf8(book.part(path)?).map_err(|_| Error::InvalidXml)
}

fn assert_refs(model: &Model, index: usize, text: &str, refs: &[TextReference]) -> Result<()> {
    let id = model.order()[index];
    assert_eq!(model_text(model, id)?, text);
    assert_eq!(model.paragraph_properties(id)?.references, refs);
    Ok(())
}

#[test]
fn new_bookmarks_links_fields_and_index_entries_round_trip_in_visible_utf8_order() -> Result<()> {
    let text = format!("{OLD}1\t2\n3");
    let end = OLD.len();
    let references = vec![
        entry(0..end, ReferenceKind::Bookmark("A".into())),
        entry(0..end, ReferenceKind::Hyperlink(TARGET.into())),
        entry(end..end, ReferenceKind::IndexEntry("B".into())),
        entry(end..end + 1, field("SEQ A \\r 1")),
        entry(end + 2..end + 3, ReferenceKind::Hyperlink("#A".into())),
        entry(end + 2..end + 3, field("PAGEREF A \\h")),
        entry(end + 4..end + 5, field("PAGE")),
    ];
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let mut props = start.model().paragraph_properties(id)?.clone();
        props.references = references.clone();
        let edited = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph(text.clone()))?;
            tx.set_paragraph_properties(id, props)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let result = reopened.snapshot()?;
        assert_refs(result.model(), 0, &text, &references)?;
        assert_eq!(result.model().diagnostics().count(), 0);
        let xml = markup(&copy, MAIN)?;
        assert!(xml.contains(r#"w:anchor="A""#));
        assert!(xml.contains(r#"w:name="A""#));
        assert!(xml.contains("XE &quot;B&quot;"));
        let rels = xml::parse(markup(&copy, RELS)?)?;
        let edge = rels
            .descendants()
            .find(|n| n.attribute("Target") == Some(TARGET))
            .unwrap();
        assert_eq!(edge.attribute("TargetMode"), Some("External"));
        assert_eq!(
            edge.attribute("Type").unwrap(),
            format!("{}/hyperlink", class.rel())
        );
        let id = edge.attribute("Id").unwrap();
        assert!(xml.contains(&format!(r#"r:id="{id}""#)));
        let undo = doc.undo(edited.version())?;
        let (restored, _) = Package::open(&package.encode(&undo)?)?;
        assert_eq!(package.part(MAIN)?, restored.part(MAIN)?);
        assert!(!restored.parts().any(|part| part.name == RELS));
    }
    Ok(())
}

#[test]
fn simple_and_split_complex_field_results_change_without_rewriting_codes_or_run_attributes()
-> Result<()> {
    let body = r#"<w:p><w:r><w:t>A</w:t></w:r><w:r><w:fldChar w:fldCharType="begin" w:dirty="1"/></w:r>
        <w:r><w:instrText xml:space="preserve"> SE</w:instrText></w:r><w:r><w:instrText xml:space="preserve">Q A \* ARABIC </w:instrText></w:r>
        <w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r x:k="1"><w:t>9</w:t></w:r>
        <w:r><w:fldChar w:fldCharType="end"/></w:r><w:fldSimple w:instr=" REF A \h " w:fldLock="true"><w:r><w:t>2</w:t></w:r></w:fldSimple>
        <w:fldSimple w:instr=" XE &quot;A&quot; "/></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let sequence = BodyField {
            instruction: " SEQ A \\* ARABIC ".into(),
            dirty: true,
            locked: false,
        };
        assert_eq!(
            sequence.code(),
            Some(FieldCode::Sequence {
                name: "A",
                action: SequenceAction::Next
            })
        );
        let mut refs = vec![
            entry(1..2, ReferenceKind::Field(sequence)),
            entry(
                2..3,
                ReferenceKind::Field(BodyField {
                    instruction: " REF A \\h ".into(),
                    dirty: false,
                    locked: true,
                }),
            ),
            entry(3..3, ReferenceKind::IndexEntry("A".into())),
        ];
        assert_refs(base.model(), 0, "A92", &refs)?;
        assert_eq!(base.model().capability(id)?, Capability::Editable);
        refs[0].bytes = 1..3;
        refs[1].bytes = 3..4;
        refs[2].bytes = 4..4;
        let mut props = base.model().paragraph_properties(id)?.clone();
        props.references = refs.clone();
        let changed = doc.edit(base.version(), |tx| {
            tx.replace(id, Object::Paragraph("A102".into()))?;
            tx.set_paragraph_properties(id, props)
        })?;
        let (copy, opened) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(
            markup(&copy, MAIN)?,
            parts.text(MAIN)?.replace(">9<", ">10<")
        );
        assert_refs(opened.snapshot()?.model(), 0, "A102", &refs)?;
        let undo = doc.undo(changed.version())?;
        let (restored, _) = Package::open(&package.encode(&undo)?)?;
        assert_eq!(restored.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn insert_update_and_remove_automatic_and_custom_notes_preserving_unrelated_note_xml() -> Result<()>
{
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let mut props = start.model().paragraph_properties(id)?.clone();
        props.references = vec![
            entry(
                0..0,
                ReferenceKind::Footnote(Note {
                    citation: None,
                    body: format!("{OLD}\n1\t2"),
                    format: Default::default(),
                }),
            ),
            entry(
                OLD.len()..OLD.len(),
                ReferenceKind::Endnote(Note {
                    citation: Some("*".into()),
                    body: NEW.into(),
                    format: Default::default(),
                }),
            ),
        ];
        let first = doc.edit(start.version(), |tx| {
            tx.replace(id, Object::Paragraph(OLD.into()))?;
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&first)?)?;
        let check = reopened.snapshot()?;
        assert_refs(check.model(), 0, OLD, &props.references)?;
        let main = markup(&copy, MAIN)?;
        assert!(main.contains(r#"<w:footnoteReference w:id="1"/>"#));
        assert!(main.contains(r#"<w:endnoteReference w:id="1" w:customMarkFollows="1"/>"#));
        let foot = "word/footnotes1.xml";
        let end = "word/endnotes1.xml";
        assert!(markup(&copy, foot)?.contains("<w:footnoteRef/>"));
        assert!(!markup(&copy, end)?.contains("<w:endnoteRef/>"));
        let rels = xml::parse(markup(&copy, RELS)?)?;
        for part in ["footnotes", "endnotes"] {
            let kind = format!("{}/{part}", class.rel());
            let edge = rels
                .descendants()
                .find(|n| n.attribute("Type") == Some(kind.as_str()))
                .unwrap();
            assert_eq!(
                edge.attribute("Target").unwrap(),
                format!("/word/{part}1.xml")
            );
        }
        let id = check.model().order()[0];
        let left = copy.part(end)?.to_vec();
        props.references[0].kind = ReferenceKind::Footnote(Note {
            citation: None,
            body: NEW.into(),
            format: Default::default(),
        });
        let edited = reopened.edit(check.version(), |tx| {
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (updated, opened) = Package::open(&copy.encode(&edited)?)?;
        assert_eq!(copy.part(MAIN)?, updated.part(MAIN)?);
        assert_eq!(copy.part(RELS)?, updated.part(RELS)?);
        assert_eq!(updated.part(end)?, left);
        assert!(markup(&updated, foot)?.contains(NEW));
        assert!(!markup(&updated, foot)?.contains(OLD));
        let current = opened.snapshot()?;
        assert_refs(current.model(), 0, OLD, &props.references)?;
        let id = current.model().order()[0];
        props.references.clear();
        let deleted = opened.edit(current.version(), |tx| {
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (deleted, after) = Package::open(&updated.encode(&deleted)?)?;
        assert_refs(after.snapshot()?.model(), 0, OLD, &[])?;
        assert!(!markup(&deleted, foot)?.contains(NEW));
        assert!(!markup(&deleted, end)?.contains(NEW));
        assert!(!markup(&deleted, MAIN)?.contains("Reference"));
    }
    Ok(())
}

#[test]
fn toc_index_and_page_field_instructions_keep_switches_and_only_change_their_own_results()
-> Result<()> {
    let body = r#"<w:p><w:fldSimple w:instr="TOC \o &quot;1-4&quot; \h \z \n"><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>
        <w:p><w:fldSimple w:instr="INDEX"><w:r><w:t>2</w:t></w:r></w:fldSimple></w:p>
        <w:p><w:fldSimple w:instr="NUMPAGES"><w:r><w:t>3</w:t></w:r></w:fldSimple></w:p>
        <w:p><w:fldSimple w:instr="SECTIONPAGES"><w:r><w:t>4</w:t></w:r></w:fldSimple></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let ids = base.model().order();
        for (index, code) in [
            FieldCode::TableOfContents {
                first: 1,
                last: 4,
                pages: false,
            },
            FieldCode::Index,
            FieldCode::NumPages,
            FieldCode::SectionPages,
        ]
        .into_iter()
        .enumerate()
        {
            let refs = &base.model().paragraph_properties(ids[index])?.references;
            let ReferenceKind::Field(field) = &refs[0].kind else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(field.code(), Some(code));
        }
        let changed = doc.edit(base.version(), |tx| {
            tx.replace(ids[1], Object::Paragraph("7".into()))
        })?;
        let (copy, opened) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(
            markup(&copy, MAIN)?,
            parts.text(MAIN)?.replace(">2<", ">7<")
        );
        assert_refs(
            opened.snapshot()?.model(),
            1,
            "7",
            &[entry(0..1, field("INDEX"))],
        )?;
    }
    Ok(())
}

#[test]
fn edit_one_shared_note_without_touching_separator_or_the_other_reference() -> Result<()> {
    let body = r#"<w:p><w:r><w:footnoteReference w:id="8"/></w:r></w:p><w:p><w:r><w:footnoteReference w:id="8"/></w:r></w:p>"#;
    let separator = r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>"#;
    let other = format!(
        r#"<w:footnote w:id="8" x:k="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t>{OLD}</w:t></w:r></w:p></w:footnote>"#
    );
    for class in [Strict, Transitional] {
        let mut parts = fixture(class, body)?;
        let base = parts.clone();
        let xml = format!(
            r#"<w:footnotes xmlns:w="{}" xmlns:x="urn:test">{separator}{other}</w:footnotes>"#,
            class.word()
        );
        crate::opc::attach_word_xml(&Opc::open(&base)?, &mut parts, "footnotes", xml)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let mut props = base.model().paragraph_properties(id)?.clone();
        let prior = props.references.clone();
        assert_eq!(
            prior,
            [entry(
                0..0,
                ReferenceKind::Footnote(Note {
                    citation: None,
                    body: OLD.into(),
                    format: Default::default(),
                })
            )]
        );
        props.references[0].kind = ReferenceKind::Footnote(Note {
            citation: None,
            body: NEW.into(),
            format: Default::default(),
        });
        let changed = doc.edit(base.version(), |tx| {
            tx.set_paragraph_properties(id, props.clone())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let checked = reopened.snapshot()?;
        assert_refs(checked.model(), 0, "", &props.references)?;
        assert_refs(checked.model(), 1, "", &prior)?;
        let notes = markup(&copy, "word/footnotes1.xml")?;
        assert!(notes.contains(separator) && notes.contains(&other) && notes.contains(NEW));
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
        assert_eq!(markup(&copy, MAIN)?.matches(r#"w:id="8""#).count(), 1);
    }
    Ok(())
}

#[test]
fn unsupported_or_nested_fields_and_unresolved_notes_keep_their_original_xml() -> Result<()> {
    for class in [Strict, Transitional] {
        for (fragment, level, kept) in [
            (
                r#"<w:fldSimple w:instr="X"><w:r><w:t>1</w:t></w:r></w:fldSimple>"#,
                Capability::Editable,
                vec![entry(0..1, field("X"))],
            ),
            (
                r#"<w:r><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="separate"/><w:fldChar w:fldCharType="begin"/><w:instrText>PAGE</w:instrText><w:fldChar w:fldCharType="end"/><w:fldChar w:fldCharType="end"/></w:r>"#,
                Capability::Editable,
                vec![entry(
                    0..0,
                    ReferenceKind::Kept(eoc_model::KeptMarkup::Field),
                )],
            ),
            (
                r#"<w:r><w:endnoteReference w:id="9"/></w:r>"#,
                Capability::Preserve,
                Vec::new(),
            ),
        ] {
            let parts = fixture(class, &format!("<w:p>{fragment}</w:p><w:p/>"))?;
            let (package, doc) = Package::open(&parts.encode()?)?;
            let base = doc.snapshot()?;
            let ids = base.model().order();
            assert_eq!(base.model().capability(ids[0])?, level);
            assert_eq!(base.model().paragraph_properties(ids[0])?.references, kept);
            // Each of them is named, whether the text beside it can be edited or not.
            assert!(base.model().diagnostics().any(|d| {
                d.kind == eoc_model::DiagnosticKind::UnsupportedObject
                    && d.location.object() == Some(ids[0])
            }));
            let edited = doc.edit(base.version(), |tx| {
                tx.replace(ids[1], Object::Paragraph("2".into()))
            })?;
            let (copy, _) = Package::open(&package.encode(&edited)?)?;
            assert!(markup(&copy, MAIN)?.contains(fragment));
        }
    }
    Ok(())
}

#[test]
fn inherited_link_attributes_and_characters_outside_a_bookmark_survive_a_text_change() -> Result<()>
{
    let start = r#"<w:bookmarkStart w:id="6" w:name="B"/>"#;
    let stop = r#"<w:bookmarkEnd w:id="6"/>"#;
    let link = r#"<w:hyperlink w:anchor="B" x:k="1"><w:r><w:t>B</w:t></w:r></w:hyperlink>"#;
    let content =
        format!("<w:p><w:r><w:t>1</w:t></w:r>{start}<w:r><w:t>{OLD}</w:t></w:r>{stop}{link}</w:p>");
    for class in [Strict, Transitional] {
        let parts = fixture(class, &content)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let end = 1 + OLD.len();
        let target = 1 + NEW.len();
        assert_refs(
            base.model(),
            0,
            &format!("1{OLD}B"),
            &[
                entry(1..end, ReferenceKind::Bookmark("B".into())),
                entry(end..end + 1, ReferenceKind::Hyperlink("#B".into())),
            ],
        )?;
        let changed = doc.edit(base.version(), |tx| {
            tx.replace(id, Object::Paragraph(format!("1{NEW}B")))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(markup(&copy, MAIN)?, parts.text(MAIN)?.replace(OLD, NEW));
        assert_refs(
            reopened.snapshot()?.model(),
            0,
            &format!("1{NEW}B"),
            &[
                entry(1..target, ReferenceKind::Bookmark("B".into())),
                entry(target..target + 1, ReferenceKind::Hyperlink("#B".into())),
            ],
        )?;
        let mut props = changed.model().paragraph_properties(id)?.clone();
        props.references.clear();
        let clear = doc.edit(changed.version(), |tx| {
            tx.set_paragraph_properties(id, props)
        })?;
        assert_eq!(package.encode(&clear), Err(Error::Unrepresentable));
    }
    Ok(())
}

#[test]
fn note_formatting_and_separators_are_read_kept_and_copied_with_the_note() -> Result<()> {
    use eoc_model::{Format, LineSpacing};
    for class in [Strict, Transitional] {
        let (w, r) = (class.word(), class.rel());
        let mut parts = fixture(
            class,
            r#"<w:p><w:r><w:t>A</w:t></w:r><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:p><w:p><w:r><w:t>B</w:t></w:r></w:p>"#,
        )?;
        parts.add(RELS, format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="f" Type="{r}/footnotes" Target="footnotes.xml"/><Relationship Id="s" Type="{r}/styles" Target="styles.xml"/><Relationship Id="t" Type="{r}/settings" Target="settings.xml"/></Relationships>"#
        ))?;
        // Word takes only the separators that the settings name.
        parts.add("word/settings.xml", format!(
            r#"<w:settings xmlns:w="{w}"><w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr></w:settings>"#
        ))?;
        parts.add("word/styles.xml", format!(
            r#"<w:styles xmlns:w="{w}"><w:docDefaults><w:pPrDefault><w:pPr><w:spacing w:line="400" w:lineRule="exact"/></w:pPr></w:pPrDefault></w:docDefaults>
            <w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="N"><w:name w:val="footnote text"/><w:basedOn w:val="a"/><w:pPr><w:spacing w:line="240" w:lineRule="exact"/></w:pPr><w:rPr><w:sz w:val="16"/></w:rPr></w:style>
            <w:style w:type="paragraph" w:styleId="S"><w:name w:val="rule"/><w:pPr><w:spacing w:line="200" w:lineRule="exact"/></w:pPr></w:style></w:styles>"#
        ))?;
        let foot = "word/footnotes.xml";
        parts.add(foot, format!(
            r#"<w:footnotes xmlns:w="{w}"><w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:pStyle w:val="S"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>
            <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
            <w:footnote w:id="1"><w:p><w:pPr><w:pStyle w:val="N"/></w:pPr><w:r><w:footnoteRef/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>2</w:t></w:r></w:p><w:p><w:pPr><w:pStyle w:val="N"/><w:jc w:val="center"/></w:pPr><w:r><w:t>3</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        ))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let model = base.model();
        let settings = model.word_settings();
        assert_eq!(settings.normal_style.as_deref(), Some("a"));
        let line =
            |rules: &[eoc_model::NoteRule]| rules.iter().map(|r| r.flow.line).collect::<Vec<_>>();
        let rules = &settings.note_rules;
        assert_eq!(line(&rules.footnote), [Some(LineSpacing::Exact(200))]);
        assert_eq!(
            line(&rules.footnote_continuation),
            [Some(LineSpacing::Exact(400))]
        );
        assert!(rules.endnote.is_empty() && rules.endnote_continuation.is_empty());
        let &[first, second] = model.order().to_vec().as_slice() else {
            return Err(Error::InvalidPackage);
        };
        let references = model.paragraph_properties(first)?.references.clone();
        let ReferenceKind::Footnote(note) = &references[0].kind else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(note.body, "12\n3");
        let paragraphs = &note.format.paragraphs;
        assert_eq!(
            paragraphs.iter().map(|p| p.start).collect::<Vec<_>>(),
            [0, 3]
        );
        assert!(paragraphs.iter().all(|p| p.style.as_deref() == Some("N")));
        assert_eq!(paragraphs[1].alignment, Some(eoc_model::Alignment::Center));
        assert_eq!(note.format.runs[0].bytes, 1..2);
        assert_eq!(
            note.format.runs[0].format,
            Format {
                bold: Some(true),
                ..Format::default()
            }
        );
        let (_, flow, format) = model.resolved_note(&paragraphs[0])?;
        assert_eq!(flow.line, Some(LineSpacing::Exact(240)));
        assert_eq!(format.font_size_hundredths_pt.map(|n| n.get()), Some(800));

        let edited = doc.edit(base.version(), |tx| {
            let mut properties = tx.model().paragraph_properties(second)?.clone();
            properties.references = vec![entry(1..1, references[0].kind.clone())];
            tx.set_paragraph_properties(second, properties)
        })?;
        let (copy, opened) = Package::open(&package.encode(&edited)?)?;
        let saved = opened.snapshot()?;
        for index in 0..2 {
            let id = saved.model().order()[index];
            assert_eq!(
                saved.model().paragraph_properties(id)?.references[0].kind,
                references[0].kind
            );
        }
        let original = parts.text(foot)?;
        let written = markup(&copy, foot)?;
        assert!(written.starts_with(original.strip_suffix("</w:footnotes>").unwrap()));
        assert_eq!(written.matches(r#"w:val="N""#).count(), 4);
    }
    Ok(())
}

#[test]
fn a_note_goes_with_the_last_paragraph_that_refers_to_it() -> Result<()> {
    let reference = |kind: &str, id: u32| {
        format!(
            r#"<w:p><w:r><w:t>{OLD}</w:t></w:r><w:r><w:{kind}Reference w:id="{id}"/></w:r></w:p>"#
        )
    };
    let body = [
        reference("footnote", 1),
        reference("footnote", 2),
        reference("footnote", 2),
        reference("endnote", 1),
    ]
    .concat();
    let note = |kind: &str, id: u32| {
        format!(
            r#"<w:{kind} w:id="{id}"><w:p w:rsidR="00A1"><w:pPr><w:pStyle w:val="N"/></w:pPr><w:r><w:{kind}Ref/></w:r><w:r><w:t xml:space="preserve"> {NEW}</w:t></w:r></w:p></w:{kind}>"#
        )
    };
    let cell = format!("<w:tbl><w:tr><w:tc>{body}</w:tc></w:tr></w:tbl><w:p/>");
    // Paragraphs of a cell lose their notes like those of the body.
    for (class, body, in_cell) in [
        (Strict, &body, false),
        (Transitional, &body, false),
        (Strict, &cell, true),
        (Transitional, &cell, true),
    ] {
        let mut parts = fixture(class, body)?;
        for (kind, ids) in [("footnote", &[1, 2][..]), ("endnote", &[1])] {
            let base = parts.clone();
            let notes: String = ids.iter().map(|&id| note(kind, id)).collect();
            let xml = format!(
                r#"<w:{kind}s xmlns:w="{}"><w:{kind} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:{kind}>{notes}</w:{kind}s>"#,
                class.word()
            );
            crate::opc::attach_word_xml(&Opc::open(&base)?, &mut parts, &format!("{kind}s"), xml)?;
        }
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let blocks = |model: &Model| -> Result<Vec<eoc_model::ObjectId>> {
            Ok(if in_cell {
                let table = model.order()[0];
                let (row, column) = (0, 0);
                model
                    .story(eoc_model::CellAddress { table, row, column })?
                    .to_vec()
            } else {
                model.order().to_vec()
            })
        };
        let ids = blocks(base.model())?;
        assert_eq!(ids.len(), 4);
        for (gone, foot, end) in [
            (&[0][..], &[2][..], &[1][..]),
            (&[1], &[1, 2], &[1]),
            (&[1, 2], &[1], &[1]),
            (&[3], &[1, 2], &[]),
        ] {
            let changed = doc.edit(doc.snapshot()?.version(), |tx| {
                gone.iter().try_for_each(|&i| tx.remove(ids[i]).map(drop))
            })?;
            let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
            let left = blocks(reopened.snapshot()?.model())?;
            assert_eq!(left.len(), 4 - gone.len());
            for (kind, left) in [("footnote", foot), ("endnote", end)] {
                let xml = markup(&copy, &format!("word/{kind}s1.xml"))?;
                assert!(xml.contains(r#"w:type="separator""#));
                assert_eq!(xml.matches(NEW).count(), left.len());
                for &id in left {
                    assert!(xml.contains(&note(kind, id)));
                }
            }
            doc.undo(changed.version())?;
        }
    }
    Ok(())
}

/// Word draws a line of its own when the settings name no separator, and text instead of a line where there is some.
#[test]
fn separators_that_the_settings_do_not_name_are_ignored_and_their_text_is_named() -> Result<()> {
    use eoc_model::{LineSpacing, UnreadKind};
    let class = Transitional;
    let (w, r) = (class.word(), class.rel());
    for (named, content, blank, unread) in [
        (false, "<w:t>Own</w:t>", false, 0),
        (true, "<w:t>Own</w:t>", true, 1),
        (true, "<w:t></w:t>", true, 0),
        (true, "<w:separator/>", false, 0),
    ] {
        let mut parts = fixture(
            class,
            r#"<w:p><w:r><w:t>A</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>"#,
        )?;
        parts.add(RELS, format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="f" Type="{r}/footnotes" Target="footnotes.xml"/><Relationship Id="t" Type="{r}/settings" Target="settings.xml"/></Relationships>"#
        ))?;
        let list = if named {
            r#"<w:footnotePr><w:footnote w:id="-1"/></w:footnotePr>"#
        } else {
            ""
        };
        parts.add(
            "word/settings.xml",
            format!(r#"<w:settings xmlns:w="{w}">{list}</w:settings>"#),
        )?;
        parts.add("word/footnotes.xml", format!(
            r#"<w:footnotes xmlns:w="{w}"><w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:line="200" w:lineRule="exact"/><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:sz w:val="48"/></w:rPr>{content}</w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t>1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        ))?;
        let (_, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let [rule] = base.model().word_settings().note_rules.footnote.as_slice() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(rule.blank, blank);
        let line = if named {
            LineSpacing::Exact(200)
        } else {
            LineSpacing::Auto(240)
        };
        assert_eq!(rule.flow.line, Some(line));
        assert_eq!(
            rule.alignment,
            named.then_some(eoc_model::Alignment::Center)
        );
        let size = rule.format.font_size_hundredths_pt.map(|size| size.get());
        assert_eq!(size == Some(2400), named && !blank);
        let items = base.model().unread();
        assert_eq!(items.len(), unread);
        assert!(items.iter().all(|item| item.kind == UnreadKind::Note));
    }
    Ok(())
}
