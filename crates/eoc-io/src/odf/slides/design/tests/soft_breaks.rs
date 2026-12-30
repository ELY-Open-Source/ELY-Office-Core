use super::*;
use eoc_model::{AnimationBuild, AnimationEffect, SlideAnimation};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const SMIL: &str = "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0";

fn native(profile: OdfVersion, styles: &str, text: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, profile)?;
    let automatic = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:style="{STYLE}" xmlns:fo="{FO}">{styles}</office:automatic-styles><office:body>"#
    );
    let page = format!(
        r#"<draw:page draw:master-page-name="Default"><draw:frame svg:width="5cm" svg:height="3cm"><draw:text-box>{text}</draw:text-box></draw:frame></draw:page>"#
    );
    let content = parts
        .text(CONTENT)?
        .replace("<office:body>", &automatic)
        .replace(crate::odf::slides::blank(), &page);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

fn check_xml(parts: &Parts, counts: &[usize]) -> Result<()> {
    let doc = parse(parts.text(CONTENT)?)?;
    let container = doc
        .descendants()
        .find(|n| n.has_tag_name((DRAW, "text-box")))
        .unwrap();
    let actual = paragraphs(container)
        .into_iter()
        .map(|p| {
            p.descendants()
                .filter(|n| n.has_tag_name((TEXT, "line-break")))
                .count()
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, counts);
    Ok(())
}

#[test]
fn numbering_and_spacing_are_physical_and_a_styled_span_can_include_consecutive_breaks()
-> Result<()> {
    let levels = flow::levels::xml(&list().levels)?;
    let styles = format!(
        r#"<text:list-style s:name="L">{levels}</text:list-style>
<s:style s:name="P" s:family="paragraph"><s:paragraph-properties fo:text-align="end" fo:margin-top="3pt" fo:margin-bottom="5pt"/></s:style>
<s:style s:name="T" s:family="text"><s:text-properties fo:font-weight="bold"/></s:style>"#
    );
    let body = r#"<text:list text:style-name="L" xml:id="L1"><text:list-item text:start-value="3">
<text:p text:style-name="P"><text:span text:style-name="T">EOC<text:line-break/><text:line-break/>形式</text:span></text:p>
</text:list-item></text:list><text:p text:style-name="P">1<text:line-break/></text:p>"#;
    for version in PROFILES {
        let source = native(version, &styles, body)?;
        let (pkg, doc) = Package::open(&source.encode()?)?;
        let before = doc.snapshot()?;
        let model = before.model();
        let id = model.order()[0];
        let design = model.box_design(id)?.unwrap();
        assert_eq!(design.soft_breaks, BTreeSet::from([1, 2, 4]));
        assert_eq!(
            design.paragraphs.keys().copied().collect::<Vec<_>>(),
            [0, 3]
        );
        assert_eq!(design.paragraphs[&0].flow.numbering, Some(list()));
        assert_eq!(design.paragraphs[&0].flow.before, Some(60));
        assert_eq!(design.paragraphs[&0].flow.after, Some(100));
        let resolved = model.effective_box(id)?;
        assert_eq!(resolved.text(), "EOC\n\n形式\n1\n");
        assert_eq!(resolved.paragraphs.len(), 5);
        assert_eq!(resolved.paragraphs[0].flow.after, Some(0));
        assert_eq!(resolved.paragraphs[2].flow.after, Some(100));
        for &index in &[1, 2, 4] {
            let item = &resolved.paragraphs[index];
            assert_eq!(item.alignment, Alignment::End);
            assert_eq!(item.flow.before, Some(0));
            assert_eq!(item.flow.numbering, None);
            assert!(item.flow.suppress_numbering);
        }
        assert_eq!(model.text_formats(id)?.len(), 1);
        assert_eq!(model.text_formats(id)?[0].bytes, 0..11);
        let edited = doc.edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(5..11, "形势")])?;
            tx.set_text_format(
                id,
                0..11,
                Format {
                    bold: Some(true),
                    italic: Some(true),
                    ..Default::default()
                },
            )
        })?;
        let bytes = pkg.encode(&edited)?;
        let saved = Parts::read(&bytes)?;
        check_xml(&saved, &[2, 1])?;
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        let current = reopened.model();
        let target = current.order()[0];
        assert_eq!(current.box_design(target)?, Some(design));
        assert_eq!(
            current.effective_box(target)?,
            edited.model().effective_box(id)?
        );
        assert_eq!(
            current.text_formats(target)?,
            edited.model().text_formats(id)?
        );
        let undone = doc.undo(edited.version())?;
        assert_eq!(
            Parts::read(&pkg.encode(&undone)?)?.text(CONTENT)?,
            source.text(CONTENT)?
        );
    }
    Ok(())
}

#[test]
fn unstyled_new_lines_are_hard_and_formatting_alone_never_turns_them_into_breaks() -> Result<()> {
    for version in PROFILES {
        let (package, doc) = Package::create(crate::FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let plain = doc.edit(start.version(), |tx| {
            tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 1_800_000,
                    height_emu: 1_080_000,
                    shape: Shape::TextBox("1\n2\n3".into()),
                },
            )?;
            Ok(())
        })?;
        let bytes = package.encode(&plain)?;
        check_xml(&Parts::read(&bytes)?, &[0, 0, 0])?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        assert!(
            start
                .model()
                .box_design(id)?
                .is_none_or(|d| d.soft_breaks.is_empty())
        );
        let style = Format {
            bold: Some(true),
            ..Default::default()
        };
        let unsafe_run = doc.edit(start.version(), |tx| {
            tx.set_text_format(id, 0..3, style.clone())
        })?;
        assert!(matches!(
            package.encode(&unsafe_run),
            Err(Error::Unrepresentable)
        ));
        let marked = doc.edit(unsafe_run.version(), |tx| {
            let mut design = tx.model().box_design(id)?.cloned().unwrap_or_default();
            design.soft_breaks.insert(1);
            tx.set_box_design(id, design)
        })?;
        let bytes = package.encode(&marked)?;
        check_xml(&Parts::read(&bytes)?, &[1, 0])?;
        let (package, doc) = Package::open(&bytes)?;
        let old = doc.snapshot()?;
        let id = old.model().order()[0];
        assert_eq!(
            old.model().box_design(id)?.unwrap().soft_breaks,
            BTreeSet::from([1])
        );
        assert_eq!(
            old.model().text_formats(id)?,
            [TextFormat {
                bytes: 0..3,
                format: style
            }]
        );
        let changed = doc.edit(old.version(), |tx| {
            tx.set_text_format(id, 0..3, Format::default())?;
            let mut design = tx.model().box_design(id)?.unwrap().clone();
            design.soft_breaks.clear();
            tx.set_box_design(id, design)
        })?;
        let bytes = package.encode(&changed)?;
        check_xml(&Parts::read(&bytes)?, &[0, 0, 0])?;
        let result = Package::open(&bytes)?.1.snapshot()?;
        let model = result.model();
        assert_eq!(model.effective_box(model.order()[0])?.text(), "1\n2\n3");
    }
    Ok(())
}

#[test]
fn a_hard_insertion_moves_manual_breaks_and_deleting_one_releases_just_that_mark() -> Result<()> {
    for version in PROFILES {
        let source = native(
            version,
            "",
            r#"<text:p>1<text:line-break/>2<text:line-break/>3</text:p>"#,
        )?;
        let (pkg, doc) = Package::open(&source.encode()?)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let inserted = doc.edit(initial.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..0, "0\n")])
        })?;
        let bytes = pkg.encode(&inserted)?;
        check_xml(&Parts::read(&bytes)?, &[0, 2])?;
        let (pkg, doc) = Package::open(&bytes)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        assert_eq!(
            initial.model().box_design(id)?.unwrap().soft_breaks,
            BTreeSet::from([2, 3])
        );
        let deleted = doc.edit(initial.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(3..4, "")])
        })?;
        let bytes = pkg.encode(&deleted)?;
        check_xml(&Parts::read(&bytes)?, &[0, 1])?;
        let final_state = Package::open(&bytes)?.1.snapshot()?;
        let model = final_state.model();
        let id = model.order()[0];
        assert_eq!(
            model.box_design(id)?.unwrap().soft_breaks,
            BTreeSet::from([2])
        );
        assert_eq!(model.effective_box(id)?.text(), "0\n12\n3");
    }
    Ok(())
}

fn animated_paragraphs(version: OdfVersion, styles: &str) -> Result<Vec<u8>> {
    let original = native(
        version,
        styles,
        r#"<text:p xml:id="P1">EOC<text:line-break/>形式</text:p><text:p xml:id="P2">7</text:p>"#,
    )?;
    let (pkg, doc) = Package::open(&original.encode()?)?;
    let start = doc.snapshot()?;
    let page = start.model().slides()[0];
    let id = start.model().order()[0];
    let with_effect = doc.edit(start.version(), |tx| {
        let mut event = SlideAnimation::new(id, AnimationEffect::Appear);
        event.build = AnimationBuild::Paragraph(1);
        tx.set_slide_animations(page, vec![event])
    })?;
    pkg.encode(&with_effect)
}

#[test]
fn unsupported_columns_preserve_manual_breaks_and_the_animated_paragraph() -> Result<()> {
    let styles = r#"<s:style s:name="G" s:family="graphic"><s:graphic-properties>
<s:columns fo:column-count="2"><s:column s:rel-width="1*"/><s:column s:rel-width="1*"/></s:columns>
</s:graphic-properties></s:style>"#;
    for version in PROFILES {
        let mut source = Parts::read(&animated_paragraphs(version, styles)?)?;
        let content = source
            .text(CONTENT)?
            .replace("<draw:frame ", r#"<draw:frame draw:style-name="G" "#);
        source.set(CONTENT, content.clone())?;
        let (pkg, doc) = Package::open(&source.encode()?)?;
        let before = doc.snapshot()?;
        let model = before.model();
        let id = model.order()[0];
        assert_eq!(model.capability(id)?, eoc_model::Capability::Preserve);
        assert_eq!(
            model.box_design(id)?.unwrap().soft_breaks,
            BTreeSet::from([1])
        );
        let [event] = model.slide_animations(model.slides()[0])? else {
            panic!()
        };
        assert_eq!(
            (event.target, event.build),
            (id, AnimationBuild::Paragraph(1))
        );
        assert_eq!(
            model.animation_paragraphs(id)?.collect::<Vec<_>>(),
            [(0..10, 0), (11..12, 0)]
        );
        let edit = doc.edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(11..12, "8")])
        });
        assert!(matches!(
            edit,
            Err(eoc_model::ModelError::Restricted { .. })
        ));
        assert_eq!(Parts::read(&pkg.encode(&before)?)?.text(CONTENT)?, content);
    }
    Ok(())
}

#[test]
fn animation_anchors_remain_on_physical_paragraphs_and_a_count_change_is_rejected() -> Result<()> {
    for version in PROFILES {
        let bytes = animated_paragraphs(version, "")?;
        check_xml(&Parts::read(&bytes)?, &[1, 0])?;
        let (pkg, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        let edited = doc.edit(state.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(4..10, "形势"), (11..12, "8")])
        })?;
        let bytes = pkg.encode(&edited)?;
        let parts = Parts::read(&bytes)?;
        check_xml(&parts, &[1, 0])?;
        let xml = parse(parts.text(CONTENT)?)?;
        for (anchor, line) in [("P1", "EOC\n形势"), ("P2", "8")] {
            let p = xml
                .descendants()
                .find(|n| n.attribute((XML, "id")) == Some(anchor))
                .unwrap();
            assert!(p.has_tag_name((TEXT, "p")));
            assert_eq!(text::read(p, MAX_EXPANDED_BYTES)?, line);
        }
        assert!(
            xml.descendants()
                .any(|n| n.attribute((SMIL, "targetElement")) == Some("P2"))
        );
        let result = Package::open(&bytes)?.1.snapshot()?;
        let model = result.model();
        let id = model.order()[0];
        assert_eq!(
            model.box_design(id)?.unwrap().soft_breaks,
            BTreeSet::from([1])
        );
        assert_eq!(model.effective_box(id)?.text(), "EOC\n形势\n8");
        let [event] = model.slide_animations(model.slides()[0])? else {
            panic!()
        };
        assert_eq!(
            (event.target, event.build),
            (id, AnimationBuild::Paragraph(1))
        );
        let current = edited.model().order()[0];
        let extra = doc.edit(edited.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(current), &[(0..0, "1\n")])
        })?;
        assert!(matches!(pkg.encode(&extra), Err(Error::Unrepresentable)));
        assert_eq!(
            Parts::read(&pkg.encode(&edited)?)?.text(CONTENT)?,
            parts.text(CONTENT)?
        );
    }
    Ok(())
}
