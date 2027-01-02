use super::*;
use eoc::{CleanAction, CleanChange};

pub(super) const MAN: &str = "[Content_Types].xml";
const MAIN_RELS: &str = "entry/_rels/body.xml.rels";
pub(super) const DOCM: &str = "application/vnd.ms-word.document.macroEnabled.main+xml";
pub(super) const XLSM: &str = "application/vnd.ms-excel.sheet.macroEnabled.main+xml";
pub(super) const PPTM: &str = "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml";
pub(super) const BOOK: &str = "application/vnd.ms-excel.sheet.macroEnabled.12";
const PACKAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package";

pub(super) fn project(source: &[u8]) -> Result<Vec<u8>> {
    let types = part(source, MAN)?.replace(
        "</m:Types>",
        r#"
        <m:Override PartName="/aux/project.bin" ContentType="application/vnd.ms-office.vbaProject"/>
        </m:Types>"#,
    );
    let zip = ZipArchive::new(Cursor::new(source))?;
    let rels = if zip.index_for_name(MAIN_RELS).is_some() {
        part(source, MAIN_RELS)?
    } else {
        format!(r#"<k:Relationships xmlns:k="{RELS}"></k:Relationships>"#)
    };
    let rels = rels.replace("</k:Relationships>",r#"
        <k:Relationship Id="macroId" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="../aux/project.bin"/>
        </k:Relationships>"#);
    with_parts(
        source,
        &[
            (MAN, types.as_bytes()),
            (MAIN_RELS, rels.as_bytes()),
            ("aux/project.bin", &[0, 1, 2, 3]),
        ],
    )
}

pub(super) fn embed(source: &[u8], name: &str, kind: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let types = part(source, MAN)?.replace(
        "</m:Types>",
        &format!(r#"<m:Override PartName="/aux/{name}" ContentType="{kind}"/></m:Types>"#),
    );
    let rels = part(source, MAIN_RELS)?.replace("</k:Relationships>",&format!(
        r#"<k:Relationship Id="inner" Type="{PACKAGE}" Target="../aux/{name}"/></k:Relationships>"#));
    with_parts(
        source,
        &[
            (MAN, types.as_bytes()),
            (MAIN_RELS, rels.as_bytes()),
            (&format!("aux/{name}"), bytes),
        ],
    )
}

#[test]
fn confirmation_applies_to_a_new_file_and_never_changes_the_source() -> Result<()> {
    for (app, mime) in [(Doc, DOCM), (Table, XLSM), (Show, PPTM)] {
        let original = project(&openxml(app, Transitional, mime)?)?;
        with_file(&original, |file| {
            let before = file.metadata()?.modified()?;
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let snap = session.document(id)?.snapshot()?;
            let plan = session.plan_macro_free_copy(&snap)?;
            assert_eq!(plan.target(), Input::Document(app.default_format()));
            assert!(plan.changes().contains(&CleanChange {
                containers: vec![],
                part: "aux/project.bin".into(),
                action: CleanAction::Remove,
            }));
            assert!(
                plan.changes()
                    .iter()
                    .any(|c| c.part == MAN && c.action == CleanAction::Rewrite)
            );
            assert_eq!(plan.encode(false), Err(Error::ConfirmationRequired));
            let clean = plan.encode(true)?;
            let zip = ZipArchive::new(Cursor::new(&clean))?;
            assert_eq!(zip.index_for_name(MAIN_RELS).is_some(), app != Doc);
            for name in [MAN, MAIN_RELS]
                .into_iter()
                .filter(|p| zip.index_for_name(p).is_some())
            {
                let xml = part(&clean, name)?;
                assert!(!xml.contains("vbaProject") && !xml.contains("macroEnabled"));
            }
            assert_eq!(
                part(&original, "entry/body.xml")?,
                part(&clean, "entry/body.xml")?
            );
            let (out, reopened) = Package::open(&clean)?;
            assert!(!reopened.is_read_only());
            assert_eq!(out.input(), plan.target());
            assert!(!out.parts().any(|p| p.name == "aux/project.bin"));
            revision(&reopened.snapshot()?, app)?;
            assert!(session.document(id)?.is_read_only());
            assert_eq!(session.document(id)?.snapshot()?.version(), snap.version());
            for target in [SaveTarget::Original, SaveTarget::NewFile] {
                assert_eq!(session.prepare_save(&snap, target), Err(Error::ReadOnly));
            }
            assert_eq!(before, file.metadata()?.modified()?);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn recursive_copy_rewrites_embedded_types_paths_and_relationships() -> Result<()> {
    let inner = project(&openxml(Table, Transitional, XLSM)?)?;
    let outer = project(&openxml(Doc, Transitional, DOCM)?)?;
    let source = embed(&outer, "nested.xlsm", BOOK, &inner)?;
    let (package, doc) = Package::open(&source)?;
    let plan = package.plan_macro_free_copy(&doc.snapshot()?)?;
    let path = "aux/nested.xlsm";
    let new = "aux/nested.xlsx";
    assert!(plan.changes().contains(&CleanChange {
        containers: vec![path.into()],
        part: "aux/project.bin".into(),
        action: CleanAction::Remove
    }));
    assert!(plan.changes().contains(&CleanChange {
        containers: vec![],
        part: path.into(),
        action: CleanAction::Rename(new.into())
    }));
    let bytes = plan.encode(true)?;
    assert_eq!(package.part(path)?, inner);
    let (copy, _) = Package::open(&bytes)?;
    assert!(!copy.parts().any(|p| p.name == path));
    let (book, doc) = Package::open(copy.part(new)?)?;
    assert_eq!(book.input(), Input::Document(Xlsx(Transitional)));
    assert!(!doc.is_read_only());
    assert_eq!(
        book.part("grid/z.xml")?,
        part(&inner, "grid/z.xml")?.as_bytes()
    );
    assert!(!book.parts().any(|p| p.name == "aux/project.bin"));
    let rels = part(&bytes, MAIN_RELS)?;
    assert!(rels.contains(r#"Target="/aux/nested.xlsx""#));
    let types = part(&bytes, MAN)?;
    assert!(types.contains("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"));
    assert!(!types.contains("macroEnabled") && !types.contains("xlsm"));
    Ok(())
}

#[test]
fn nested_opaque_objects_bad_containers_and_collisions_produce_no_plan() -> Result<()> {
    let source = project(&openxml(Doc, Transitional, DOCM)?)?;
    let nested = project(&openxml(Table, Transitional, XLSM)?)?;
    let opaque = embed(
        &nested,
        "opaque.dat",
        "application/octet-stream",
        &[0, 1, 2],
    )?;
    let conflict = embed(&source, "nested.xlsm", BOOK, &nested)?;
    for original in [
        embed(&source, "bad.xlsm", BOOK, &opaque)?,
        embed(&source, "bad.xlsm", BOOK, &nested[..nested.len() - 10])?,
        embed(
            &source,
            "bad.bin",
            "application/vnd.openxmlformats-officedocument.oleObject",
            &[0, 1],
        )?,
        embed(&source, "bad.xlsm", BOOK, &source)?,
        with_parts(&conflict, &[("aux/nested.xlsx", &nested)])?,
    ] {
        let (package, doc) = Package::open(&original)?;
        let before = doc.snapshot()?;
        assert!(package.plan_macro_free_copy(&before).is_err());
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert_eq!(package.part("aux/project.bin")?, [0, 1, 2, 3]);
    }
    Ok(())
}

#[test]
fn macro_removal_needs_a_complete_matching_snapshot() -> Result<()> {
    let source = project(&openxml(Table, Transitional, XLSM)?)?;
    let (package, doc) = Package::open_first_bytes(&source, 1)?;
    let (_, other) = Package::open(&source)?;
    assert!(matches!(
        package.plan_macro_free_copy(&other.snapshot()?),
        Err(Error::Model(ModelError::WrongDocument))
    ));
    assert!(matches!(
        package.plan_macro_free_copy(&doc.snapshot()?),
        Err(Error::Incomplete)
    ));
    Ok(())
}

#[test]
fn signed_nested_documents_are_preserved_only_when_unaffected() -> Result<()> {
    const SIGNATURE: &str = "META-INF/documentsignatures.xml";
    const SCRIPT: &str = "Basic/Library/data.xml";
    let (_, child) = blank_and_first(Odt(OdfVersion::V1_4), ORIGINAL)?;
    let signed = with_parts(&child,&[(SIGNATURE,br#"<document-signatures xmlns="urn:oasis:names:tc:opendocument:xmlns:digitalsignature:1.0"/>"#)])?;
    let outer = project(&openxml(Doc, Transitional, DOCM)?)?;
    let active = with_parts(&signed, &[(SCRIPT, b"<data/>")])?;
    for (inner, affected) in [(&signed, false), (&active, true)] {
        let source = embed(
            &outer,
            "nested.odt",
            "application/vnd.oasis.opendocument.text",
            inner,
        )?;
        let (pkg, doc) = Package::open(&source)?;
        let plan = pkg.plan_macro_free_copy(&doc.snapshot()?)?;
        assert_eq!(plan.changes().iter().any(|v| v.part == SIGNATURE), affected);
        let (copy, _) = Package::open(&plan.encode(true)?)?;
        let value = copy.part("aux/nested.odt")?;
        if !affected {
            assert_eq!(value, inner);
        }
        let (nested, doc) = Package::open(value)?;
        assert_eq!(doc.is_read_only(), !affected);
        assert!(!nested.parts().any(|p| p.name == SCRIPT));
        assert_eq!(nested.parts().any(|p| p.name == SIGNATURE), !affected);
        assert_eq!(part(inner, "content.xml")?, part(value, "content.xml")?);
    }
    Ok(())
}

#[test]
fn basic_and_listeners_are_removed_across_odf_versions_without_a_signature_diagnostic() -> Result<()>
{
    use eoc_model::DiagnosticKind;
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        for format in [Odt(version), Ods(version), Odp(version)] {
            let (_, bytes) = blank_and_first(format, ORIGINAL)?;
            let mut xml = part(&bytes, "content.xml")?;
            assert!(xml.contains("<office:body>"));
            xml = xml.replace(
                "<office:body>",
                r#"<office:scripts><office:script/></office:scripts><office:body>"#,
            );
            let source = with_parts(
                &bytes,
                &[
                    ("content.xml", xml.as_bytes()),
                    ("Basic/Library/data.xml", b"<data/>"),
                ],
            )?;
            let (pkg, doc) = Package::open(&source)?;
            assert!(doc.is_read_only());
            let snapshot = doc.snapshot()?;
            assert!(
                snapshot
                    .model()
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::MacroEnabled)
            );
            assert!(
                !snapshot
                    .model()
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::SignedDocument)
            );
            let plan = pkg.plan_macro_free_copy(&snapshot)?;
            assert_eq!(plan.target(), Input::Document(format));
            assert_eq!(plan.encode(false), Err(Error::ConfirmationRequired));
            let clean = plan.encode(true)?;
            assert_eq!(part(&clean, "content.xml")?, part(&bytes, "content.xml")?);
            let (copy, opened) = Package::open(&clean)?;
            assert!(!opened.is_read_only());
            assert!(!copy.parts().any(|p| p.name.starts_with("Basic/")));
            verify(&clean, format, Some(ORIGINAL))?;
        }
    }
    Ok(())
}

#[test]
fn recursive_copy_caps_depth_and_rejects_uninspectable_descendants() -> Result<()> {
    let original = project(&openxml(Doc, Transitional, DOCM)?)?;
    let mut nested = original.clone();
    for _ in 0..17 {
        nested = embed(
            &original,
            "entry.docm",
            "application/vnd.ms-word.document.macroEnabled.12",
            &nested,
        )?;
    }
    let (package, doc) = Package::open(&nested)?;
    assert!(matches!(
        package.plan_macro_free_copy(&doc.snapshot()?),
        Err(Error::Limit)
    ));
    Ok(())
}

#[test]
fn macro_package_defaults_cannot_survive_when_targets_have_independent_overrides() -> Result<()> {
    let inner = project(&openxml(Table, Transitional, XLSM)?)?;
    let outer = project(&openxml(Doc, Transitional, DOCM)?)?;
    let bytes = embed(&outer, "nested.pkg", BOOK, &inner)?;
    let types = part(&bytes, MAN)?.replace(
        &format!(r#"<m:Override PartName="/aux/nested.pkg" ContentType="{BOOK}"/>"#),
        &format!(
            r#"<m:Default Extension="pkg" ContentType="{BOOK}"/>
                    <m:Default Extension="xlsm" ContentType="{BOOK}"/>
                    <m:Override PartName="/aux/second.pkg" ContentType="{BOOK}"/>"#
        ),
    );
    let input = with_parts(
        &bytes,
        &[(MAN, types.as_bytes()), ("aux/second.pkg", &inner)],
    )?;
    let (package, doc) = Package::open(&input)?;
    let cleaned = package
        .plan_macro_free_copy(&doc.snapshot()?)?
        .encode(true)?;
    assert!(
        !part(&cleaned, MAN)?
            .to_ascii_lowercase()
            .contains("macroenabled")
    );
    let (package, _) = Package::open(&cleaned)?;
    for child in ["aux/nested.pkg", "aux/second.pkg"] {
        let (child, document) = Package::open(package.part(child)?)?;
        assert_eq!(child.input(), Input::Document(Xlsx(Transitional)));
        assert!(!document.is_read_only());
        assert!(!child.parts().any(|p| p.name == "aux/project.bin"));
    }
    Ok(())
}

#[test]
fn a_listener_in_an_odf_master_only_also_disables_regular_saving() -> Result<()> {
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let (_, bytes) = blank_and_first(Odp(version), ORIGINAL)?;
        let styles = part(&bytes, "styles.xml")?.replace(
            r#"style:page-layout-name="pm1"/>"#,
            r#"style:page-layout-name="pm1"><office:event-listeners>
            <script:event-listener xmlns:script="urn:oasis:names:tc:opendocument:xmlns:script:1.0" script:macro-name="1"/>
            </office:event-listeners></style:master-page>"#,
        );
        let source = with_parts(&bytes, &[("styles.xml", styles.as_bytes())])?;
        assert!(eoc_io::probe(&source, None)?.read_only);
        let (package, doc) = Package::open_first_bytes(&source, 1)?;
        assert!(doc.is_read_only());
        let snapshot = doc.snapshot()?;
        assert!(
            snapshot
                .model()
                .diagnostics()
                .any(|d| d.kind == eoc_model::DiagnosticKind::MacroEnabled)
        );
        assert_eq!(package.encode(&snapshot), Err(Error::ReadOnly));
        let output = package.plan_macro_free_copy(&snapshot)?.encode(true)?;
        assert!(!part(&output, "styles.xml")?.contains("macro-name"));
        assert!(!eoc_io::probe(&output, None)?.read_only);
        assert_eq!(part(&output, "content.xml")?, part(&source, "content.xml")?);
    }
    Ok(())
}
