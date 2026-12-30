use super::*;
use crate::opc::{Opc, attach_word_xml};

fn lang(tag: &str) -> Format {
    Format {
        language: Some(tag.into()),
        ..Format::default()
    }
}

fn at(model: &Model, id: ObjectId, byte: usize) -> Result<Option<String>> {
    Ok(model
        .layout_formats(EditTarget::Object(id))?
        .into_iter()
        .find(|span| span.bytes.contains(&byte))
        .and_then(|span| span.format.language))
}

#[test]
fn defaults_paragraph_and_character_styles_and_direct_runs_choose_the_latin_language() -> Result<()>
{
    let body = r#"<w:p><w:r><w:rPr><w:lang w:eastAsia="zh-CN" w:bidi="ar-SA"/></w:rPr><w:t>color</w:t></w:r></w:p>
        <w:p><w:pPr><w:pStyle w:val="P"/><w:rPr><w:lang w:val="en-NZ"/></w:rPr></w:pPr>
        <w:r><w:t>colour</w:t></w:r>
        <w:r><w:rPr><w:rStyle w:val="C"/></w:rPr><w:t>hello</w:t></w:r>
        <w:r><w:rPr><w:rStyle w:val="C"/><w:lang w:val="en-CA"/></w:rPr><w:t>world</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let w = class.word();
        let source = xml_document(class, body);
        let styles = format!(
            r#"<w:styles xmlns:w="{w}" xmlns:x="urn:x">
            <w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US" w:eastAsia="zh-CN"/></w:rPr></w:rPrDefault></w:docDefaults>
            <w:style w:type="paragraph" w:styleId="P"><w:basedOn w:val="B"/></w:style>
            <w:style w:type="paragraph" w:styleId="B"><w:rPr><w:lang w:val='en-GB' w:bidi="ar-SA" x:k="1"/></w:rPr></w:style>
            <w:style w:type="character" w:styleId="C"><w:rPr><w:lang w:val='en-AU' w:eastAsia="ja-JP"/></w:rPr></w:style>
            </w:styles>"#
        );
        let settings =
            format!(r#"<w:settings xmlns:w="{w}"><w:themeFontLang w:val="en-JM"/></w:settings>"#);
        let mut parts = crate::opc::blank(DocumentApp::Doc, class)?;
        parts.set(MAIN, source.clone())?;
        let base = parts.clone();
        let book = Opc::open(&base)?;
        attach_word_xml(&book, &mut parts, "styles", styles.clone())?;
        attach_word_xml(&book, &mut parts, "settings", settings)?;
        let styles_path = Opc::open(&parts)?.single_related(MAIN, "styles")?.unwrap();
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let verify = |model: &Model, paragraph: &str, character: &str| -> Result<()> {
            let [first, second] = model.order() else {
                return Err(Error::InvalidPackage);
            };
            assert_eq!(
                model.word_settings().default_format.language.as_deref(),
                Some("en-US")
            );
            assert_eq!(model.document_language(), Some("en-US"));
            assert!(model.text_formats(*first)?.is_empty());
            assert_eq!(at(model, *first, 0)?.as_deref(), Some("en-US"));
            assert_eq!(at(model, *second, 0)?.as_deref(), Some(paragraph));
            assert_eq!(at(model, *second, 6)?.as_deref(), Some(character));
            assert_eq!(at(model, *second, 11)?.as_deref(), Some("en-CA"));
            assert_eq!(model.paragraph_properties(*second)?.mark, lang("en-NZ"));
            assert_eq!(
                model.text_formats(*second)?,
                [TextFormat {
                    bytes: 11..16,
                    format: lang("en-CA")
                }]
            );
            Ok(())
        };
        verify(original.model(), "en-GB", "en-AU")?;
        let changed = doc.edit(original.version(), |tx| {
            for (key, value) in [("B", "en-ZA"), ("C", "en-IN")] {
                let id = tx.model().style_by_key(key).unwrap();
                let mut style = tx.model().style(id)?.clone();
                style.format.language = Some(value.into());
                tx.update_style(id, style)?;
            }
            Ok(())
        })?;
        let (copy, saved) = Package::open(&package.encode(&changed)?)?;
        verify(saved.snapshot()?.model(), "en-ZA", "en-IN")?;
        assert_eq!(copy.part(MAIN)?, source.as_bytes());
        assert_eq!(
            copy.part(&styles_path)?,
            styles
                .replace("en-GB", "en-ZA")
                .replace("en-AU", "en-IN")
                .as_bytes()
        );
    }
    Ok(())
}

#[test]
fn editing_one_language_attribute_preserves_foreign_attributes_and_other_script_slots() -> Result<()>
{
    for class in [Strict, Transitional] {
        let body = format!(
            r#"<w:p><x:item x:k="1"/><w:r w:rsidR="00112233"><w:rPr x:k="4"><w:b/>
            <w:lang xmlns:v="{}" w:bidi="ar-SA" v:val='en&#45;US' x:val="en-CA" w:eastAsia="zh-CN"/>
            </w:rPr><w:t>初color</w:t></w:r></w:p>"#,
            class.word()
        );
        let source = xml_document(class, &body);
        let (package, doc) = open(class, source.clone())?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        assert_eq!(at(before.model(), id, 3)?.as_deref(), Some("en-US"));
        let updated = doc.edit(before.version(), |tx| {
            tx.set_text_format(id, 0.."初color".len(), lang("en-GB"))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&updated)?)?;
        assert_eq!(
            copy.part(MAIN)?,
            source.replace("en&#45;US", "en-GB").as_bytes()
        );
        let saved = reopened.snapshot()?;
        let id = saved.model().order()[0];
        let formats = saved.model().text_formats(id)?;
        assert_eq!(formats.len(), 1);
        assert_eq!(formats[0].format.language.as_deref(), Some("en-GB"));
        assert_eq!(formats[0].format.bold, Some(true));
        let restored = doc.undo(updated.version())?;
        let (original, _) = Package::open(&package.encode(&restored)?)?;
        assert_eq!(original.part(MAIN)?, source.as_bytes());
    }
    Ok(())
}

#[test]
fn splitting_a_mixed_run_keeps_the_language_on_both_unselected_sides() -> Result<()> {
    let props =
        r#"<w:rPr><w:lang w:val="en-GB" w:eastAsia="zh-CN" w:bidi="he-IL" x:k="2"/></w:rPr>"#;
    let body = format!(r#"<w:p><w:r>{props}<w:t>初color&#45;colour</w:t></w:r></w:p>"#);
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, &body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let edited = doc.edit(before.version(), |tx| {
            tx.set_text_format(id, "初".len().."初color".len(), lang("en-US"))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let selected = props.replace("en-GB", "en-US");
        let expected = format!(
            r#"<w:p><w:r>{props}<w:t>初</w:t></w:r><w:r>{selected}<w:t>color</w:t></w:r><w:r>{props}<w:t>&#45;colour</w:t></w:r></w:p>"#
        );
        assert_eq!(copy.part(MAIN)?, xml_document(class, &expected).as_bytes());
        let after = reopened.snapshot()?;
        let new = after.model().order()[0];
        assert_eq!(model_text(after.model(), new)?, "初color-colour");
        assert_eq!(
            after.model().text_formats(new)?,
            edited.model().text_formats(id)?
        );
    }
    Ok(())
}

#[test]
fn adding_and_removing_a_latin_language_preserves_the_existing_script_attributes() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:lang w:eastAsia="zh-CN" w:bidi="ar-SA" x:val="1"/></w:rPr><w:t>hello</w:t></w:r>
        <w:r><w:t>world</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        assert!(before.model().text_formats(id)?.is_empty());
        let edited = doc.edit(before.version(), |tx| {
            tx.set_text_format(id, 0..10, lang("en-GB"))
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let value = reopened.snapshot()?;
        let id = value.model().order()[0];
        assert_eq!(
            value.model().text_formats(id)?,
            [TextFormat {
                bytes: 0..10,
                format: lang("en-GB")
            }]
        );
        let cleared = reopened.edit(value.version(), |tx| {
            tx.set_text_format(id, 0..10, Format::default())
        })?;
        let (final_package, saved) = Package::open(&copy.encode(&cleared)?)?;
        let snap = saved.snapshot()?;
        assert!(
            snap.model()
                .text_formats(snap.model().order()[0])?
                .is_empty()
        );
        let w = class.word();
        let source =
            std::str::from_utf8(final_package.part(MAIN)?).map_err(|_| Error::InvalidXml)?;
        let tree = xml::parse(source)?;
        let mut tags = tree.descendants().filter(|n| n.has_tag_name((w, "lang")));
        let tag = tags.next().unwrap();
        assert!(tags.next().is_none());
        assert!(!tag.has_attribute((w, "val")));
        assert_eq!(tag.attribute((w, "eastAsia")), Some("zh-CN"));
        assert_eq!(tag.attribute((w, "bidi")), Some("ar-SA"));
        assert_eq!(tag.attribute(("urn:x", "val")), Some("1"));
    }
    Ok(())
}

#[test]
fn unknown_language_content_is_never_discarded_by_a_direct_change() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:lang w:val="en-GB"><w:em w:val="dot"/></w:lang></w:rPr><w:t>hello</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let source = xml_document(class, body);
        let (package, doc) = open(class, source.clone())?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let edited = doc.edit(before.version(), |tx| {
            tx.set_text_format(id, 0..5, lang("en-US"))
        })?;
        assert_eq!(package.encode(&edited), Err(Error::Unrepresentable));
        let restored = doc.undo(edited.version())?;
        let (copy, _) = Package::open(&package.encode(&restored)?)?;
        assert_eq!(copy.part(MAIN)?, source.as_bytes());
    }
    Ok(())
}

#[test]
fn a_rejected_text_deletion_restores_its_stored_language() -> Result<()> {
    use eoc_model::ReviewDecision;
    let body = r#"<w:p><w:r><w:rPr><w:lang w:val="en-GB"/></w:rPr><w:t>colour</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let (package, doc) = open(class, xml_document(class, body))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let edited = doc.track_text(before.version(), id, 0..6, "color", "EOC", None)?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let value = reopened.snapshot()?;
        let restored = reopened.review(value.version(), None, ReviewDecision::Reject)?;
        let (_, saved) = Package::open(&copy.encode(&restored)?)?;
        let snapshot = saved.snapshot()?;
        let id = snapshot.model().order()[0];
        assert_eq!(model_text(snapshot.model(), id)?, "colour");
        assert_eq!(at(snapshot.model(), id, 0)?.as_deref(), Some("en-GB"));
    }
    Ok(())
}
