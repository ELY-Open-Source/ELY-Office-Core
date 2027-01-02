use eoc_model::{EditTarget, Format, FormatLoss, FormatProperty, Model, ObjectId, TextFormat};

use super::{Error, FO, Result, STYLE};
use crate::odf::{self, CONTENT, INDEX, OFFICE, STYLES};
use crate::{DocumentApp, OdfVersion, Package, Parts, xml};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn parts(
    version: OdfVersion,
    defaults: &str,
    named: &str,
    automatic: &str,
    body: &str,
) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Doc, version)?;
    let source = parts.text(CONTENT)?
        .replace("<office:body>", &format!(r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">{automatic}</office:automatic-styles><office:body>"#))
        .replace("<text:p/>", body);
    parts.set(CONTENT, source)?;
    let version = version.as_str();
    let sheet = format!(
        r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:f="{FO}" o:version="{version}"><o:styles><s:default-style s:family="paragraph"><s:text-properties {defaults}/></s:default-style>{named}</o:styles></o:document-styles>"#
    );
    parts.add(STYLES, sheet)?;
    let index = parts.text(INDEX)?.replace("</manifest:manifest>", r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#);
    parts.set(INDEX, index)?;
    Ok(parts)
}

fn format(tag: &str) -> Format {
    Format {
        language: Some(tag.into()),
        ..Format::default()
    }
}

fn effective(model: &Model, id: ObjectId) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    model
        .layout_formats(EditTarget::Object(id))?
        .into_iter()
        .map(|run| {
            Ok((
                run.bytes,
                run.format.language.ok_or(Error::Unrepresentable)?,
            ))
        })
        .collect()
}

#[test]
fn default_named_and_automatic_languages_survive_mixed_text_edits_and_undo() -> Result<()> {
    let named = r#"<s:style s:family="paragraph" s:name="P0"><s:text-properties f:language="en" f:country="GB"/></s:style><s:style s:family="paragraph" s:name="P" s:parent-style-name="P0"/><s:style s:family="text" s:name="B"><s:text-properties f:language="en" f:country="GB"/></s:style>"#;
    let automatic = r#"<s:style s:family="text" s:name="A"><s:text-properties f:language="en" f:country="US" f:font-weight="bold" s:language-asian="zh" s:country-asian="CN"/></s:style><s:style s:family="paragraph" s:name="C"><s:text-properties f:language="en" f:country="CA"/></s:style>"#;
    let body = r#"<text:p>color <text:span text:style-name="B">colour</text:span></text:p><text:p text:style-name="P">colour <text:span text:style-name="A">color</text:span></text:p><text:p text:style-name="C">colour</text:p>"#;
    for version in VERSIONS {
        let source = parts(
            version,
            r#"f:language="en" f:country="US""#,
            named,
            automatic,
            body,
        )?;
        let (package, doc) = Package::open(&source.encode()?)?;
        let initial = doc.snapshot()?;
        let model = initial.model();
        let ids = model.order();
        assert_eq!(model.document_language(), Some("en-US"));
        assert!(!model.has_word_settings());
        assert!(model.text_formats(ids[0])?.is_empty());
        assert_eq!(
            effective(model, ids[0])?,
            [(0..6, "en-US".into()), (6..12, "en-GB".into())]
        );
        assert_eq!(
            effective(model, ids[1])?,
            [(0..7, "en-GB".into()), (7..12, "en-US".into())]
        );
        assert_eq!(effective(model, ids[2])?, [(0..6, "en-CA".into())]);
        let mut preserved = model.text_formats(ids[1])?[0].format.clone();
        assert_eq!(preserved.bold, Some(true));
        preserved.language = Some("en-GB".into());
        let changed = doc.edit(initial.version(), |tx| {
            tx.set_text_format(ids[0], 0..5, format("en-AU"))?;
            tx.set_text_format(ids[1], 7..12, preserved.clone())?;
            tx.set_text_format(ids[2], 0..6, format("en-Latn-ZA"))
        })?;
        let (saved, reopened) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(saved.part(STYLES)?, package.part(STYLES)?);
        let content = saved.parts.text(CONTENT)?;
        assert!(content.contains(automatic));
        assert!(content.contains(r#"fo:script="Latn""#));
        assert!(content.contains(r#"fo:country="ZA""#));
        assert!(!content.contains("rfc-language-tag"));
        let current = reopened.snapshot()?;
        let model = current.model();
        let ids = model.order();
        assert_eq!(model.document_language(), Some("en-US"));
        assert_eq!(
            effective(model, ids[0])?,
            [
                (0..5, "en-AU".into()),
                (5..6, "en-US".into()),
                (6..12, "en-GB".into())
            ]
        );
        assert_eq!(
            model.text_formats(ids[1])?,
            [TextFormat {
                bytes: 7..12,
                format: preserved
            }]
        );
        assert_eq!(effective(model, ids[2])?, [(0..6, "en-Latn-ZA".into())]);
        let undone = doc.undo(changed.version())?;
        let (restored, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(restored.part(CONTENT)?, package.part(CONTENT)?);
        assert_eq!(restored.part(STYLES)?, package.part(STYLES)?);
    }
    Ok(())
}

#[test]
fn editing_rfc_and_fallback_attributes_removes_only_the_latin_language_keys() -> Result<()> {
    let named = r#"<s:style s:family="text" s:name="T"><s:text-properties f:language="en" f:country="GB" s:rfc-language-tag="en-GB-oxendict" s:language-complex="ar" s:country-complex="EG" f:font-style="italic"/></s:style>"#;
    let automatic = r#"<s:style s:family="text" s:name="A"><s:text-properties f:language="en" f:country="GB" s:rfc-language-tag="en-GB-oxendict" s:language-asian="zh" s:country-asian="CN"/></s:style>"#;
    let body = r#"<text:p><text:span text:style-name="T">colour</text:span></text:p><text:p><text:span text:style-name="A">colour</text:span></text:p><text:p>color</text:p>"#;
    for version in VERSIONS {
        let source = parts(
            version,
            r#"f:language="en" f:country="US""#,
            named,
            automatic,
            body,
        )?;
        let (package, doc) = Package::open(&source.encode()?)?;
        let initial = doc.snapshot()?;
        let model = initial.model();
        let ids = model.order();
        for &id in &ids[..2] {
            assert_eq!(effective(model, id)?, [(0..6, "en-GB-oxendict".into())]);
        }
        let style_id = model.style_by_key("T").ok_or(Error::InvalidPackage)?;
        let mut style = model.style(style_id)?.clone();
        style.format.language = Some("en-Latn-CA".into());
        let changed = doc.edit(initial.version(), |tx| {
            tx.update_style(style_id, style)?;
            tx.set_text_format(ids[1], 0..6, Format::default())?;
            tx.set_text_format(ids[2], 0..5, format("en-US-x-eoc"))
        })?;
        let (saved, reopened) = Package::open(&package.encode(&changed)?)?;
        let sheet = saved.parts.text(STYLES)?;
        assert!(!sheet.contains("rfc-language-tag"));
        assert!(
            sheet.contains(
                r#"s:language-complex="ar" s:country-complex="EG" f:font-style="italic""#
            )
        );
        let content = saved.parts.text(CONTENT)?;
        assert!(content.contains(automatic));
        assert!(content.contains(r#"style:rfc-language-tag="en-US-x-eoc""#));
        let tree = xml::parse(content)?;
        let retained = tree
            .descendants()
            .find(|n| {
                n.attribute((STYLE, "country-asian")) == Some("CN")
                    && n.attribute((STYLE, "rfc-language-tag")).is_none()
            })
            .ok_or(Error::Unrepresentable)?;
        assert!(retained.attribute((FO, "language")).is_none());
        assert!(retained.attribute((FO, "country")).is_none());
        let current = reopened.snapshot()?;
        let model = current.model();
        for (&id, (end, tag)) in
            model
                .order()
                .iter()
                .zip([(6, "en-Latn-CA"), (6, "en-US"), (5, "en-US-x-eoc")])
        {
            assert_eq!(effective(model, id)?, [(0..end, tag.into())]);
        }
    }
    Ok(())
}

#[test]
fn contradictory_sources_and_unrepresentable_language_edits_are_rejected() -> Result<()> {
    let conflict = r#"f:language="en" f:country="US" s:rfc-language-tag="en-GB-oxendict""#;
    let style =
        format!(r#"<s:style s:family="text" s:name="T"><s:text-properties {conflict}/></s:style>"#);
    let body = r#"<text:p><text:span text:style-name="T">color</text:span></text:p>"#;
    for version in VERSIONS {
        for (default, named, automatic) in [
            (conflict, "", ""),
            ("", style.as_str(), ""),
            ("", "", style.as_str()),
        ] {
            let original = parts(version, default, named, automatic, body)?;
            assert!(matches!(
                Package::open(&original.encode()?),
                Err(Error::Unsupported)
            ));
        }
        let original = parts(
            version,
            r#"f:language="en""#,
            "",
            "",
            "<text:p>color</text:p>",
        )?;
        let (package, doc) = Package::open(&original.encode()?)?;
        let initial = doc.snapshot()?;
        assert_eq!(initial.model().document_language(), Some("en"));
        let id = initial.model().order()[0];
        let edited = doc.edit(initial.version(), |tx| {
            tx.set_text_format(id, 0..5, format("en_US"))
        });
        assert_eq!(
            edited.err(),
            Some(FormatLoss::Text(FormatProperty::Language).into())
        );
        let (copy, _) = Package::open(&package.encode(&doc.snapshot()?)?)?;
        assert_eq!(copy.part(CONTENT)?, package.part(CONTENT)?);
        assert_eq!(copy.part(STYLES)?, package.part(STYLES)?);
    }
    Ok(())
}

#[test]
fn only_tags_beyond_the_fo_components_need_an_rfc_attribute() -> Result<()> {
    for (tag, rfc) in [
        ("en", false),
        ("en-GB", false),
        ("en-Latn-US", false),
        ("eng-Latn", false),
        ("en-001", true),
        ("en-GB-oxendict", true),
        ("de-CH-1901", true),
        ("en-US-u-ca-gregory", true),
        ("x-eoc", true),
    ] {
        let attrs = super::super::text_attributes(&format(tag))?;
        assert_eq!(attrs.contains_key("style:rfc-language-tag"), rfc);
        assert_eq!(attrs.contains_key("fo:language"), !rfc);
        let attrs = super::super::text_xml_attributes(&attrs)?;
        let text =
            format!(r#"<style:text-properties xmlns:style="{STYLE}" xmlns:fo="{FO}"{attrs}/>"#);
        let doc = xml::parse(&text)?;
        assert_eq!(super::read(doc.root_element())?.as_deref(), Some(tag));
    }
    for tag in [
        "",
        "en US",
        "en--US",
        "en-x",
        "x",
        "en-US-US",
        "en-a-GB-A-CA",
        "de-1901-1901",
    ] {
        assert_eq!(
            super::super::text_attributes(&format(tag)),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn an_inherited_character_language_overrides_a_paragraph_automatic_language() -> Result<()> {
    let named = r#"<s:style s:family="text" s:name="B0"><s:text-properties f:language="en" f:country="GB"/></s:style><s:style s:family="text" s:name="B" s:parent-style-name="B0"/>"#;
    let automatic = r#"<s:style s:family="paragraph" s:name="C"><s:text-properties f:language="en" f:country="CA"/></s:style><s:style s:family="text" s:name="D" s:parent-style-name="B"><s:text-properties f:font-style="italic"/></s:style>"#;
    let body = r#"<text:p text:style-name="C">colour <text:span text:style-name="D">colour</text:span> <text:span text:style-name="B">colour</text:span></text:p>"#;
    for version in VERSIONS {
        let source = parts(
            version,
            r#"f:language="en" f:country="US""#,
            named,
            automatic,
            body,
        )?;
        let (package, doc) = Package::open(&source.encode()?)?;
        let base = doc.snapshot()?;
        let model = base.model();
        let id = model.order()[0];
        let expected = |inner: &str| {
            [
                (0..7, "en-CA".to_owned()),
                (7..13, inner.to_owned()),
                (13..14, "en-CA".to_owned()),
                (14..20, inner.to_owned()),
            ]
        };
        assert_eq!(effective(model, id)?, expected("en-GB"));
        let key = model.style_by_key("B0").ok_or(Error::InvalidPackage)?;
        let mut style = model.style(key)?.clone();
        style.format.language = Some("en-AU".to_owned());
        let edited = doc.edit(base.version(), |tx| tx.update_style(key, style))?;
        assert_eq!(effective(edited.model(), id)?, expected("en-AU"));
        let (copy, opened) = Package::open(&package.encode(&edited)?)?;
        assert_eq!(copy.part(CONTENT)?, package.part(CONTENT)?);
        let snapshot = opened.snapshot()?;
        let model = snapshot.model();
        assert_eq!(effective(model, model.order()[0])?, expected("en-AU"));
        let key = model.style_by_key("B0").ok_or(Error::InvalidPackage)?;
        let mut style = model.style(key)?.clone();
        style.format.language = None;
        let cleared = opened.edit(snapshot.version(), |tx| tx.update_style(key, style))?;
        assert_eq!(
            effective(cleared.model(), model.order()[0])?,
            expected("en-US")
        );
        let (_, again) = Package::open(&copy.encode(&cleared)?)?;
        let current = again.snapshot()?;
        let model = current.model();
        assert_eq!(effective(model, model.order()[0])?, expected("en-US"));
    }
    Ok(())
}
