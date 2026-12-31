use super::*;
use crate::{Conformance, DocumentApp, FileFormat, Input, OdfVersion};

const RELS: &str = "word/_rels/document.xml.rels";

fn broken_link(parts: &Parts) -> Result<Parts> {
    let mut out = parts.clone();
    let xml = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdLost" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="lost.png"/></Relationships>"#;
    if out.contains(RELS) {
        out.set(RELS, xml.into())?;
    } else {
        out.add(RELS, xml.into())?;
    }
    Ok(out)
}

#[test]
fn own_output_passes_and_damaged_containers_fail() -> Result<()> {
    for app in [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show] {
        for format in [app.default_format(), app.odf(OdfVersion::V1_4)] {
            let (package, document) = Package::create(format)?;
            let bytes = package.encode(&document.snapshot()?)?;
            assert_eq!(
                package.check_written(&bytes)?.input,
                Input::Document(format)
            );
            assert!(package.check_written(&bytes[..bytes.len() - 9]).is_err());
            let mut damaged = bytes.clone();
            let middle = damaged.len() / 3;
            for byte in &mut damaged[middle..middle + 40] {
                *byte ^= 0x5a;
            }
            assert!(package.check_written(&damaged).is_err());
        }
    }
    Ok(())
}

#[test]
fn a_new_dangling_relationship_fails_but_one_from_the_source_is_kept() -> Result<()> {
    let format = FileFormat::Docx(Conformance::Transitional);
    let (package, _) = Package::create(format)?;
    let broken = broken_link(&package.parts)?;
    let bytes = broken.encode()?;
    assert_eq!(package.check_written(&bytes), Err(Error::InvalidPackage));
    let same = Package {
        parts: broken,
        ..package
    };
    assert_eq!(same.check_written(&bytes)?.input, Input::Document(format));
    Ok(())
}

#[test]
fn an_unlisted_part_in_open_document_output_fails() -> Result<()> {
    let (package, _) = Package::create(FileFormat::Odt(OdfVersion::V1_4))?;
    let mut parts = package.parts.clone();
    parts.add("extra.xml", "<a/>".into())?;
    assert_eq!(
        package.check_written(&parts.encode()?),
        Err(Error::InvalidPackage)
    );
    Ok(())
}
