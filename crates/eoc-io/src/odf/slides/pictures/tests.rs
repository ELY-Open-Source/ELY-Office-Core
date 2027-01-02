use eoc_model::{Crop, Picture, PictureData};
use eoc_render::{ImageError, decode_image, picture_data};

use super::*;
use crate::odf::{self, CONTENT, INDEX, MANIFEST, STYLE, STYLES, XLINK, text::FO};
use crate::xml::parse;
use crate::{FileFormat, OdfVersion, Package, Parts};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="3"><circle r="1"/></svg>"#;
const PATH: &str = "Pictures/1 2.svg";
const ALT: &str = "初版往返校验文本<&>";

fn two_page_tiff() -> Vec<u8> {
    let mut data = b"II*\0\x08\0\0\0".to_vec();
    for (offset, next) in [(188u32, 98u32), (190, 0)] {
        data.extend(7u16.to_le_bytes());
        for (tag, ty, value) in [
            (256u16, 4u16, 2u32),
            (257, 4, 1),
            (258, 3, 8),
            (259, 3, 1),
            (262, 3, 1),
            (273, 4, offset),
            (279, 4, 2),
        ] {
            data.extend(tag.to_le_bytes());
            data.extend(ty.to_le_bytes());
            data.extend(1u32.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        data.extend(next.to_le_bytes());
    }
    assert_eq!(data.len(), 188);
    data.extend([1, 2, 3, 4]);
    data
}

fn object(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: -1,
        top_emu: 19,
        width_emu: 666_667,
        height_emu: 172_345,
        shape,
    })
}

fn at(model: &Model, index: usize) -> Result<&Picture> {
    let Shape::Picture(picture) = &drawing(model, model.order()[index])?.shape else {
        return Err(Error::Unrepresentable);
    };
    Ok(picture)
}

fn same_objects(expected: &Model, actual: &Model) -> Result<()> {
    assert_eq!(expected.order().len(), actual.order().len());
    for (&a, &b) in expected.order().iter().zip(actual.order()) {
        assert_eq!(expected.object(a)?, actual.object(b)?);
    }
    Ok(())
}

#[test]
fn all_profiles_round_trip_mixed_layers_and_the_complete_tiff() -> Result<()> {
    let source = two_page_tiff();
    let first = picture_data(source.as_slice().into())?;
    let crop = Crop::new(1, 2, 19_731, 55_555)?;
    for version in VERSIONS {
        let format = FileFormat::Odp(version);
        let (package, doc) = Package::create(format)?;
        let added = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(object(Shape::TextBox("1".into())))?;
            tx.insert(object(Shape::Picture(Picture {
                data: first.clone(),
                crop,
                alt_text: ALT.into(),
            })))?;
            tx.insert(object(Shape::TextBox("2".into())))?;
            Ok(())
        })?;
        let bytes = package.encode(&added)?;
        let (package, doc) = Package::open(&bytes)?;
        assert_eq!(package.input(), crate::Input::Document(format));
        let start = doc.snapshot()?;
        same_objects(added.model(), start.model())?;
        let original = at(start.model(), 1)?;
        assert_eq!(original.data.bytes(), source);
        assert_eq!(
            decode_image(original.data.bytes(), 1)?.page.rgba,
            [3, 3, 3, 255, 4, 4, 4, 255]
        );
        let id = start.model().order()[1];
        let inset = Crop::new(5_555, 14_321, 32_123, 3)?;
        let cropped = doc.edit(start.version(), |tx| tx.crop_picture(id, inset))?;
        let bytes = package.encode(&cropped)?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        same_objects(cropped.model(), start.model())?;
        assert_eq!(package.part("Pictures/eoc1.tif")?, source);
        let id = start.model().order()[1];
        let replacement = picture_data(SVG.into())?;
        let replaced = doc.edit(start.version(), |tx| tx.replace_picture(id, replacement))?;
        let bytes = package.encode(&replaced)?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        same_objects(replaced.model(), start.model())?;
        let pic = at(start.model(), 1)?;
        assert_eq!((pic.data.width_px(), pic.data.height_px()), (5, 3));
        assert_eq!(pic.data.bytes(), SVG);
        assert_eq!((pic.alt_text.as_str(), pic.crop), (ALT, inset));
        assert_eq!(package.part("Pictures/eoc1.tif")?, source);
        let id = start.model().order()[1];
        let deleted = doc.edit(start.version(), |tx| tx.remove(id).map(|_| ()))?;
        let bytes = package.encode(&deleted)?;
        let (package, doc) = Package::open(&bytes)?;
        same_objects(deleted.model(), doc.snapshot()?.model())?;
        assert_eq!(package.part("Pictures/eoc1.tif")?, source);
    }
    Ok(())
}

fn page(children: &str) -> String {
    format!(r#"<draw:page draw:master-page-name="Default">{children}</draw:page>"#)
}

fn frame(id: &str, z: u32, extra: &str) -> String {
    format!(
        r#"<draw:frame xml:id="{id}" draw:z-index="{z}" draw:style-name="g" svg:width="2cm" svg:height="1cm"><draw:image x:href="./Pictures/1%202.svg"/><svg:title>2</svg:title><svg:desc>1</svg:desc>{extra}</draw:frame>"#
    )
}

fn sample(pages: &str) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, OdfVersion::V1_4)?;
    let group = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}"><s:style s:name="g" s:family="graphic"><s:graphic-properties draw:opacity="75%" f:clip="rect(0.225pt, 0.375pt, 0.675pt, 0.75pt)"/></s:style></office:automatic-styles><office:body xmlns:x="{XLINK}" xmlns:u="urn:1">"#
    );
    let content = parts
        .text(CONTENT)?
        .replace("<office:body>", &group)
        .replace(odf::slides::blank(), pages);
    parts.set(CONTENT, content)?;
    let index = parts.text(INDEX)?.replace("</manifest:manifest>", &format!(
        r#"<manifest:file-entry manifest:full-path="{PATH}" manifest:media-type="image/svg+xml"/></manifest:manifest>"#
    ));
    parts.set(INDEX, index)?;
    parts.add_bytes(PATH, SVG.to_vec())?;
    Ok(parts)
}

#[test]
fn replacing_one_shared_image_retains_the_other_frame_and_style_verbatim() -> Result<()> {
    let one = frame("a", 10, r#"<u:data u:k="1"/>"#);
    let two = frame("b", 20, "");
    let parts = sample(&page(&format!("{one}{two}")))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let old = doc.snapshot()?;
    assert_eq!(
        at(old.model(), 0)?.crop,
        Crop::new(20_000, 10_000, 10_000, 30_000)?
    );
    let replacement = picture_data(two_page_tiff().into())?;
    let id = old.model().order()[0];
    let edited = doc.edit(old.version(), |tx| {
        tx.replace_picture(id, replacement)?;
        tx.crop_picture(id, Crop::default())
    })?;
    let bytes = package.encode(&edited)?;
    let out = Parts::read(&bytes)?;
    let content = out.text(CONTENT)?;
    assert!(content.contains(&two));
    assert!(content.contains(r#"<u:data u:k="1"/>"#));
    assert!(content.contains(r#"f:clip="rect(0.225pt, 0.375pt, 0.675pt, 0.75pt)""#));
    assert_eq!(content.matches(r#"draw:opacity="75%""#).count(), 2);
    assert_eq!(out.bytes(PATH)?, SVG);
    assert_eq!(out.bytes(STYLES)?, parts.bytes(STYLES)?);
    let index = parse(out.text(INDEX)?)?;
    let entry = odf::manifest_entry(index.root_element(), "Pictures/eoc1.tif")?;
    assert_eq!(
        entry.attribute((MANIFEST, "media-type")),
        Some("image/tiff")
    );
    let reopened = Package::open(&bytes)?.1.snapshot()?;
    same_objects(edited.model(), reopened.model())
}

#[test]
fn copy_and_reorder_rebind_only_the_changed_media_and_stacking_order() -> Result<()> {
    let label = r#"<draw:frame draw:z-index="20" svg:width="1cm" svg:height="1cm"><draw:text-box><text:p>2</text:p></draw:text-box></draw:frame>"#;
    let parts = sample(&page(&format!("{}{label}", frame("a", 10, ""))))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let ids = start.model().order();
    let data = picture_data(two_page_tiff().into())?;
    let mut label = drawing(start.model(), ids[1])?.clone();
    label.shape = Shape::TextBox("3".to_owned());
    let next = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate(ids[0])?;
        tx.replace_picture(copy, data)?;
        tx.move_to(ids[1], 0)?;
        tx.replace(ids[1], Object::Drawing(label))
    })?;
    let bytes = package.encode(&next)?;
    let out = Parts::read(&bytes)?;
    let content = parse(out.text(CONTENT)?)?;
    let frames: Vec<_> = content
        .descendants()
        .filter(|n| n.has_tag_name((DRAW, "frame")))
        .collect();
    let z: Vec<_> = frames
        .iter()
        .map(|n| n.attribute((DRAW, "z-index")))
        .collect();
    assert_eq!(z, [Some("10"), Some("20"), Some("21")]);
    assert!(
        frames[0]
            .children()
            .any(|n| n.has_tag_name((DRAW, "text-box")))
    );
    let href = |index: usize| {
        frames[index]
            .children()
            .find_map(|node| node.attribute((XLINK, "href")))
    };
    assert_eq!(href(1), Some("./Pictures/1%202.svg"));
    assert_eq!(href(2), Some("Pictures/eoc1.tif"));
    let reopened = Package::open(&bytes)?.1.snapshot()?;
    same_objects(next.model(), reopened.model())
}

#[test]
fn page_batches_and_reordering_keep_the_source_page_for_new_and_original_pictures() -> Result<()> {
    let pages = [
        page(""),
        page(&frame("a", 10, "")),
        page(&frame("b", 10, "")),
    ]
    .concat();
    let parts = sample(&pages)?;
    let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
    assert!(!package.parts.loaded(PATH));
    let batch = package.prepare_load(2)?.unwrap();
    package.publish_load(&doc, batch)?;
    assert!(package.parts.loaded(PATH));
    let start = doc.snapshot()?;
    let pages = start.model().slides();
    let data = picture_data(two_page_tiff().into())?;
    let next = doc.edit(start.version(), |tx| {
        tx.insert_on_slide(
            pages[0],
            Drawing {
                left_emu: 0,
                top_emu: 0,
                width_emu: 3,
                height_emu: 2,
                shape: Shape::Picture(Picture {
                    data,
                    crop: Crop::new(18_273, 1, 23, 4)?,
                    alt_text: "3".into(),
                }),
            },
        )?;
        tx.remove_slide(pages[1])?;
        tx.move_slide(pages[2], 0)
    })?;
    let bytes = package.encode(&next)?;
    let reopened = Package::open(&bytes)?.1.snapshot()?;
    same_objects(next.model(), reopened.model())?;
    assert_eq!(reopened.model().slides().len(), 2);
    for (i, &id) in reopened.model().order().iter().enumerate() {
        assert_eq!(
            reopened.model().slide_of(id)?,
            Some(reopened.model().slides()[i])
        );
    }
    Ok(())
}

#[test]
fn inline_data_replacement_does_not_create_a_part_or_drop_the_title() -> Result<()> {
    let data = crate::external::encode_image_data(SVG)?;
    let body = format!(
        r#"<draw:frame svg:width="1cm" svg:height="1cm"><draw:image draw:mime-type="image/svg+xml"><office:binary-data>{data}</office:binary-data></draw:image><svg:title>1</svg:title></draw:frame>"#
    );
    let parts = sample(&page(&body))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    assert_eq!(at(start.model(), 0)?.alt_text, "1");
    let id = start.model().order()[0];
    let data = picture_data(two_page_tiff().into())?;
    let next = doc.edit(start.version(), |tx| tx.replace_picture(id, data))?;
    let bytes = package.encode(&next)?;
    let out = Parts::read(&bytes)?;
    assert!(out.names().eq(parts.names()));
    assert_eq!(out.bytes(INDEX)?, parts.bytes(INDEX)?);
    assert!(
        out.text(CONTENT)?
            .contains(r#"draw:mime-type="image/tiff""#)
    );
    assert!(out.text(CONTENT)?.contains("<svg:title>1</svg:title>"));
    let reopened = Package::open(&bytes)?.1.snapshot()?;
    same_objects(next.model(), reopened.model())
}

#[test]
fn ambiguous_or_external_sources_stay_out_of_editable_picture_layers() -> Result<()> {
    let frames = [
        r#"<draw:image x:href="https://example.invalid/1.svg"/>"#,
        r#"<draw:image xml:base="https://example.invalid/" x:href="absent.svg"/>"#,
        r#"<draw:image x:href="Pictures/1%202.svg"/><draw:image x:href="Pictures/1%202.svg"/>"#,
        r#"<draw:object/><draw:image x:href="Pictures/1%202.svg"/>"#,
    ]
    .map(|images| format!(r#"<draw:frame svg:width="2cm" svg:height="1cm">{images}</draw:frame>"#));
    let parts = sample(&page(&frames.concat()))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    assert!(start.model().order().is_empty());
    assert_eq!(
        start
            .model()
            .diagnostics()
            .filter(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject)
            .count(),
        4
    );
    let encoded = Parts::read(&package.encode(&start)?)?;
    assert_eq!(encoded.bytes(CONTENT)?, parts.bytes(CONTENT)?);
    Ok(())
}

#[test]
fn cannot_delete_a_referenced_picture_or_unknown_frame_extension() -> Result<()> {
    let animation = r#"<a:par xmlns:a="urn:oasis:names:tc:opendocument:xmlns:animation:1.0" xmlns:s="urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0" s:targetElement="a"/>"#;
    for value in [
        format!("{}{animation}", frame("a", 10, "")),
        frame("b", 10, "<u:data/>"),
    ] {
        let parts = sample(&page(&value))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let next = doc.edit(start.version(), |tx| tx.remove(id).map(|_| ()))?;
        assert_eq!(package.encode(&next), Err(Error::Unrepresentable));
        assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
    }
    Ok(())
}

#[test]
fn rejects_inconsistent_or_active_replacements_without_touching_the_original() -> Result<()> {
    let parts = sample(&page(&frame("a", 10, "")))?;
    let active = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><image href="https://example.invalid/"/></svg>"#;
    for (bytes, expected) in [
        (SVG, ImageError::DimensionMismatch),
        (active.as_slice(), ImageError::ExternalContent),
    ] {
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let replacement = PictureData::new(bytes.into(), 1, 1)?;
        let next = doc.edit(start.version(), |tx| tx.replace_picture(id, replacement))?;
        assert_eq!(package.encode(&next), Err(Error::Image(expected)));
        assert_eq!(package.part(PATH)?, SVG);
        assert_eq!(package.part(INDEX)?, parts.bytes(INDEX)?);
    }
    Ok(())
}
