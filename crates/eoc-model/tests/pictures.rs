use std::sync::Arc;

use eoc_model::{
    Capability, ContentControl, Crop, DiagnosticKind, Document, Drawing, EditTarget, Location,
    Model, ModelError, Object, ObjectId, ParagraphProperties, Picture, PictureData, PictureLayout,
    Shape, Style, WrapMode,
};

const ORIGINAL: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="2160"><circle r="1"/></svg>"#;
const REPLACEMENT: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";

fn drawing(shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: -300,
        top_emu: 200,
        width_emu: 250_000,
        height_emu: 700_000,
        shape,
    })
}

fn picture(data: &PictureData, crop: Crop) -> Object {
    drawing(Shape::Picture(Picture {
        data: data.clone(),
        crop,
        alt_text: "27".into(),
    }))
}

#[test]
fn crop_and_replacement_change_only_the_selected_copy() -> Result<(), ModelError> {
    let bytes = Arc::<[u8]>::from(ORIGINAL);
    let original = PictureData::new(Arc::clone(&bytes), 4096, 2160)?;
    let replacement = PictureData::new(REPLACEMENT.into(), 1, 1)?;
    let crop = Crop::new(5_100, 9_020, 13_845, 22_000)?;
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let style = model.insert_style(Style::default())?;
    let first = model.insert(picture(&original, Crop::default()))?;
    model.set_style(first, Some(style))?;
    let selected = model.duplicate(first)?;
    let last = model.insert(drawing(Shape::TextBox("9".into())))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let cropped = doc.edit(start.version(), |tx| tx.crop_picture(selected, crop))?;
    let replaced = doc.edit(cropped.version(), |tx| {
        tx.replace_picture(selected, replacement.clone())
    })?;
    assert!(std::ptr::eq(original.bytes(), bytes.as_ref()));
    for (snapshot, data, width, height) in [
        (&cropped, &original, 4096, 2160),
        (&replaced, &replacement, 1, 1),
    ] {
        let current = snapshot.model();
        assert_eq!(current.order(), &[first, selected, last]);
        assert_eq!(current.copy_source(selected), Some(first));
        assert_eq!(current.slide_of(selected)?, Some(page));
        assert_eq!(current.object_style(selected)?, Some(style));
        assert_eq!(current.object(first)?, start.model().object(first)?);
        assert_eq!(current.object(last)?, start.model().object(last)?);
        assert_eq!(snapshot.changes().updated, [selected].into());
        assert_eq!(snapshot.changes().invalidated, [selected].into());
        assert!(snapshot.changes().reordered.is_empty());
        let object = current.object(selected)?;
        assert_eq!(object, &picture(data, crop));
        let Object::Drawing(Drawing {
            shape: Shape::Picture(stored),
            ..
        }) = object
        else {
            return Err(ModelError::InvalidLocation);
        };
        assert!(std::ptr::eq(stored.data.bytes(), data.bytes()));
        assert_eq!(stored.data.width_px(), width);
        assert_eq!(stored.data.height_px(), height);
    }
    assert_eq!(
        start.model().object(selected)?,
        &picture(&original, Crop::default())
    );
    let undo = doc.undo(replaced.version())?;
    assert_eq!(undo.content_id(), cropped.content_id());
    let reset = doc.undo(undo.version())?;
    assert_eq!(reset.content_id(), start.content_id());
    assert!(!doc.is_modified()?);
    let redo = doc.redo(reset.version())?;
    assert_eq!(redo.content_id(), cropped.content_id());
    assert_eq!(
        doc.redo(redo.version())?.content_id(),
        replaced.content_id()
    );
    Ok(())
}

#[test]
fn replacing_and_cropping_together_keeps_connectors_and_one_undo_step() -> Result<(), ModelError> {
    let original = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let replacement = PictureData::new(REPLACEMENT.into(), 1, 1)?;
    let crop = Crop::new(1, 2, 3, 4)?;
    let mut model = Model::default();
    let start = model.insert(picture(&original, Crop::default()))?;
    let end = model.insert(drawing(Shape::Rectangle))?;
    let line = model.insert(drawing(Shape::Connector { start, end }))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let changed = doc.edit(before.version(), |tx| {
        tx.replace_picture(start, replacement.clone())?;
        tx.crop_picture(start, crop)
    })?;
    assert_eq!(changed.model().object(start)?, &picture(&replacement, crop));
    assert_eq!(changed.changes().updated, [start].into());
    assert_eq!(changed.changes().invalidated, [start, line].into());
    let removal = doc.edit(changed.version(), |tx| tx.remove(start).map(|_| ()));
    assert_eq!(
        removal.err(),
        Some(ModelError::ObjectInUse {
            target: start,
            source: line,
        })
    );
    let same = doc.edit(changed.version(), |tx| {
        tx.replace_picture(start, PictureData::new(REPLACEMENT.into(), 1, 1)?)?;
        tx.crop_picture(start, crop)
    })?;
    assert!(same.changes().is_empty());
    let undone = doc.undo(same.version())?;
    assert_eq!(undone.content_id(), before.content_id());
    assert!(!doc.can_undo(undone.version())?);
    Ok(())
}

#[test]
fn insertion_and_removal_preserve_surviving_layers_and_history() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let object = picture(&data, Crop::default());
    let mut model = Model::default();
    let bottom = model.insert(drawing(Shape::Rectangle))?;
    let top = model.insert(drawing(Shape::Ellipse))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let inserted = doc.edit(start.version(), |tx| {
        let id = tx.insert(object.clone())?;
        tx.move_to(id, 1)
    })?;
    let id = inserted.model().order()[1];
    assert_eq!(inserted.model().order(), &[bottom, id, top]);
    assert_eq!(inserted.changes().inserted, [id].into());
    assert!(inserted.changes().reordered.is_empty());
    let removed = doc.edit(inserted.version(), |tx| {
        assert_eq!(tx.remove(id)?, object);
        Ok(())
    })?;
    assert_eq!(removed.model().order(), &[bottom, top]);
    assert_eq!(removed.changes().removed, [id].into());
    assert!(removed.changes().reordered.is_empty());
    assert!(!doc.is_modified()?);
    let missing = doc.edit(removed.version(), |tx| tx.crop_picture(id, Crop::default()));
    assert_eq!(missing.err(), Some(ModelError::MissingObject(id)));
    let restored = doc.undo(removed.version())?;
    assert_eq!(restored.model().order(), &[bottom, id, top]);
    assert_eq!(restored.model().object(id)?, &object);
    assert_eq!(
        doc.redo(restored.version())?.model().order(),
        &[bottom, top]
    );
    Ok(())
}

#[test]
fn invalid_or_protected_targets_roll_back_the_entire_edit() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let next = PictureData::new(REPLACEMENT.into(), 1, 1)?;
    let crop = Crop::new(1, 2, 3, 4)?;
    let mut model = Model::default();
    let free = model.insert(picture(&data, Crop::default()))?;
    let locked = model.insert(picture(&data, Crop::default()))?;
    let shape = model.insert(drawing(Shape::Ellipse))?;
    let text = model.insert(Object::Paragraph("1".into()))?;
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(locked))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let restricted = ModelError::Restricted {
        object: Some(locked),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    };
    for (id, error) in [
        (shape, ModelError::InvalidLocation),
        (text, ModelError::InvalidLocation),
        (locked, restricted),
    ] {
        let attempt = doc.edit(start.version(), |tx| {
            tx.crop_picture(free, crop)?;
            tx.replace_picture(id, next.clone())
        });
        assert_eq!(attempt.err(), Some(error));
        let attempt = doc.edit(start.version(), |tx| {
            tx.replace_picture(free, next.clone())?;
            tx.crop_picture(id, Crop::default())
        });
        assert_eq!(attempt.err(), Some(error));
    }
    let removed = doc.edit(start.version(), |tx| tx.remove(locked).map(|_| ()));
    assert_eq!(removed.err(), Some(restricted));
    assert_eq!(doc.snapshot()?.version(), start.version());
    assert_eq!(
        doc.snapshot()?.model().object(free)?,
        start.model().object(free)?
    );
    assert!(!doc.can_undo(start.version())?);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn dimensions_and_visible_area_must_be_positive() -> Result<(), ModelError> {
    let empty: &[u8] = &[];
    for (bytes, width, height) in [(ORIGINAL, 0, 1), (ORIGINAL, 1, 0), (empty, 1, 1)] {
        assert_eq!(
            PictureData::new(bytes.into(), width, height),
            Err(ModelError::InvalidLocation)
        );
    }
    for invalid in [
        Crop::new(60_000, 0, 40_000, 0),
        Crop::new(0, 1, 0, 99_999),
        Crop::new(1, 0, u32::MAX, 0),
        Crop::new(0, u32::MAX, 0, 1),
    ] {
        assert_eq!(invalid, Err(ModelError::InvalidLocation));
    }
    assert_eq!(Crop::new(0, 0, 0, 0)?, Crop::default());
    let crop = Crop::new(2, 3, 99_997, 99_996)?;
    assert_eq!(
        [crop.left(), crop.top(), crop.right(), crop.bottom()],
        [2, 3, 99_997, 99_996]
    );
    Ok(())
}

fn anchored(
    model: &mut Model,
    image: &Object,
    owner: ObjectId,
    byte: usize,
) -> Result<ObjectId, ModelError> {
    let id = model.insert(image.clone())?;
    model.set_picture_anchor(id, owner, byte)?;
    Ok(id)
}

#[test]
fn picture_anchors_use_utf8_boundaries_of_local_story_paragraphs_only() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    let mut model = Model::default();
    let value = "A中e\u{301}🙂B";
    let owner = model.insert(Object::Paragraph(value.into()))?;
    let other = model.insert(drawing(Shape::TextBox(value.into())))?;
    let id = anchored(&mut model, &image, owner, 0)?;
    for at in [1, 4, 5, 7, 11, value.len()] {
        model.set_picture_anchor(id, owner, at)?;
        assert_eq!(model.picture_anchor(id)?, Some((owner, at)));
        assert_eq!(model.dependents(owner)?.collect::<Vec<_>>(), [id]);
    }
    for at in [2, 3, 6, 8, 9, 10, value.len() + 1, usize::MAX] {
        assert_eq!(
            model.set_picture_anchor(id, owner, at),
            Err(ModelError::InvalidLocation)
        );
    }
    for (picture, paragraph) in [(owner, owner), (other, owner), (id, other), (id, id)] {
        assert_eq!(
            model.set_picture_anchor(picture, paragraph, 0),
            Err(ModelError::InvalidLocation)
        );
    }
    let mut foreign = Model::default();
    let p = foreign.insert(Object::Paragraph("1".into()))?;
    let key = foreign.insert(image.clone())?;
    assert_eq!(
        model.set_picture_anchor(id, p, 0),
        Err(ModelError::MissingObject(p))
    );
    assert_eq!(
        model.set_picture_anchor(key, owner, 0),
        Err(ModelError::MissingObject(key))
    );
    assert_eq!(model.picture_anchor(id)?, Some((owner, value.len())));
    assert_eq!(foreign.picture_anchor(key)?, None);
    let mut slides = Model::default();
    slides.begin_slide()?;
    let target = slides.insert(Object::Paragraph("1".into()))?;
    let shape = slides.insert(image)?;
    assert_eq!(
        slides.set_picture_anchor(shape, target, 0),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        slides.set_picture_layer(shape, 1),
        Err(ModelError::InvalidLocation)
    );
    assert!(slides.picture_layers()?.is_empty());
    Ok(())
}

#[test]
fn a_locked_anchor_follows_inserted_text_but_rebinding_requires_an_explicit_unlock()
-> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let mut model = Model::default();
    let owner = model.insert(Object::Paragraph("AB".into()))?;
    let id = anchored(&mut model, &picture(&data, Crop::default()), owner, 1)?;
    let destination = model.insert(Object::Paragraph("CD".into()))?;
    let layout = PictureLayout {
        locked: true,
        wrap: WrapMode::Square,
        ..PictureLayout::default()
    };
    model.set_picture_layout(id, layout.clone())?;
    model.set_picture_layer(id, 23)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    for (target, byte) in [(owner, 2), (destination, 1)] {
        let attempt = doc.edit(base.version(), |tx| {
            tx.set_picture_layer(id, 42)?;
            tx.set_picture_anchor(id, target, byte)
        });
        assert_eq!(attempt.err(), Some(ModelError::InvalidLocation));
        assert_eq!(doc.snapshot()?.version(), base.version());
        assert_eq!(doc.snapshot()?.model().picture_layer(id)?, Some(23));
        assert!(!doc.can_undo(base.version())?);
    }
    let typed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(owner), &[(0..0, "中")])
    })?;
    assert_eq!(typed.model().picture_anchor(id)?, Some((owner, 4)));
    assert_eq!(typed.model().picture_layout(id)?, Some(&layout));
    assert_eq!(typed.changes().updated, [owner, id].into());
    let moved = doc.edit(typed.version(), |tx| {
        tx.set_picture_layout(
            id,
            PictureLayout {
                locked: false,
                ..layout.clone()
            },
        )?;
        tx.set_picture_anchor(id, destination, 1)
    })?;
    assert_eq!(moved.model().picture_anchor(id)?, Some((destination, 1)));
    assert_eq!(moved.model().picture_layer(id)?, Some(23));
    assert!(moved.model().dependents(owner)?.next().is_none());
    assert_eq!(
        moved.model().dependents(destination)?.collect::<Vec<_>>(),
        [id]
    );
    let undone = doc.undo(moved.version())?;
    assert_eq!(undone.model().picture_layout(id)?, Some(&layout));
    assert_eq!(undone.model().picture_anchor(id)?, Some((owner, 4)));
    assert_eq!(doc.undo(undone.version())?.content_id(), base.content_id());
    Ok(())
}

#[test]
fn protected_paragraphs_reject_new_or_removed_anchors_atomically() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    for control in [false, true] {
        let mut model = Model::default();
        let owner = model.insert(Object::Paragraph("ABC".into()))?;
        let id = anchored(&mut model, &image, owner, 1)?;
        let other = model.insert(Object::Paragraph("D".into()))?;
        let free = anchored(&mut model, &image, other, 1)?;
        let level = if control {
            model.set_paragraph_properties(
                owner,
                ParagraphProperties {
                    controls: vec![ContentControl {
                        tag: "1".into(),
                        alias: None,
                        bytes: 0..3,
                        lock_content: true,
                        lock_control: false,
                    }],
                    ..ParagraphProperties::default()
                },
            )?;
            Capability::Preserve
        } else {
            model.report(DiagnosticKind::ProtectedRegion, Location::Object(owner))?;
            Capability::ReadOnly
        };
        let doc = Document::new(model)?;
        let base = doc.snapshot()?;
        let denied = ModelError::Restricted {
            object: Some(owner),
            level,
            reason: DiagnosticKind::ProtectedRegion,
        };
        for attempt in [
            doc.edit(base.version(), |tx| tx.set_picture_anchor(id, other, 0)),
            doc.edit(base.version(), |tx| tx.set_picture_anchor(free, owner, 1)),
            doc.edit(base.version(), |tx| tx.duplicate(id).map(drop)),
            doc.edit(base.version(), |tx| {
                tx.set_picture_layer(free, 10)?;
                tx.remove(id).map(drop)
            }),
            doc.edit(base.version(), |tx| {
                tx.set_picture_layer(free, 10)?;
                tx.replace(id, drawing(Shape::Rectangle))
            }),
        ] {
            assert_eq!(attempt.err(), Some(denied));
        }
        let current = doc.snapshot()?;
        assert_eq!(current.version(), base.version());
        assert_eq!(current.model().order(), &[owner, id, other, free]);
        assert_eq!(current.model().picture_anchor(id)?, Some((owner, 1)));
        assert_eq!(current.model().picture_anchor(free)?, Some((other, 1)));
        assert_eq!(current.model().picture_layer(free)?, None);
        assert_eq!(current.model().dependents(owner)?.collect::<Vec<_>>(), [id]);
        assert!(!doc.is_modified()? && !doc.can_undo(current.version())?);
    }
    Ok(())
}

#[test]
fn each_picture_copy_keeps_its_owner_alive_until_removed_or_retyped() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let mut model = Model::default();
    let owner = model.insert(Object::Paragraph("1".into()))?;
    let id = anchored(&mut model, &picture(&data, Crop::default()), owner, 1)?;
    model.set_picture_layer(id, 17)?;
    model.set_picture_layout(
        id,
        PictureLayout {
            wrap: WrapMode::Square,
            ..PictureLayout::default()
        },
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let copied = doc.edit(base.version(), |tx| tx.duplicate(id).map(drop))?;
    let copy = copied.model().order()[2];
    assert_eq!(copied.model().copy_source(copy), Some(id));
    assert_eq!(copied.model().picture_anchor(copy)?, Some((owner, 1)));
    assert_eq!(copied.model().picture_layer(copy)?, None);
    assert_eq!(
        copied.model().dependents(owner)?.collect::<Vec<_>>(),
        [id, copy]
    );
    let removed = doc.edit(copied.version(), |tx| tx.remove(copy).map(drop))?;
    let in_use = ModelError::ObjectInUse {
        target: owner,
        source: id,
    };
    assert_eq!(
        doc.edit(removed.version(), |tx| tx.remove(owner).map(drop))
            .err(),
        Some(in_use)
    );
    assert_eq!(
        doc.edit(removed.version(), |tx| tx
            .replace(owner, drawing(Shape::Ellipse)))
            .err(),
        Some(in_use)
    );
    let changed = doc.edit(removed.version(), |tx| {
        tx.replace(id, drawing(Shape::Rectangle))?;
        assert!(tx.model().dependents(owner)?.next().is_none());
        tx.remove(owner).map(drop)
    })?;
    assert_eq!(changed.model().order(), &[id]);
    assert_eq!(changed.model().picture_anchor(id)?, None);
    assert_eq!(changed.model().picture_layout(id)?, None);
    assert_eq!(changed.model().picture_layer(id)?, None);
    let restored = doc.undo(changed.version())?;
    assert_eq!(
        restored.model().dependents(owner)?.collect::<Vec<_>>(),
        [id]
    );
    assert_eq!(restored.model().picture_layer(id)?, Some(17));
    let restored = doc.undo(restored.version())?;
    assert_eq!(restored.content_id(), copied.content_id());
    assert_eq!(
        doc.redo(restored.version())?.content_id(),
        removed.content_id()
    );
    Ok(())
}

#[test]
fn paragraph_edits_rebase_all_anchors_in_original_utf8_coordinates() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    let mut model = Model::default();
    let owner = model.insert(Object::Paragraph("A中BC".into()))?;
    let last = anchored(&mut model, &image, owner, 6)?;
    let first = anchored(&mut model, &image, owner, 0)?;
    let b = anchored(&mut model, &image, owner, 4)?;
    let c = anchored(&mut model, &image, owner, 5)?;
    let a = anchored(&mut model, &image, owner, 1)?;
    let check = |model: &Model, text: &str, positions: [usize; 5]| -> Result<(), ModelError> {
        assert_eq!(model.object(owner)?, &Object::Paragraph(text.into()));
        for (id, at) in [first, a, b, c, last].into_iter().zip(positions) {
            assert_eq!(model.picture_anchor(id)?, Some((owner, at)));
            assert!(text.is_char_boundary(at));
        }
        Ok(())
    };
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let changed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(
            EditTarget::Object(owner),
            &[(0..0, "7"), (1..4, "XY"), (4..5, ""), (6..6, "中")],
        )
    })?;
    check(changed.model(), "7AXYC中", [0, 2, 4, 4, 8])?;
    assert_eq!(changed.changes().updated, [owner, a, c, last].into());
    assert_eq!(
        changed.changes().invalidated,
        [owner, first, a, b, c, last].into()
    );
    let replaced = doc.edit(changed.version(), |tx| {
        tx.replace(owner, Object::Paragraph("7A中C中".into()))
    })?;
    check(replaced.model(), "7A中C中", [0, 2, 5, 5, 9])?;
    let inserted = doc.edit(replaced.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(owner), &[(2..2, "Q")])
    })?;
    check(inserted.model(), "7AQ中C中", [0, 3, 6, 6, 10])?;
    check(base.model(), "A中BC", [0, 1, 4, 5, 6])?;
    let undo = doc.undo(inserted.version())?;
    check(undo.model(), "7A中C中", [0, 2, 5, 5, 9])?;
    let redo = doc.redo(undo.version())?;
    check(redo.model(), "7AQ中C中", [0, 3, 6, 6, 10])
}

#[test]
fn equal_final_text_still_records_an_anchor_move_in_history() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let mut model = Model::default();
    let owner = model.insert(Object::Paragraph("AA".into()))?;
    let id = anchored(&mut model, &picture(&data, Crop::default()), owner, 1)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let changed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(owner), &[(0..1, ""), (2..2, "A")])
    })?;
    assert_eq!(changed.model().object(owner)?, base.model().object(owner)?);
    assert_eq!(changed.model().picture_anchor(id)?, Some((owner, 0)));
    assert_eq!(changed.changes().updated, [id].into());
    assert!(doc.is_modified()?);
    let undone = doc.undo(changed.version())?;
    assert_eq!(undone.model().picture_anchor(id)?, Some((owner, 1)));
    assert_eq!(undone.content_id(), base.content_id());
    assert!(!doc.is_modified()?);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.model().picture_anchor(id)?, Some((owner, 0)));
    assert_eq!(redone.content_id(), changed.content_id());
    Ok(())
}

#[test]
fn moving_an_anchor_paragraph_both_ways_keeps_its_adjacent_pictures_together()
-> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    let mut model = Model::default();
    let lead = model.insert(Object::Paragraph("A".into()))?;
    let p = model.insert(Object::Paragraph("BC".into()))?;
    let a = anchored(&mut model, &image, p, 1)?;
    let b = anchored(&mut model, &image, p, 2)?;
    let tail = model.insert(Object::Paragraph("D".into()))?;
    let q = model.insert(Object::Paragraph("E".into()))?;
    let other = anchored(&mut model, &image, q, 0)?;
    model.set_picture_layout(
        a,
        PictureLayout {
            wrap: WrapMode::Square,
            locked: true,
            ..PictureLayout::default()
        },
    )?;
    model.set_picture_layer(a, 90)?;
    model.set_picture_layer(b, 10)?;
    model.set_picture_layer(other, 50)?;
    let check = |model: &Model, order: &[ObjectId]| -> Result<(), ModelError> {
        assert_eq!(model.order(), order);
        assert_eq!(model.picture_anchor(a)?, Some((p, 1)));
        assert_eq!(model.picture_anchor(b)?, Some((p, 2)));
        assert_eq!(model.picture_anchor(other)?, Some((q, 0)));
        assert_eq!(
            model.picture_layers()?,
            [(a, 90), (b, 10), (other, 50)].into()
        );
        Ok(())
    };
    let original = [lead, p, a, b, tail, q, other];
    let end = [lead, tail, q, other, p, a, b];
    let start = [p, a, b, lead, tail, q, other];
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    assert_eq!(
        doc.edit(base.version(), |tx| tx.move_to(p, usize::MAX))
            .err(),
        Some(ModelError::InvalidPosition {
            index: usize::MAX,
            len: 7
        })
    );
    let inside = doc.edit(base.version(), |tx| tx.move_to(p, 3))?;
    assert!(inside.changes().is_empty());
    assert!(!doc.can_undo(inside.version())?);
    check(inside.model(), &original)?;
    let down = doc.edit(inside.version(), |tx| tx.move_to(p, 6))?;
    check(down.model(), &end)?;
    assert_eq!(down.changes().reordered, [tail, q, other, p, a, b].into());
    assert!(down.changes().updated.is_empty());
    let up = doc.edit(down.version(), |tx| tx.move_to(p, 0))?;
    check(up.model(), &start)?;
    assert_eq!(up.changes().reordered, start.into());
    assert!(up.changes().updated.is_empty());
    check(base.model(), &original)?;
    let back = doc.undo(up.version())?;
    check(back.model(), &end)?;
    let reset = doc.undo(back.version())?;
    check(reset.model(), &original)?;
    assert!(!doc.can_undo(reset.version())?);
    let forward = doc.redo(reset.version())?;
    check(forward.model(), &end)?;
    let restored = doc.redo(forward.version())?;
    check(restored.model(), &start)?;
    assert!(!doc.can_redo(restored.version())?);
    Ok(())
}

#[test]
fn implicit_layers_are_resolved_separately_on_each_side_of_the_text() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("A".into()))?;
    let a = anchored(&mut model, &image, p, 0)?;
    let x = anchored(&mut model, &image, p, 0)?;
    let b = anchored(&mut model, &image, p, 0)?;
    let y = anchored(&mut model, &image, p, 1)?;
    let c = anchored(&mut model, &image, p, 1)?;
    let z = anchored(&mut model, &image, p, 1)?;
    let tail = anchored(&mut model, &image, p, 1)?;
    for id in [x, y, z] {
        model.set_picture_layout(
            id,
            PictureLayout {
                wrap: WrapMode::Behind,
                ..PictureLayout::default()
            },
        )?;
    }
    for (id, layer) in [(a, 10), (x, 100), (c, 20), (z, 200)] {
        model.set_picture_layer(id, layer)?;
    }
    let levels = model.picture_layers()?;
    assert_eq!(levels.len(), 7);
    assert_eq!((levels[&a], levels[&c]), (10, 20));
    assert_eq!((levels[&x], levels[&z]), (100, 200));
    assert!(10 < levels[&b] && levels[&b] < 20);
    assert!(100 < levels[&y] && levels[&y] < 200);
    assert!(levels[&tail] > 20);
    for id in [b, y, tail] {
        assert_eq!(model.picture_layer(id)?, None);
    }
    model.set_picture_layer(a, 90)?;
    assert_eq!(model.picture_layers(), Err(ModelError::InvalidLocation));
    model.set_picture_layer(b, 40)?;
    let resolved = model.picture_layers()?;
    assert_eq!((resolved[&a], resolved[&b], resolved[&c]), (90, 40, 20));
    for id in [x, y, z, tail] {
        assert_eq!(resolved[&id], levels[&id]);
    }
    Ok(())
}

fn at_origin(mut image: Object) -> Result<Object, ModelError> {
    let Object::Drawing(drawing) = &mut image else {
        return Err(ModelError::InvalidLocation);
    };
    drawing.left_emu = 0;
    drawing.top_emu = 0;
    Ok(image)
}

#[test]
fn inline_conversion_keeps_the_anchor_and_drops_only_the_selected_layer() -> Result<(), ModelError>
{
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = at_origin(picture(&data, Crop::default()))?;
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph(String::new()))?;
    let id = anchored(&mut model, &image, p, 0)?;
    assert_eq!(
        model.set_picture_layer(id, 1),
        Err(ModelError::InvalidLocation)
    );
    assert!(model.picture_layers()?.is_empty());
    model.set_picture_layout(
        id,
        PictureLayout {
            wrap: WrapMode::InFront,
            ..PictureLayout::default()
        },
    )?;
    model.set_picture_layer(id, u32::MAX)?;
    let copy = model.duplicate(id)?;
    assert_eq!(model.picture_layer(copy)?, None);
    assert_eq!(
        model.picture_layers()?,
        [(id, u32::MAX), (copy, u32::MAX)].into()
    );
    model.set_picture_layer(copy, u32::MAX)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let inline = doc.edit(base.version(), |tx| {
        tx.set_picture_layout(id, PictureLayout::default())
    })?;
    assert_eq!(inline.changes().updated, [id].into());
    assert_eq!(inline.model().picture_layer(id)?, None);
    assert_eq!(inline.model().picture_layers()?, [(copy, u32::MAX)].into());
    for key in [id, copy] {
        assert_eq!(inline.model().picture_anchor(key)?, Some((p, 0)));
    }
    let typed = doc.edit(inline.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(0..0, "中")])
    })?;
    for key in [id, copy] {
        assert_eq!(typed.model().picture_anchor(key)?, Some((p, "中".len())));
    }
    let reset = doc.undo(typed.version())?;
    let restored = doc.undo(reset.version())?;
    assert_eq!(
        restored.model().picture_layers()?,
        base.model().picture_layers()?
    );
    assert_eq!(restored.model().picture_layer(id)?, Some(u32::MAX));
    Ok(())
}

#[test]
fn replacing_at_the_origin_only_clears_an_implicitly_inline_layer() -> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    let origin = at_origin(image.clone())?;
    let layout = PictureLayout {
        wrap: WrapMode::Square,
        ..PictureLayout::default()
    };
    let mut model = Model::default();
    let owner = model.insert(Object::Paragraph("A".into()))?;
    let implicit = anchored(&mut model, &image, owner, 0)?;
    let explicit = anchored(&mut model, &image, owner, 1)?;
    model.set_picture_layout(explicit, layout.clone())?;
    model.set_picture_layer(implicit, 17)?;
    model.set_picture_layer(explicit, 42)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let rejected = doc.edit(base.version(), |tx| {
        tx.replace(implicit, origin.clone())?;
        tx.replace(explicit, origin.clone())?;
        assert_eq!(tx.model().picture_layer(implicit)?, None);
        tx.set_picture_layer(implicit, 24)
    });
    assert_eq!(rejected.err(), Some(ModelError::InvalidLocation));
    let unchanged = doc.snapshot()?;
    assert_eq!(unchanged.version(), base.version());
    assert!(!doc.is_modified()? && !doc.can_undo(unchanged.version())?);
    assert_eq!(
        unchanged.model().picture_layers()?,
        [(implicit, 17), (explicit, 42)].into()
    );
    for id in [implicit, explicit] {
        assert_eq!(unchanged.model().object(id)?, &image);
    }
    let moved = doc.edit(base.version(), |tx| {
        tx.replace(implicit, origin.clone())?;
        tx.replace(explicit, origin.clone())
    })?;
    assert_eq!(moved.changes().updated, [implicit, explicit].into());
    assert_eq!(moved.model().picture_layout(implicit)?, None);
    assert_eq!(moved.model().picture_layer(implicit)?, None);
    assert_eq!(moved.model().picture_anchor(implicit)?, Some((owner, 0)));
    assert_eq!(moved.model().picture_layout(explicit)?, Some(&layout));
    assert_eq!(moved.model().picture_layer(explicit)?, Some(42));
    assert_eq!(moved.model().picture_anchor(explicit)?, Some((owner, 1)));
    assert_eq!(moved.model().picture_layers()?, [(explicit, 42)].into());
    let floated = doc.edit(moved.version(), |tx| tx.replace(implicit, image))?;
    assert_eq!(floated.model().picture_layer(implicit)?, None);
    assert!(floated.model().picture_layers()?[&implicit] < 42);
    let undone = doc.undo(floated.version())?;
    assert_eq!(undone.content_id(), moved.content_id());
    let reset = doc.undo(undone.version())?;
    assert_eq!(reset.model().picture_layer(implicit)?, Some(17));
    assert_eq!(reset.content_id(), base.content_id());
    let redone = doc.redo(reset.version())?;
    assert_eq!(redone.model().picture_layer(implicit)?, None);
    assert_eq!(redone.model().picture_layer(explicit)?, Some(42));
    Ok(())
}

#[test]
fn a_picture_beside_content_that_is_only_kept_can_be_removed_but_not_moved()
-> Result<(), ModelError> {
    let data = PictureData::new(ORIGINAL.into(), 4096, 2160)?;
    let image = picture(&data, Crop::default());
    let mut model = Model::default();
    let owner = model.insert(Object::Paragraph("ABC".into()))?;
    let id = anchored(&mut model, &image, owner, 1)?;
    let other = model.insert(Object::Paragraph("D".into()))?;
    model.report(DiagnosticKind::UnsupportedObject, Location::Object(owner))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    assert_eq!(base.model().capability(owner)?, Capability::Preserve);
    let moved = doc.edit(base.version(), |tx| tx.set_picture_anchor(id, other, 0));
    assert!(matches!(
        moved,
        Err(ModelError::Restricted {
            reason: DiagnosticKind::UnsupportedObject,
            ..
        })
    ));
    let removed = doc.edit(base.version(), |tx| tx.remove(id).map(drop))?;
    assert_eq!(removed.model().order(), &[owner, other]);
    assert!(removed.model().dependents(owner)?.next().is_none());
    let undone = doc.undo(removed.version())?;
    assert_eq!(undone.model().picture_anchor(id)?, Some((owner, 1)));
    Ok(())
}
