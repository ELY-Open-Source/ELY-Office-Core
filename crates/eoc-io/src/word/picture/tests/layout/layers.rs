use super::*;

#[test]
fn source_order_and_reverse_heights_survive_a_locked_anchor_paragraph_move() -> Result<()> {
    for class in [Strict, Transitional] {
        let first = anchor(class, 1, 90, SQUARE)
            .replace(r#"locked="0""#, r#"locked="1""#)
            .replace(r#"relativeHeight="90""#, r#"relativeHeight='00090'"#);
        let second = anchor(class, 2, 10, SQUARE);
        let behind =
            anchor(class, 3, 10, "<wp:wrapNone/>").replace(r#"behindDoc="0""#, r#"behindDoc="1""#);
        let lead = "<w:p><w:r><w:t>1</w:t></w:r></w:p>";
        let anchored = format!("<w:p><w:r><w:t>形式</w:t>{first}{second}<w:t>1</w:t></w:r></w:p>");
        let tail = format!("<w:p><w:r>{behind}</w:r></w:p>");
        let parts = fixture(class, &format!("{lead}{anchored}{tail}"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let base = doc.snapshot()?;
        let ids = base.model().order();
        assert_eq!(ids.len(), 5);
        assert_eq!(base.model().picture_anchor(ids[2])?, Some((ids[1], 6)));
        assert_eq!(base.model().picture_layer(ids[2])?, Some(90));
        assert_eq!(base.model().picture_layer(ids[3])?, Some(10));
        assert_eq!(base.model().picture_layer(ids[4])?, Some(10));
        assert_eq!(at(base.model(), 4)?.wrap, WrapMode::Behind);
        assert!(matches!(
            doc.edit(base.version(), |tx| tx
                .set_picture_anchor(ids[2], ids[0], 0)),
            Err(ModelError::InvalidLocation)
        ));
        assert_eq!(doc.snapshot()?.version(), base.version());
        let moved = doc.edit(base.version(), |tx| {
            tx.move_to(ids[1], 0)?;
            tx.move_to(ids[2], 1)?;
            tx.move_to(ids[3], 2)
        })?;
        let (saved, copy) = Package::open(&package.encode(&moved)?)?;
        assert_eq!(
            body(&saved)?,
            parts
                .text(MAIN)?
                .replace(&format!("{lead}{anchored}"), &format!("{anchored}{lead}"))
        );
        let state = copy.snapshot()?;
        let order = state.model().order();
        assert_eq!(state.model().picture_anchor(order[1])?, Some((order[0], 6)));
        assert!(at(state.model(), 1)?.locked);
        assert_eq!(state.model().picture_layer(order[1])?, Some(90));
        assert_eq!(state.model().picture_layer(order[2])?, Some(10));
        let changed = copy.edit(state.version(), |tx| tx.set_picture_layer(order[2], 90))?;
        let (updated, copy) = Package::open(&saved.encode(&changed)?)?;
        assert_eq!(
            body(&updated)?,
            body(&saved)?.replacen(r#"relativeHeight="10""#, r#"relativeHeight="90""#, 1)
        );
        let state = copy.snapshot()?;
        let order = state.model().order();
        assert_eq!(state.model().picture_layer(order[1])?, Some(90));
        assert_eq!(state.model().picture_layer(order[2])?, Some(90));
        assert_eq!(state.model().picture_layer(order[4])?, Some(10));
        let inserted = copy.edit(state.version(), |tx| {
            tx.replace_utf8(eoc_model::EditTarget::Object(order[0]), &[(0..0, "EOC")])
        })?;
        let (output, copy) = Package::open(&updated.encode(&inserted)?)?;
        let read = copy.snapshot()?;
        let keys = read.model().order();
        for &picture in &keys[1..=2] {
            assert_eq!(read.model().picture_anchor(picture)?, Some((keys[0], 9)));
            assert_eq!(read.model().picture_layer(picture)?, Some(90));
        }
        assert!(body(&output)?.contains(&first));
        assert_eq!(output.part(RELS)?, parts.bytes(RELS)?);
        assert_eq!(output.part(SOURCE)?, GIF);
    }
    Ok(())
}

#[test]
fn explicit_layers_can_tie_and_inline_conversion_drops_only_the_layer() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let start = doc.snapshot()?;
        let image = picture(GIF, 0, Crop::default())?;
        let owner = start.model().order()[0];
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(owner, Object::Paragraph("1".into()))?;
            for level in [Some(u32::MAX), None, Some(u32::MAX), Some(0)] {
                let id = tx.insert(image.clone())?;
                tx.set_picture_layout(
                    id,
                    PictureLayout {
                        wrap: WrapMode::InFront,
                        ..Default::default()
                    },
                )?;
                tx.set_picture_anchor(id, owner, 1)?;
                if let Some(level) = level {
                    tx.set_picture_layer(id, level)?;
                }
            }
            Ok(())
        })?;
        let (saved, copy) = Package::open(&package.encode(&changed)?)?;
        let state = copy.snapshot()?;
        let ids = state.model().order();
        assert_eq!(ids.len(), 5);
        for (id, level) in ids[1..].iter().zip([u32::MAX, u32::MAX, u32::MAX, 0]) {
            assert_eq!(state.model().picture_layer(*id)?, Some(level));
            assert_eq!(state.model().picture_anchor(*id)?, Some((ids[0], 1)));
        }
        let changed = copy.edit(state.version(), |tx| {
            tx.set_picture_layout(ids[1], PictureLayout::default())
        })?;
        assert_eq!(changed.model().picture_layer(ids[1])?, None);
        assert!(matches!(
            copy.edit(changed.version(), |tx| tx.set_picture_layer(ids[1], 1)),
            Err(ModelError::InvalidLocation)
        ));
        let (updated, reopened) = Package::open(&saved.encode(&changed)?)?;
        assert_eq!(body(&updated)?.matches("relativeHeight=").count(), 3);
        let snapshot = reopened.snapshot()?;
        let order = snapshot.model().order();
        assert_eq!(snapshot.model().picture_layer(order[1])?, None);
        assert_eq!(
            snapshot.model().picture_anchor(order[1])?,
            Some((order[0], 1))
        );
        assert_eq!(snapshot.model().picture_layer(order[2])?, Some(u32::MAX));
        assert_eq!(snapshot.model().picture_layer(order[4])?, Some(0));
    }
    Ok(())
}

#[test]
fn an_insert_between_reversed_layers_needs_an_explicit_height() -> Result<()> {
    for class in [Strict, Transitional] {
        let a = anchor(class, 1, 90, SQUARE);
        let b = anchor(class, 2, 10, SQUARE);
        let parts = fixture(
            class,
            &format!("<w:p><w:r>{a}</w:r></w:p><w:p><w:r>{b}</w:r></w:p>"),
        )?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let extra = picture(GIF, 1200, Crop::default())?;
        let inserted = doc.edit(start.version(), |tx| {
            let id = tx.insert(extra)?;
            tx.move_to(id, 1)
        })?;
        assert_eq!(package.encode(&inserted), Err(Error::Unrepresentable));
        assert_eq!(package.part(MAIN)?, parts.bytes(MAIN)?);
        let id = inserted.model().order()[1];
        let chosen = doc.edit(inserted.version(), |tx| tx.set_picture_layer(id, 40))?;
        let (saved, copy) = Package::open(&package.encode(&chosen)?)?;
        let text = body(&saved)?;
        assert!(text.contains(&a) && text.contains(&b));
        let state = copy.snapshot()?;
        for (key, z) in state.model().order().iter().zip([90, 40, 10]) {
            assert_eq!(state.model().picture_layer(*key)?, Some(z));
        }
    }
    Ok(())
}
