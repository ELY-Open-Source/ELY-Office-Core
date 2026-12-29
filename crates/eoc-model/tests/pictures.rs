use std::sync::Arc;

use eoc_model::{
    Capability, Crop, DiagnosticKind, Document, Drawing, Location, Model, ModelError, Object,
    Picture, PictureData, Shape, Style,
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
