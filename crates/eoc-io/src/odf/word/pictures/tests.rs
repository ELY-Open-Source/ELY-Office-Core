mod layout;

use eoc_model::{
    Alignment, Capability, Crop, DiagnosticKind, Drawing, Model, ModelError, Object,
    ParagraphFormat, Picture, Shape,
};
use eoc_render::picture_data;

use crate::odf::{
    self, CONTENT, DRAW, INDEX, MANIFEST, MIME, OFFICE, STYLE, STYLES, TEXT, XLINK, text::FO,
};
use crate::xml::parse;
use crate::{DocumentApp, Error, FileFormat, Input, OdfVersion, Package, Parts, Result};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const SOURCE: &str = "Pictures/original.gif";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="2160"><text font-family="EOCMissingFontFixture">1</text></svg>"#;

fn frame(alt: u32) -> String {
    format!(
        r#"<draw:frame text:anchor-type="as-char" draw:style-name="g" svg:width="2cm" svg:height="1cm"><draw:image x:href="{SOURCE}" x:type="simple"/><svg:desc>{alt} &amp; 1</svg:desc></draw:frame>"#
    )
}

fn sample(version: OdfVersion, body: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Doc, version)?;
    let styles = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">
<s:style s:name="g" s:family="graphic"><s:graphic-properties draw:opacity="75%" f:clip="rect(0.075pt 0.075pt 0.225pt 0.15pt)"/></s:style>
<s:style s:name="locked" s:family="graphic" s:parent-style-name="g"><s:graphic-properties s:protect="content"/></s:style>
</office:automatic-styles><office:body xmlns:x="{XLINK}" xmlns:u="urn:x">"#
    );
    let xml = parts
        .text(CONTENT)?
        .replace("<office:body>", &styles)
        .replace("<text:p/>", body);
    parts.set(CONTENT, xml)?;
    let index = parts.text(INDEX)?.replace(
        "</manifest:manifest>",
        &format!(
            r#"<manifest:file-entry manifest:full-path="{SOURCE}" manifest:media-type="image/gif"/></manifest:manifest>"#
        ),
    );
    parts.set(INDEX, index)?;
    parts.add_bytes(SOURCE, GIF.to_vec())?;
    Ok(parts)
}

fn picture(model: &Model, index: usize) -> Result<&Picture> {
    let Shape::Picture(value) = &super::drawing(model, model.order()[index])?.shape else {
        return Err(Error::InvalidPackage);
    };
    Ok(value)
}

fn same_objects(expected: &Model, actual: &Model) -> Result<()> {
    assert_eq!(expected.order().len(), actual.order().len());
    for (&a, &b) in expected.order().iter().zip(actual.order()) {
        assert_eq!(expected.object(a)?, actual.object(b)?);
        if matches!(expected.object(a)?, Object::Paragraph(_)) {
            assert_eq!(expected.paragraph_format(a)?, actual.paragraph_format(b)?);
        }
    }
    Ok(())
}

#[test]
fn four_profiles_insert_a_single_image_paragraph_between_two_text_paragraphs() -> Result<()> {
    for version in VERSIONS {
        let format = FileFormat::Odt(version);
        let (package, doc) = Package::create(format)?;
        let first = doc.snapshot()?;
        let data = picture_data(SVG.into())?;
        let crop = Crop::new(1, 4_111, 33_333, 61_009)?;
        let changed = doc.edit(first.version(), |tx| {
            tx.replace(first.model().order()[0], Object::Paragraph("1".into()))?;
            let last = tx.insert(Object::Paragraph("2".into()))?;
            let image = tx.insert(Object::Drawing(Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 799_997,
                height_emu: 333_333,
                shape: Shape::Picture(Picture {
                    data,
                    crop,
                    alt_text: "27 & <1>\n\t".into(),
                }),
            }))?;
            tx.move_to(image, 1)?;
            tx.set_paragraph_format(
                last,
                ParagraphFormat {
                    alignment: Some(Alignment::End),
                    ..ParagraphFormat::default()
                },
            )
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(copy.input(), Input::Document(format));
        let saved = reopened.snapshot()?;
        same_objects(changed.model(), saved.model())?;
        let image = picture(saved.model(), 1)?;
        assert_eq!(image.data.bytes(), SVG);
        assert_eq!(
            (image.data.width_px(), image.data.height_px()),
            (4096, 2160)
        );
        assert_eq!(image.crop, crop);
        let xml = parse(copy.parts.text(CONTENT)?)?;
        let body = odf::body(xml.root_element(), DocumentApp::Doc)?;
        let paragraphs: Vec<_> = super::super::units(body).collect();
        assert_eq!(paragraphs.len(), 3);
        let frame = paragraphs[1]
            .first_element_child()
            .ok_or(Error::InvalidXml)?;
        assert!(frame.has_tag_name((DRAW, "frame")));
        assert_eq!(frame.attribute((TEXT, "anchor-type")), Some("as-char"));
        let path = frame
            .children()
            .find_map(|n| n.attribute((XLINK, "href")))
            .ok_or(Error::InvalidPackage)?;
        assert_eq!(copy.part(path)?, SVG);
        let index = parse(copy.parts.text(INDEX)?)?;
        let entry = odf::manifest_entry(index.root_element(), path)?;
        assert_eq!(
            entry.attribute((MANIFEST, "media-type")),
            Some("image/svg+xml")
        );
        let undone = doc.undo(changed.version())?;
        let (original, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(original.part(CONTENT)?, package.part(CONTENT)?);
        assert_eq!(original.part(INDEX)?, package.part(INDEX)?);
        assert!(!original.parts.contains(path));
        let replayed = doc.redo(undone.version())?;
        let (_, reopened) = Package::open(&package.encode(&replayed)?)?;
        same_objects(changed.model(), reopened.snapshot()?.model())?;
    }
    Ok(())
}

#[test]
fn mixed_text_crop_and_replacement_preserve_the_shared_image_and_later_paragraph_format()
-> Result<()> {
    let first = frame(2).replace("</draw:frame>", r#"<u:k u:n="3"/></draw:frame>"#);
    let other = frame(4);
    let body = format!(
        "<text:p>0</text:p><text:p>1{first}2</text:p><text:p>{other}</text:p><text:p>3</text:p>"
    );
    for version in VERSIONS {
        let parts = sample(version, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let ids = start.model().order();
        assert_eq!(ids.len(), 5);
        assert_eq!(
            start.model().object(ids[1])?,
            &Object::Paragraph("12".into())
        );
        let original = super::drawing(start.model(), ids[2])?;
        assert_eq!((original.left_emu, original.top_emu), (0, 0));
        assert_eq!(
            (original.width_emu, original.height_emu),
            (720_000, 360_000)
        );
        let image = picture(start.model(), 2)?;
        assert_eq!(image.alt_text, "2 & 1");
        assert_eq!(image.crop, Crop::new(20_000, 10_000, 10_000, 30_000)?);
        let crop = Crop::new(987, 13, 7_543, 1)?;
        let cropped = doc.edit(start.version(), |tx| tx.crop_picture(ids[2], crop))?;
        let (copy, reopened) = Package::open(&package.encode(&cropped)?)?;
        assert_eq!(copy.part(INDEX)?, parts.bytes(INDEX)?);
        assert_eq!(copy.part(SOURCE)?, GIF);
        assert!(copy.parts.text(CONTENT)?.contains(&other));
        same_objects(cropped.model(), reopened.snapshot()?.model())?;
        let data = picture_data(SVG.into())?;
        let edited = doc.edit(cropped.version(), |tx| {
            tx.replace(ids[1], Object::Paragraph("13".into()))?;
            tx.replace_picture(ids[2], data)?;
            tx.set_paragraph_format(
                ids[4],
                ParagraphFormat {
                    alignment: Some(Alignment::Center),
                    ..ParagraphFormat::default()
                },
            )
        })?;
        let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
        let saved = reopened.snapshot()?;
        same_objects(edited.model(), saved.model())?;
        let image = picture(saved.model(), 2)?;
        assert_eq!(image.data.bytes(), SVG);
        assert_eq!((image.alt_text.as_str(), image.crop), ("2 & 1", crop));
        assert_eq!(picture(saved.model(), 3)?.data.bytes(), GIF);
        assert_eq!(copy.part(SOURCE)?, GIF);
        let xml = copy.parts.text(CONTENT)?;
        assert!(xml.contains(&other));
        assert!(xml.contains(r#"<u:k u:n="3"/></draw:frame>3</text:p>"#));
        assert_eq!(xml.matches(r#"draw:opacity="75%""#).count(), 2);
        assert_eq!(
            xml.matches(r#"f:clip="rect(0.075pt 0.075pt 0.225pt 0.15pt)""#)
                .count(),
            1
        );
    }
    Ok(())
}

#[test]
fn reordering_copying_and_deleting_image_paragraphs_do_not_duplicate_or_unlink_shared_media()
-> Result<()> {
    let frame = frame(1);
    let body = format!("<text:p>1</text:p><text:p>{frame}</text:p><text:p>2</text:p>");
    let parts = sample(OdfVersion::V1_4, &body)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[1];
    let copied = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate(id)?;
        tx.crop_picture(copy, Crop::default())?;
        tx.move_to(copy, 0)?;
        tx.move_to(id, 1)
    })?;
    let (copy, reopened) = Package::open(&package.encode(&copied)?)?;
    let saved = reopened.snapshot()?;
    same_objects(copied.model(), saved.model())?;
    let xml = copy.parts.text(CONTENT)?;
    assert_eq!(xml.matches(SOURCE).count(), 2);
    assert_eq!(xml.matches(&frame).count(), 1);
    assert!(xml.contains("<text:p>1</text:p><text:p>2</text:p>"));
    assert_eq!(copy.part(INDEX)?, parts.bytes(INDEX)?);
    assert_eq!(copy.part(SOURCE)?, GIF);
    let deleted = reopened.edit(saved.version(), |tx| {
        tx.remove(saved.model().order()[1]).map(drop)
    })?;
    let (single, reopened) = Package::open(&copy.encode(&deleted)?)?;
    same_objects(deleted.model(), reopened.snapshot()?.model())?;
    assert_eq!(single.parts.text(CONTENT)?.matches(SOURCE).count(), 1);
    assert_eq!(single.part(INDEX)?, parts.bytes(INDEX)?);
    assert_eq!(single.part(SOURCE)?, GIF);
    Ok(())
}

#[test]
fn deleting_a_mixed_frame_preserves_the_remaining_text_and_frame_boundaries() -> Result<()> {
    let first = frame(1);
    let second = frame(2);
    for (left, right) in [("1", "2"), ("", "")] {
        let body = format!("<text:p>{left}{first}{second}{right}</text:p>");
        let parts = sample(OdfVersion::V1_3, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        assert_eq!(start.model().order().len(), 3);
        let changed = doc.edit(start.version(), |tx| {
            tx.remove(start.model().order()[1]).map(drop)
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let saved = reopened.snapshot()?;
        same_objects(changed.model(), saved.model())?;
        assert_eq!(picture(saved.model(), 1)?.alt_text, "2 & 1");
        let xml = copy.parts.text(CONTENT)?;
        assert!(xml.contains(&second));
        assert!(!xml.contains(&first));
        assert_eq!(copy.part(SOURCE)?, GIF);
        assert_eq!(copy.part(INDEX)?, parts.bytes(INDEX)?);
        if !left.is_empty() {
            assert_eq!(xml, parts.text(CONTENT)?.replace(&first, ""));
        }
    }
    Ok(())
}

#[test]
fn clearing_text_next_to_a_picture_keeps_exactly_one_paragraph_anchor_across_saves() -> Result<()> {
    for lead in ["1", "<text:span>1</text:span>"] {
        let body = format!("<text:p>{lead}{}</text:p>", frame(1));
        let parts = sample(OdfVersion::V1_4, &body)?;
        let (mut package, mut doc) = Package::open(&parts.encode()?)?;
        for step in 0..3 {
            let start = doc.snapshot()?;
            let ids = start.model().order();
            assert_eq!(ids.len(), 2);
            let crop = Crop::new(1000 + step, 0, 0, 0)?;
            let changed = doc.edit(start.version(), |tx| {
                if step == 0 {
                    tx.replace(ids[0], Object::Paragraph(String::new()))?;
                }
                tx.crop_picture(ids[1], crop)
            })?;
            (package, doc) = Package::open(&package.encode(&changed)?)?;
            same_objects(changed.model(), doc.snapshot()?.model())?;
            assert_eq!(
                package.parts.text(CONTENT)?.matches("<text:span").count(),
                1
            );
        }
    }
    Ok(())
}

#[test]
fn batches_count_source_paragraphs_and_protect_both_styles_and_sections() -> Result<()> {
    let locked = frame(3).replace(r#"style-name="g""#, r#"style-name="locked""#);
    let body = format!(
        r#"<text:p>0</text:p><text:p>1{locked}2</text:p><text:section text:name="S" text:protected="true"><text:p>{}</text:p></text:section>"#,
        frame(4)
    );
    let parts = sample(OdfVersion::V1_4Extended, &body)?;
    let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
    let front = doc.snapshot()?;
    assert_eq!(front.model().order().len(), 1);
    assert_eq!(package.load_progress().body.total, 3);
    assert!(!package.parts.loaded(SOURCE));
    assert_eq!(package.encode(&front), Err(Error::Incomplete));
    let next = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
    package.publish_load(&doc, next)?;
    assert!(package.parts.loaded(SOURCE));
    let middle = doc.snapshot()?;
    assert_eq!(middle.model().order().len(), 3);
    assert_eq!(
        picture(middle.model(), 2)?.crop,
        Crop::new(20_000, 10_000, 10_000, 30_000)?
    );
    assert_eq!(package.encode(&middle), Err(Error::Incomplete));
    let next = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
    package.publish_load(&doc, next)?;
    let full = doc.snapshot()?;
    assert_eq!(full.model().order().len(), 4);
    for &id in &full.model().order()[2..] {
        assert_eq!(full.model().capability(id)?, Capability::ReadOnly);
        let attempt = doc.edit(full.version(), |tx| tx.crop_picture(id, Crop::default()));
        assert!(matches!(
            attempt,
            Err(ModelError::Restricted {
                reason: DiagnosticKind::ProtectedRegion,
                ..
            })
        ));
        assert_eq!(doc.snapshot()?.version(), full.version());
    }
    let changed = doc.edit(full.version(), |tx| {
        tx.replace(full.model().order()[0], Object::Paragraph("5".into()))
    })?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    same_objects(changed.model(), reopened.snapshot()?.model())?;
    assert_eq!(copy.part(SOURCE)?, GIF);
    assert_eq!(
        copy.parts.text(CONTENT)?,
        parts.text(CONTENT)?.replace(">0<", ">5<")
    );
    Ok(())
}

#[test]
fn moving_a_mixed_image_away_from_its_text_or_deleting_a_referenced_image_refuses_output()
-> Result<()> {
    let plain = frame(1);
    let target = frame(2).replace("<draw:frame ", r#"<draw:frame xml:id="A" "#);
    let body = format!(
        r##"<text:p>1{plain}2</text:p><text:p>3</text:p><text:p>{target}</text:p><text:p><text:a x:href="#A">4</text:a></text:p>"##
    );
    let parts = sample(OdfVersion::V1_2, &body)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let ids = start.model().order();
    assert_eq!(ids.len(), 5);
    let moved = doc.edit(start.version(), |tx| tx.move_to(ids[1], 2))?;
    assert_eq!(package.encode(&moved), Err(Error::Unrepresentable));
    let restored = doc.undo(moved.version())?;
    let deleted = doc.edit(restored.version(), |tx| tx.remove(ids[3]).map(drop))?;
    assert_eq!(package.encode(&deleted), Err(Error::Unrepresentable));
    assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
    assert_eq!(package.part(SOURCE)?, GIF);
    Ok(())
}

#[test]
fn template_conversion_reserves_existing_package_names_and_keeps_the_original_media() -> Result<()>
{
    let version = OdfVersion::V1_4Extended;
    let body = format!("<text:p>{}</text:p>", frame(1));
    let mut parts = sample(version, &body)?;
    let media = parts.text(MIME)?.to_owned();
    let template = format!("{media}-template");
    let reserved = "Pictures/eoc1.svg";
    let original =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="3"><circle r="1"/></svg>"#;
    let index = parts
        .text(INDEX)?
        .replace(&media, &template)
        .replace("</manifest:manifest>", &format!(
            r#"<manifest:file-entry manifest:full-path="{reserved}" manifest:media-type="image/svg+xml"/></manifest:manifest>"#
        ));
    parts.set(MIME, template)?;
    parts.set(INDEX, index)?;
    parts.add_bytes(reserved, original.to_vec())?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    assert_eq!(package.input(), Input::Template(FileFormat::Odt(version)));
    let start = doc.snapshot()?;
    let data = picture_data(SVG.into())?;
    let changed = doc.edit(start.version(), |tx| {
        tx.replace_picture(start.model().order()[0], data)
    })?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    assert_eq!(copy.input(), Input::Document(FileFormat::Odt(version)));
    same_objects(changed.model(), reopened.snapshot()?.model())?;
    assert_eq!(copy.part(MIME)?, media.as_bytes());
    assert_eq!(copy.part(reserved)?, original);
    assert_eq!(copy.part(SOURCE)?, GIF);
    assert_eq!(copy.part("Pictures/eoc2.svg")?, SVG);
    Ok(())
}

#[test]
fn inline_span_edits_stay_inline_and_leave_the_external_frame_untouched() -> Result<()> {
    let binary = crate::external::encode_image_data(GIF)?;
    let image = frame(1).replace(
        &format!(r#"<draw:image x:href="{SOURCE}" x:type="simple"/>"#),
        &format!(r#"<draw:image draw:mime-type="image/gif"><office:binary-data>{binary}</office:binary-data></draw:image>"#),
    );
    let external = frame(2).replace(SOURCE, "https://example.invalid/1.gif");
    let body =
        format!("<text:p><text:span>1{image}2</text:span></text:p><text:p>{external}</text:p>");
    let parts = sample(OdfVersion::V1_2, &body)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let ids = start.model().order();
    assert_eq!(ids.len(), 3);
    assert_eq!(start.model().capability(ids[2])?, Capability::Preserve);
    assert_eq!(picture(start.model(), 1)?.data.bytes(), GIF);
    let mut replacement = super::drawing(start.model(), ids[1])?.clone();
    replacement.shape = Shape::Picture(Picture {
        data: picture_data(SVG.into())?,
        crop: Crop::default(),
        alt_text: "27 & <1>".into(),
    });
    let changed = doc.edit(start.version(), |tx| {
        tx.replace(ids[1], Object::Drawing(replacement))
    })?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    same_objects(changed.model(), reopened.snapshot()?.model())?;
    assert!(copy.parts.names().eq(parts.names()));
    assert_eq!(copy.part(INDEX)?, parts.bytes(INDEX)?);
    let xml = copy.parts.text(CONTENT)?;
    assert!(xml.contains(&external));
    assert!(xml.contains(r#"<draw:image draw:mime-type="image/svg+xml">"#));
    assert!(xml.contains(&crate::external::encode_image_data(SVG)?));
    assert!(xml.contains("</draw:frame>2</text:span>"));
    Ok(())
}

#[test]
fn first_batch_and_full_open_apply_the_same_default_graphic_crop_and_protection() -> Result<()> {
    let image = frame(1).replace(r#" draw:style-name="g""#, "");
    let body = format!("<text:p>{image}</text:p><text:p>2</text:p>");
    let mut parts = sample(OdfVersion::V1_3, &body)?;
    let index = parts.text(INDEX)?.replace(
        "</manifest:manifest>",
        r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#,
    );
    parts.set(INDEX, index)?;
    parts.add(
        STYLES,
        format!(
            r#"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:f="{FO}" o:version="1.3">
<o:styles><s:default-style s:family="graphic">
<s:graphic-properties s:protect="content" f:clip="rect(0.15pt, 0.0375pt, 0.075pt, 0.1875pt)"/>
</s:default-style></o:styles></o:document-styles>"#
        ),
    )?;
    let bytes = parts.encode()?;
    let (mut package, doc) = Package::open_first_bytes(&bytes, 1)?;
    let first = doc.snapshot()?;
    assert_eq!(package.load_progress().body.loaded, 1);
    assert_eq!(package.load_progress().body.total, 2);
    assert!(package.parts.loaded(STYLES));
    let next = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
    package.publish_load(&doc, next)?;
    let complete = doc.snapshot()?;
    let full = Package::open(&bytes)?.1.snapshot()?;
    let crop = Crop::new(25_000, 20_000, 5_000, 10_000)?;
    for snapshot in [&first, &complete, &full] {
        let model = snapshot.model();
        let id = model.order()[0];
        assert_eq!(picture(model, 0)?.crop, crop);
        assert_eq!(model.capability(id)?, Capability::ReadOnly);
        assert!(model.diagnostics().any(|d| {
            d.kind == DiagnosticKind::ProtectedRegion && d.location.object() == Some(id)
        }));
    }
    same_objects(full.model(), complete.model())
}

#[test]
fn a_word_document_keeps_its_pictures_inside_the_text() -> Result<()> {
    let data = picture_data(GIF.into())?;
    let image = || {
        Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 127_000,
            height_emu: 127_000,
            shape: Shape::Picture(Picture {
                data: data.clone(),
                crop: Crop::default(),
                alt_text: String::new(),
            }),
        })
    };
    let (package, doc) = Package::create(FileFormat::Docx(crate::Conformance::Transitional))?;
    let blank = doc.snapshot()?;
    let first = blank.model().order()[0];
    // Before, inside and after text with entities and spaces, two at one place, and an empty text.
    let expected = [
        ("a<&b  中c", vec![0, 2, 3, 3, 10]),
        ("", vec![0]),
        ("end", vec![]),
    ];
    let filled = doc.edit(blank.version(), |tx| {
        for (text, places) in &expected {
            let paragraph = tx.insert(Object::Paragraph((*text).into()))?;
            for &byte in places {
                let id = tx.insert(image())?;
                tx.set_picture_anchor(id, paragraph, byte)?;
            }
        }
        tx.remove(first)?;
        Ok(())
    })?;
    for version in VERSIONS {
        let plan = package.plan_conversion(&filled, FileFormat::Odt(version))?;
        let saved = Package::open(&plan.encode_confirmed()?)?.1.snapshot()?;
        let model = saved.model();
        let mut found: Vec<(String, Vec<usize>)> = Vec::new();
        for &id in model.order() {
            match model.object(id)? {
                Object::Paragraph(text) => found.push((text.to_string(), Vec::new())),
                _ => {
                    let (owner, byte) = model.picture_anchor(id)?.ok_or(Error::InvalidPackage)?;
                    let (text, places) = found.last_mut().ok_or(Error::InvalidPackage)?;
                    assert_eq!(
                        model.object(owner)?,
                        &Object::Paragraph(text.as_str().into())
                    );
                    places.push(byte);
                }
            }
        }
        let found: Vec<_> = found.iter().map(|(t, p)| (t.as_str(), p.clone())).collect();
        assert_eq!(found, expected);
    }
    Ok(())
}
