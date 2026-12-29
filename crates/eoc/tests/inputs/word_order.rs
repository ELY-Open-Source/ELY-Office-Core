use super::*;

pub(super) fn check_order(
    bytes: &[u8],
    format: FileFormat,
    main: &str,
    expected: &str,
) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let &[source, other, marked] = before.model().order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(
        before.model().object(source)?,
        before.model().object(marked)?
    );
    let edited = doc.edit(before.version(), |tx| {
        let copy = tx.duplicate(source)?;
        tx.remove(source)?;
        tx.move_to(marked, 0)?;
        tx.move_to(copy, 1)?;
        tx.replace(copy, Object::Paragraph("1".into()))?;
        tx.replace(marked, Object::Paragraph(REVISED.into()))
    })?;
    let copy = edited.model().order()[1];
    assert_eq!(edited.model().order(), &[marked, copy, other]);
    assert_eq!(edited.model().copy_source(copy), Some(source));
    let saved = session.encode(&edited, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, main)?, expected);
    let restored = doc.undo(edited.version())?;
    assert!(!doc.is_modified()?);
    assert_eq!(restored.model().order(), before.model().order());
    let original = session.encode(&restored, SaveTarget::NewFile)?;
    assert_eq!(part(&original, main)?, part(bytes, main)?);
    let redone = doc.redo(restored.version())?;
    assert_eq!(redone.model().order(), edited.model().order());
    assert_eq!(
        part(&session.encode(&redone, SaveTarget::NewFile)?, main)?,
        expected
    );
    session.close(id)?;

    let id = session.open_bytes(&saved)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let doc = session.document(id)?;
    let opened = doc.snapshot()?;
    let order = opened.model().order();
    assert_eq!(order.len(), 3);
    for (&id, value) in order.iter().zip([REVISED, "1", "0"]) {
        assert_eq!(opened.model().object(id)?, &Object::Paragraph(value.into()));
    }
    let lost = doc.edit(opened.version(), |tx| {
        let same_text = tx.remove(order[0])?;
        let replacement = tx.insert(same_text)?;
        tx.move_to(replacement, 0)
    })?;
    assert_ne!(lost.model().order()[0], order[0]);
    assert_eq!(
        session.encode(&lost, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    let recovered = doc.undo(lost.version())?;
    assert_eq!(
        part(&session.encode(&recovered, SaveTarget::NewFile)?, main)?,
        expected
    );
    Ok(())
}

#[test]
fn docx_moves_equal_paragraphs_by_identity_after_deleting_the_copy_source() -> Result<()> {
    let main = "entry/body.xml";
    let plain = format!("<d:p><d:r><d:t>{ORIGINAL}</d:t></d:r></d:p>");
    let styled = plain.replace("<d:r>", "<d:r><d:rPr><d:i/></d:rPr>");
    let other = plain.replace(ORIGINAL, "0");
    let marked = plain.replace("<d:p>", r#"<d:p xmlns:x="urn:x" x:k="A"><x:z x:n='B'/>"#);
    for class in [Strict, Transitional] {
        let base = doc_with_tail(class, "", "")?;
        let xml = part(&base, main)?;
        let input = xml.replace(&plain, &format!("{styled}{other}{marked}"));
        let output = xml.replace(
            &plain,
            &format!(
                "{}{}{other}",
                marked.replace(ORIGINAL, REVISED),
                styled.replace(ORIGINAL, "1")
            ),
        );
        let bytes = with_parts(&base, &[(main, input.as_bytes())])?;
        check_order(&bytes, Docx(class), main, &output)?;
    }
    Ok(())
}
