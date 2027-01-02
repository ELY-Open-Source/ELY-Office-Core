use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::DocumentApp;
use crate::opc::{blank, override_xml};

const MAIN: &str = "word/document.xml";
const ROOT: &str = "_rels/.rels";
const PROJECT: &str = "application/vnd.ms-office.vbaProject";
const VBA: &str = "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature";

/// A file without links between its parts where the format allows that.
fn plain(app: DocumentApp) -> Result<Parts> {
    match app {
        DocumentApp::Doc => crate::opc::unstyled(Transitional),
        _ => blank(app, Transitional),
    }
}

fn with_macros(app: DocumentApp) -> Result<Parts> {
    let mut parts = plain(app)?;
    let (_, native, _, enabled) = CONTENT_TYPES[app as usize];
    parts.set(TYPES, parts.text(TYPES)?.replace(native, enabled))?;
    Ok(parts)
}

fn append(parts: &mut Parts, file: &str, child: &str) -> Result<()> {
    let text = parts.text(file)?;
    let doc = parse(text)?;
    let mut edits = Edits::default();
    edits.append(doc.root_element(), child.into())?;
    parts.set(file, edits.apply(text)?)
}

fn part(parts: &mut Parts, file: &str, content: &str, data: &str) -> Result<()> {
    parts.add(file, data.into())?;
    append(parts, TYPES, &override_xml(file, content)?)
}

fn links(parts: &mut Parts, from: &str, children: &str) -> Result<()> {
    let path = relationship::path(from);
    if parts.contains(&path) {
        return append(parts, &path, children);
    }
    let ns = relationship::NS;
    parts.add(
        &path,
        format!(r#"<Relationships xmlns="{ns}">{children}</Relationships>"#),
    )
}

fn edge(id: &str, rel: &str, target: &str) -> String {
    format!(r#"<Relationship Id="{id}" Type="{rel}" Target="{target}"/>"#)
}

fn same(left: &Parts, right: &Parts) -> Result<()> {
    assert!(left.names().eq(right.names()));
    assert_eq!(left.comment(), right.comment());
    for name in left.names() {
        assert_eq!(left.bytes(name)?, right.bytes(name)?, "{name}");
    }
    Ok(())
}

fn rejected(mut parts: Parts) {
    let original = parts.clone();
    assert_eq!(clean(&mut parts), Err(Error::Unrepresentable));
    assert!(original.names().eq(parts.names()));
    assert!(
        original
            .names()
            .all(|name| original.unchanged(&parts, name))
    );
}

#[test]
fn convert_only_the_main_type_and_reopen_each_app() -> Result<()> {
    for (app, _, _, _) in CONTENT_TYPES {
        let mut parts = with_macros(app)?;
        assert_eq!(Opc::open(&parts)?.input, Input::MacroEnabled(app));
        clean(&mut parts)?;
        same(&plain(app)?, &parts)?;
        let mut reopened = Parts::read(&parts.encode()?)?;
        assert_eq!(
            Opc::open(&reopened)?.input,
            Input::Document(app.default_format())
        );
        clean(&mut reopened)?;
        same(&parts, &reopened)?;
        let mut strict = blank(app, Strict)?;
        let original = strict.clone();
        clean(&mut strict)?;
        assert!(
            original
                .names()
                .all(|name| original.unchanged(&strict, name))
        );
    }
    Ok(())
}

#[test]
fn project_default_and_signatures_do_not_consume_overrides_or_embedded_packages() -> Result<()> {
    let mut parts = with_macros(DocumentApp::Doc)?;
    let nested = "word/embeddings/book.xlsm";
    let printer = "word/settings.bin";
    part(
        &mut parts,
        nested,
        "application/vnd.ms-excel.sheet.macroEnabled.12",
        "opaque",
    )?;
    part(&mut parts, printer, "application/octet-stream", "device")?;
    parts.set_comment(b"metadata".to_vec())?;
    let ns = relationship::NS;
    let rel = Transitional.rel();
    let keep = format!(
        r#"<q:Relationship Target='./embeddings/book.xlsm' Id='book' Type='{rel}/package'/>
        <q:Relationship Target='settings.bin' Id='print' Type='{rel}/printerSettings'/>
        <q:Relationship TargetMode='External' Id='ext' Target='https://example.invalid/vbaProject.bin?a=1&amp;b=2' Type='{rel}/hyperlink'/>
        <q:Relationship Type='{rel}/hyperlink' Id='self' Target='#one'/>"#
    );
    let file = relationship::path(MAIN);
    parts.add(
        &file,
        format!(r#"<q:Relationships xmlns:q="{ns}">{keep}</q:Relationships>"#),
    )?;
    let mut expected = parts.clone();
    let native = main_type(DocumentApp::Doc);
    let enabled = CONTENT_TYPES[DocumentApp::Doc as usize].3;
    expected.set(TYPES, expected.text(TYPES)?.replace(enabled, native))?;
    append(
        &mut parts,
        TYPES,
        &format!(r#"<Default Extension="BIN" ContentType="{PROJECT}"/>"#),
    )?;
    let project = "parts/one.bin";
    parts.add(project, "inert".into())?;
    append(
        &mut parts,
        &file,
        &format!(r#"<q:Relationship Id="project" Target="../parts/one.bin" Type="{VBA}"/>"#),
    )?;
    part(
        &mut parts,
        "data.xml",
        "application/vnd.ms-word.vbaData+xml",
        "<data/>",
    )?;
    let data = format!("{OFFICE}2006/relationships/wordVbaData");
    links(&mut parts, project, &edge("data", &data, "../data.xml"))?;
    let path = relationship::path(project);
    append(&mut parts, TYPES, &override_xml(&path, RELS)?)?;
    for (id, year, variant) in [
        ("a", "2006", ""),
        ("b", "2014", "Agile"),
        ("c", "2020/07", "V3"),
    ] {
        let name = format!("parts/{id}.bin");
        let kind = format!("{PROJECT}Signature{variant}");
        let relation = format!("{OFFICE}{year}/relationships/vbaProjectSignature{variant}");
        part(&mut parts, &name, &kind, "inert")?;
        links(
            &mut parts,
            project,
            &edge(id, &relation, &format!("/{name}")),
        )?;
    }
    clean(&mut parts)?;
    same(&expected, &parts)?;
    clean(&mut parts)?;
    same(&expected, &parts)
}

#[test]
fn remove_package_origin_signatures_certificates_and_owned_relationship_parts() -> Result<()> {
    let mut parts = with_macros(DocumentApp::Show)?;
    let origin = "_xmlsignatures/origin.sigs";
    let sig = "_xmlsignatures/sig.xml";
    let cert = "_xmlsignatures/cert.cer";
    let prefix = "application/vnd.openxmlformats-package.digital-signature";
    parts.add(origin, String::new())?;
    append(
        &mut parts,
        TYPES,
        &format!(r#"<Default Extension="sigs" ContentType="{prefix}-origin"/>"#),
    )?;
    part(
        &mut parts,
        sig,
        &format!("{prefix}-xmlsignature+xml"),
        "<empty/>",
    )?;
    part(&mut parts, cert, &format!("{prefix}-certificate"), "inert")?;
    links(
        &mut parts,
        "",
        &edge("origin", &format!("{PKG}/origin"), origin),
    )?;
    links(
        &mut parts,
        origin,
        &edge("sig", &format!("{PKG}/signature"), "sig.xml"),
    )?;
    links(
        &mut parts,
        sig,
        &edge("cert", &format!("{PKG}/certificate"), "cert.cer"),
    )?;
    assert!(Opc::open(&parts)?.signed);
    clean(&mut parts)?;
    same(&blank(DocumentApp::Show, Transitional)?, &parts)?;
    assert!(!Opc::open(&parts)?.signed);
    Ok(())
}

#[test]
fn remove_only_ribbon_owned_images_across_both_versions() -> Result<()> {
    for (year, version) in [
        ("2006", "2006/01"),
        ("2007", "2009/07"),
        ("2007", "2007/10"),
    ] {
        let mut parts = blank(DocumentApp::Doc, Transitional)?;
        let rel = format!("{}/image", Transitional.rel());
        part(&mut parts, "media/common.png", "image/png", "shared")?;
        part(
            &mut parts,
            "item.xml",
            "application/xml",
            r#"<customUI xmlns="urn:foreign"/>"#,
        )?;
        links(
            &mut parts,
            MAIN,
            &edge("image", &rel, "../media/common.png"),
        )?;
        let expected = parts.clone();
        let ui = "ui/ribbon.xml";
        let kind = format!("{OFFICE}{year}/relationships/ui/extensibility");
        let xml =
            format!(r#"<u:customUI xmlns:u="{OFFICE}{version}/customui"><u:ribbon/></u:customUI>"#);
        part(&mut parts, ui, "application/xml", &xml)?;
        links(&mut parts, "", &edge("ui", &kind, ui))?;
        part(&mut parts, "ui/icon.png", "image/png", "exclusive")?;
        links(&mut parts, ui, &edge("one", &rel, "icon.png"))?;
        links(&mut parts, ui, &edge("two", &rel, "/media/common.png"))?;
        clean(&mut parts)?;
        same(&expected, &parts)?;
    }
    Ok(())
}

#[test]
fn default_main_type_and_detached_declarations_are_checked_by_effective_type() -> Result<()> {
    let mut parts = with_macros(DocumentApp::Doc)?;
    let (_, native, _, enabled) = CONTENT_TYPES[DocumentApp::Doc as usize];
    let xml = parts.text(TYPES)?.replace(
        &override_xml(MAIN, enabled)?,
        &format!(r#"<Default Extension="XML" ContentType="{enabled}"/>"#),
    );
    parts.set(TYPES, xml.clone())?;
    let mut ambiguous = parts.clone();
    ambiguous.add("second.xml", "<x/>".into())?;
    rejected(ambiguous);
    part(
        &mut parts,
        "hidden.dat",
        "APPLICATION/VND.MS-OFFICE.VBAPROJECT",
        "inert",
    )?;
    part(
        &mut parts,
        "details.xml",
        "application/xml",
        r#"<w:vbaSuppData xmlns:w="http://schemas.microsoft.com/office/word/2006/wordml"/>"#,
    )?;
    append(&mut parts, TYPES, &override_xml("absent.bin", PROJECT)?)?;
    clean(&mut parts)?;
    assert_eq!(parts.text(TYPES)?, xml.replace(enabled, native));
    assert_eq!(parts.names().count(), 3);
    Ok(())
}

fn project() -> Result<Parts> {
    let mut parts = with_macros(DocumentApp::Doc)?;
    part(&mut parts, "word/part.bin", PROJECT, "inert")?;
    links(&mut parts, MAIN, &edge("p", VBA, "part.bin"))?;
    Ok(parts)
}

#[test]
fn refuse_cross_references_including_fragments_and_inactive_markup() -> Result<()> {
    for target in ["part.bin", "./part.bin#node", "/word/part.bin#node"] {
        let mut parts = project()?;
        links(&mut parts, MAIN, &edge("extra", "urn:other", target))?;
        rejected(parts);
    }
    for ns in [Transitional.rel(), Strict.rel()] {
        let mut parts = project()?;
        let extra = format!(
            r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"
           xmlns:q="urn:inactive" xmlns:z="{ns}"><mc:Choice Requires="q"><q:item z:id="p"/></mc:Choice>
           <mc:Fallback><w:p/></mc:Fallback></mc:AlternateContent>"#
        );
        let xml = parts.text(MAIN)?.replace("<w:p/>", &extra);
        parts.set(MAIN, xml)?;
        rejected(parts);
    }
    let mut parts = project()?;
    let extra = r#"<item xmlns:o="urn:schemas-microsoft-com:office:office" o:relid="p"/>"#;
    append(&mut parts, MAIN, extra)?;
    rejected(parts);
    Ok(())
}

#[test]
fn reject_wrong_namespaces_collisions_and_hidden_relationship_metadata() -> Result<()> {
    for node in [
        format!(
            r#"<q:Override xmlns:q="urn:x" PartName="/word/part.bin" ContentType="{PROJECT}"/>"#
        ),
        override_xml("word/PART.bin", PROJECT)?,
        override_xml("word/part.bin", PROJECT)?,
        format!(r#"<Default Extension="RELS" ContentType="{RELS}"/>"#),
        format!(r#"<Default Extension="bin" ContentType="{PROJECT}"><x/></Default>"#),
    ] {
        let mut parts = project()?;
        append(&mut parts, TYPES, &node)?;
        rejected(parts);
    }
    for node in [
        format!(r#"<Relationship xmlns="urn:x" Id="x" Target="word/part.bin" Type="{VBA}"/>"#),
        format!(
            r#"<Relationship Id="x" Target="word/part.bin" Type="{VBA}"><extra/></Relationship>"#
        ),
        format!(r#"<Relationship Id="x" TargetMode="External" Target="urn:inert" Type="{VBA}"/>"#),
        edge("rId1", VBA, "word/part.bin"),
        edge("bad", VBA, MAIN),
    ] {
        let mut parts = project()?;
        append(&mut parts, ROOT, &node)?;
        rejected(parts);
    }
    for alias in ["word/Part.BIN", "word/p%61rt.bin", "word%2Fpart.bin"] {
        let mut parts = project()?;
        part(&mut parts, alias, "application/octet-stream", "other")?;
        rejected(parts);
    }
    Ok(())
}

#[test]
fn unresolved_owners_targets_and_conflicting_types_leave_input_unchanged() -> Result<()> {
    for (source, uri, target) in [
        (MAIN, VBA, "../missing.bin"),
        (MAIN, "urn:other", "../missing.xml#label"),
        (MAIN, "urn:other", "../../outside.xml"),
        (MAIN, "urn:other", "_rels/document.xml.rels"),
        ("word/part.bin", "urn:unknown", "document.xml"),
        ("absent.xml", "urn:other", MAIN),
        (
            MAIN,
            "http://schemas.microsoft.com/office/2006/relationships/wordVbaData",
            "part.bin",
        ),
    ] {
        let mut parts = project()?;
        links(&mut parts, source, &edge("bad", uri, target))?;
        rejected(parts);
    }
    let mut parts = project()?;
    part(&mut parts, "word/icon.png", "image/png", "inert")?;
    links(&mut parts, MAIN, &edge("bad", VBA, "icon.png"))?;
    rejected(parts);
    let mut parts = project()?;
    parts.add("word/raw.bin", "undeclared".into())?;
    rejected(parts);
    Ok(())
}

#[test]
fn refuse_macro_sheets_and_unclassified_conventional_parts() -> Result<()> {
    for kind in ["xlMacrosheet", "xlIntlMacrosheet"] {
        let mut parts = with_macros(DocumentApp::Table)?;
        part(&mut parts, "xl/page.xml", "application/xml", "<x/>")?;
        let uri = format!("{OFFICE}2006/relationships/{kind}");
        links(
            &mut parts,
            "xl/workbook.xml",
            &edge("sheet", &uri, "page.xml"),
        )?;
        rejected(parts);
    }
    for content in [
        "application/vnd.ms-excel.macrosheet+xml",
        "application/vnd.ms-excel.intlmacrosheet+xml",
    ] {
        let mut parts = with_macros(DocumentApp::Table)?;
        part(&mut parts, "xl/page.xml", content, "<x/>")?;
        rejected(parts);
    }
    for path in [
        "_xmlsignatures/unknown",
        "word/vbaProject.bin",
        "word/vbaProj%65ct.bin",
    ] {
        let mut parts = with_macros(DocumentApp::Doc)?;
        part(&mut parts, path, "application/octet-stream", "inert")?;
        rejected(parts);
    }
    Ok(())
}

#[test]
fn external_targets_are_checked_by_scheme_without_rewriting_normal_links() -> Result<()> {
    let rel = Transitional.rel();
    let external = |target: &str| {
        format!(
            r#"<Relationship Id="e" Type="{rel}/hyperlink" TargetMode="External" Target="{target}"/>"#
        )
    };
    for target in [
        "script:",
        "MACRO:",
        "vnd.sun.star.script:",
        "java&#x09;script:",
        "VBScript&#x3a;",
        "%6dacro%3A",
        "ppaction://macro",
        "data:",
    ] {
        let mut parts = project()?;
        links(&mut parts, MAIN, &external(target))?;
        rejected(parts);
    }
    for target in [
        "https://example.invalid/?q=macro:",
        "file:///folder/notes.txt",
        "mailto:name@example.invalid",
        "../outside%20file",
    ] {
        let mut parts = project()?;
        let link = external(target);
        links(&mut parts, MAIN, &link)?;
        clean(&mut parts)?;
        let mut expected = crate::opc::unstyled(Transitional)?;
        links(&mut expected, MAIN, &link)?;
        same(&expected, &parts)?;
    }
    Ok(())
}
