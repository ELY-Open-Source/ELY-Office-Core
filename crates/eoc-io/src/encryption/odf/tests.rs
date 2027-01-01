use std::io::Write;

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;
use crate::{DocumentApp, OdfVersion, Parts, odf};

const CREDENTIAL: &str = "test-only-文档-e\u{301}";

fn can_seal(data: &[u8]) -> Result<bool> {
    Ok(profile(data)?.whole.is_some())
}

fn encrypted(plain: &[u8]) -> Result<Vec<u8>> {
    let params = Argon2Params::new(2, 128, 2).map_err(|_| Error::Unsupported)?;
    odf_crypto::encrypt_with_params(plain, CREDENTIAL, params).map_err(|_| Error::Unrepresentable)
}

fn stored(entries: &[(&str, &[u8])], comment: &[u8]) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for &(path, bytes) in entries {
        zip.start_file(path, options)?;
        zip.write_all(bytes)?;
    }
    zip.set_raw_comment(comment.into())?;
    Ok(zip.finish()?.into_inner())
}

#[test]
fn whole_package_preserves_inner_bytes_comment_and_custom_costs() -> Result<()> {
    for (app, version) in [
        (DocumentApp::Doc, OdfVersion::V1_2),
        (DocumentApp::Table, OdfVersion::V1_3),
        (DocumentApp::Show, OdfVersion::V1_4Extended),
    ] {
        let mut parts = odf::blank(app, version)?;
        let first = parts.encode()?;
        let original = encrypted(&first)?;
        assert!(can_seal(&original)?);
        assert!(open(&original, CREDENTIAL)?.0 == first);
        let comment = b"\xff\0inner-package-comment-PK\x05\x06";
        parts.set_comment(comment.to_vec())?;
        let content = format!("{}\n", parts.text(CONTENT)?);
        parts.set(CONTENT, content)?;
        let edited = parts.encode()?;
        let written = seal(&original, &edited, CREDENTIAL)?;
        let before = profile(&original)?.whole.ok_or(Error::Integrity)?;
        let after = profile(&written)?.whole.ok_or(Error::Integrity)?;
        assert_eq!(
            (after.params.t(), after.params.m_kib(), after.params.p()),
            (2, 128, 2)
        );
        assert!(before.iv != after.iv && before.salt != after.salt);
        assert!(!written.windows(comment.len()).any(|bytes| bytes == comment));
        let inner = odf_crypto::decrypt(&written, CREDENTIAL).map_err(decrypt_error)?;
        assert!(inner == edited);
        assert!(open(&written, CREDENTIAL)?.0 == edited);
        assert!(open(&original, CREDENTIAL)?.0 == first);
    }
    Ok(())
}

#[test]
fn invalid_credentials_and_damaged_payload_return_no_plaintext() -> Result<()> {
    let plain = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?.encode()?;
    let mut original = encrypted(&plain)?;
    for password in ["", "incorrect-test-input"] {
        assert!(matches!(
            open(&original, password),
            Err(Error::InvalidCredential)
        ));
    }
    assert!(matches!(
        seal(&original, &plain, ""),
        Err(Error::InvalidCredential)
    ));
    let mut zip = ZipArchive::new(Cursor::new(original.as_slice()))?;
    let offset = zip
        .by_name(PAYLOAD)?
        .data_start()
        .ok_or(Error::InvalidPackage)?;
    original[offset as usize] ^= 1;
    assert!(matches!(open(&original, CREDENTIAL), Err(Error::Integrity)));
    Ok(())
}

#[test]
fn refuse_changes_to_outer_metadata_or_inner_type() -> Result<()> {
    let doc = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?.encode()?;
    let sheet = odf::blank(DocumentApp::Table, OdfVersion::V1_4)?.encode()?;
    let original = encrypted(&doc)?;
    assert!(matches!(
        seal(&original, &sheet, CREDENTIAL),
        Err(Error::Integrity)
    ));
    assert!(seal(&original, &original, CREDENTIAL).is_err());
    let parts = Parts::read(&original)?;
    let payload = parts.bytes(PAYLOAD)?;
    let manifest = parts.text(INDEX)?;
    let mime = parts.text(MIME)?;
    let wrong = Parts::read(&sheet)?;
    let wrong_mime = wrong.text(MIME)?;
    let wrong_manifest = manifest.replace(mime, wrong_mime);
    let mismatch = stored(
        &[
            (MIME, wrong_mime.as_bytes()),
            (PAYLOAD, payload),
            (INDEX, wrong_manifest.as_bytes()),
        ],
        b"",
    )?;
    assert!(matches!(open(&mismatch, CREDENTIAL), Err(Error::Integrity)));
    let entries = [
        (MIME, mime.as_bytes()),
        (PAYLOAD, payload),
        (INDEX, manifest.as_bytes()),
    ];
    assert!(can_seal(&stored(&entries, b"outer")?).is_err());
    let mut extra = entries.to_vec();
    extra.push(("META-INF/documentsignatures.xml", b"<s/>"));
    assert!(can_seal(&stored(&extra, b"")?).is_err());
    Ok(())
}

#[test]
fn manifest_limits_and_unsupported_profiles_are_rejected_before_derivation() -> Result<()> {
    let doc = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?.encode()?;
    let source = Parts::read(&encrypted(&doc)?)?;
    let manifest = source.text(INDEX)?;
    let package = |xml: &str| {
        stored(
            &[
                (MIME, source.bytes(MIME)?),
                (PAYLOAD, source.bytes(PAYLOAD)?),
                (INDEX, xml.as_bytes()),
            ],
            b"",
        )
    };
    let large = format!("manifest:size=\"{}\"", crate::MAX_PACKAGE_BYTES + 1);
    let size = format!("manifest:size=\"{}\"", doc.len());
    for (from, at_limit) in [
        ("argon2-memory=\"128\"", "argon2-memory=\"262144\""),
        ("argon2-iterations=\"2\"", "argon2-iterations=\"10\""),
        ("argon2-lanes=\"2\"", "argon2-lanes=\"16\""),
    ] {
        let bytes = package(&manifest.replace(from, at_limit))?;
        assert!(can_seal(&bytes)?);
    }
    for (from, to) in [
        (size.as_str(), large.as_str()),
        ("argon2-memory=\"128\"", "argon2-memory=\"262145\""),
        ("argon2-iterations=\"2\"", "argon2-iterations=\"11\""),
        ("argon2-lanes=\"2\"", "argon2-lanes=\"17\""),
    ] {
        assert!(manifest.contains(from));
        let bytes = package(&manifest.replace(from, to))?;
        assert_eq!(can_seal(&bytes), Err(Error::Limit));
    }
    for (from, to) in [
        ("aes256-gcm", "unknown"),
        ("aes256-gcm", "aes128-gcm"),
        ("manifest:version=\"1.4\"", "manifest:version=\"1.3\""),
        (
            "manifest:version=\"1.4\"",
            "manifest:version=\"1.4\" xmlns:custom=\"urn:test\"",
        ),
        (
            "<manifest:encryption-data>",
            "<manifest:encryption-data other=\"1\">",
        ),
        (
            "</manifest:file-entry>",
            "<manifest:encryption-data/></manifest:file-entry>",
        ),
    ] {
        assert!(manifest.contains(from));
        let bytes = package(&manifest.replace(from, to))?;
        assert!(can_seal(&bytes).is_err());
        assert!(seal(&bytes, &doc, CREDENTIAL).is_err());
    }
    Ok(())
}

#[test]
fn encrypted_template_can_become_its_document_but_not_change_app() -> Result<()> {
    let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
    let mime = parts.text(MIME)?;
    let template = format!("{mime}-template");
    let manifest = parts.text(INDEX)?.replace(mime, &template);
    parts.set(MIME, template)?;
    parts.set(INDEX, manifest)?;
    let plain = parts.encode()?;
    let original = encrypted(&plain)?;
    assert!(open(&original, CREDENTIAL)?.0 == plain);
    assert!(can_seal(&original)?);
    let doc = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?.encode()?;
    let saved = seal(&original, &doc, CREDENTIAL)?;
    assert!(open(&saved, CREDENTIAL)?.0 == doc);
    let sheet = odf::blank(DocumentApp::Table, OdfVersion::V1_4)?.encode()?;
    assert!(matches!(
        seal(&original, &sheet, CREDENTIAL),
        Err(Error::Integrity)
    ));
    Ok(())
}

#[test]
fn per_entry_profiles_are_never_converted_to_whole_package_on_save() -> Result<()> {
    let plain = odf::blank(DocumentApp::Doc, OdfVersion::V1_3)?;
    let mime = plain.text(MIME)?;
    let xml = format!(
        r#"<manifest:manifest xmlns:manifest="{MANIFEST}" manifest:version="1.3">
        <manifest:file-entry manifest:full-path="/" manifest:media-type="{mime}"/>
        <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml" manifest:size="100">
        <manifest:encryption-data manifest:checksum-type="{MANIFEST}#sha256-1k"
            manifest:checksum="AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=">
        <manifest:algorithm manifest:algorithm-name="http://www.w3.org/2001/04/xmlenc#aes256-cbc"
            manifest:initialisation-vector="AAAAAAAAAAAAAAAAAAAAAA=="/>
        <manifest:start-key-generation manifest:start-key-generation-name="http://www.w3.org/2001/04/xmlenc#sha256" manifest:key-size="32"/>
        <manifest:key-derivation manifest:key-derivation-name="PBKDF2" manifest:key-size="32"
            manifest:iteration-count="1024" manifest:salt="AAAAAAAAAAAAAAAAAAAAAA=="/>
        </manifest:encryption-data></manifest:file-entry></manifest:manifest>"#
    );
    // A manifest-only probe must refuse saving without testing a password.
    let blowfish = xml
        .replace(
            "http://www.w3.org/2001/04/xmlenc#aes256-cbc",
            "Blowfish CFB",
        )
        .replace(
            "initialisation-vector=\"AAAAAAAAAAAAAAAAAAAAAA==\"",
            "initialisation-vector=\"AAAAAAAAAAA=\"",
        )
        .replace(
            "http://www.w3.org/2001/04/xmlenc#sha256\" manifest:key-size=\"32\"",
            "SHA1\" manifest:key-size=\"20\"",
        )
        .replace(&format!("{MANIFEST}#sha256-1k"), "SHA1/1K")
        .replace(
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        )
        .replace("key-size=\"32\"", "key-size=\"16\"");
    for manifest in [xml, blowfish] {
        let source = stored(
            &[
                (MIME, mime.as_bytes()),
                (CONTENT, &[0; 16]),
                (INDEX, manifest.as_bytes()),
            ],
            b"",
        )?;
        assert!(!can_seal(&source)?);
        assert!(matches!(
            seal(&source, &plain.encode()?, CREDENTIAL),
            Err(Error::ProtectionRequired)
        ));
    }
    Ok(())
}

#[test]
fn key_derivation_threads_count_against_the_compute_limit() -> Result<()> {
    use eoc_model::tasks::{Queue, Scheduler, TaskSpec, available_compute};

    let plain = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?.encode()?;
    let original = encrypted(&plain)?;
    let scheduler = Scheduler::new(NonZeroUsize::MIN);
    let spec = TaskSpec::new(Queue::Standard);
    let opened = scheduler
        .enter(spec, || open(&original, CREDENTIAL))
        .unwrap()?;
    assert!(opened.0 == plain);
    let stats = scheduler.stats();
    assert_eq!(stats.peak, available_compute().unwrap().get().min(2));
    assert_eq!(stats.running, 0);
    Ok(())
}
