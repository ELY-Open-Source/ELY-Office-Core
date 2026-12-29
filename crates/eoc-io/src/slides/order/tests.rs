use eoc_model::{Document, Drawing, Object, Shape};

use super::*;

fn shape(value: &str) -> Object {
    Object::Drawing(Drawing {
        left_emu: 1,
        top_emu: 2,
        width_emu: 3,
        height_emu: 4,
        shape: Shape::TextBox(value.into()),
    })
}

fn deck() -> Result<Document> {
    let mut model = Model::default();
    for values in [&["1", "2", "3"][..], &[], &["4", "5"]] {
        model.begin_slide()?;
        for value in values {
            model.insert(shape(value))?;
        }
    }
    Ok(Document::new(model)?)
}

#[test]
fn source_slots_follow_original_pages_including_empty_and_removed_pages() -> Result<()> {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        for drop in [None, Some(0), Some(1), Some(2)] {
            let doc = deck()?;
            let initial = doc.snapshot()?;
            let before = initial.model();
            let slides = before.slides();
            let ids = before.order();
            let groups = [&ids[..3], &ids[3..3], &ids[3..]];
            let edited = doc.edit(initial.version(), |tx| {
                for (at, index) in order.into_iter().enumerate() {
                    tx.move_slide(slides[index], at)?;
                }
                if let Some(index) = drop {
                    tx.remove_slide(slides[index])?;
                }
                Ok(())
            })?;
            let after = edited.model();
            let kept = order.into_iter().filter(|&i| Some(i) != drop);
            assert_eq!(
                after.slides(),
                kept.clone().map(|i| slides[i]).collect::<Vec<_>>()
            );
            assert_eq!(
                after.order(),
                kept.flat_map(|i| groups[i]).copied().collect::<Vec<_>>()
            );

            let (source, removed) = by_source(before, after)?;
            assert_eq!(removed, drop.into_iter().collect());
            let expected = match drop {
                Some(0) => &ids[3..],
                Some(2) => &ids[..3],
                _ => ids,
            };
            assert_eq!(source.as_ref(), expected);
            let mut original = ids;
            let mut pending = source.as_ref();
            for (index, group) in groups.into_iter().enumerate() {
                let plan = page(group.len(), &mut original, &mut pending, before, after)?;
                if Some(index) == drop {
                    assert!(plan.entries.is_empty());
                    assert_eq!(plan.deleted, (0..group.len()).collect());
                } else {
                    assert!(!plan.structural);
                    assert!(plan.deleted.is_empty());
                    assert_eq!(plan.entries.len(), group.len());
                    for (at, item) in plan.entries.iter().enumerate() {
                        assert_eq!((item.source, item.copy, item.old), (at, false, item.value));
                    }
                }
            }
            assert!(original.is_empty() && pending.is_empty());
        }
    }
    Ok(())
}

#[test]
fn reorder_and_replaced_copy_keep_page_local_positions_through_history() -> Result<()> {
    let doc = deck()?;
    let initial = doc.snapshot()?;
    let before = initial.model();
    let slides = before.slides();
    let ids = before.order();
    let changed = doc.edit(initial.version(), |tx| {
        tx.move_slide(slides[2], 0)?;
        tx.remove_slide(slides[1])?;
        tx.move_to(ids[2], 2)?;
        let copy = tx.duplicate(ids[3])?;
        tx.replace(copy, shape("6"))?;
        tx.remove(ids[3])?;
        Ok(())
    })?;
    let copy = changed.model().order()[1];
    let undo = doc.undo(changed.version())?;
    assert_eq!(undo.model().slides(), slides);
    let (restored, removed) = by_source(before, undo.model())?;
    assert!(removed.is_empty());
    assert_eq!(restored.as_ref(), ids);
    let redo = doc.redo(undo.version())?;
    for snapshot in [&changed, &redo] {
        let after = snapshot.model();
        assert_eq!(after.slides(), &[slides[2], slides[0]]);
        assert_eq!(after.order(), &[ids[4], copy, ids[2], ids[0], ids[1]]);
        assert_eq!(after.slide_of(copy)?, Some(slides[2]));
        assert_eq!(after.copy_source(copy), Some(ids[3]));
        let (source, removed) = by_source(before, after)?;
        assert_eq!(removed, BTreeSet::from([1]));
        assert_eq!(source.as_ref(), &[ids[2], ids[0], ids[1], ids[4], copy]);
        let mut original = ids;
        let mut pending = source.as_ref();
        let first = page(3, &mut original, &mut pending, before, after)?;
        assert!(first.structural && first.deleted.is_empty());
        assert_eq!(
            first
                .entries
                .iter()
                .map(|p| (p.source, p.copy, p.value))
                .collect::<Vec<_>>(),
            [(2, false, "3"), (0, false, "1"), (1, false, "2")]
        );
        let blank = page(0, &mut original, &mut pending, before, after)?;
        assert!(blank.entries.is_empty() && blank.deleted.is_empty());
        let last = page(2, &mut original, &mut pending, before, after)?;
        assert!(last.structural);
        assert_eq!(last.deleted, BTreeSet::from([0]));
        assert_eq!(
            last.entries
                .iter()
                .map(|p| (p.source, p.copy, p.old, p.value))
                .collect::<Vec<_>>(),
            [(1, false, "5", "5"), (0, true, "4", "6")]
        );
        assert!(original.is_empty() && pending.is_empty());
    }
    Ok(())
}

#[test]
fn foreign_page_and_interleaved_objects_cannot_be_routed_to_source_slots() -> Result<()> {
    let doc = deck()?;
    let initial = doc.snapshot()?;
    let before = initial.model();
    let foreign = deck()?.snapshot()?;
    assert_eq!(
        by_source(before, &Model::default()),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        by_source(before, foreign.model()),
        Err(Error::InvalidSlideIndex)
    );
    let mixed = doc.edit(initial.version(), |tx| {
        tx.move_slide(before.slides()[1], 0)?;
        tx.move_to(before.order()[3], 0)
    })?;
    assert_eq!(
        by_source(before, mixed.model()),
        Err(Error::Unrepresentable)
    );
    Ok(())
}
