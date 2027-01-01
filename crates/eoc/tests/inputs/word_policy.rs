use super::*;
use eoc_model::{Capability, DiagnosticKind, Location};

pub(super) fn protected(class: Conformance, empty: bool) -> Result<Vec<u8>> {
    let (word, rel) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/wordprocessingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    };
    let base = doc_with_tail(
        class,
        "",
        r#"<m:Override PartName="/entry/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#,
    )?;
    let settings = format!(
        r#"<d:settings xmlns:d="{word}"><d:documentProtection d:edit="readOnly" d:enforcement="1"/></d:settings>"#
    );
    let relationships = links(rel, &[("s", "settings", "settings.xml")]);
    let paragraph = format!("<d:p><d:r><d:t>{ORIGINAL}</d:t></d:r></d:p>");
    let content = if empty {
        String::new()
    } else {
        format!(r#"<d:permStart d:id="1" d:edGrp="everyone"/>{paragraph}<d:permEnd d:id="1"/>"#)
    };
    let body = part(&base, "entry/body.xml")?.replace(&paragraph, &content);
    with_parts(
        &base,
        &[
            ("entry/body.xml", body.as_bytes()),
            ("entry/settings.xml", settings.as_bytes()),
            ("entry/_rels/body.xml.rels", relationships.as_bytes()),
        ],
    )
}

#[test]
fn everyone_can_edit_inside_the_range_but_not_change_document_structure() -> Result<()> {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&protected(class, false)?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let &[paragraph] = start.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(start.model().capability(paragraph)?, Capability::Editable);
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(paragraph, Object::Paragraph(REVISED.into()))
        })?;
        let denied = ModelError::Restricted {
            object: None,
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedStructure,
        };
        let append = doc.edit(changed.version(), |tx| {
            tx.insert(Object::Paragraph(ORIGINAL.into())).map(drop)
        });
        assert_eq!(append.err().as_ref(), Some(&denied));
        let remove = doc.edit(changed.version(), |tx| tx.remove(paragraph).map(drop));
        assert_eq!(remove.err(), Some(denied));
        assert_eq!(doc.snapshot()?.version(), changed.version());
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        let reopened = session.open_bytes(&bytes)?;
        let copy = session.document(reopened)?.snapshot()?;
        let &[first] = copy.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(
            copy.model().object(first)?,
            &Object::Paragraph(REVISED.into())
        );
        assert_eq!(copy.model().capability(first)?, Capability::Editable);
        assert!(copy.model().diagnostics().any(|issue| {
            issue.kind == DiagnosticKind::ProtectedStructure && issue.location == Location::Document
        }));
    }
    Ok(())
}

#[test]
fn protection_survives_an_empty_body() -> Result<()> {
    for class in [Strict, Transitional] {
        let (_, doc) = Package::open(&protected(class, true)?)?;
        let start = doc.snapshot()?;
        assert!(start.model().order().is_empty());
        let append = doc.edit(start.version(), |tx| {
            tx.insert(Object::Paragraph(ORIGINAL.into())).map(drop)
        });
        assert_eq!(
            append.err(),
            Some(ModelError::Restricted {
                object: None,
                level: Capability::ReadOnly,
                reason: DiagnosticKind::ProtectedStructure,
            })
        );
        assert!(doc.snapshot()?.model().order().is_empty());
    }
    Ok(())
}

#[test]
fn insertion_without_author_is_preserved_while_an_independent_link_can_change() -> Result<()> {
    let inserted =
        format!(r#"<d:p><d:ins d:id="1"><d:r><d:t>{ORIGINAL}</d:t></d:r></d:ins></d:p>"#);
    let tail = format!(
        r#"{inserted}<d:p><d:hyperlink d:anchor="A"><d:r><d:t>{ORIGINAL}</d:t></d:r></d:hyperlink></d:p>"#
    );
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&doc_with_tail(class, &tail, "")?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let &[_, revision, link] = start.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(start.model().capability(revision)?, Capability::Preserve);
        assert_eq!(start.model().capability(link)?, Capability::Editable);
        let denied = doc.edit(start.version(), |tx| {
            tx.replace(revision, Object::Paragraph(REVISED.into()))
        });
        assert_eq!(
            denied.err(),
            Some(ModelError::Restricted {
                object: Some(revision),
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
            })
        );
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(link, Object::Paragraph(REVISED.into()))
        })?;
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        assert!(part(&bytes, "entry/body.xml")?.contains(&inserted));
        let reopened = session.open_bytes(&bytes)?;
        let copy = session.document(reopened)?.snapshot()?;
        let &[_, revision, link] = copy.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(copy.model().capability(revision)?, Capability::Preserve);
        assert_eq!(
            copy.model().object(link)?,
            &Object::Paragraph(REVISED.into())
        );
    }
    Ok(())
}

#[test]
fn an_insertion_stays_open_through_edits_and_survives_a_neighboring_link_edit() -> Result<()> {
    let inserted = format!(
        r#"<d:p><d:ins d:id="1" d:author="1"><d:r><d:t>{ORIGINAL}</d:t></d:r></d:ins></d:p>"#
    );
    let tail = format!(
        r#"{inserted}<d:p><d:hyperlink d:anchor="A"><d:r><d:t>{ORIGINAL}</d:t></d:r></d:hyperlink></d:p>"#
    );
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let id = session.open_bytes(&doc_with_tail(class, &tail, "")?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let &[_, revision, link] = start.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(start.model().capability(revision)?, Capability::Editable);
        // As in Word, text typed without tracking is not part of the insertion, and the rest stays open.
        let edited = doc.edit(start.version(), |tx| {
            tx.replace(revision, Object::Paragraph(REVISED.into()))
        })?;
        let [rest] = edited.model().revisions(revision)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(rest.kind, eoc_model::RevisionKind::Insertion);
        assert_eq!(rest.bytes, "修订后".len()..REVISED.len());
        let before = start.model().revisions(revision)?.to_vec();
        let start = doc.undo(edited.version())?;
        assert_eq!(start.model().revisions(revision)?, before);
        let changed = doc.edit(start.version(), |tx| {
            tx.replace(link, Object::Paragraph(REVISED.into()))
        })?;
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        assert!(part(&bytes, "entry/body.xml")?.contains(&inserted));
        let reopened = session.open_bytes(&bytes)?;
        let copy = session.document(reopened)?;
        let snapshot = copy.snapshot()?;
        let &[_, revision, link] = snapshot.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let [change] = snapshot.model().revisions(revision)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(change.author, "1");
        assert_eq!(change.created_unix_ms, None);
        assert_eq!(change.kind, eoc_model::RevisionKind::Insertion);
        assert_eq!(change.bytes, 0..ORIGINAL.len());
        let reviewed = copy.review(
            snapshot.version(),
            Some(change.id),
            eoc_model::ReviewDecision::Reject,
        )?;
        assert_eq!(
            reviewed.model().object(revision)?,
            &Object::Paragraph(String::new())
        );
        assert_eq!(
            reviewed.model().object(link)?,
            &Object::Paragraph(REVISED.into())
        );
        let saved = session.encode(&reviewed, SaveTarget::NewFile)?;
        assert!(!part(&saved, "entry/body.xml")?.contains("<d:ins "));
        let open = session.open_bytes(&saved)?;
        let cleaned = session.document(open)?.snapshot()?;
        assert!(
            cleaned
                .model()
                .revisions(cleaned.model().order()[1])?
                .is_empty()
        );
    }
    Ok(())
}
