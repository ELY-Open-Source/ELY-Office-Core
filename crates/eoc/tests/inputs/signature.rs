use super::*;
use eoc::CleanAction::{Remove, Rewrite};
use eoc::{CleanAction, CleanChange};
use eoc_model::{Capability, DiagnosticKind, Impact, Location};

const SIGNATURE: &str = r#"<d:Signature xmlns:d="http://www.w3.org/2000/09/xmldsig#">
    <d:SignedInfo><d:Reference URI=""/></d:SignedInfo>
    <d:SignatureValue>AA==</d:SignatureValue></d:Signature>"#;
const ORIGIN: &str = "_xmlsignatures/origin.sigs";
const EDGES: &str = "_xmlsignatures/_rels/origin.sigs.rels";
const SIGNED_XML: &str = "_xmlsignatures/sig.xml";
const ODF_XML: &str = "META-INF/documentsignatures.xml";
const INDEX: &str = "META-INF/manifest.xml";

pub(super) fn signed_docx(class: Conformance, tail: &str) -> Result<Vec<u8>> {
    let media = "application/vnd.openxmlformats-package.digital-signature";
    let types = format!(
        r#"<m:Default Extension="sigs" ContentType="{media}-origin"/>
        <m:Override PartName="/{SIGNED_XML}" ContentType="{media}-xmlsignature+xml"/>"#
    );
    let bytes = doc_with_tail(class, tail, &types)?;
    let root = part(&bytes, "_rels/.rels")?.replace(
        "</k:Relationships>",
        &format!(
            r#"<k:Relationship Id="o" Type="{RELS}/digital-signature/origin" Target="/{ORIGIN}"/></k:Relationships>"#
        ),
    );
    let edges = links(RELS, &[("s", "digital-signature/signature", "sig.xml")]);
    with_parts(
        &bytes,
        &[
            ("_rels/.rels", root.as_bytes()),
            (ORIGIN, b""),
            (EDGES, edges.as_bytes()),
            (SIGNED_XML, SIGNATURE.as_bytes()),
        ],
    )
}

pub(super) fn signed_odt() -> Result<Vec<u8>> {
    let (_, bytes) = blank_and_first(Odt(OdfVersion::V1_4), ORIGINAL)?;
    let xml = format!(
        r#"<document-signatures xmlns="urn:oasis:names:tc:opendocument:xmlns:digitalsignature:1.0">
        {SIGNATURE}</document-signatures>"#
    );
    let manifest = part(&bytes, INDEX)?.replace(
        "</manifest:manifest>",
        &format!(
            r#"<manifest:file-entry manifest:full-path="{ODF_XML}" manifest:media-type="text/xml"/></manifest:manifest>"#
        ),
    );
    with_parts(
        &bytes,
        &[(INDEX, manifest.as_bytes()), (ODF_XML, xml.as_bytes())],
    )
}

fn check_signed(snapshot: &Snapshot) {
    assert!(snapshot.model().diagnostics().any(|issue| {
        issue.kind == DiagnosticKind::SignedDocument
            && issue.location == Location::Document
            && issue.impact == Impact::OverwriteForbidden
            && issue.blocks_save
    }));
}

fn check_copy(bytes: &[u8], format: FileFormat, expected: &[(&str, CleanAction)]) -> Result<()> {
    with_file(bytes, |file| {
        let modified = file.metadata()?.modified()?;
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        let doc = session.document(id)?;
        assert!(doc.is_read_only());
        let before = doc.snapshot()?;
        check_signed(&before);
        let (paragraph, value) = revision(&before, Doc)?;
        assert_eq!(
            doc.edit(before.version(), |tx| tx.replace(paragraph, value))
                .err(),
            Some(ModelError::ReadOnly)
        );
        for target in [SaveTarget::Original, SaveTarget::NewFile] {
            assert_eq!(session.prepare_save(&before, target), Err(Error::ReadOnly));
            assert_eq!(session.encode(&before, target), Err(Error::ReadOnly));
        }
        let impact = session.plan_unsigned_copy(&before)?;
        assert_eq!(
            session.open_unsigned_copy(impact, false),
            Err(Error::ConfirmationRequired)
        );
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );

        let impact = session.plan_unsigned_copy(&before)?;
        assert_eq!(impact.source(), before.version());
        assert_eq!(impact.changes().len(), expected.len());
        for (name, action) in expected {
            assert!(impact.changes().contains(&CleanChange {
                containers: vec![],
                part: (*name).into(),
                action: action.clone(),
            }));
        }
        let copy = session.open_unsigned_copy(impact, true)?;
        assert_ne!(copy, id);
        assert_eq!(session.input(copy)?, Input::Document(format));
        assert!(session.source(copy)?.is_none());
        let doc = session.document(copy)?;
        assert!(!doc.is_read_only());
        let start = doc.snapshot()?;
        assert!(matches!(
            session.plan_unsigned_copy(&start),
            Err(Error::Unsupported)
        ));
        assert!(
            !start
                .model()
                .diagnostics()
                .any(|issue| issue.kind == DiagnosticKind::SignedDocument)
        );
        let (paragraph, value) = revision(&start, Doc)?;
        let edited = doc.edit(start.version(), |tx| tx.replace(paragraph, value))?;
        assert_eq!(
            session.encode(&edited, SaveTarget::Original),
            Err(Error::NeedsNewFile)
        );
        let output = session.encode(&edited, SaveTarget::NewFile)?;
        verify(&output, format, Some(REVISED))?;
        let archive = ZipArchive::new(Cursor::new(&output))?;
        for (name, action) in expected {
            assert_eq!(session.part(id, name)?, part(bytes, name)?.as_bytes());
            if *action == Remove {
                assert!(archive.index_for_name(name).is_none());
            } else {
                let xml = part(&output, name)?;
                assert!(!xml.contains("digital-signature") && !xml.contains(ODF_XML));
            }
        }
        let original = session.document(id)?;
        assert!(original.is_read_only() && !original.is_modified()?);
        let after = original.snapshot()?;
        assert_eq!(after.version(), before.version());
        check_signed(&after);
        check_contents(&after, Doc, Some(ORIGINAL))?;
        session.check_source(id, file)?;
        assert_eq!(file.metadata()?.modified()?, modified);
        Ok(())
    })
}

#[test]
fn signed_sources_require_confirmation_and_only_the_new_copy_can_be_edited() -> Result<()> {
    for class in [Strict, Transitional] {
        check_copy(
            &signed_docx(class, "")?,
            Docx(class),
            &[
                ("[Content_Types].xml", Rewrite),
                ("_rels/.rels", Rewrite),
                (ORIGIN, Remove),
                (EDGES, Remove),
                (SIGNED_XML, Remove),
            ],
        )?;
    }
    check_copy(
        &signed_odt()?,
        Odt(OdfVersion::V1_4),
        &[(INDEX, Rewrite), (ODF_XML, Remove)],
    )
}

#[test]
fn source_changes_block_both_planning_and_confirmation() -> Result<()> {
    let bytes = signed_docx(Strict, "")?;
    with_path(&bytes, |file, path| {
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        let before = session.document(id)?.snapshot()?;
        let impact = session.plan_unsigned_copy(&before)?;
        let mut changed = bytes.clone();
        changed[10] ^= 1; // Local ZIP header time, same total size.
        std::fs::write(path, &changed)?;
        assert_eq!(
            session.open_unsigned_copy(impact, true),
            Err(Error::SourceChanged)
        );
        assert!(matches!(
            session.plan_unsigned_copy(&before),
            Err(Error::SourceChanged)
        ));
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );
        assert!(session.document(id)?.is_read_only());
        assert_eq!(std::fs::read(path)?, changed);
        Ok(())
    })
}

#[test]
fn impact_is_bound_to_the_open_document_even_for_identical_bytes() -> Result<()> {
    let bytes = signed_odt()?;
    let mut session = Session::default();
    let mut other = Session::default();
    let id = session.open_bytes(&bytes)?;
    let other_id = other.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    let wrong = Err(Error::Model(ModelError::WrongDocument));
    assert!(matches!(
        other.plan_unsigned_copy(&snapshot),
        Err(Error::Model(ModelError::WrongDocument))
    ));
    let impact = session.plan_unsigned_copy(&snapshot)?;
    assert_eq!(other.open_unsigned_copy(impact, true), wrong);
    assert!(other.document(other_id)?.is_read_only());
    let impact = session.plan_unsigned_copy(&snapshot)?;
    session.close(id)?;
    let replacement = session.open_bytes(&bytes)?;
    assert_eq!(session.open_unsigned_copy(impact, true), wrong);
    assert!(session.document(replacement)?.is_read_only());
    Ok(())
}

#[test]
fn broken_signature_envelopes_remain_read_only_and_cannot_produce_a_plan() -> Result<()> {
    for (bytes, path) in [
        (signed_docx(Transitional, "")?, SIGNED_XML),
        (signed_odt()?, ODF_XML),
    ] {
        let xml = part(&bytes, path)?.replace("AA==", "");
        let broken = with_parts(&bytes, &[(path, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&broken)?;
        let before = session.document(id)?.snapshot()?;
        check_signed(&before);
        assert!(matches!(
            session.plan_unsigned_copy(&before),
            Err(Error::Unrepresentable)
        ));
        assert!(session.document(id)?.is_read_only());
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            before.version()
        );
        assert_eq!(session.part(id, path)?, xml.as_bytes());
    }
    Ok(())
}

#[test]
fn unsigned_copy_requires_all_paragraphs_and_keeps_content_locks() -> Result<()> {
    let tail = r#"<d:sdt><d:sdtPr><d:lock d:val="sdtContentLocked"/></d:sdtPr>
        <d:sdtContent><d:p><d:r><d:t>1</d:t></d:r></d:p></d:sdtContent></d:sdt>"#;
    let bytes = signed_docx(Strict, tail)?;
    let mut session = Session::default();
    let id = session.open_first_bytes(&bytes, 1)?;
    let partial = session.document(id)?.snapshot()?;
    assert!(matches!(
        session.plan_unsigned_copy(&partial),
        Err(Error::Incomplete)
    ));
    let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
    session.publish_load(id, batch)?;
    assert!(matches!(
        session.plan_unsigned_copy(&partial),
        Err(Error::Incomplete)
    ));
    let full = session.document(id)?.snapshot()?;
    let impact = session.plan_unsigned_copy(&full)?;
    let copy = session.open_unsigned_copy(impact, true)?;
    let doc = session.document(copy)?;
    let start = doc.snapshot()?;
    let &[front, locked] = start.model().order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(start.model().capability(front)?, Capability::Editable);
    let denied = ModelError::Restricted {
        object: Some(locked),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    };
    let edit = doc.edit(start.version(), |tx| {
        tx.replace(locked, Object::Paragraph(REVISED.into()))
    });
    assert_eq!(edit.err(), Some(denied));
    assert_eq!(doc.snapshot()?.version(), start.version());
    let saved = session.encode(&start, SaveTarget::NewFile)?;
    assert!(part(&saved, "entry/body.xml")?.contains(tail));
    let (_, reopened) = Package::open(&saved)?;
    let snapshot = reopened.snapshot()?;
    assert_eq!(
        snapshot.model().capability(snapshot.model().order()[1])?,
        Capability::ReadOnly
    );
    Ok(())
}
