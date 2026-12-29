use std::io::{Cursor, Read, Write};

use eoc_io::Conformance::{Strict, Transitional};
use eoc_io::FileFormat::{self, Docx, Odp, Ods, Odt, Pptx, Xlsx};
use eoc_io::Input::{self, Document, MacroEnabled, Template};
use eoc_io::OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended};
use eoc_io::{Error, Package, Probe, Result, probe};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const DOC: &str = "word/document.xml";

fn blank(format: FileFormat) -> Result<Vec<u8>> {
    let (package, document) = Package::create(format)?;
    package.encode(&document.snapshot()?)
}

fn replace(bytes: &[u8], from: &str, to: &str) -> Result<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(bytes))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut changed = false;
    for index in 0..source.len() {
        let mut file = source.by_index(index)?;
        let mut body = String::new();
        file.read_to_string(&mut body)?;
        let name = file.name()?;
        changed |= name.contains(from) || body.contains(from);
        out.start_file(name.replace(from, to), stored)?;
        out.write_all(body.replace(from, to).as_bytes())?;
    }
    assert!(changed);
    Ok(out.finish()?.into_inner())
}

fn check(bytes: &[u8], input: Input, ext: &str, part: &str, kind: &str) -> Result<()> {
    assert_eq!(input.extension(), ext);
    let dotted = format!(".{}", ext.to_ascii_uppercase());
    let other = if ext == "docx" { "ods" } else { "docx" };
    for (hint, conflict) in [
        (None, false),
        (Some(ext), false),
        (Some(dotted.as_str()), false),
        (Some(other), true),
    ] {
        assert_eq!(
            probe(bytes, hint)?,
            Probe {
                input,
                main_part: part.into(),
                content_type: kind.into(),
                read_only: matches!(input, MacroEnabled(_)),
                extension_conflict: conflict,
            }
        );
    }
    Ok(())
}

#[test]
fn open_xml_type_and_conformance_override_the_extension() -> Result<()> {
    for class in [Strict, Transitional] {
        for (format, path, family, kind, app, ext, template, macros) in [
            (
                Docx(class),
                DOC,
                "wordprocessingml",
                "document",
                "word",
                "docx",
                "dotx",
                "docm",
            ),
            (
                Xlsx(class),
                "xl/workbook.xml",
                "spreadsheetml",
                "sheet",
                "excel",
                "xlsx",
                "xltx",
                "xlsm",
            ),
            (
                Pptx(class),
                "ppt/presentation.xml",
                "presentationml",
                "presentation",
                "powerpoint",
                "pptx",
                "potx",
                "pptm",
            ),
        ] {
            let bytes = blank(format)?;
            let prefix = format!("application/vnd.openxmlformats-officedocument.{family}");
            let native = format!("{prefix}.{kind}.main+xml");
            check(&bytes, Document(format), ext, path, &native)?;
            let mime = format!("{prefix}.template.main+xml");
            check(
                &replace(&bytes, &native, &mime)?,
                Template(format),
                template,
                path,
                &mime,
            )?;
            let mime = format!("application/vnd.ms-{app}.{kind}.macroEnabled.main+xml");
            let bytes = replace(&bytes, &native, &mime)?;
            if class == Transitional {
                check(&bytes, MacroEnabled(format.app()), macros, path, &mime)?;
            } else {
                assert_eq!(probe(&bytes, Some(macros)), Err(Error::Unsupported));
            }
        }
    }
    Ok(())
}

#[test]
fn odf_mimetype_and_version_distinguish_documents_and_templates() -> Result<()> {
    for version in [V1_2, V1_3, V1_4, V1_4Extended] {
        for (format, kind, ext, template) in [
            (Odt(version), "text", "odt", "ott"),
            (Ods(version), "spreadsheet", "ods", "ots"),
            (Odp(version), "presentation", "odp", "otp"),
        ] {
            let bytes = blank(format)?;
            let mime = format!("application/vnd.oasis.opendocument.{kind}");
            check(&bytes, Document(format), ext, "content.xml", &mime)?;
            let target = format!("{mime}-template");
            check(
                &replace(&bytes, &mime, &target)?,
                Template(format),
                template,
                "content.xml",
                &target,
            )?;
        }
    }
    Ok(())
}

#[test]
fn signature_marker_changes_access_without_changing_the_document_type() -> Result<()> {
    let bytes = blank(Odt(V1_4))?;
    let mut expected = probe(&bytes, Some("odt"))?;
    assert!(!expected.read_only);
    let mut signed = ZipWriter::new_append(Cursor::new(bytes))?;
    signed.start_file(
        "META-INF/documentsignatures.xml",
        SimpleFileOptions::default(),
    )?;
    signed.write_all(
        br#"<document-signatures xmlns="urn:oasis:names:tc:opendocument:xmlns:digitalsignature:1.0"/>"#,
    )?;
    expected.read_only = true;
    assert_eq!(
        probe(&signed.finish()?.into_inner(), Some("odt"))?,
        expected
    );
    Ok(())
}

#[test]
fn follow_the_internal_target_at_its_actual_location() -> Result<()> {
    let bytes = replace(&blank(Docx(Strict))?, DOC, "1/2.xml")?;
    let relative = replace(&bytes, r#"Target="/1/2.xml""#, r#"Target="1/2.xml""#)?;
    check(
        &relative,
        Document(Docx(Strict)),
        "docx",
        "1/2.xml",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
    )
}

#[test]
fn require_one_internal_office_document_and_the_relationships_content_type() -> Result<()> {
    let bytes = blank(Docx(Strict))?;
    let duplicate = r#"<Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="/word/document.xml"/></Relationships>"#;
    for (from, to) in [
        ("</Relationships>", duplicate),
        (" Target=", r#" TargetMode="External" Target="#),
        (r#"Target="/word/document.xml""#, r#"Target="/2.xml""#),
        ("/relationships/officeDocument", "/relationships/customXml"),
        (
            "application/vnd.openxmlformats-package.relationships+xml",
            "text/xml",
        ),
    ] {
        let damaged = replace(&bytes, from, to)?;
        assert_eq!(probe(&damaged, Some("docx")), Err(Error::InvalidPackage));
    }
    Ok(())
}

#[test]
fn reject_inconsistent_namespaces_versions_and_mixed_containers() -> Result<()> {
    for (format, from, to) in [
        (
            Docx(Strict),
            "ooxml/wordprocessingml/main",
            "ooxml/spreadsheetml/main",
        ),
        (
            Xlsx(Transitional),
            r#"conformance="transitional""#,
            r#"conformance="strict""#,
        ),
        (
            Odt(V1_4),
            r#"office:version="1.4""#,
            r#"office:version="1.3""#,
        ),
        (Ods(V1_3), "xmlns:office:1.0", "xmlns:office:2.0"),
        (Odp(V1_2), "opendocument.presentation", "opendocument.text"),
    ] {
        let damaged = replace(&blank(format)?, from, to)?;
        assert_eq!(probe(&damaged, None), Err(Error::InvalidPackage));
    }
    let mut mixed = ZipWriter::new(Cursor::new(Vec::new()));
    for format in [Odt(V1_4), Docx(Strict)] {
        mixed.merge_archive(ZipArchive::new(Cursor::new(blank(format)?))?)?;
    }
    let bytes = mixed.finish()?.into_inner();
    let mut archive = ZipArchive::new(Cursor::new(&bytes))?;
    archive.validate_header_consistency()?;
    assert_eq!(archive.by_name("mimetype")?.data_start(), Some(38));
    assert!(archive.by_name("[Content_Types].xml")?.size() > 0);
    assert_eq!(probe(&bytes, Some("docx")), Err(Error::InvalidPackage));
    Ok(())
}

#[test]
fn probing_does_not_inflate_worksheet_or_slide_data() -> Result<()> {
    for (format, path) in [
        (Xlsx(Strict), "xl/worksheets/sheet1.xml"),
        (Pptx(Transitional), "ppt/slides/slide1.xml"),
    ] {
        let mut bytes = blank(format)?;
        let expected = probe(&bytes, None)?;
        let start = {
            let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
            let part = zip.by_name(path)?;
            part.data_start().unwrap() as usize
        };
        bytes[start] ^= 0xff;
        assert_eq!(probe(&bytes, None)?, expected);
        assert!(Package::open(&bytes).is_err());
    }
    Ok(())
}

#[test]
fn office_document_must_resolve_to_a_file_after_removing_dot_segments() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = blank(Docx(class))?;
        let with_target = |target: &str| {
            replace(
                &source,
                r#"Target="/word/document.xml""#,
                &format!(r#"Target="{target}""#),
            )
        };
        for target in [
            "/word/document.xml/.",
            "/word/document.xml/x/..",
            "word/document.xml/.",
            "word/document.xml/x/..",
            "word/document.xml/",
        ] {
            let bytes = with_target(target)?;
            assert_eq!(probe(&bytes, None), Err(Error::InvalidPackage), "{target}");
            assert!(matches!(Package::open(&bytes), Err(Error::InvalidPackage)));
            assert!(matches!(
                Package::open_first_bytes(&bytes, 1),
                Err(Error::InvalidPackage)
            ));
            assert_eq!(eoc_io::repair_copy(&bytes), Err(Error::InvalidPackage));
        }
        for target in ["/word/./document.xml", "./word/x/../document.xml"] {
            let bytes = with_target(target)?;
            assert_eq!(probe(&bytes, None)?.main_part, DOC);
            let (package, doc) = Package::open_first_bytes(&bytes, 1)?;
            let encoded = package.encode(&doc.snapshot()?)?;
            assert_eq!(Package::open(&encoded)?.0.input(), Document(Docx(class)));
        }
    }
    Ok(())
}
