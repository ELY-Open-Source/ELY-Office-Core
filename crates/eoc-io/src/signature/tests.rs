use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::DocumentApp::{Doc, Show, Table};
use crate::odf::{CONTENT, INDEX, MIME};
use crate::{OdfVersion, Package};

const MEDIA: &str = "application/vnd.openxmlformats-package.digital-signature";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature";
const ODF_SIGNATURE: &str = "META-INF/documentsignatures.xml";

fn signature() -> String {
    format!(
        r#"<d:Signature xmlns:d="{DS}"><d:SignedInfo><d:Reference URI=""/></d:SignedInfo>
        <d:SignatureValue>AA==</d:SignatureValue></d:Signature>"#
    )
}

fn append(parts: &mut Parts, path: &str, child: &str) -> Result<()> {
    let text = parts.text(path)?;
    let doc = parse(text)?;
    let mut edits = Edits::default();
    edits.append(doc.root_element(), child.into())?;
    parts.set(path, edits.apply(text)?)
}

fn links(parts: &mut Parts, from: &str, children: &str) -> Result<()> {
    let ns = relationship::NS;
    parts.add(
        &relationship::path(from),
        format!(r#"<Relationships xmlns="{ns}">{children}</Relationships>"#),
    )
}

fn signed_opc(mut parts: Parts, folder: &str) -> Result<Parts> {
    let origin = format!("{folder}/origin.sigs");
    parts.add(&origin, String::new())?;
    append(
        &mut parts,
        ROOT,
        &format!(r#"<Relationship Id="o" Target="/{origin}" Type="{REL}/origin"/>"#),
    )?;
    append(
        &mut parts,
        TYPES,
        &format!(r#"<Default Extension="SIGS" ContentType="{MEDIA}-origin"/>"#),
    )?;
    let cert = format!("{folder}/certificate.cer");
    parts.add_bytes(&cert, vec![1, 2, 3])?;
    append(
        &mut parts,
        TYPES,
        &opc::override_xml(&cert, &format!("{MEDIA}-certificate"))?,
    )?;
    let mut edges = String::new();
    for id in ["s1", "s2"] {
        let path = format!("{folder}/{id}.xml");
        parts.add(&path, signature())?;
        append(
            &mut parts,
            TYPES,
            &opc::override_xml(&path, &format!("{MEDIA}-xmlsignature+xml"))?,
        )?;
        edges.push_str(&format!(
            r#"<Relationship Id="{id}" Type="{REL}/signature" Target="./{id}.xml"/>"#
        ));
        links(
            &mut parts,
            &path,
            &format!(r#"<Relationship Id="c" Type="{REL}/certificate" Target="/{cert}"/>"#),
        )?;
    }
    links(&mut parts, &origin, &edges)?;
    Ok(parts)
}

fn signed_odf(mut parts: Parts) -> Result<Parts> {
    parts.add(
        ODF_SIGNATURE,
        format!(
            r#"<document-signatures xmlns="{DSIG}">{}{}</document-signatures>"#,
            signature(),
            signature()
        ),
    )?;
    Ok(parts)
}

fn declare(parts: &mut Parts, path: &str, media: &str) -> Result<()> {
    append(
        parts,
        INDEX,
        &format!(
            r#"<manifest:file-entry manifest:full-path="{path}" manifest:media-type="{media}"/>"#
        ),
    )
}

fn check_copy(source: Parts, expected: &Parts) -> Result<()> {
    let bytes = source.encode()?;
    let original = Parts::read(&bytes)?;
    let before = original.clone();
    assert!(present(&original)?);
    let copy = strip(&original)?;
    let output = copy.encode()?;
    let reopened = Parts::read(&output)?;
    assert!(!present(&reopened)?);
    assert!(reopened.names().eq(expected.names()));
    assert_eq!(reopened.comment(), expected.comment());
    for name in expected.names() {
        assert_eq!(reopened.bytes(name)?, expected.bytes(name)?, "{name}");
    }
    assert!(original.names().eq(before.names()));
    assert!(
        original
            .names()
            .all(|name| before.unchanged(&original, name))
    );
    assert_eq!(original.encode()?, bytes);
    let (input, signed) = Package::open(&bytes)?;
    let (copy, unsigned) = Package::open(&output)?;
    assert_eq!(copy.input(), input.input());
    assert!(signed.is_read_only());
    for (doc, expected) in [(signed, true), (unsigned, false)] {
        let snapshot = doc.snapshot()?;
        let marked = snapshot
            .model()
            .diagnostics()
            .any(|issue| issue.kind == eoc_model::DiagnosticKind::SignedDocument);
        assert_eq!(marked, expected);
    }
    Ok(())
}

fn reject(source: Parts) -> Result<()> {
    let before = source.clone();
    assert!(present(&source)?);
    assert!(strip(&source).is_err());
    assert!(source.names().eq(before.names()));
    assert!(source.names().all(|name| before.unchanged(&source, name)));
    Ok(())
}

#[test]
fn multiple_signatures_shared_certificate_and_relocated_origin_round_trip() -> Result<()> {
    for (app, native, template, _) in opc::CONTENT_TYPES {
        for class in [Strict, Transitional] {
            let mut base = opc::blank(app, class)?;
            base.set_comment(b"\0metadata".to_vec())?;
            append(
                &mut base,
                TYPES,
                r#"<Default Extension="cer" ContentType="application/octet-stream"/>"#,
            )?;
            check_copy(signed_opc(base.clone(), "_xmlsignatures")?, &base)?;
            base.set(TYPES, base.text(TYPES)?.replace(native, template))?;
            check_copy(signed_opc(base.clone(), "aux")?, &base)?;
        }
    }
    Ok(())
}

#[test]
fn word_protection_unrelated_parts_and_nested_signed_package_survive() -> Result<()> {
    let mut base = opc::unstyled(Transitional)?;
    let settings = "word/settings.xml";
    let ns = Transitional.word();
    base.add(
        settings,
        format!(
            r#"<w:settings xmlns:w="{ns}"><w:documentProtection w:edit="readOnly" w:enforcement="true"/></w:settings>"#
        ),
    )?;
    append(
        &mut base,
        TYPES,
        &opc::override_xml(
            settings,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml",
        )?,
    )?;
    let rel = Transitional.rel();
    links(
        &mut base,
        "word/document.xml",
        &format!(
            r#"<Relationship Id="a" Type="{rel}/settings" Target="settings.xml"/>
            <Relationship Id="b" Type="{rel}/package" Target="embeddings/book.ods"/>"#
        ),
    )?;
    let path = "word/embeddings/book.ods";
    let child = signed_odf(odf::blank(Table, OdfVersion::V1_4)?)?;
    base.add_bytes(path, child.encode()?)?;
    append(
        &mut base,
        TYPES,
        &opc::override_xml(path, child.text(MIME)?)?,
    )?;
    base.add_bytes("aux.bin", vec![0, 255])?;
    append(
        &mut base,
        TYPES,
        &opc::override_xml("aux.bin", "application/octet-stream")?,
    )?;
    check_copy(signed_opc(base.clone(), "_xmlsignatures")?, &base)
}

#[test]
fn odf_manifest_entries_are_optional_and_protection_stays_intact() -> Result<()> {
    for app in [Doc, Table, Show] {
        for version in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let mut base = odf::blank(app, version)?;
            if app == Doc {
                base.set(
                    CONTENT,
                    base.text(CONTENT)?.replace(
                        "<text:p/>",
                        r#"<text:section text:name="Q" text:protected="true"><text:p/></text:section>"#,
                    ),
                )?;
            }
            check_copy(signed_odf(base.clone())?, &base)?;
            let kind = base.text(MIME)?.to_owned();
            let template = format!("{kind}-template");
            base.set(INDEX, base.text(INDEX)?.replace(&kind, &template))?;
            base.set(MIME, template)?;
            let mut signed = signed_odf(base.clone())?;
            declare(&mut signed, ODF_SIGNATURE, "text/xml")?;
            check_copy(signed, &base)?;
        }
    }
    Ok(())
}

#[test]
fn detect_dangling_metadata_without_loading_content_or_signatures() -> Result<()> {
    let mut base = opc::blank(Doc, Strict)?;
    base.add("._xmlsignatures/notes.xml", "<notes/>".into())?;
    append(
        &mut base,
        TYPES,
        &opc::override_xml("._xmlsignatures/notes.xml", "text/xml")?,
    )?;
    assert!(!present(&base)?);
    assert!(matches!(strip(&base), Err(Error::Unsupported)));
    for (name, node) in [
        (
            TYPES,
            format!(r#"<Default Extension="sigs" ContentType="{MEDIA}-origin"/>"#),
        ),
        (
            TYPES,
            opc::override_xml("missing.cer", &format!("{MEDIA}-certificate"))?,
        ),
        (
            TYPES,
            opc::override_xml("_xmlsignatures/a.xml", "text/xml")?,
        ),
        (
            ROOT,
            format!(r#"<Relationship Id="r" Type="{REL}/signature" Target="a.xml"/>"#),
        ),
        (
            ROOT,
            r#"<Relationship Id="r" Type="urn:x:other" Target="_xmlsignatures/absent"/>"#.into(),
        ),
    ] {
        let mut parts = base.clone();
        append(&mut parts, name, &node)?;
        let parts = Parts::read(&parts.encode()?)?;
        assert!(present(&parts)?);
        assert!(!parts.loaded("word/document.xml"));
        reject(parts)?;
    }
    let mut parts = base;
    parts.add("_XMLSIGNAT%55RES/item", String::new())?;
    reject(parts)?;
    let mut odf = odf::blank(Doc, OdfVersion::V1_3)?;
    declare(&mut odf, ODF_SIGNATURE, "text/xml")?;
    reject(odf)?;
    let signed = signed_odf(odf::blank(Doc, OdfVersion::V1_3)?)?;
    let parts = Parts::read(&signed.encode()?)?;
    assert!(present(&parts)?);
    assert!(!parts.loaded(CONTENT) && !parts.loaded(ODF_SIGNATURE));
    Ok(())
}

#[test]
fn reject_unowned_signature_edges_payloads_and_active_packages() -> Result<()> {
    let base = signed_opc(opc::unstyled(Transitional)?, "aux")?;
    for (path, before, after) in [
        (ROOT, r#"Id="o""#, r#"Id="o" TargetMode="External""#),
        ("aux/_rels/origin.sigs.rels", "./s2.xml", "./s1.xml"),
        ("aux/_rels/s1.xml.rels", "/certificate\"", "/signature\""),
        ("aux/s1.xml", DS, "urn:unrelated"),
        ("aux/s2.xml", "AA==", ""),
        (TYPES, "digital-signature-certificate", "other"),
        (TYPES, opc::CONTENT_TYPES[0].1, opc::CONTENT_TYPES[0].3),
    ] {
        let mut parts = base.clone();
        let changed = parts.text(path)?.replace(before, after);
        assert_ne!(parts.text(path)?, changed);
        parts.set(path, changed)?;
        reject(parts)?;
    }
    let mut parts = base.clone();
    parts.set("aux/origin.sigs", "data".into())?;
    reject(parts)?;
    let mut parts = base.clone();
    links(
        &mut parts,
        "word/document.xml",
        r#"<Relationship Id="x" Type="urn:other" Target="../aux/s1.xml#view"/>"#,
    )?;
    reject(parts)?;
    let mut parts = base.clone();
    parts.add("orphan.xml", signature())?;
    append(
        &mut parts,
        TYPES,
        &opc::override_xml("orphan.xml", &format!("{MEDIA}-xmlsignature+xml"))?,
    )?;
    reject(parts)?;
    let mut parts = base;
    append(
        &mut parts,
        TYPES,
        &format!(r#"<Default Extension="unused" ContentType="{MEDIA}-certificate"/>"#),
    )?;
    reject(parts)
}

#[test]
fn reject_odf_conflicts_unrelated_metadata_and_script_changes() -> Result<()> {
    let base = signed_odf(odf::blank(Doc, OdfVersion::V1_4)?)?;
    for path in [
        "META-INF/other-signatures.xml",
        "Object 1/META-INF/documentsignatures.xml",
        "Basic/Library/module.xml",
    ] {
        let mut parts = base.clone();
        parts.add(path, "<other/>".into())?;
        reject(parts)?;
    }
    for media in ["application/octet-stream", "image/png"] {
        let mut parts = base.clone();
        declare(&mut parts, ODF_SIGNATURE, media)?;
        reject(parts)?;
    }
    let mut parts = base.clone();
    declare(&mut parts, ODF_SIGNATURE, "text/xml")?;
    declare(&mut parts, ODF_SIGNATURE, "text/xml")?;
    reject(parts)?;
    let mut parts = base.clone();
    append(
        &mut parts,
        INDEX,
        &format!(
            r#"<manifest:file-entry manifest:full-path="{ODF_SIGNATURE}" manifest:media-type="text/xml">1</manifest:file-entry>"#
        ),
    )?;
    reject(parts)?;
    let mut parts = base.clone();
    declare(&mut parts, "META-INF/absentsignatures.xml", "text/xml")?;
    reject(parts)?;
    let mut parts = base.clone();
    parts.set(
        CONTENT,
        parts.text(CONTENT)?.replace(
            "<office:body>",
            "<office:scripts><office:script/></office:scripts><office:body>",
        ),
    )?;
    reject(parts)?;
    for body in [
        format!(r#"<document-signatures xmlns="{DSIG}"/>"#),
        format!(r#"<document-signatures xmlns="{DSIG}"><x/></document-signatures>"#),
        signature(),
    ] {
        let mut parts = base.clone();
        parts.set(ODF_SIGNATURE, body)?;
        reject(parts)?;
    }
    Ok(())
}
