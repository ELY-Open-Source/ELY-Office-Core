use super::*;

pub(super) fn copy_delete_undo(bytes: &[u8], format: FileFormat) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    check_contents(&start, Show, Some(ORIGINAL))?;
    let original = start.model().order()[0];
    let revised = object(Show, REVISED)?;
    let both = doc.edit(start.version(), |tx| {
        let copy = tx.duplicate(original)?;
        tx.replace(copy, revised)?;
        tx.move_to(copy, 0)
    })?;
    let copy = both.model().order()[0];
    assert_ne!(copy, original);
    assert_eq!(both.model().copy_source(copy), Some(original));
    let single = doc.edit(both.version(), |tx| tx.remove(original).map(|_| ()))?;
    assert_eq!(single.model().order(), &[copy]);
    let deleted = session.encode(&single, SaveTarget::NewFile)?;
    verify(&deleted, format, Some(REVISED))?;
    let undo = doc.undo(single.version())?;
    assert_eq!(undo.model().order(), &[copy, original]);
    assert_eq!(undo.content_id(), both.content_id());
    let restored = session.encode(&undo, SaveTarget::NewFile)?;
    let reopened = session.open_bytes(&restored)?;
    assert_eq!(session.input(reopened)?, Input::Document(format));
    let snapshot = session.document(reopened)?.snapshot()?;
    let model = snapshot.model();
    assert_eq!(model.order().len(), 2);
    for (&id, value) in model.order().iter().zip([REVISED, ORIGINAL]) {
        assert_eq!(model.object(id)?, &object(Show, value)?);
    }
    check_contents(&start, Show, Some(ORIGINAL))?;
    Ok((deleted, restored))
}

#[test]
fn hidden_slide_shape_survives_deleting_its_source_and_undoing() -> Result<()> {
    let path = "ppt/slides/slide1.xml";
    for class in [Strict, Transitional] {
        let format = Pptx(class);
        let (_, bytes) = blank_and_first(format, ORIGINAL)?;
        let slide =
            part(&bytes, path)?.replace(r#"name="TextBox 1""#, r#"name="TextBox 1" hidden="1""#);
        let input = with_parts(&bytes, &[(path, slide.as_bytes())])?;
        let (single, both) = copy_delete_undo(&input, format)?;
        for (output, count) in [(&single, 1), (&both, 2)] {
            assert_eq!(part(output, path)?.matches(r#"hidden="1""#).count(), count);
        }
    }
    Ok(())
}
