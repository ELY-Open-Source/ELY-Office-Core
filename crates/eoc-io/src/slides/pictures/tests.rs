use super::*;
use crate::opc::{TYPES, blank, override_xml, relationship};
use crate::{DocumentApp, FileFormat, Package};
use eoc_model::{Capability, DiagnosticKind, Snapshot};
use eoc_render::{ImageError, picture_data};

const PATH: &str = "ppt/slides/slide1.xml";
const RELS: &str = "ppt/slides/_rels/slide1.xml.rels";
const MEDIA: &str = "ppt/media/source.bmp";
const BMP: &[u8] = &[
    66, 77, 36, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 12, 0, 0, 0, 2, 0, 1, 0, 1, 0, 1, 0, 0, 0, 255,
    255, 0, 0, 0x80, 0, 0, 0,
];
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

fn shape(id: u32) -> String {
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="{id}" descr="初版往返校验文本 &amp; {id}"/>
<p:cNvPicPr><d:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>
<p:blipFill><d:blip k:embed="pic"/><d:srcRect l="5%" t="1.234%"/>
<d:stretch><d:fillRect/></d:stretch></p:blipFill><p:spPr><d:xfrm><d:off x="-635" y="635"/>
<d:ext cx="1000000" cy="480000"/></d:xfrm><d:prstGeom prst="rect"><d:avLst/></d:prstGeom>
</p:spPr></p:pic>"#
    )
}

fn fixture(class: Conformance, shapes: &str) -> Result<Parts> {
    let mut parts = blank(DocumentApp::Show, class)?;
    let slide = parts
        .text(PATH)?
        .replace(
            "<p:sld ",
            &format!(
                r#"<p:sld xmlns:d="{}" xmlns:k="{}" xmlns:u="urn:1" "#,
                class.drawing(),
                class.rel()
            ),
        )
        .replace("</p:spTree>", &format!("{shapes}</p:spTree>"));
    parts.set(PATH, slide)?;
    parts.set(
        RELS,
        parts.text(RELS)?.replace(
            "</Relationships>",
            &format!(
                r#"<Relationship Id="pic" Type="{}/image" Target="../media/source.bmp"/>
<Relationship Id="ext" Type="{}/image" TargetMode="External" Target="https://example.invalid/"/>
<Relationship Id="unknown" Type="urn:1" Target="/custom/item.bin"/></Relationships>"#,
                class.rel(),
                class.rel()
            ),
        ),
    )?;
    parts.set(
        TYPES,
        parts.text(TYPES)?.replace(
            "</Types>",
            &format!(
                r#"<Default Extension="bmp" ContentType="image/bmp"/>{}</Types>"#,
                override_xml("custom/item.bin", "application/octet-stream")?
            ),
        ),
    )?;
    parts.add_bytes(MEDIA, BMP.to_vec())?;
    parts.add_bytes("custom/item.bin", vec![0, 255, 15])?;
    Ok(parts)
}

fn roundtrip(package: &Package, state: &Snapshot) -> Result<Parts> {
    let bytes = package.encode(state)?;
    let reopened = Package::open(&bytes)?.1.snapshot()?;
    assert_eq!(state.model().order().len(), reopened.model().order().len());
    for (&old, &new) in state.model().order().iter().zip(reopened.model().order()) {
        assert_eq!(state.model().object(old)?, reopened.model().object(new)?);
    }
    Parts::read(&bytes)
}

fn object(bytes: &[u8]) -> Result<Object> {
    Ok(Object::Drawing(Drawing {
        left_emu: -1,
        top_emu: 2,
        width_emu: 12345,
        height_emu: 34567,
        shape: Shape::Picture(Picture {
            data: picture_data(bytes.into())?,
            crop: Crop::new(5, 5000, 0, 0)?,
            alt_text: "初版往返校验文本<&>\r\n\t".into(),
        }),
    }))
}

#[test]
fn insert_into_blank_slide_keeps_uncropped_original_and_all_neighbor_parts() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = Package::create(FileFormat::Pptx(class))?;
        let original = doc.snapshot()?;
        let initial = Parts::read(&package.encode(&original)?)?;
        let picture = object(BMP)?;
        let next = doc.edit(original.version(), |tx| tx.insert(picture).map(|_| ()))?;
        let out = roundtrip(&package, &next)?;
        let book = Opc::open(&out)?;
        assert_eq!(book.class, class);
        let path = book.related(PATH, "rIdImage1", "image")?;
        assert_eq!(out.bytes(&path)?, BMP);
        assert!(out.text(PATH)?.contains(match class {
            Conformance::Strict => r#"l="0.005%" t="5.000%""#,
            Conformance::Transitional => r#"l="5" t="5000""#,
        }));
        for name in initial
            .names()
            .filter(|&n| ![PATH, RELS, TYPES].contains(&n))
        {
            assert_eq!(initial.bytes(name)?, out.bytes(name)?);
        }
        let undo = doc.undo(next.version())?;
        let back = roundtrip(&package, &undo)?;
        assert!(!back.contains(&path));
        assert_eq!(back.text(PATH)?, initial.text(PATH)?);
    }
    Ok(())
}

#[test]
fn new_text_boxes_and_pictures_share_a_single_blank_slide_in_layer_order() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = Package::create(FileFormat::Pptx(class))?;
        let first = object(BMP)?;
        let second = object(GIF)?;
        let text = Object::Drawing(Drawing {
            left_emu: 1,
            top_emu: 2,
            width_emu: 3,
            height_emu: 4,
            shape: Shape::TextBox("初版往返校验文本".into()),
        });
        let next = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(first)?;
            tx.insert(text)?;
            tx.insert(second)?;
            Ok(())
        })?;
        let saved = roundtrip(&package, &next)?;
        let book = Opc::open(&saved)?;
        assert_eq!(
            saved.bytes(&book.related(PATH, "rIdImage1", "image")?)?,
            BMP
        );
        assert_eq!(
            saved.bytes(&book.related(PATH, "rIdImage2", "image")?)?,
            GIF
        );
        let nodes = xml::parse(saved.text(PATH)?)?;
        let ids: Vec<_> = nodes
            .descendants()
            .filter(|node| node.has_tag_name((class.presentation(), "cNvPr")))
            .filter_map(|node| node.attribute("id"))
            .collect();
        assert_eq!(ids, ["1", "2", "3", "4"]);
    }
    Ok(())
}

#[test]
fn shared_image_crop_replace_and_undo_keep_unselected_text_and_picture_verbatim() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let first = shape(2).replace(" t=\"1.234%\"", " t=\"1.234%\" u:n=\"1\"");
        let text = super::super::shape_xml(class, (1, 2, 3, 4), "初版往返校验文本", 3, 1)?;
        let tail = format!("{text}{}", shape(4));
        let parts = fixture(class, &format!("{first}{tail}"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let ids = initial.model().order();
        assert_eq!(ids.len(), 3);
        let (position, picture) = drawing(initial.model(), ids[0])?;
        assert_eq!(position, (-635, 635, 1_000_000, 480_000));
        assert_eq!(picture.alt_text, "初版往返校验文本 & 2");
        assert_eq!(picture.crop, Crop::new(5000, 1234, 0, 0)?);
        assert_eq!((picture.data.width_px(), picture.data.height_px()), (2, 1));
        let neighbor = drawing(initial.model(), ids[2])?.1;
        assert!(std::ptr::eq(picture.data.bytes(), neighbor.data.bytes()));
        let crop = Crop::new(2575, 1234, 2500, 30)?;
        let cropped = doc.edit(initial.version(), |tx| tx.crop_picture(ids[0], crop))?;
        let cropped_parts = roundtrip(&package, &cropped)?;
        assert!(cropped_parts.text(PATH)?.contains(r#"t="1.234%" u:n="1""#));
        assert!(cropped_parts.text(PATH)?.contains(&tail));
        for name in parts.names().filter(|&n| n != PATH) {
            assert_eq!(parts.bytes(name)?, cropped_parts.bytes(name)?);
        }
        let data = picture_data(GIF.into())?;
        let changed = doc.edit(cropped.version(), |tx| tx.replace_picture(ids[0], data))?;
        let output = roundtrip(&package, &changed)?;
        assert_eq!(drawing(changed.model(), ids[0])?.1.crop, crop);
        assert_eq!(
            output.text(PATH)?,
            cropped_parts
                .text(PATH)?
                .replacen(r#"k:embed="pic""#, r#"k:embed="rIdImage1""#, 1)
        );
        assert_eq!(output.bytes(MEDIA)?, BMP);
        let target = Opc::open(&output)?.related(PATH, "rIdImage1", "image")?;
        assert_eq!(output.bytes(&target)?, GIF);
        assert_eq!(
            output.bytes("custom/item.bin")?,
            parts.bytes("custom/item.bin")?
        );
        let undo = roundtrip(&package, &doc.undo(changed.version())?)?;
        assert_eq!(undo.text(PATH)?, cropped_parts.text(PATH)?);
        assert_eq!(undo.text(RELS)?, parts.text(RELS)?);
        assert!(!undo.contains(&target));
    }
    Ok(())
}

#[test]
fn mixed_layer_copy_move_insert_delete_and_text_edit_reopen_in_order() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let text = super::super::shape_xml(class, (1, 2, 3, 4), "1", 3, 1)?;
        let parts = fixture(class, &format!("{}{text}{}<p:extLst/>", shape(2), shape(4)))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let ids = initial.model().order();
        let inserted = object(GIF)?;
        let edited = doc.edit(initial.version(), |tx| {
            let copy = tx.duplicate(ids[0])?;
            tx.crop_picture(copy, Crop::default())?;
            tx.move_to(copy, 0)?;
            tx.remove(ids[2])?;
            let new = tx.insert(inserted)?;
            tx.move_to(new, 1)?;
            let Object::Drawing(mut textbox) = tx.model().object(ids[1])?.clone() else {
                unreachable!()
            };
            textbox.shape = Shape::TextBox("2".into());
            tx.replace(ids[1], Object::Drawing(textbox))
        })?;
        let out = roundtrip(&package, &edited)?;
        let slide = out.text(PATH)?;
        assert!(slide.contains(&shape(2)));
        assert!(!slide.contains(&shape(4)));
        assert!(slide.contains(&text.replace(">1<", ">2<")));
        assert_eq!(slide.matches("k:embed=\"pic\"").count(), 2);
        assert_eq!(slide.matches("<p:pic").count(), 3);
        assert!(slide.contains("<p:extLst/></p:spTree>"));
        let deleted = doc.edit(edited.version(), |tx| {
            for &id in edited.model().order() {
                if is_picture(edited.model(), id) {
                    tx.remove(id)?;
                }
            }
            Ok(())
        })?;
        let only_text = roundtrip(&package, &deleted)?;
        assert!(!only_text.text(PATH)?.contains("<p:pic"));
        assert_eq!(only_text.bytes(MEDIA)?, BMP);
        assert_eq!(only_text.text(RELS)?, parts.text(RELS)?);
    }
    Ok(())
}

#[test]
fn replacing_one_slide_preserves_the_other_slides_shared_image() -> Result<()> {
    let class = Conformance::Strict;
    let mut parts = fixture(class, &shape(2))?;
    let main = "ppt/presentation.xml";
    let main_rels = relationship::path(main);
    let second = "ppt/slides/slide2.xml";
    let second_rels = relationship::path(second);
    parts.add(second, parts.text(PATH)?.into())?;
    parts.add(&second_rels, parts.text(RELS)?.into())?;
    parts.set(
        main,
        parts.text(main)?.replace(
            "</p:sldIdLst>",
            r#"<p:sldId id="257" r:id="s2"/></p:sldIdLst>"#,
        ),
    )?;
    parts.set(&main_rels, parts.text(&main_rels)?.replace("</Relationships>", &format!(
        r#"<Relationship Id="s2" Type="{}/slide" Target="slides/slide2.xml"/></Relationships>"#,
        class.rel()
    )))?;
    let content = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
    parts.set(
        TYPES,
        parts.text(TYPES)?.replace(
            "</Types>",
            &format!("{}</Types>", override_xml(second, content)?),
        ),
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let first = before.model().order()[0];
    let replacement = picture_data(GIF.into())?;
    let changed = doc.edit(before.version(), |tx| {
        tx.replace_picture(first, replacement)
    })?;
    let out = roundtrip(&package, &changed)?;
    for path in [second, &second_rels, MEDIA, main, &main_rels] {
        assert_eq!(parts.bytes(path)?, out.bytes(path)?);
    }
    Ok(())
}

#[test]
fn picture_comment_follows_original_id_and_blocks_dangling_deletion() -> Result<()> {
    let class = Conformance::Transitional;
    let mut parts = fixture(class, &shape(2))?;
    let path = "ppt/comments/comment1.xml";
    let comments = r#"<ac:deMkLst xmlns:ac="http://schemas.microsoft.com/office/drawing/2013/main/command"><ac:picMk id="2"/></ac:deMkLst>"#;
    parts.add(path, comments.into())?;
    parts.set(RELS, parts.text(RELS)?.replace("</Relationships>", r#"<Relationship Id="c" Type="http://schemas.microsoft.com/office/2018/10/relationships/comments" Target="../comments/comment1.xml"/></Relationships>"#))?;
    parts.set(
        TYPES,
        parts.text(TYPES)?.replace(
            "</Types>",
            &format!("{}</Types>", override_xml(path, "application/xml")?),
        ),
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let data = picture_data(GIF.into())?;
    let changed = doc.edit(initial.version(), |tx| {
        tx.replace_picture(id, data)?;
        tx.crop_picture(id, Crop::default())
    })?;
    let saved = roundtrip(&package, &changed)?;
    assert_eq!(saved.text(path)?, comments);
    assert!(
        saved
            .text(PATH)?
            .contains(r#"<p:cNvPr id="2" name="2" descr="初版往返校验文本 &amp; 2"/>"#)
    );
    let deleted = doc.edit(changed.version(), |tx| tx.remove(id).map(drop))?;
    assert_eq!(package.encode(&deleted), Err(Error::Unrepresentable));
    assert_eq!(roundtrip(&package, &changed)?.text(path)?, comments);
    Ok(())
}

#[test]
fn first_crop_and_bounds_patch_preserve_the_original_title_and_other_attributes() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let source = shape(2)
            .replace(" descr=", " title=")
            .replace(r#"<d:srcRect l="5%" t="1.234%"/>"#, "")
            .replace(r#" y="635""#, r#" y="00635" u:z="0""#);
        let parts = fixture(class, &source)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let (_, picture) = drawing(initial.model(), id)?;
        assert_eq!(picture.alt_text, "初版往返校验文本 & 2");
        assert_eq!(picture.crop, Crop::default());
        let crop = Crop::new(500, 1500, 2500, 3500)?;
        let changed = doc.edit(initial.version(), |tx| {
            tx.crop_picture(id, crop)?;
            let Object::Drawing(mut drawing) = tx.model().object(id)?.clone() else {
                unreachable!()
            };
            drawing.left_emu = 74;
            drawing.height_emu = 25;
            tx.replace(id, Object::Drawing(drawing))
        })?;
        let output = roundtrip(&package, &changed)?;
        let expected = source
            .replace(r#"x="-635""#, r#"x="74""#)
            .replace(r#"cy="480000""#, r#"cy="25""#)
            .replace(
                r#"k:embed="pic"/>"#,
                &format!(r#"k:embed="pic"/>{}"#, picture::crop_xml(class, crop)),
            );
        assert!(output.text(PATH)?.contains(&expected));
        for name in parts.names().filter(|&n| n != PATH) {
            assert_eq!(output.bytes(name)?, parts.bytes(name)?);
        }
    }
    Ok(())
}

#[test]
fn external_and_alternate_images_are_preserved_while_neighbor_crop_is_editable() -> Result<()> {
    let class = Conformance::Transitional;
    let linked = shape(3).replace("k:embed=\"pic\"", "k:embed=\"pic\" k:link=\"ext\"");
    let other = shape(4).replace("<d:blip k:embed=\"pic\"/>",
        r#"<d:blip k:embed="pic"><d:extLst><d:ext uri="urn:1"><u:svgBlip k:embed="pic"/></d:ext></d:extLst></d:blip>"#);
    let tail = format!("{linked}{other}");
    let parts = fixture(class, &format!("{}{tail}", shape(2)))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    assert_eq!(before.model().order().len(), 1);
    assert_eq!(
        before
            .model()
            .diagnostics()
            .filter(|d| d.kind == DiagnosticKind::UnsupportedObject)
            .count(),
        2
    );
    let first = before.model().order()[0];
    let changed = doc.edit(before.version(), |tx| {
        tx.crop_picture(first, Crop::default())
    })?;
    let out = roundtrip(&package, &changed)?;
    assert!(out.text(PATH)?.contains(&tail));
    assert_eq!(out.text(RELS)?, parts.text(RELS)?);
    assert_eq!(out.bytes(MEDIA)?, BMP);
    Ok(())
}

#[test]
fn protected_crop_stale_geometry_and_referenced_deletion_never_overwrite_source() -> Result<()> {
    let class = Conformance::Strict;
    let locked = shape(2).replace("noChangeAspect", "noCrop");
    let parts = fixture(class, &locked)?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    assert_ne!(before.model().capability(id)?, Capability::Editable);
    assert!(
        doc.edit(before.version(), |tx| tx.crop_picture(id, Crop::default()))
            .is_err()
    );
    let mut parts = fixture(class, &shape(2))?;
    parts.set(
        PATH,
        parts.text(PATH)?.replace(
            "</p:sld>",
            r#"<p:timing><p:bldLst><p:bldP spid="2" grpId="0"/></p:bldLst></p:timing></p:sld>"#,
        ),
    )?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let invalid = PictureData::new(GIF.into(), 2, 1)?;
    let changed = doc.edit(before.version(), |tx| tx.replace_picture(id, invalid))?;
    assert_eq!(
        package.encode(&changed),
        Err(Error::Image(ImageError::DimensionMismatch))
    );
    let restored = doc.undo(changed.version())?;
    let deleted = doc.edit(restored.version(), |tx| tx.remove(id).map(drop))?;
    assert_eq!(package.encode(&deleted), Err(Error::Unrepresentable));
    assert_eq!(roundtrip(&package, &before)?.text(PATH)?, parts.text(PATH)?);
    Ok(())
}

/// A 2 by 1 PNG with valid checksums whose compressed pixels cannot be read.
const UNREADABLE: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 244, 34, 127, 138, 0, 0, 0, 6, 73, 68, 65, 84, 120, 156, 255, 255, 255, 255, 29, 202,
    124, 158, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[test]
fn a_picture_with_unreadable_pixels_opens_is_reported_when_drawn_and_survives_a_text_edit()
-> Result<()> {
    let mut parts = fixture(Conformance::Transitional, &shape(9))?;
    parts.set_bytes(MEDIA, UNREADABLE.to_vec())?;
    let types = parts.text(TYPES)?.replace("image/bmp", "image/png");
    parts.set(TYPES, types)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let Object::Drawing(drawing) = start.model().object(id)? else {
        panic!()
    };
    let Shape::Picture(picture) = &drawing.shape else {
        panic!()
    };
    assert_eq!((picture.data.width_px(), picture.data.height_px()), (2, 1));
    assert_eq!(
        eoc_render::decode_picture(&picture.data),
        Err(ImageError::InvalidData)
    );
    assert_eq!(
        picture_data(UNREADABLE.into()),
        Err(ImageError::InvalidData)
    );
    let mut moved = drawing.clone();
    moved.left_emu += 635;
    let next = doc.edit(start.version(), |tx| {
        tx.replace(id, Object::Drawing(moved)).map(|_| ())
    })?;
    assert_eq!(roundtrip(&package, &next)?.bytes(MEDIA)?, UNREADABLE);
    Ok(())
}

#[test]
fn an_empty_picture_placeholder_is_kept_and_noted_as_absent_from_the_still_slide() -> Result<()> {
    let holder = |props: &str| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="7" name="Picture Placeholder 2"/><p:cNvSpPr/>
<p:nvPr><p:ph type="pic" idx="1"/></p:nvPr></p:nvSpPr><p:spPr>{props}</p:spPr></p:sp>"#
        )
    };
    // A fill of its own could be visible, so that shape still counts as unread.
    let filled = r#"<d:solidFill><d:srgbClr val="FF0000"/></d:solidFill>"#;
    for (props, impact) in [
        ("", eoc_model::Impact::NotOnSlide),
        (filled, eoc_model::Impact::OriginalRequired),
    ] {
        let parts = fixture(Conformance::Transitional, &(holder(props) + &shape(9)))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        assert_eq!(start.model().order().len(), 1);
        let issues: Vec<_> = start.model().diagnostics().collect();
        let [issue] = issues.as_slice() else {
            panic!("{issues:?}")
        };
        assert_eq!((issue.source_slide, issue.impact), (Some(page), impact));
        assert_eq!(issue.kind, DiagnosticKind::UnsupportedObject);
        let saved = Parts::read(&package.encode(&start)?)?;
        assert!(saved.text(PATH)?.contains(&holder(props)));
    }
    Ok(())
}
