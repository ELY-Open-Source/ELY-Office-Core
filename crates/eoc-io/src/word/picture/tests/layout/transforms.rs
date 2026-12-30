use super::*;
use eoc_model::{DrawingStyle, EditTarget};

fn style(angle: i32, flip_x: bool, flip_y: bool) -> DrawingStyle {
    DrawingStyle {
        angle,
        flip_x,
        flip_y,
        ..Default::default()
    }
}

fn binding(model: &Model, image: usize, paragraph: usize, byte: usize) -> Result<()> {
    let ids = model.order();
    assert_eq!(
        model.picture_anchor(ids[image])?,
        Some((ids[paragraph], byte))
    );
    Ok(())
}

#[test]
fn rotating_and_flipping_an_attached_image_patches_only_its_transform() -> Result<()> {
    for class in [Strict, Transitional] {
        let xfrm = r#"<a:xfrm rot='5400000' flipH="true" flipV="false">"#;
        let source = anchor(class, 1, 23, SQUARE).replace("<a:xfrm>", xfrm);
        let next = frame(class, 2);
        let last = anchor(class, 3, 44, SQUARE);
        let body = format!(
            "<w:p><w:r><w:t>形式&#38;</w:t><w:tab/>{source}<w:t>2</w:t>{next}</w:r></w:p><w:p><w:r>{last}</w:r></w:p>"
        );
        let parts = fixture(class, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let ids = original.model().order();
        assert_eq!(ids.len(), 4);
        binding(original.model(), 1, 0, 8)?;
        binding(original.model(), 2, 0, 9)?;
        assert_eq!(original.model().picture_anchor(ids[3])?, None);
        assert_eq!(
            original.model().drawing_style(ids[1])?,
            Some(&style(5_400_000, true, false))
        );
        let updated = style(-1_800_000, false, true);
        let changed = doc.edit(original.version(), |tx| {
            tx.set_drawing_style(ids[1], updated.clone())
        })?;
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        assert_eq!(
            saved.part(MAIN)?,
            parts
                .text(MAIN)?
                .replace(xfrm, r#"<a:xfrm rot='-1800000' flipH="0" flipV="1">"#)
                .as_bytes()
        );
        assert_eq!(saved.part(RELS)?, parts.bytes(RELS)?);
        assert_eq!(saved.part(SOURCE)?, GIF);
        let snapshot = copy.snapshot()?;
        binding(snapshot.model(), 1, 0, 8)?;
        assert_eq!(
            snapshot
                .model()
                .drawing_style(snapshot.model().order()[1])?,
            Some(&updated)
        );
        let edited = doc.edit(changed.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(ids[0]), &[(0..6, "EOC")])
        })?;
        binding(edited.model(), 1, 0, 5)?;
        binding(edited.model(), 2, 0, 6)?;
        let (saved, copy) = Package::open(&package.encode(&edited)?)?;
        assert!(
            std::str::from_utf8(saved.part(MAIN)?)
                .unwrap()
                .contains("EOC&#38;")
        );
        let snapshot = copy.snapshot()?;
        binding(snapshot.model(), 1, 0, 5)?;
        binding(snapshot.model(), 2, 0, 6)?;
        let restored = doc.undo(edited.version())?;
        let original = doc.undo(restored.version())?;
        let (saved, _) = Package::open(&package.encode(&original)?)?;
        assert_eq!(saved.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn inserting_pictures_at_utf8_boundaries_preserves_run_text_and_layer_order() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>形式&#38;形势</w:t></w:r></w:p>"#;
        let parts = fixture(class, source)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let owner = original.model().order()[0];
        let image = picture(GIF, 7200, Crop::new(0, 10, 20, 0)?)?;
        let inline = picture(GIF, 0, Crop::default())?;
        let rotated = style(1_350_000, true, true);
        let changed = doc.edit(original.version(), |tx| {
            for byte in [3, 3, 7, 13] {
                let key = tx.insert(image.clone())?;
                tx.set_picture_layout(
                    key,
                    PictureLayout {
                        wrap: WrapMode::Square,
                        horizontal: HorizontalOrigin::Character,
                        vertical: VerticalOrigin::Paragraph,
                        ..Default::default()
                    },
                )?;
                tx.set_drawing_style(key, rotated.clone())?;
                tx.set_picture_anchor(key, owner, byte)?;
            }
            let standalone = tx.insert(inline)?;
            tx.set_drawing_style(standalone, style(-60000, false, true))
        })?;
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        let snapshot = copy.snapshot()?;
        let model = snapshot.model();
        assert_objects(changed.model(), model)?;
        for (i, at) in [3, 3, 7, 13].into_iter().enumerate() {
            binding(model, i + 1, 0, at)?;
            let id = model.order()[i + 1];
            assert_eq!(model.drawing_style(id)?, Some(&rotated));
        }
        let id = model.order()[5];
        assert_eq!(model.picture_anchor(id)?, None);
        assert_eq!(model.drawing_style(id)?, Some(&style(-60000, false, true)));
        let content = body(&saved)?;
        assert!(content.contains("&#38;"));
        assert_eq!(content.matches("<w:b/>").count(), 1);
        let tree = xml::parse(content)?;
        let levels: Vec<_> = tree
            .descendants()
            .filter_map(|n| n.attribute("relativeHeight"))
            .map(|s| s.parse::<u32>().unwrap())
            .collect();
        assert_eq!(levels.len(), 4);
        assert!(levels.windows(2).all(|pair| pair[0] < pair[1]));
        let next = copy.edit(snapshot.version(), |tx| {
            tx.set_drawing_style(id, DrawingStyle::default())?;
            let extra = tx.insert(image.clone())?;
            tx.move_to(extra, 2)?;
            tx.set_picture_anchor(extra, model.order()[0], 3)
        })?;
        let (second, reopened) = Package::open(&saved.encode(&next)?)?;
        let snap = reopened.snapshot()?;
        assert_objects(next.model(), snap.model())?;
        binding(snap.model(), 2, 0, 3)?;
        assert_eq!(snap.model().drawing_style(snap.model().order()[6])?, None);
        assert_eq!(body(&second)?.matches("relativeHeight=").count(), 5);
    }
    Ok(())
}

#[test]
fn empty_anchoring_paragraph_is_not_reopened_as_a_standalone_picture() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let base = doc.snapshot()?;
        let picture = picture(GIF, 10, Crop::default())?;
        let changed = doc.edit(base.version(), |tx| {
            let key = tx.insert(picture)?;
            tx.set_picture_anchor(key, base.model().order()[0], 0)
        })?;
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        let loaded = copy.snapshot()?;
        assert_objects(changed.model(), loaded.model())?;
        binding(loaded.model(), 1, 0, 0)?;
        let owner = loaded.model().order()[0];
        let id = loaded.model().order()[1];
        let typed = copy.edit(loaded.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(owner), &[(0..0, "形式")])
        })?;
        let (_, reopened) = Package::open(&saved.encode(&typed)?)?;
        binding(reopened.snapshot()?.model(), 1, 0, 6)?;
        let moved = copy.edit(typed.version(), |tx| tx.set_picture_anchor(id, owner, 3))?;
        let (_, reopened) = Package::open(&saved.encode(&moved)?)?;
        binding(reopened.snapshot()?.model(), 1, 0, 3)?;
    }
    Ok(())
}

#[test]
fn unsupported_transform_metadata_does_not_block_unrelated_changes_or_allow_lossy_editing()
-> Result<()> {
    for class in [Strict, Transitional] {
        let first =
            anchor(class, 1, 8, SQUARE).replace("<a:xfrm>", r#"<a:xfrm x:q="5" rot="5400000">"#);
        let parts = fixture(class, &format!("<w:p><w:r>{first}</w:r></w:p><w:p/>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let ids = initial.model().order();
        let edited = doc.edit(initial.version(), |tx| {
            tx.replace(ids[1], Object::Paragraph("1".into()))
        })?;
        let (copy, _) = Package::open(&package.encode(&edited)?)?;
        assert!(body(&copy)?.contains(&first));
        let changed = doc.edit(edited.version(), |tx| {
            tx.set_drawing_style(ids[0], style(60000, false, false))
        })?;
        assert_eq!(package.encode(&changed), Err(Error::Unrepresentable));
        assert_eq!(package.part(MAIN)?, parts.bytes(MAIN)?);
        let bad = first.replace("5400000", "1.5");
        let invalid = fixture(class, &format!("<w:p><w:r>{bad}</w:r></w:p>"))?;
        let (saved, copy) = Package::open(&invalid.encode()?)?;
        let snapshot = copy.snapshot()?;
        assert!(
            snapshot
                .model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
        );
        assert_eq!(saved.part(MAIN)?, invalid.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn protected_mixed_anchor_is_loaded_before_edit_restrictions_and_stays_read_only() -> Result<()> {
    for class in [Strict, Transitional] {
        let first = anchor(class, 1, 8, SQUARE).replace("<a:xfrm>", r#"<a:xfrm flipH="true">"#);
        let body = format!(
            r#"<w:p/><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>形式</w:t>{first}</w:r></w:p></w:sdtContent></w:sdt>"#
        );
        let parts = fixture(class, &body)?;
        let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        let batch = package.prepare_load(1)?.unwrap();
        package.publish_load(&doc, batch)?;
        let full = doc.snapshot()?;
        binding(full.model(), 2, 1, 6)?;
        let id = full.model().order()[2];
        assert_eq!(
            full.model().drawing_style(id)?,
            Some(&style(0, true, false))
        );
        assert_eq!(full.model().capability(id)?, Capability::ReadOnly);
        assert!(matches!(
            doc.edit(full.version(), |tx| tx
                .set_drawing_style(id, style(60_000, false, false))),
            Err(ModelError::Restricted { .. })
        ));
        assert_eq!(package.part(MAIN)?, parts.bytes(MAIN)?);
    }
    Ok(())
}

#[test]
fn adding_an_absent_transform_preserves_the_original_shape_and_updates_size() -> Result<()> {
    for class in [Strict, Transitional] {
        let missing = frame(class, 1).replace(
            r#"<a:xfrm><a:off x="0" y="0"/><a:ext cx="120000" cy="65000"/></a:xfrm>"#,
            "",
        );
        let parts = fixture(class, &format!("<w:p><w:r>{missing}</w:r></w:p>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let mut object = original.model().object(id)?.clone();
        let Object::Drawing(d) = &mut object else {
            return Err(Error::InvalidPackage);
        };
        d.width_emu = 1828800;
        d.height_emu = 914400;
        let next = style(-5400000, true, false);
        let changed = doc.edit(original.version(), |tx| {
            tx.replace(id, object)?;
            tx.set_drawing_style(id, next.clone())
        })?;
        let (copy, doc) = Package::open(&package.encode(&changed)?)?;
        let raw = body(&copy)?;
        assert_eq!(raw.matches(r#"cx="1828800" cy="914400""#).count(), 2);
        assert!(raw.contains(r#"</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>"#));
        assert!(raw.contains(r#"x:k="1""#));
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
        let opened = doc.snapshot()?;
        assert_objects(changed.model(), opened.model())?;
        let id = opened.model().order()[0];
        assert_eq!(opened.model().drawing_style(id)?, Some(&next));
        let invalid = doc.edit(opened.version(), |tx| {
            tx.set_drawing_style(
                id,
                DrawingStyle {
                    opacity: 100,
                    ..next.clone()
                },
            )
        })?;
        assert_eq!(copy.encode(&invalid), Err(Error::Unrepresentable));
    }
    Ok(())
}
