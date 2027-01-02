use crate::Conformance::{self, Strict, Transitional};
use crate::DocumentApp::{self, Doc, Show, Table};
use crate::{Error, Package, Result, opc, probe, word};
use eoc_model::DiagnosticKind;

fn make(app: DocumentApp, class: Conformance, rule: &str) -> Result<Vec<u8>> {
    if app == Doc {
        let settings = format!(
            r#"<w:settings xmlns:w="{}">{rule}</w:settings>"#,
            class.word()
        );
        return opc::build(Doc, class, |b| {
            word::unstyled(b)?;
            b.part(
                "word/settings.xml",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml",
                settings,
            )?;
            b.rel("word/document.xml", "rId2", "settings", "word/settings.xml")
        })?
        .encode();
    }
    let mut parts = opc::blank(app, class)?;
    let main = opc::Opc::open(&parts)?.main.to_owned();
    let anchor = if app == Table {
        "<sheets>"
    } else {
        "</p:presentation>"
    };
    let xml = parts.text(&main)?;
    assert!(xml.contains(anchor));
    parts.set(&main, xml.replace(anchor, &format!("{rule}{anchor}")))?;
    parts.encode()
}

#[test]
fn reservation_requires_separate_authority_before_edit_or_save() -> Result<()> {
    for class in [Strict, Transitional] {
        for (app, xml) in [
            (Doc, "<w:writeProtection/>"),
            (
                Doc,
                r#"<w:writeProtection w:hash="AA==" w:recommended="off"/>"#,
            ),
            (Doc, r#"<w:writeProtection w:recommended="on"/>"#),
            (
                Table,
                r#"<fileSharing reservationPassword="0001" readOnlyRecommended="0"/>"#,
            ),
            (Table, r#"<fileSharing hashValue="AA=="/>"#),
            (Table, r#"<fileSharing readOnlyRecommended="1"/>"#),
            (Show, r#"<p:modifyVerifier hashData="AA=="/>"#),
        ] {
            let source = make(app, class, xml)?;
            assert!(probe(&source, None)?.read_only);
            let (package, doc) = Package::open(&source)?;
            assert!(doc.is_read_only());
            let snapshot = doc.snapshot()?;
            assert!(
                snapshot
                    .model()
                    .diagnostics()
                    .any(|d| d.kind == DiagnosticKind::ReadOnlyDocument)
            );
            assert!(doc.edit(snapshot.version(), |_| panic!()).is_err());
            assert_eq!(package.encode(&snapshot), Err(Error::ReadOnly));
            assert_eq!(
                package.plan_unsigned_copy(&snapshot).err(),
                Some(Error::Unsupported)
            );
            let (partial, doc) = Package::open_first_bytes(&source, 1)?;
            assert!(doc.is_read_only());
            assert_eq!(partial.check_output(&doc.snapshot()?), Err(Error::ReadOnly));
        }
    }
    Ok(())
}

#[test]
fn disabled_recommendation_keeps_editable_document_and_settings() -> Result<()> {
    for class in [Strict, Transitional] {
        for (app, xml) in [
            (Doc, r#"<w:writeProtection w:recommended="false"/>"#),
            (
                Table,
                r#"<fileSharing readOnlyRecommended="0" userName="A"/>"#,
            ),
            (Table, "<fileSharing/>"),
        ] {
            let source = make(app, class, xml)?;
            assert!(!probe(&source, None)?.read_only);
            let (package, doc) = Package::open(&source)?;
            assert!(!doc.is_read_only());
            let output = package.encode(&doc.snapshot()?)?;
            let (saved, doc) = Package::open(&output)?;
            assert!(!doc.is_read_only());
            let part = if app == Doc {
                "word/settings.xml"
            } else {
                "xl/workbook.xml"
            };
            assert_eq!(package.part(part)?, saved.part(part)?);
        }
    }
    Ok(())
}

#[test]
fn ambiguous_or_invalid_reservation_is_rejected() -> Result<()> {
    for (app, xml, error) in [
        (
            Table,
            r#"<fileSharing readOnlyRecommended="?"/>"#,
            Error::InvalidXml,
        ),
        (
            Doc,
            r#"<w:writeProtection w:recommended="?"/>"#,
            Error::InvalidXml,
        ),
        (
            Show,
            "<p:modifyVerifier/><p:modifyVerifier/>",
            Error::InvalidPackage,
        ),
    ] {
        assert_eq!(Package::open(&make(app, Strict, xml)?).err(), Some(error));
    }
    Ok(())
}
