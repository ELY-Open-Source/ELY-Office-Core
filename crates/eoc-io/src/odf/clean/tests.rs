use super::*;
use crate::odf::{blank, manifest_entry, read_text};
use crate::{DocumentApp, FileFormat, Input, OdfVersion, Package};

fn declare(parts: &mut Parts, path: &str, media: &str) -> Result<()> {
    let entry = format!(
        r#"<manifest:file-entry manifest:full-path="{path}" manifest:media-type="{media}"/>"#
    );
    parts.set(
        INDEX,
        parts.text(INDEX)?.replace(
            "</manifest:manifest>",
            &format!("{entry}</manifest:manifest>"),
        ),
    )
}

fn assert_stable(parts: &Parts) -> Result<()> {
    let mut copy = Parts::read(&parts.encode()?)?;
    let before = copy.clone();
    clean(&mut copy)?;
    assert!(copy.names().eq(before.names()));
    assert!(copy.names().all(|name| copy.unchanged(&before, name)));
    let (reopened, document) = Package::open(&copy.encode()?)?;
    assert_eq!(reopened.input(), inspect(parts)?.0);
    assert!(!document.is_read_only());
    Ok(())
}

fn paragraph(body: &str) -> Result<Parts> {
    let mut parts = blank(DocumentApp::Doc, OdfVersion::V1_4)?;
    parts.set(CONTENT, parts.text(CONTENT)?.replace(
        "<text:p/>",
        &format!(r#"<text:p xmlns:x="{XLINK}" xmlns:s="{SCRIPT}" xmlns:p="{PRESENTATION}">{body}</text:p>"#),
    ))?;
    Ok(parts)
}

#[test]
fn remove_projects_and_signatures_without_rewriting_ordinary_parts() -> Result<()> {
    for app in [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show] {
        for version in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let mut parts = blank(app, version)?;
            let meta =
                format!(r#"<o:document-meta xmlns:o="{OFFICE}"><o:meta/></o:document-meta>"#);
            parts.add("meta.xml", meta)?;
            declare(&mut parts, "meta.xml", "text/xml")?;
            let expected = parts.clone();
            for path in [
                "Basic/",
                "Basic/Standard/",
                "Basic/Standard/Module1.xml",
                "Scripts/unused",
                "META-INF/macrosignatures.xml",
                "META-INF/1signatures-2.xml",
            ] {
                parts.add(path, String::new())?;
                declare(&mut parts, path, "")?;
            }
            parts.add("META-INF/documentsignatures.xml", String::new())?;
            parts.add("Scripts/extra", String::new())?;
            let before = parts.clone();
            assert!(inspect(&parts)?.1);
            clean(&mut parts)?;
            assert_eq!(inspect(&parts)?, (Input::Document(app.odf(version)), false));
            assert!(parts.names().eq(expected.names()));
            for name in parts.names() {
                assert_eq!(parts.bytes(name)?, expected.bytes(name)?);
                assert!(name == INDEX || parts.unchanged(&before, name));
            }
            assert_stable(&parts)?;
        }
    }
    Ok(())
}

#[test]
fn preserve_captions_styles_safe_navigation_and_local_extension_evidence() -> Result<()> {
    let marker = r#"<p:event-listener s:event-name="click" p:action="next-page"/>"#;
    let ordinary = r#"<text:a x:href="https://example.invalid/Scripts/">D</text:a>"#;
    let mut parts = paragraph(&format!(
        r#"A<text:script s:language="none"/>
        <text:execute-macro text:name="absent"><office:event-listeners>
        <s:event-listener s:macro-name="absent"/></office:event-listeners>B&amp;</text:execute-macro>
        <text:a x:href="vnd.sun.star.scr&#x69;pt:" text:style-name="link"><text:span>C</text:span></text:a>
        {ordinary}<text:a x:href="./%42asic/Standard/Module1.xml">E</text:a>
        <draw:frame><office:event-listeners><s:event-listener/>{marker}
        <p:event-listener p:action="execute"/></office:event-listeners></draw:frame>"#
    ))?;
    parts.set(CONTENT, parts.text(CONTENT)?.replace(
        "<office:body>",
        &format!(r#"<office:scripts xmlns:local="{LOEXT}"><office:script><local:stub/></office:script></office:scripts><office:body>"#),
    ))?;
    clean(&mut parts)?;
    assert_eq!(
        inspect(&parts)?.0,
        Input::Document(FileFormat::Odt(OdfVersion::V1_4Extended))
    );
    let xml = parts.text(CONTENT)?;
    for gone in [
        "absent",
        "office:script",
        "s:event-listener",
        "vnd.sun.star",
        "execute",
        "%42asic",
        "local:stub",
    ] {
        assert!(!xml.contains(gone));
    }
    for kept in [ordinary, marker, r#"text:style-name="link""#, "B&amp;"] {
        assert!(xml.contains(kept));
    }
    let doc = parse(xml)?;
    let p = doc
        .descendants()
        .find(|n| n.has_tag_name((TEXT, "p")))
        .unwrap();
    assert_eq!(read_text(p, 64)?, "A B& C DE");
    assert_stable(&parts)
}

#[test]
fn clean_nested_folder_indexes_and_resolve_relative_iri() -> Result<()> {
    let mut parts = paragraph(r#"<draw:frame><draw:object x:href="./Object%201"/></draw:frame>"#)?;
    let mut object = blank(DocumentApp::Table, OdfVersion::V1_3)?;
    object.set(CONTENT, object.text(CONTENT)?.replace(
        "<office:spreadsheet>",
        r#"<office:spreadsheet><table:content-validations><table:content-validation>
        <table:error-macro table:execute="true"/></table:content-validation></table:content-validations>"#,
    ))?;
    let media = object.text(MIME)?.to_owned();
    declare(&mut parts, "Object 1/", &media)?;
    let active = "Basic/Standard/Module1.xml";
    declare(&mut object, active, "text/xml")?;
    for (path, kind, content) in [
        (CONTENT, "text/xml", object.text(CONTENT)?),
        (INDEX, "text/xml", object.text(INDEX)?),
        (active, "text/xml", "<stub/>"),
        ("META-INF/macrosignatures.xml", "text/xml", "<stub/>"),
    ] {
        let full = format!("Object 1/{path}");
        declare(&mut parts, &full, kind)?;
        parts.add(&full, content.to_owned())?;
    }
    let original = parts.clone();
    let mut conflict = original.clone();
    let index = "Object 1/META-INF/manifest.xml";
    conflict.set(
        index,
        conflict.text(index)?.replace("text/xml", "application/xml"),
    )?;
    assert_eq!(clean(&mut conflict), Err(Error::Unrepresentable));
    clean(&mut parts)?;
    assert!(parts.unchanged(&original, CONTENT));
    assert!(!parts.names().any(discarded));
    assert!(!parts.text("Object 1/content.xml")?.contains("error-macro"));
    for name in [INDEX, "Object 1/META-INF/manifest.xml"] {
        let index = parts.text(name)?;
        assert!(!index.contains("Basic") && !index.contains("signatures"));
        manifest_entry(parse(index)?.root_element(), "/")?;
    }
    assert_stable(&parts)
}

#[test]
fn no_signature_survives_a_signature_only_copy() -> Result<()> {
    let mut parts = blank(DocumentApp::Doc, OdfVersion::V1_2)?;
    let before = parts.clone();
    parts.add(
        "META-INF/documentsignatures.xml",
        format!(r#"<document-signatures xmlns="{DSIG}"/>"#),
    )?;
    clean(&mut parts)?;
    assert!(parts.names().eq(before.names()));
    assert!(parts.names().all(|name| parts.unchanged(&before, name)));
    assert_stable(&parts)
}

#[test]
fn never_commit_partial_removals_if_a_dependency_cannot_be_proved() -> Result<()> {
    for body in [
        r#"<draw:object x:href="missing"/>"#,
        r#"<draw:object x:href="https://example.invalid/"/>"#,
        r#"<draw:object x:href="Basic/"/>"#,
        r#"<draw:object><office:binary-data/></draw:object>"#,
        r#"<draw:object-ole/>"#,
        r#"<draw:plugin/>"#,
        r#"<draw:applet/>"#,
        r#"<draw:image x:href="Scripts/preview"/>"#,
        r#"<text:script x:href="styles.xml"/>"#,
        r#"<text:script><text:span>caption</text:span></text:script>"#,
        r#"<s:event-listener><text:p>caption</text:p></s:event-listener>"#,
        r#"<table:error-macro><text:p>caption</text:p></table:error-macro>"#,
        r#"<draw:object><office:document/>caption</draw:object>"#,
        r#"<stub:execute-macro xmlns:stub="urn:stub"/>"#,
        r#"<old:module xmlns:old="http://openoffice.org/2000/script"/>"#,
        r#"<text:script xml:id="ref"/>"#,
        r#"<office:event-listeners><p:event-listener p:action="unknown"/></office:event-listeners>"#,
        r#"<s:unknown/>"#,
        r#"<text:span s:macro-name="absent"/>"#,
        r#"<text:a xml:base="./" x:href="relative"/>"#,
    ] {
        let mut parts = paragraph(body)?;
        parts.add("Basic/empty", String::new())?;
        declare(&mut parts, "Basic/empty", "")?;
        let original = parts.clone();
        assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
        assert!(parts.names().eq(original.names()));
        assert!(parts.names().all(|name| parts.unchanged(&original, name)));
    }
    Ok(())
}

#[test]
fn scan_xml_by_media_as_well_as_suffix_and_keep_rdf_properties() -> Result<()> {
    let mut parts = blank(DocumentApp::Show, OdfVersion::V1_3)?;
    let rdf = format!(r#"<r:RDF xmlns:r="{RDF}"><r:Description r:about="content.xml"/></r:RDF>"#);
    parts.add("manifest.rdf", rdf.clone())?;
    declare(&mut parts, "manifest.rdf", "application/rdf+xml")?;
    parts.add("extra", format!(r#"<z xmlns:t="{TEXT}"><t:script/></z>"#))?;
    declare(&mut parts, "extra", "application/xml")?;
    parts.set(
        STYLES,
        parts.text(STYLES)?.replace(
            "<office:master-styles>",
            &format!(r#"<office:master-styles><s:event-listener xmlns:s="{SCRIPT}"/>"#),
        ),
    )?;
    clean(&mut parts)?;
    assert_eq!(parts.text("manifest.rdf")?, rdf);
    assert!(!parts.text("extra")?.contains("t:script"));
    assert!(!parts.text(STYLES)?.contains("event-listener"));
    assert_stable(&parts)?;
    parts.set(
        "manifest.rdf",
        rdf.replace("content.xml", "./Scripts/unknown"),
    )?;
    assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn reject_duplicate_paths_undeclared_parts_and_invalid_xml() -> Result<()> {
    let base = blank(DocumentApp::Doc, OdfVersion::V1_4)?;
    let mut parts = base.clone();
    declare(&mut parts, "Scripts/", "")?;
    declare(&mut parts, "Scripts/", "")?;
    assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
    for path in ["./Basic/1", "Basic/../meta.xml", "%42asic/1", "/Scripts/1"] {
        let mut parts = base.clone();
        declare(&mut parts, path, "text/xml")?;
        assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
    }
    let mut parts = base.clone();
    parts.add("extra.xml", "<".into())?;
    assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
    declare(&mut parts, "extra.xml", "text/xml")?;
    assert_eq!(clean(&mut parts), Err(Error::InvalidXml));
    Ok(())
}

#[test]
fn detect_unbound_triggers_individually_but_ignore_ordinary_text_and_actions() -> Result<()> {
    for marker in [
        r#"<text:execute-macro text:name="absent">caption</text:execute-macro>"#,
        r#"<text:a x:href="vnd.sun.star.scr%69pt:">caption</text:a>"#,
        r#"<draw:a x:href="MACRO:"><draw:frame/></draw:a>"#,
        r#"<p:event-listener p:action="verb"/>"#,
        r#"<table:error-macro/>"#,
        r#"<s:event-listener/>"#,
    ] {
        let mut parts = paragraph(marker)?;
        assert!(parse(parts.text(CONTENT)?)?.descendants().any(has_trigger));
        clean(&mut parts)?;
        assert!(!parse(parts.text(CONTENT)?)?.descendants().any(has_trigger));
        assert_stable(&parts)?;
    }
    let mut plain = paragraph(
        r#"<text:span>vnd.sun.star.script: Basic/Scripts</text:span><p:event-listener p:action="next-page"/>"#,
    )?;
    let before = plain.clone();
    assert!(!parse(plain.text(CONTENT)?)?.descendants().any(has_trigger));
    clean(&mut plain)?;
    assert!(plain.unchanged(&before, CONTENT));
    Ok(())
}

#[test]
fn refuse_mismatched_nested_documents_and_scan_inline_content() -> Result<()> {
    let mut parts = paragraph(r#"<draw:object x:href="./Object%202/"/>"#)?;
    let child = blank(DocumentApp::Doc, OdfVersion::V1_2)?;
    parts.add("Object 2/content.xml", child.text(CONTENT)?.to_owned())?;
    declare(&mut parts, "Object 2/", &format!("{ODF}spreadsheet"))?;
    declare(&mut parts, "Object 2/content.xml", "text/xml")?;
    assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
    let mut inline = paragraph(
        r#"<draw:object><office:document office:version="1.4">
        <office:scripts><office:script/></office:scripts>
        <office:body><office:text><text:p>caption</text:p></office:text></office:body>
        </office:document></draw:object>"#,
    )?;
    clean(&mut inline)?;
    let xml = inline.text(CONTENT)?;
    assert!(!xml.contains("office:script") && xml.contains("caption"));
    assert_stable(&inline)
}

#[test]
fn retain_ordinary_embedded_sheet_formulas_and_refuse_unresolved_calls() -> Result<()> {
    for (expression, allowed) in [
        ("sum([.A1];2)", true),
        ("1+2", true),
        ("ABSENT()", false),
        ("IF(1;ABSENT();3)", false),
    ] {
        let mut parts = blank(DocumentApp::Table, OdfVersion::V1_3)?;
        parts.set(
            CONTENT,
            parts.text(CONTENT)?.replace(
                "<table:table-cell/>",
                &format!(
                    r#"<table:table-cell xmlns:f="{FORMULA}" table:formula="f:={expression}"/>"#
                ),
            ),
        )?;
        let before = parts.clone();
        if allowed {
            clean(&mut parts)?;
            assert!(parts.unchanged(&before, CONTENT));
        } else {
            assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
        }
    }
    Ok(())
}
