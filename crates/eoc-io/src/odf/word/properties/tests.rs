use eoc_model::{DiagnosticKind, Document, EditTarget, Location, Object};

use super::*;
use crate::odf::INDEX;
use crate::{OdfVersion, Package};

fn parts(body: &str, automatic: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
    let source = parts
        .text(CONTENT)?
        .replace("<office:body>", &format!("{automatic}<office:body>"))
        .replace(
            "<office:text>",
            &format!(r#"<office:text xmlns:t="{TEXT}" xmlns:x="urn:x">"#),
        )
        .replace("<text:p/>", body);
    parts.set(CONTENT, source)?;
    Ok(parts)
}

fn open(body: &str, automatic: &str) -> Result<(Package, Document)> {
    Package::open(&parts(body, automatic)?.encode()?)
}

fn format(level: u32, alignment: Option<Alignment>) -> ParagraphFormat {
    ParagraphFormat {
        heading_level: NonZeroU32::new(level),
        alignment,
    }
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Default::default()
    }
}

#[test]
fn heading_changes_retain_default_levels_extensions_and_empty_elements() -> Result<()> {
    let body = r#"<t:h x:k='1'>1</t:h><t:p xml:id='A'>2<x:z x:k='2'/>3</t:p><t:h t:outline-level='2' x:k='3'>4</t:h><t:p/><t:h t:outline-level="3">5</t:h>"#;
    let (package, doc) = open(body, "")?;
    let first = doc.snapshot()?;
    let ids = first.model().order();
    assert_eq!(first.model().paragraph_format(ids[0])?, format(1, None));
    assert_eq!(first.model().paragraph_format(ids[1])?, format(0, None));
    assert_eq!(first.model().paragraph_format(ids[2])?, format(2, None));
    let levels = [0, 2, 7, 1, 0];
    let edited = doc.edit(first.version(), |tx| {
        for (&id, level) in ids.iter().zip(levels) {
            tx.set_paragraph_format(id, format(level, None))?;
        }
        Ok(())
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let source = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(source.contains("<t:p x:k='1'>1</t:p>"));
    assert!(source.contains("xml:id='A'>2<x:z x:k='2'/>3</t:h>"));
    assert!(source.contains("<t:h t:outline-level='7' x:k='3'>4</t:h>"));
    assert!(source.contains("<t:p>5</t:p>"));
    assert!(!source.contains("automatic-styles"));
    let snapshot = reopened.snapshot()?;
    let model = snapshot.model();
    for (&id, level) in model.order().iter().zip(levels) {
        assert_eq!(model.paragraph_format(id)?, format(level, None));
    }
    let original = doc.undo(edited.version())?;
    let (undone, _) = Package::open(&package.encode(&original)?)?;
    assert_eq!(undone.part(CONTENT)?, package.part(CONTENT)?);
    Ok(())
}

#[test]
fn shared_automatic_style_is_copied_with_other_properties_and_can_clear_alignment() -> Result<()> {
    let shared = r#"<s:style s:family='paragraph' s:name='A'><s:paragraph-properties f:margin-left='2cm' f:text-align='end'/><s:text-properties f:font-family='A'/></s:style>"#;
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{shared}<!--1--></office:automatic-styles>"#
    );
    let unchanged = r#"<text:p text:style-name='A'>2</text:p>"#;
    let (package, doc) = open(
        &format!("<text:p text:style-name='A'>1</text:p>{unchanged}"),
        &auto,
    )?;
    let first = doc.snapshot()?;
    let id = first.model().order()[0];
    assert_eq!(
        first.model().paragraph_format(id)?,
        format(0, Some(Alignment::End))
    );
    let edited = doc.edit(first.version(), |tx| {
        tx.set_paragraph_format(id, format(2, Some(Alignment::Center)))
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let source = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(source.contains(&format!("{shared}<!--1-->")));
    assert!(source.contains(unchanged));
    assert!(source.contains("f:margin-left='2cm' f:text-align='center'"));
    assert_eq!(source.matches("f:font-family='A'").count(), 2);
    let snapshot = reopened.snapshot()?;
    let model = snapshot.model();
    let ids = model.order();
    assert_eq!(
        model.paragraph_format(ids[0])?,
        format(2, Some(Alignment::Center))
    );
    assert_eq!(
        model.paragraph_format(ids[1])?,
        format(0, Some(Alignment::End))
    );
    let cleared = reopened.edit(snapshot.version(), |tx| {
        tx.set_paragraph_format(ids[0], format(2, None))
    })?;
    let (out, next) = Package::open(&copy.encode(&cleared)?)?;
    let source = std::str::from_utf8(out.part(CONTENT)?).unwrap();
    assert_eq!(source.matches("f:margin-left='2cm'").count(), 3);
    let current = next.snapshot()?;
    assert_eq!(
        current
            .model()
            .paragraph_format(current.model().order()[0])?,
        format(2, None)
    );
    Ok(())
}

#[test]
fn text_overrides_preserve_entities_nested_styles_and_unknown_nodes() -> Result<()> {
    let shared = r#"<s:style s:family="text" s:name="A"><s:text-properties f:font-family="A" f:font-weight="bold"/></s:style>"#;
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{shared}</office:automatic-styles>"#
    );
    let body = r#"<t:p><t:span t:style-name='A'>&#49;2<t:span>34初</t:span>&#54;</t:span></t:p><t:p>1<x:z x:k='A'/>2</t:p><t:p>&#51;</t:p>"#;
    let (package, doc) = open(body, &auto)?;
    let before = doc.snapshot()?;
    let ids = before.model().order();
    let font = Format {
        font_family: Some("EOCMissingFontFixture".into()),
        bold: Some(false),
        italic: Some(true),
        color_rgb: Some([1, 2, 0xab]),
        font_size_hundredths_pt: NonZeroU32::new(1234),
        ..Default::default()
    };
    let edited = doc.edit(before.version(), |tx| {
        tx.set_text_format(ids[0], 1..7, font.clone())?;
        tx.set_text_format(ids[1], 0..2, font)
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let source = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    for piece in [
        shared,
        "<t:span t:style-name='A'>&#49;",
        "&#54;</t:span>",
        "<x:z x:k='A'/>",
        "<t:p>&#51;</t:p>",
    ] {
        assert!(source.contains(piece));
    }
    let xml = xml::parse(source)?;
    let styles = xml
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "text-properties")))
        .collect::<Vec<_>>();
    assert_eq!(styles.len(), 2);
    let style = styles[1];
    for (key, expected) in [
        ("font-family", "'EOCMissingFontFixture'"),
        ("font-size", "12.34pt"),
        ("font-style", "italic"),
        ("font-weight", "normal"),
    ] {
        assert_eq!(style.attribute((FO, key)), Some(expected));
        for suffix in ["asian", "complex"] {
            let name = format!("{key}-{suffix}");
            assert_eq!(style.attribute((STYLE, name.as_str())), Some(expected));
        }
    }
    assert_eq!(style.attribute((FO, "color")), Some("#0102AB"));
    let current = reopened.snapshot()?;
    let model = current.model();
    let ids = model.order();
    assert_eq!(paragraph(model, ids[0])?, "1234初6");
    assert_eq!(paragraph(model, ids[1])?, "12");
    assert_eq!(
        model.text_formats(ids[0])?,
        edited.model().text_formats(edited.model().order()[0])?
    );
    assert_eq!(
        model.text_formats(ids[1])?,
        edited.model().text_formats(edited.model().order()[1])?
    );
    let diagnostics = current.diagnostics(&Default::default())?;
    for (object, bytes, family) in [
        (ids[0], 0..1, "A"),
        (ids[0], 1..7, "EOCMissingFontFixture"),
        (ids[0], 7..8, "A"),
        (ids[1], 0..2, "EOCMissingFontFixture"),
    ] {
        assert!(
            diagnostics
                .iter()
                .any(|d| d.kind == DiagnosticKind::MissingFont
                    && d.location
                        == Location::Text {
                            object,
                            bytes: bytes.clone(),
                            family: family.into()
                        })
        );
    }
    Ok(())
}

#[test]
fn folded_spaces_split_repetition_and_controls_keep_their_visible_ranges() -> Result<()> {
    let body = r#"<t:p xmlns:text="urn:x">  &#49;&#32;  <t:span>  2</t:span><t:s t:c='4'/><t:tab/><t:line-break/>3</t:p>"#;
    let (package, doc) = open(body, "")?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let value = "1 2    \t\n3";
    assert_eq!(paragraph(initial.model(), id)?, value);
    let edited = doc.edit(initial.version(), |tx| {
        tx.set_text_format(id, 1..5, bold())?;
        tx.set_text_format(id, 6..9, bold())
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let source = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(source.contains("  &#49;<text:span"));
    assert!(source.contains("&#32;  </text:span>"));
    assert!(source.contains("<t:tab/></text:span>"));
    assert!(source.contains("<t:line-break/></text:span>"));
    let tree = xml::parse(source)?;
    let counts = tree
        .descendants()
        .filter(|n| n.has_tag_name((TEXT, "s")))
        .map(|n| n.attribute((TEXT, "c")).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(counts, ["2", "1", "1"]);
    let snapshot = reopened.snapshot()?;
    assert_eq!(
        paragraph(snapshot.model(), snapshot.model().order()[0])?,
        value
    );
    Ok(())
}

#[test]
fn properties_follow_replacements_and_inserted_paragraphs_after_structural_checks() -> Result<()> {
    let (package, doc) = open(
        "<text:p><text:span>12</text:span><text:span>34</text:span></text:p>",
        "<office:automatic-styles/>",
    )?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(1..3, "初")])?;
        tx.set_text_format(id, 1..4, bold())?;
        let new = tx.insert(Object::Paragraph("5".into()))?;
        tx.set_paragraph_format(new, format(3, Some(Alignment::Justify)))?;
        tx.set_text_format(new, 0..1, bold())
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let source = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(source.contains(">初</text:span></text:span><text:span>4</text:span>"));
    assert!(source.contains(">5</text:span></text:h>"));
    assert_eq!(source.matches("style:family=\"text\"").count(), 1);
    let snapshot = reopened.snapshot()?;
    let model = snapshot.model();
    let ids = model.order();
    assert_eq!(paragraph(model, ids[0])?, "1初4");
    assert_eq!(paragraph(model, ids[1])?, "5");
    assert_eq!(
        model.paragraph_format(ids[1])?,
        format(3, Some(Alignment::Justify))
    );
    Ok(())
}

#[test]
fn named_parent_and_reserved_references_are_not_overwritten() -> Result<()> {
    let mut original = parts(
        r#"<text:p text:style-name="EOC1">1</text:p><text:p text:style-name="EOC2">2</text:p>"#,
        "",
    )?;
    let sheet = format!(
        r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" o:version="1.4"><o:styles><s:style s:family="paragraph" s:name="EOC1"/><s:style s:family="text" s:name="EOC3"/></o:styles></o:document-styles>"#
    );
    original.add(STYLES, sheet.clone())?;
    let manifest = original.text(INDEX)?.replace("</manifest:manifest>", r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#);
    original.set(INDEX, manifest)?;
    let (package, doc) = Package::open(&original.encode()?)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let changed = doc.edit(initial.version(), |tx| {
        tx.set_paragraph_format(id, format(0, Some(Alignment::Start)))
    })?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    let source = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(source.contains(r#"style:name="EOC4""#));
    assert!(source.contains(r#"style:parent-style-name="EOC1""#));
    assert!(source.contains(r#"<text:p text:style-name="EOC2">2</text:p>"#));
    assert_eq!(copy.part(STYLES)?, sheet.as_bytes());
    let snapshot = reopened.snapshot()?;
    let id = snapshot.model().order()[0];
    let cleared = reopened.edit(snapshot.version(), |tx| {
        tx.set_paragraph_format(id, ParagraphFormat::default())
    })?;
    let (out, next) = Package::open(&copy.encode(&cleared)?)?;
    let xml = std::str::from_utf8(out.part(CONTENT)?).unwrap();
    assert!(xml.contains(r#"<text:p text:style-name="EOC1">1</text:p>"#));
    assert_eq!(xml.matches("<style:style ").count(), 1);
    let current = next.snapshot()?;
    assert_eq!(
        current
            .model()
            .paragraph_format(current.model().order()[0])?,
        ParagraphFormat::default()
    );
    Ok(())
}

#[test]
fn ambiguous_styles_and_heading_numbering_refuse_lossy_edits() -> Result<()> {
    let p = r#"<text:p text:style-name="A">1</text:p>"#;
    let style = r#"<s:style s:family="paragraph" s:name="A"/>"#;
    let duplicate = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}">{style}{style}</office:automatic-styles>"#
    );
    let unknown = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}"><s:style s:family="paragraph" s:name="A" xml:id="A"><x:z xmlns:x="urn:x"/></s:style></office:automatic-styles>"#
    );
    for (body, auto) in [
        (p, duplicate.as_str()),
        (p, unknown.as_str()),
        (p, ""),
        (
            r#"<text:h text:outline-level="1" text:restart-numbering="true">1</text:h>"#,
            "",
        ),
    ] {
        let (package, doc) = open(body, auto)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let edited = doc.edit(initial.version(), |tx| {
            tx.set_paragraph_format(id, format(0, Some(Alignment::Center)))
        })?;
        assert_eq!(package.encode(&edited), Err(Error::Unrepresentable));
        let undone = doc.undo(edited.version())?;
        let (copy, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(copy.part(CONTENT)?, package.part(CONTENT)?);
    }
    Ok(())
}

#[test]
fn repeated_edits_reuse_exact_character_properties_after_reopening() -> Result<()> {
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}"><s:style s:family="text" s:name="A"><s:text-properties s:font-weight-asian="bold" f:font-weight="bold" s:font-weight-complex="bold"/></s:style></office:automatic-styles>"#
    );
    let (package, doc) = open("<text:p>1234</text:p>", &auto)?;
    let first = doc.snapshot()?;
    let id = first.model().order()[0];
    let edited = doc.edit(first.version(), |tx| tx.set_text_format(id, 1..3, bold()))?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let content = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(content.contains(&auto));
    assert!(
        content.contains(r#"<text:p>1<text:span text:style-name="A">23</text:span>4</text:p>"#)
    );
    let snapshot = reopened.snapshot()?;
    let id = snapshot.model().order()[0];
    let repeated = reopened.edit(snapshot.version(), |tx| {
        tx.set_text_format(id, 1..3, bold())
    })?;
    let (out, _) = Package::open(&copy.encode(&repeated)?)?;
    assert_eq!(out.part(CONTENT)?, copy.part(CONTENT)?);
    Ok(())
}

#[test]
fn clearing_middle_of_equal_runs_keeps_neighboring_entity_spelling_and_style_references()
-> Result<()> {
    let shared = r#"<s:style s:name="A" s:family="text"><s:text-properties f:font-weight="bold"/></s:style>"#;
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{shared}</office:automatic-styles>"#
    );
    let a = r#"<t:span t:style-name='A'>&#65;</t:span>"#;
    let b = r#"<t:span t:style-name='A'>&#x4E2D;</t:span>"#;
    let c = r#"<t:span t:style-name='A'>&#67;</t:span>"#;
    let body = format!("<t:p>{a}{b}{c}</t:p>");
    let (package, doc) = open(&body, &auto)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    assert_eq!(
        start.model().text_formats(id)?,
        &[TextFormat {
            bytes: 0..5,
            format: bold()
        }]
    );
    let edited = doc.edit(start.version(), |tx| {
        tx.set_text_format(id, 1..4, Format::default())
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let content = str::from_utf8(copy.part(CONTENT)?).unwrap();
    assert!(content.contains(&auto));
    assert!(content.contains(&format!("<t:p>{a}<t:span>&#x4E2D;</t:span>{c}</t:p>")));
    let result = reopened.snapshot()?;
    let id = result.model().order()[0];
    assert_eq!(paragraph(result.model(), id)?, "A中C");
    assert_eq!(
        result.model().text_formats(id)?,
        &[
            TextFormat {
                bytes: 0..1,
                format: bold()
            },
            TextFormat {
                bytes: 4..5,
                format: bold()
            },
        ]
    );
    let next = reopened.edit(result.version(), |tx| tx.set_text_format(id, 1..4, bold()))?;
    let (copy, reopened) = Package::open(&copy.encode(&next)?)?;
    let content = str::from_utf8(copy.part(CONTENT)?).unwrap();
    let tree = xml::parse(content)?;
    assert_eq!(
        tree.descendants()
            .filter(|n| n.has_tag_name((TEXT, "span")))
            .count(),
        3
    );
    let restored = reopened.snapshot()?;
    assert_eq!(
        restored.model().text_formats(restored.model().order()[0])?,
        &[TextFormat {
            bytes: 0..5,
            format: bold()
        }]
    );
    Ok(())
}

#[test]
fn clearing_direct_paragraph_text_and_editing_alignment_keeps_unmodeled_styles_on_a_private_copy()
-> Result<()> {
    let shared = r##"<s:style s:name="P" s:family="paragraph"><s:paragraph-properties f:text-align="center" f:margin-left="12pt"/><s:text-properties f:background-color="#123456" s:text-position="super" s:text-underline-style="solid"/></s:style>"##;
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{shared}</office:automatic-styles>"#
    );
    let second = r#"<t:p t:style-name='P'>B</t:p>"#;
    let body = format!(r#"<t:p t:style-name="P">A&#x4E2D;&#67;</t:p>{second}"#);
    let (package, doc) = open(&body, &auto)?;
    let base = doc.snapshot()?;
    let p = base.model().order()[0];
    let expected = Format {
        script: Some(Script::Superscript),
        highlight_rgb: Some([0x12, 0x34, 0x56]),
        ..Format::default()
    };
    assert_eq!(
        base.model().text_formats(p)?,
        &[TextFormat {
            bytes: 0..5,
            format: expected.clone()
        }]
    );
    let changed = doc.edit(base.version(), |tx| {
        tx.set_text_format(p, 1..4, Format::default())?;
        tx.set_paragraph_format(p, format(0, Some(Alignment::End)))
    })?;
    let (saved, doc) = Package::open(&package.encode(&changed)?)?;
    let source = str::from_utf8(saved.part(CONTENT)?).unwrap();
    assert!(source.contains(shared));
    assert!(source.contains(second));
    assert!(source.contains("&#x4E2D;"));
    assert_eq!(
        source.matches(r#"s:text-underline-style="solid""#).count(),
        2
    );
    let result = doc.snapshot()?;
    for (&old, &new) in changed.model().order().iter().zip(result.model().order()) {
        assert_eq!(changed.model().object(old)?, result.model().object(new)?);
        assert_eq!(
            changed.model().paragraph_format(old)?,
            result.model().paragraph_format(new)?
        );
        assert_eq!(
            changed.model().paragraph_properties(old)?.flow,
            result.model().paragraph_properties(new)?.flow
        );
        assert_eq!(
            changed.model().text_formats(old)?,
            result.model().text_formats(new)?
        );
    }
    assert_eq!(
        result.model().text_formats(result.model().order()[1])?,
        &[TextFormat {
            bytes: 0..1,
            format: expected
        }]
    );
    Ok(())
}

#[test]
fn a_conflicting_script_variant_cannot_be_dropped_implicitly() -> Result<()> {
    let style = r#"<s:style s:name="A" s:family="text"><s:text-properties f:font-weight="bold" s:font-weight-asian="normal"/></s:style>"#;
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{style}</office:automatic-styles>"#
    );
    let (package, doc) = open(r#"<t:p><t:span t:style-name="A">A中</t:span></t:p>"#, &auto)?;
    let base = doc.snapshot()?;
    let p = base.model().order()[0];
    let cleared = doc.edit(base.version(), |tx| {
        tx.set_text_format(p, 0..1, Format::default())
    })?;
    assert_eq!(package.encode(&cleared), Err(Error::Unrepresentable));
    let undo = doc.undo(cleared.version())?;
    let (copy, _) = Package::open(&package.encode(&undo)?)?;
    assert_eq!(copy.part(CONTENT)?, package.part(CONTENT)?);
    Ok(())
}

#[test]
fn structural_validation_still_rejects_old_style_changes_and_extension_loss() -> Result<()> {
    let auto = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}"><s:style s:family="paragraph" s:name="A"/><x:z xmlns:x="urn:x"/></office:automatic-styles>"#
    );
    let source = parts("<text:p>1</text:p>", &auto)?;
    for (before, after) in [
        (r#"s:name="A""#, r#"s:name="B""#),
        (r#"<x:z xmlns:x="urn:x"/>"#, ""),
    ] {
        let mut modified = source.clone();
        modified.set(CONTENT, source.text(CONTENT)?.replace(before, after))?;
        assert_eq!(
            odf::verify::check(&source, &modified, DocumentApp::Doc),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}
