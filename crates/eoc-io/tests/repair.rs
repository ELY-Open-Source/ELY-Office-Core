use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use eoc_io::Conformance::{Strict, Transitional};
use eoc_io::FileFormat::{self, Docx, Odp, Ods, Odt, Pptx, Xlsx};
use eoc_io::OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended};
use eoc_io::{Error, Input, Package, Repair, RepairedCopy, Result, repair_copy};
use eoc_model::Object;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const ROOT: &str = "_rels/.rels";
const TYPES: &str = "[Content_Types].xml";
const MANIFEST: &str = "META-INF/manifest.xml";
const DOC: &str = "word/document.xml";
const WORD: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const ORIGINAL: &str = "初版往返校验文本";
const COMMENT: &[u8] = &[0, 0xff, 1];

type Files = BTreeMap<String, Vec<u8>>;

fn entries(bytes: &[u8]) -> Result<Files> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut files = Files::new();
    for i in 0..zip.len() {
        let mut part = zip.by_index(i)?;
        let mut data = Vec::new();
        part.read_to_end(&mut data)?;
        assert!(files.insert(part.name()?.into_owned(), data).is_none());
    }
    Ok(files)
}

fn blank(format: FileFormat) -> Result<Files> {
    let (package, document) = Package::create(format)?;
    let healthy = package.encode(&document.snapshot()?)?;
    assert!(repair_copy(&healthy).is_err());
    entries(&healthy)
}

fn damage(files: &Files) -> Result<RepairedCopy> {
    damaged_with_comment(files, COMMENT, &[])
}

fn damaged_with_comment(files: &Files, comment: &[u8], trailing: &[u8]) -> Result<RepairedCopy> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.set_raw_comment(comment.into())?;
    for (path, bytes) in files {
        zip.start_file(
            path.as_str(),
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(bytes)?;
    }
    let mut source = zip.finish()?.into_inner();
    source.extend_from_slice(trailing);
    // Word and PowerPoint open an OpenDocument file without its mimetype, and so does EOC.
    if !files.contains_key(MANIFEST) {
        assert!(Package::open(&source).is_err());
    }
    let original = source.clone();
    let result = repair_copy(&source);
    assert_eq!(source, original);
    result
}

#[test]
fn repairing_a_presentation_preserves_its_comment_or_refuses_the_copy() -> Result<()> {
    let original = b"ElyShow\n{ \"slides\": [{\"slide\":0, \"timer\":{\"id\":7,\"seconds\":30,\"spot\":\"corner\"}}],\"version\":1 }";
    for (format, missing) in [
        (Pptx(Strict), ROOT),
        (Pptx(Transitional), ROOT),
        (Odp(V1_2), "mimetype"),
        (Odp(V1_3), "mimetype"),
        (Odp(V1_4), "mimetype"),
        (Odp(V1_4Extended), "mimetype"),
    ] {
        let mut files = blank(format)?;
        files.remove(missing).unwrap();
        for comment in [original.as_slice(), COMMENT] {
            let copy = damaged_with_comment(&files, comment, &[])?;
            assert_eq!(
                ZipArchive::new(Cursor::new(&copy.bytes))?.comment(),
                comment
            );
            let (package, document) = Package::open(&copy.bytes)?;
            package.check_show_comment()?;
            let snapshot = document.snapshot()?;
            let model = snapshot.model();
            let timer = model.slide_settings(model.slides()[0])?.timer.as_ref();
            assert_eq!(timer.map(|t| t.id), (comment == original).then_some(7));
        }
        assert_eq!(
            damaged_with_comment(&files, b"ElyShow\n{", &[]),
            Err(Error::InvalidShowComment)
        );
        assert_eq!(
            damaged_with_comment(
                &files,
                b"ElyShow\n{\"version\":1,\"slides\":[{\"slide\":1}]}",
                &[]
            ),
            Err(Error::InvalidSlideIndex)
        );
        assert_eq!(
            damaged_with_comment(&files, COMMENT, original),
            Err(Error::InvalidShowComment)
        );
    }
    Ok(())
}

fn replace(files: &mut Files, part: &str, from: &str, to: &str) {
    let value = files.get_mut(part).unwrap();
    let source = str::from_utf8(value).unwrap();
    assert!(source.contains(from));
    *value = source.replace(from, to).into_bytes();
}

#[test]
fn reconstruct_root_for_each_app_and_conformance_without_touching_parts() -> Result<()> {
    for class in [Strict, Transitional] {
        for (format, target) in [
            (Docx(class), DOC),
            (Xlsx(class), "xl/workbook.xml"),
            (Pptx(class), "ppt/presentation.xml"),
        ] {
            let mut files = blank(format)?;
            files.remove(ROOT).unwrap();
            let copy = damage(&files)?;
            assert_eq!(
                copy.repairs,
                [Repair::RestoreOfficeDocumentRelationship {
                    part: ROOT,
                    created_part: true,
                    id: "rId1".into(),
                    target: target.into(),
                    conformance: class,
                }]
            );
            let mut output = entries(&copy.bytes)?;
            output.remove(ROOT).unwrap();
            assert_eq!(output, files);
            assert_eq!(
                Package::open(&copy.bytes)?.0.input(),
                Input::Document(format)
            );
            assert!(repair_copy(&copy.bytes).is_err());
        }
    }
    Ok(())
}

#[test]
fn append_to_existing_relationships_preserves_xml_binary_and_comment() -> Result<()> {
    let mut files = blank(Docx(Strict))?;
    let kept = r#"<q:Relationship Id='rId1' Type='urn:x:2' Target='/p.bin'/>"#;
    let root = format!(r#"<q:Relationships xmlns:q="{RELS}">{kept}</q:Relationships>"#);
    files.insert(ROOT.into(), root.into_bytes());
    files.insert("p.bin".into(), vec![0, 0xfe, 0xff]);
    replace(
        &mut files,
        DOC,
        "<w:p/>",
        &format!("<w:p><w:r><w:t>{ORIGINAL}</w:t></w:r></w:p>"),
    );
    let main = files.remove(DOC).unwrap();
    files.insert("entry/a&b.xml".into(), main);
    replace(&mut files, TYPES, DOC, "entry/a&amp;b.xml");
    replace(
        &mut files,
        TYPES,
        "</Types>",
        r#"<Default Extension="bin" ContentType="application/octet-stream"/></Types>"#,
    );
    let copy = damage(&files)?;
    assert_eq!(
        copy.repairs,
        [Repair::RestoreOfficeDocumentRelationship {
            part: ROOT,
            created_part: false,
            id: "rId2".into(),
            target: "entry/a&b.xml".into(),
            conformance: Strict,
        }]
    );
    let (package, document) = Package::open(&copy.bytes)?;
    assert_eq!(package.input(), Input::Document(Docx(Strict)));
    let snapshot = document.snapshot()?;
    let model = snapshot.model();
    assert_eq!(
        model.object(model.order()[0])?,
        &Object::Paragraph(ORIGINAL.into())
    );
    let mut out = entries(&copy.bytes)?;
    let root = String::from_utf8(out.remove(ROOT).unwrap()).unwrap();
    assert!(root.contains(kept));
    assert!(root.contains(r#"Target="/entry/a&amp;b.xml""#));
    files.remove(ROOT).unwrap();
    assert_eq!(out, files);
    assert_eq!(
        ZipArchive::new(Cursor::new(&copy.bytes))?.comment(),
        COMMENT
    );
    Ok(())
}

#[test]
fn restore_unique_default_main_type_but_never_pick_between_matches() -> Result<()> {
    let mut files = blank(Docx(Transitional))?;
    files.remove(ROOT).unwrap();
    // The main part is the only XML file here, so that one default type fits it alone.
    files.remove("word/_rels/document.xml.rels").unwrap();
    for kind in ["styles", "settings"] {
        files.remove(format!("word/{kind}.xml").as_str()).unwrap();
        let declaration = format!(
            r#"<Override xmlns="http://schemas.openxmlformats.org/package/2006/content-types" PartName="/word/{kind}.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml"/>"#
        );
        replace(&mut files, TYPES, &declaration, "");
    }
    replace(&mut files, TYPES, "<Override ", "<Default ");
    replace(
        &mut files,
        TYPES,
        r#"PartName="/word/document.xml""#,
        r#"Extension="xml""#,
    );
    let copy = damage(&files)?;
    assert_eq!(
        Package::open(&copy.bytes)?.0.input(),
        Input::Document(Docx(Transitional))
    );
    files.insert("2.xml".into(), files[DOC].clone());
    assert_eq!(damage(&files), Err(Error::InvalidPackage));
    Ok(())
}

#[test]
fn restore_mimetype_first_uncompressed_and_keep_version_and_body() -> Result<()> {
    for version in [V1_2, V1_3, V1_4, V1_4Extended] {
        for format in [Odt(version), Ods(version), Odp(version)] {
            let mut files = blank(format)?;
            let mime = files.remove("mimetype").unwrap();
            let copy = damage(&files)?;
            assert_eq!(
                copy.repairs,
                [Repair::RestoreMimetype {
                    part: "mimetype",
                    media_type: String::from_utf8(mime.clone()).unwrap(),
                }]
            );
            let mut zip = ZipArchive::new(Cursor::new(&copy.bytes))?;
            assert_eq!(zip.comment(), COMMENT);
            let first = zip.by_index(0)?;
            assert_eq!(first.name()?, "mimetype");
            assert_eq!(first.header_start(), 0);
            assert_eq!(first.data_start(), Some(38));
            assert_eq!(first.compression(), CompressionMethod::Stored);
            files.insert("mimetype".into(), mime);
            assert_eq!(entries(&copy.bytes)?, files);
            assert_eq!(
                Package::open(&copy.bytes)?.0.input(),
                Input::Document(format)
            );
            assert!(repair_copy(&copy.bytes).is_err());
        }
    }
    Ok(())
}

#[test]
fn reject_conflicting_or_damaged_packages_instead_of_guessing() -> Result<()> {
    assert!(repair_copy(&[0, 1, 2]).is_err());
    let mut files = blank(Docx(Strict))?;
    replace(&mut files, ROOT, DOC, "2.xml");
    assert_eq!(damage(&files), Err(Error::InvalidPackage));
    replace(&mut files, ROOT, "/officeDocument\"", "/customXml\"");
    assert_eq!(damage(&files)?.missing, ["2.xml"]);
    files.remove(ROOT).unwrap();
    let mut duplicate = files.clone();
    duplicate.insert("2.xml".into(), files[DOC].clone());
    replace(
        &mut duplicate,
        TYPES,
        "</Types>",
        &format!(r#"<Override PartName="/2.xml" ContentType="{WORD}"/></Types>"#),
    );
    assert_eq!(damage(&duplicate), Err(Error::InvalidPackage));
    let mut wrong = files.clone();
    replace(&mut wrong, DOC, "w:document", "w:workbook");
    assert_eq!(damage(&wrong), Err(Error::InvalidPackage));
    let mut version = files.clone();
    replace(&mut version, DOC, "strict", "transitional");
    assert_eq!(damage(&version), Err(Error::InvalidPackage));
    let mut mixed = files.clone();
    mixed.insert(MANIFEST.into(), blank(Odt(V1_2))?[MANIFEST].clone());
    assert_eq!(damage(&mixed), Err(Error::InvalidPackage));
    files.insert(DOC.into(), b"<".to_vec());
    assert_eq!(damage(&files), Err(Error::InvalidXml));
    let mut sheet = blank(Xlsx(Strict))?;
    sheet.remove(ROOT).unwrap();
    let whole = damage(&sheet)?;
    assert!(whole.missing.is_empty());
    sheet.remove("xl/worksheets/sheet1.xml").unwrap();
    let copy = damage(&sheet)?;
    assert_eq!(copy.repairs, whole.repairs);
    assert_eq!(copy.missing, ["xl/worksheets/sheet1.xml"]);
    Ok(())
}

#[test]
fn reject_ambiguous_manifest_and_inconsistent_content() -> Result<()> {
    let mut files = blank(Odt(V1_4))?;
    files.remove("mimetype").unwrap();
    let mut duplicate = files.clone();
    replace(
        &mut duplicate,
        MANIFEST,
        "</manifest:manifest>",
        r#"<manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/></manifest:manifest>"#,
    );
    assert_eq!(damage(&duplicate), Err(Error::InvalidPackage));
    replace(
        &mut files,
        MANIFEST,
        "opendocument.text",
        "opendocument.spreadsheet",
    );
    assert_eq!(damage(&files), Err(Error::InvalidPackage));
    Ok(())
}

#[test]
fn reject_signed_or_macro_bearing_sources_even_after_root_loss() -> Result<()> {
    let mut files = blank(Docx(Transitional))?;
    files.remove(ROOT).unwrap();
    for path in ["_xmlsignatures/sig1.xml", "word/vbaProject.bin"] {
        let mut protected = files.clone();
        protected.insert(path.into(), vec![0]);
        assert_eq!(damage(&protected), Err(Error::ReadOnly));
    }
    replace(
        &mut files,
        TYPES,
        WORD,
        "application/vnd.ms-word.document.macroEnabled.main+xml",
    );
    assert_eq!(damage(&files), Err(Error::ReadOnly));
    let mut files = blank(Odt(V1_3))?;
    files.remove("mimetype").unwrap();
    for path in ["META-INF/1signatures-2.xml", "Basic/1.xml", "Scripts/1"] {
        let mut protected = files.clone();
        protected.insert(path.into(), vec![0]);
        assert_eq!(damage(&protected), Err(Error::ReadOnly));
    }
    for script in [
        "<office:scripts><office:script/></office:scripts><office:body>",
        r#"<office:scripts><office:event-listeners><s:event-listener xmlns:s="urn:oasis:names:tc:opendocument:xmlns:script:1.0"/></office:event-listeners></office:scripts><office:body>"#,
    ] {
        let mut protected = files.clone();
        replace(&mut protected, "content.xml", "<office:body>", script);
        assert_eq!(damage(&protected), Err(Error::ReadOnly));
    }
    replace(
        &mut files,
        "content.xml",
        "<text:p/>",
        "<text:p><text:script/></text:p>",
    );
    assert_eq!(damage(&files), Err(Error::ReadOnly));
    Ok(())
}
