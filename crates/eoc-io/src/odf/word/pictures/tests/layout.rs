use eoc_model::{AnchorAlign, HorizontalOrigin, PictureLayout, VerticalOrigin, WrapMode, WrapSide};

use super::*;
use crate::odf::SVG as SVG_NS;

fn placement(model: &Model, index: usize) -> Result<&PictureLayout> {
    model
        .picture_layout(model.order()[index])?
        .ok_or(Error::InvalidPackage)
}

fn through() -> PictureLayout {
    PictureLayout {
        wrap: WrapMode::Through,
        side: WrapSide::Largest,
        horizontal: HorizontalOrigin::Character,
        vertical: VerticalOrigin::Paragraph,
        align_x: Some(AnchorAlign::Center),
        align_y: Some(AnchorAlign::End),
        distances: [1, 27, 113, 72_101],
        contour: vec![
            (0, 0),
            (21600, 0),
            (10800, 9400),
            (21600, 21600),
            (0, 21600),
        ],
        ..PictureLayout::default()
    }
}

#[test]
fn mixed_layout_edits_clone_the_graphic_style_and_keep_shared_media() -> Result<()> {
    let first = frame(1).replace("</draw:frame>", r#"<u:k u:n="3"/></draw:frame>"#);
    let second = frame(2);
    let body = format!("<text:p>1{first}2</text:p><text:p>{second}</text:p>");
    for version in VERSIONS {
        let parts = sample(version, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[1];
        assert_eq!(placement(original.model(), 1)?, &PictureLayout::default());
        let changed = doc.edit(original.version(), |tx| {
            tx.set_picture_layout(id, through())
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let saved = reopened.snapshot()?;
        same_objects(original.model(), saved.model())?;
        assert_eq!(placement(saved.model(), 1)?, &through());
        assert_eq!(placement(saved.model(), 2)?, &PictureLayout::default());
        assert_eq!(copy.part(INDEX)?, parts.bytes(INDEX)?);
        assert_eq!(copy.part(SOURCE)?, GIF);
        let source = copy.parts.text(CONTENT)?;
        assert!(source.contains(&second));
        assert!(source.contains(r#"<u:k u:n="3"/></draw:frame>2</text:p>"#));
        assert_eq!(source.matches(r#"draw:opacity="75%""#).count(), 2);
        let tree = parse(source)?;
        let f = tree
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "frame")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(f.attribute((TEXT, "anchor-type")), Some("char"));
        let poly = f
            .children()
            .find(|n| n.has_tag_name((DRAW, "contour-polygon")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(poly.attribute((SVG_NS, "viewBox")), Some("0 0 21600 21600"));
        assert_eq!(
            poly.attribute((DRAW, "points")),
            Some("0,0 21600,0 10800,9400 21600,21600 0,21600")
        );
        let name = f.attribute((DRAW, "style-name")).ok_or(Error::InvalidXml)?;
        let props = tree
            .descendants()
            .find(|n| n.attribute((STYLE, "name")) == Some(name))
            .and_then(|n| n.first_element_child())
            .ok_or(Error::InvalidXml)?;
        assert_eq!(props.attribute((STYLE, "wrap")), Some("biggest"));
        assert_eq!(props.attribute((STYLE, "wrap-contour")), Some("true"));
        assert_eq!(props.attribute((STYLE, "wrap-contour-mode")), Some("full"));
        assert_eq!(props.attribute((STYLE, "horizontal-rel")), Some("char"));
        assert_eq!(props.attribute((STYLE, "vertical-rel")), Some("paragraph"));

        let next = PictureLayout {
            wrap: WrapMode::Square,
            side: WrapSide::Right,
            horizontal: HorizontalOrigin::Margin,
            vertical: VerticalOrigin::Page,
            ..PictureLayout::default()
        };
        let crop = Crop::new(2_341, 832, 999, 10_000)?;
        let data = picture_data(SVG.into())?;
        let changed_again = reopened.edit(saved.version(), |tx| {
            let id = saved.model().order()[1];
            tx.crop_picture(id, crop)?;
            tx.replace_picture(id, data)?;
            tx.set_picture_layout(id, next.clone())
        })?;
        let (updated, doc_again) = Package::open(&copy.encode(&changed_again)?)?;
        let roundtrip = doc_again.snapshot()?;
        same_objects(changed_again.model(), roundtrip.model())?;
        assert_eq!(placement(roundtrip.model(), 1)?, &next);
        assert_eq!(picture(roundtrip.model(), 1)?.crop, crop);
        assert_eq!(picture(roundtrip.model(), 1)?.data.bytes(), SVG);
        assert_eq!(picture(roundtrip.model(), 2)?.data.bytes(), GIF);
        assert!(updated.parts.text(CONTENT)?.contains(&second));
        assert!(!updated.parts.text(CONTENT)?.contains("contour-polygon"));
        assert_eq!(updated.part(SOURCE)?, GIF);
        let undone = doc.undo(changed.version())?;
        let (restored, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(restored.part(CONTENT)?, parts.bytes(CONTENT)?);
        let replay = doc.redo(undone.version())?;
        let (_, again) = Package::open(&package.encode(&replay)?)?;
        assert_eq!(placement(again.snapshot()?.model(), 1)?, &through());
    }
    Ok(())
}

#[test]
fn imported_contours_follow_resizing_without_changing_relative_crop() -> Result<()> {
    let poly = r#"<draw:contour-polygon svg:width="2cm" svg:height="1cm" svg:viewBox="5 7 100 100" draw:points="5,7 105,7 105,107"/>"#;
    let image = frame(1)
        .replace(
            r#"text:anchor-type="as-char""#,
            r#"text:anchor-type="paragraph" svg:x="-0.5cm" svg:y="4cm""#,
        )
        .replace("<svg:desc>", &format!("{poly}<svg:desc>"));
    let mut parts = sample(
        OdfVersion::V1_3,
        &format!("<text:p>{image}</text:p><text:p>2</text:p>"),
    )?;
    let xml=parts.text(CONTENT)?.replace(r#"draw:opacity="75%""#,r#"s:wrap="parallel" s:wrap-contour="true" s:wrap-contour-mode="outside" s:horizontal-rel="paragraph" s:vertical-rel="paragraph" s:vertical-pos="middle" s:horizontal-pos="from-left" f:margin="1mm" f:margin-right="2mm""#);
    parts.set(CONTENT, xml)?;
    let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
    let first = doc.snapshot()?;
    let expected = PictureLayout {
        wrap: WrapMode::Tight,
        horizontal: HorizontalOrigin::Column,
        vertical: VerticalOrigin::Paragraph,
        align_y: Some(AnchorAlign::Center),
        distances: [36000, 72000, 36000, 36000],
        contour: vec![(0, 0), (21600, 0), (21600, 21600)],
        ..PictureLayout::default()
    };
    assert_eq!(placement(first.model(), 0)?, &expected);
    let next = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
    package.publish_load(&doc, next)?;
    let original = doc.snapshot()?;
    let id = original.model().order()[0];
    assert_eq!(placement(original.model(), 0)?, &expected);
    let mut image = super::super::drawing(original.model(), id)?.clone();
    assert_eq!((image.left_emu, image.top_emu), (-180_000, 0));
    image.width_emu = 900_001;
    image.height_emu = 333_333;
    image.left_emu = -123_456;
    let changed = doc.edit(original.version(), |tx| {
        tx.replace(id, Object::Drawing(image))
    })?;
    let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
    let saved = reopened.snapshot()?;
    same_objects(changed.model(), saved.model())?;
    assert_eq!(placement(saved.model(), 0)?, &expected);
    assert_eq!(
        picture(saved.model(), 0)?.crop,
        picture(original.model(), 0)?.crop
    );
    let xml = parse(copy.parts.text(CONTENT)?)?;
    let poly = xml
        .descendants()
        .find(|n| n.has_tag_name((DRAW, "contour-polygon")))
        .ok_or(Error::InvalidXml)?;
    let f = poly.parent_element().ok_or(Error::InvalidXml)?;
    for key in ["width", "height"] {
        assert_eq!(poly.attribute((SVG_NS, key)), f.attribute((SVG_NS, key)));
    }
    assert_eq!(f.attribute((SVG_NS, "y")), Some("4cm"));
    Ok(())
}

#[test]
fn unsupported_layout_stays_read_only_and_survives_unrelated_text_edits() -> Result<()> {
    for source in [
        frame(1).replace(r#"text:anchor-type="as-char""#,r#"text:anchor-type="page" text:anchor-page-number="2""#),
        frame(1).replace("<svg:desc>",r#"<draw:contour-path svg:viewBox="0 0 1 1" svg:width="2cm" svg:height="1cm" svg:d="M0 0L1 1L1 0Z"/><svg:desc>"#),
        frame(1).replace("<draw:frame ",&format!(r#"<draw:frame xmlns:s="{STYLE}" s:rel-width="50%" "#)),
    ] {
        let parts=sample(OdfVersion::V1_4,&format!("<text:p>{source}</text:p><text:p>1</text:p>"))?;
        let (package,doc)=Package::open(&parts.encode()?)?;
        let original=doc.snapshot()?;
        let id=original.model().order()[0];
        assert_eq!(original.model().capability(id)?,Capability::Preserve);
        assert_eq!(original.model().picture_layout(id)?,None);
        assert_eq!(picture(original.model(),0)?.data.bytes(),GIF);
        let attempted=doc.edit(original.version(),|tx|tx.set_picture_layout(id,through()));
        assert!(matches!(attempted,Err(ModelError::Restricted{reason:DiagnosticKind::UnsupportedObject,..})));
        let changed=doc.edit(original.version(),|tx|tx.replace(original.model().order()[1],Object::Paragraph("2".into())))?;
        let (copy,reopened)=Package::open(&package.encode(&changed)?)?;
        assert_eq!(copy.parts.text(CONTENT)?,parts.text(CONTENT)?.replace(">1<",">2<"));
        assert_eq!(copy.part(SOURCE)?,GIF);
        same_objects(changed.model(),reopened.snapshot()?.model())?;
    }
    Ok(())
}

#[test]
fn reject_unavailable_floating_constraints_before_replacing_the_source() -> Result<()> {
    let base = PictureLayout {
        wrap: WrapMode::Square,
        ..PictureLayout::default()
    };
    for version in VERSIONS {
        let parts = sample(version, &format!("<text:p>{}</text:p>", frame(1)))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        for layout in [
            PictureLayout {
                locked: true,
                ..base.clone()
            },
            PictureLayout {
                layout_in_cell: false,
                ..base.clone()
            },
            PictureLayout {
                vertical: VerticalOrigin::Line,
                ..base.clone()
            },
            PictureLayout {
                align_y: Some(AnchorAlign::Inside),
                ..base.clone()
            },
            PictureLayout {
                allow_overlap: false,
                ..base.clone()
            },
        ] {
            let original = doc.snapshot()?;
            let id = original.model().order()[0];
            let changed = doc.edit(original.version(), |tx| {
                tx.set_picture_layout(id, layout.clone())
            })?;
            if !layout.allow_overlap
                && matches!(version, OdfVersion::V1_4 | OdfVersion::V1_4Extended)
            {
                let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
                assert_eq!(placement(reopened.snapshot()?.model(), 0)?, &layout);
                let tree = parse(copy.parts.text(CONTENT)?)?;
                assert!(
                    tree.descendants()
                        .any(|n| n.attribute((DRAW, "allow-overlap")) == Some("false"))
                );
            } else {
                assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
            }
            assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
            doc.undo(changed.version())?;
        }
    }
    Ok(())
}
