#[path = "history/races.rs"]
mod races;

use eoc_model::{Affinity, Document, EditTarget, Model, ModelError, Object, Snapshot, Typing};

fn paragraph() -> Result<(Document, EditTarget), ModelError> {
    let mut model = Model::default();
    let target = EditTarget::Object(model.insert(Object::Paragraph(String::new()))?);
    Ok((Document::new(model)?, target))
}

fn append(
    doc: &Document,
    target: EditTarget,
    typing: &mut Typing,
    value: &str,
) -> Result<Snapshot, ModelError> {
    let old = doc.snapshot()?;
    let end = target.text(old.model())?.len();
    doc.type_utf8(old.version(), target, end, value, typing)
}

#[test]
fn delayed_save_splits_the_current_run_and_preserves_its_suffix() -> Result<(), ModelError> {
    let (doc, p) = paragraph()?;
    let mut typing = Typing::default();
    let initial = doc.snapshot()?;
    let anchor = initial.anchor_utf8(p, 0, Affinity::After)?;
    append(&doc, p, &mut typing, "1")?;
    let two = append(&doc, p, &mut typing, "2")?;
    append(&doc, p, &mut typing, "3")?;
    doc.mark_saved(&two)?;
    assert!(doc.is_modified()?);
    assert_eq!(doc.saved_revision()?, 2);
    let four = append(&doc, p, &mut typing, "4")?;
    assert_eq!(four.resolve_utf8(&anchor)?, 4);
    let back = doc.undo(four.version())?;
    assert_eq!(back.content_id(), two.content_id());
    assert_eq!(back.resolve_utf8(&anchor)?, 2);
    assert!(!doc.is_modified()?);
    assert!(!doc.needs_write(&back)?);
    let base = doc.undo(back.version())?;
    assert_eq!(base.content_id(), initial.content_id());
    assert!(!doc.can_undo(base.version())?);
    let saved = doc.redo(base.version())?;
    let end = doc.redo(saved.version())?;
    assert_eq!(end.content_id(), four.content_id());
    assert_eq!(p.text(end.model())?, "1234");
    assert!(!doc.can_redo(end.version())?);
    Ok(())
}

#[test]
fn multiple_receipts_split_the_right_edges_in_undo_and_reversed_redo() -> Result<(), ModelError> {
    let (doc, p) = paragraph()?;
    let mut typing = Typing::default();
    let one = append(&doc, p, &mut typing, "1")?;
    let two = append(&doc, p, &mut typing, "2")?;
    let three = append(&doc, p, &mut typing, "3")?;
    let four = append(&doc, p, &mut typing, "4")?;
    let five = append(&doc, p, &mut Typing::default(), "5")?;
    doc.mark_saved(&one)?;
    doc.mark_saved(&two)?;
    let last = doc.undo(five.version())?;
    assert_eq!(last.content_id(), four.content_id());
    let back = doc.undo(last.version())?;
    assert_eq!(back.content_id(), two.content_id());
    assert!(!doc.is_modified()?);
    let back = doc.undo(back.version())?;
    assert_eq!(back.content_id(), one.content_id());
    doc.mark_saved(&three)?;
    assert!(doc.is_modified()?);
    let mut live = back;
    for expected in [&two, &three, &four, &five] {
        assert!(doc.can_redo(live.version())?);
        live = doc.redo(live.version())?;
        assert_eq!(live.content_id(), expected.content_id());
        assert_eq!(
            doc.is_modified()?,
            expected.content_id() != three.content_id()
        );
    }
    assert_eq!(
        doc.mark_saved(&two).unwrap_err(),
        ModelError::StaleRevision {
            expected: 2,
            actual: 3
        }
    );
    assert!(!doc.can_redo(live.version())?);
    Ok(())
}

#[test]
fn a_late_save_on_a_discarded_branch_does_not_recreate_redo_or_join_other_content()
-> Result<(), ModelError> {
    let (doc, p) = paragraph()?;
    let mut typing = Typing::default();
    let one = append(&doc, p, &mut typing, "a")?;
    let two = append(&doc, p, &mut typing, "b")?;
    let root = doc.undo(two.version())?;
    let other = append(&doc, p, &mut typing, "x")?;
    doc.mark_saved(&one)?;
    let next = append(&doc, p, &mut typing, "y")?;
    assert_eq!(p.text(next.model())?, "xy");
    assert!(doc.is_modified()?);
    assert!(!doc.can_redo(next.version())?);
    let back = doc.undo(next.version())?;
    assert_eq!(back.content_id(), root.content_id());
    assert!(!doc.can_undo(back.version())?);
    assert_eq!(doc.redo(back.version())?.content_id(), next.content_id());
    assert!(matches!(
        doc.can_undo(other.version()),
        Err(ModelError::StaleRevision { .. })
    ));
    Ok(())
}

#[test]
fn restoring_the_saved_text_by_retyping_also_breaks_the_next_group() -> Result<(), ModelError> {
    let (doc, p) = paragraph()?;
    let mut typing = Typing::default();
    let one = append(&doc, p, &mut typing, "a")?;
    let two = append(&doc, p, &mut typing, "b")?;
    doc.mark_saved(&two)?;
    let empty = doc.undo(two.version())?;
    assert_eq!(p.text(empty.model())?, "");
    let redone_a = append(&doc, p, &mut typing, "a")?;
    assert_ne!(redone_a.content_id(), one.content_id());
    let redone_b = append(&doc, p, &mut typing, "b")?;
    assert_eq!(redone_b.content_id(), two.content_id());
    assert!(!doc.is_modified()?);
    let c = append(&doc, p, &mut typing, "c")?;
    let saved = doc.undo(c.version())?;
    assert_eq!(saved.content_id(), two.content_id());
    assert!(!doc.is_modified()?);
    assert_eq!(doc.undo(saved.version())?.content_id(), empty.content_id());
    Ok(())
}

#[test]
fn matching_the_late_save_by_content_separates_the_next_keystroke() -> Result<(), ModelError> {
    let (doc, p) = paragraph()?;
    let mut typing = Typing::default();
    let old = append(&doc, p, &mut typing, "a")?;
    doc.undo(old.version())?;
    let duplicate = append(&doc, p, &mut typing, "a")?;
    assert_ne!(old.content_id(), duplicate.content_id());
    doc.mark_saved(&old)?;
    assert!(!doc.is_modified()?);
    let next = append(&doc, p, &mut typing, "b")?;
    let back = doc.undo(next.version())?;
    assert_eq!(back.content_id(), duplicate.content_id());
    assert!(!doc.is_modified()?);
    Ok(())
}
