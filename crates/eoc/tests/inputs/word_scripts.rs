use super::*;
use eoc_model::{DiagnosticKind, Location};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

fn check_scripts(snapshot: &Snapshot, value: &str, missing: &[Range<usize>]) -> Result<()> {
    let &[_, object] = snapshot.model().order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(
        snapshot.model().object(object)?,
        &Object::Paragraph(value.into())
    );
    let catalog = BTreeMap::from([("A".to_owned(), BTreeSet::from(['1', '初']))]);
    let issues = snapshot.diagnostics(&catalog)?;
    assert_eq!(issues.len(), missing.len());
    for (issue, bytes) in issues.iter().zip(missing) {
        assert_eq!(issue.kind, DiagnosticKind::MissingFont);
        assert_eq!(
            issue.location,
            Location::Text {
                object,
                bytes: bytes.clone(),
                family: "B".into(),
            }
        );
    }
    Ok(())
}

#[test]
fn replacing_ascii_with_east_asian_text_rechecks_declared_faces() -> Result<()> {
    let tail = r#"<d:p><d:r><d:rPr><d:rFonts d:ascii="A" d:eastAsia="B"/></d:rPr><d:t>1</d:t></d:r></d:p>"#;
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&doc_with_tail(class, tail, "")?)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        check_scripts(&before, "1", &[])?;
        let object = before.model().order()[1];
        let changed = doc.edit(before.version(), |tx| {
            tx.replace(object, Object::Paragraph("初".into()))
        })?;
        let range = 0..3;
        let missing = std::slice::from_ref(&range);
        check_scripts(&changed, "初", missing)?;
        let undone = doc.undo(changed.version())?;
        check_scripts(&undone, "1", &[])?;
        let redone = doc.redo(undone.version())?;
        check_scripts(&redone, "初", missing)?;
        let cleared = doc.edit(redone.version(), |tx| {
            tx.replace(object, Object::Paragraph(String::new()))
        })?;
        check_scripts(&cleared, "", &[])?;
        let restored = doc.edit(cleared.version(), |tx| {
            tx.replace(object, Object::Paragraph("初".into()))
        })?;
        check_scripts(&restored, "初", missing)?;
        let empty_output = session.encode(&cleared, SaveTarget::NewFile)?;
        let output = session.encode(&redone, SaveTarget::NewFile)?;
        let reopened = session.open_bytes(&output)?;
        check_scripts(&session.document(reopened)?.snapshot()?, "初", missing)?;
        let empty_id = session.open_bytes(&empty_output)?;
        let empty_doc = session.document(empty_id)?;
        let empty = empty_doc.snapshot()?;
        check_scripts(&empty, "", &[])?;
        let filled = empty_doc.edit(empty.version(), |tx| {
            tx.replace(empty.model().order()[1], Object::Paragraph("初".into()))
        })?;
        check_scripts(&filled, "初", missing)?;
    }
    Ok(())
}

#[test]
fn mixed_text_keeps_separate_script_slots_across_local_edits() -> Result<()> {
    let tail = r#"<d:p><d:r><d:rPr><d:rFonts d:ascii="A" d:eastAsia="B"/></d:rPr><d:t>111</d:t></d:r>
        <d:r><d:rPr><d:rFonts d:ascii="B"/></d:rPr><d:t>1</d:t></d:r></d:p>"#;
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&doc_with_tail(class, tail, "")?)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let object = before.model().order()[1];
        let mixed = doc.edit(before.version(), |tx| {
            tx.replace(object, Object::Paragraph("1初1初11".into()))
        })?;
        check_scripts(&mixed, "1初1初11", &[1..4, 5..8, 9..10])?;
        let undone = doc.undo(mixed.version())?;
        let changed = doc.edit(undone.version(), |tx| {
            tx.replace(object, Object::Paragraph("111初".into()))
        })?;
        check_scripts(&changed, "111初", &[])?;
        for (snapshot, value, missing) in [
            (&mixed, "1初1初11", &[1..4, 5..8, 9..10][..]),
            (&changed, "111初", &[][..]),
        ] {
            let output = session.encode(snapshot, SaveTarget::NewFile)?;
            let reopened = session.open_bytes(&output)?;
            check_scripts(&session.document(reopened)?.snapshot()?, value, missing)?;
        }
    }
    Ok(())
}
