use super::*;
use eoc::model::ParagraphPlace;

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
    let removed = session.encode(&lost, SaveTarget::NewFile);
    if matches!(format, FileFormat::Docx(_)) {
        // A deleted paragraph takes its unknown markup with it. The new one starts without any.
        let text = part(&removed?, main)?;
        assert!(!text.contains("urn:x") && text.contains(REVISED));
    } else {
        assert_eq!(removed, Err(Error::Unrepresentable));
    }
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

/// Word numbers every paragraph and its sessions. None of that, and no content that stands by itself, ties a paragraph down.
#[test]
fn docx_paragraphs_that_word_wrote_go_and_new_ones_stand_before_each_of_them() -> Result<()> {
    let main = "entry/body.xml";
    let plain = format!("<d:p><d:r><d:t>{ORIGINAL}</d:t></d:r></d:p>");
    let number = r#"xmlns:n="http://schemas.microsoft.com/office/word/2010/wordml" n:paraId="1A2B3C4D" n:textId="77777777" d:rsidR="00A1" d:rsidRDefault="00A1""#;
    let run = |text: &str| {
        format!(
            r#"<d:r d:rsidRPr="00A2"><d:rPr><d:rFonts d:hint="eastAsia"/></d:rPr><d:t>{text}</d:t></d:r>"#
        )
    };
    let removable = [
        format!("<d:p {number}>{}</d:p>", run("a")),
        format!(
            r#"<d:p {number}><d:pPr><d:jc d:val="center"/><d:rPr><d:rFonts d:hint="eastAsia"/></d:rPr></d:pPr>{}</d:p>"#,
            run("b")
        ),
        format!(
            r#"<d:p {number}>{}<d:sdt><d:sdtPr><d:id d:val="5"/><d:text/></d:sdtPr><d:sdtContent>{}</d:sdtContent></d:sdt></d:p>"#,
            run("c"),
            run("d")
        ),
        format!(
            r#"<d:p {number}><d:pPr><d:sectPr><d:cols d:space="720"/></d:sectPr></d:pPr>{}</d:p>"#,
            run("g")
        ),
    ];
    // The model keeps paragraphs with tracked text, unread fields or unread objects.
    let tied = [
        format!(
            r#"<d:p {number}><d:ins d:id="9" d:author="A">{}</d:ins></d:p>"#,
            run("h")
        ),
        format!(
            r#"<d:p {number}><d:r><m:AlternateContent xmlns:m="http://schemas.openxmlformats.org/markup-compatibility/2006"><m:Choice xmlns:q="urn:q" Requires="q"><q:box/></m:Choice><m:Fallback><d:pict/></m:Fallback></m:AlternateContent></d:r>{}</d:p>"#,
            run("i")
        ),
        format!(
            r#"<d:p {number}><d:bookmarkStart d:id="7" d:name="B"/>{}<d:bookmarkEnd d:id="7"/><d:r><d:fldChar d:fldCharType="begin"/></d:r><d:r><d:instrText>DATE</d:instrText></d:r><d:r><d:fldChar d:fldCharType="separate"/></d:r>{}<d:r><d:fldChar d:fldCharType="end"/></d:r></d:p>"#,
            run("e"),
            run("f")
        ),
    ];
    let paragraphs: Vec<_> = removable.iter().chain(&tied).collect();
    let texts = ["a", "b", "cd", "g", "h", "i", "ef"];
    for class in [Strict, Transitional] {
        let base = doc_with_tail(class, "", "")?;
        let xml = part(&base, main)?;
        let whole: String = paragraphs.iter().map(|p| p.as_str()).collect();
        let input = xml.replace(&plain, &whole);
        let bytes = with_parts(&base, &[(main, input.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        for (index, paragraph) in paragraphs.iter().enumerate() {
            let before = doc.snapshot()?;
            let order = before.model().order();
            assert_eq!(order.len(), texts.len());
            for (&id, text) in order.iter().zip(texts) {
                assert_eq!(
                    before.model().object(id)?,
                    &Object::Paragraph(text.to_owned())
                );
            }
            // A paragraph moved here joins the section before it, so that the break can go along.
            let moved = doc.edit(before.version(), |tx| {
                let new = tx.insert(Object::Paragraph(REVISED.into()))?;
                tx.move_to(new, index)
            })?;
            let saved = part(&session.encode(&moved, SaveTarget::NewFile)?, main)?;
            assert!(saved.contains(REVISED) && saved.matches("<d:cols").count() == 1);
            let before = doc.undo(moved.version())?;
            let place = ParagraphPlace::Before(before.model().order()[index]);
            let added = doc.edit(before.version(), |tx| {
                tx.insert_paragraph(REVISED.into(), place).map(drop)
            })?;
            let saved = part(&session.encode(&added, SaveTarget::NewFile)?, main)?;
            let at = input.find(paragraph.as_str()).unwrap();
            assert!(saved.starts_with(&input[..at]) && saved.ends_with(&input[at..]));
            assert!(saved[at..saved.len() - input[at..].len()].contains(REVISED));
            let back = doc.undo(added.version())?;
            let target = back.model().order()[index];
            let gone = doc.edit(back.version(), |tx| tx.remove(target).map(drop));
            if index < removable.len() {
                let gone = gone?;
                let saved = part(&session.encode(&gone, SaveTarget::NewFile)?, main)?;
                assert_eq!(saved, input.replace(paragraph.as_str(), ""));
                doc.undo(gone.version())?;
            } else if let Ok(gone) = gone {
                assert_eq!(
                    session.encode(&gone, SaveTarget::NewFile),
                    Err(Error::Unrepresentable)
                );
                doc.undo(gone.version())?;
            }
        }
    }
    Ok(())
}
