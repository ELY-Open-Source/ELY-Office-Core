use std::io::{Cursor, Read, Write};

use cfb::CompoundFile;
use eoc_io::Conformance::{Strict, Transitional};
use eoc_io::DocumentApp::{self, Doc, Show, Table};
use eoc_io::Encryption::{self, OfficeAgile, OpenDocument};
use eoc_io::OdfVersion::{V1_3, V1_4};
use eoc_io::{CleanAction, Error, FileFormat, Input, Package, Result, probe, repair_copy};
use eoc_model::{Cell, Document, Drawing, Object, Shape};
use msoffice_crypto::{
    EncryptParams, IntegrityOutcome, IntegrityPolicy, decrypt_ooxml_with_policy,
    encrypt_ooxml_with_params,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const PASSWORD: &str = "test-only-文件🔏";
const CREDENTIAL: &[u8] = PASSWORD.as_bytes();
const ORIGINAL: &str = "eoc-04.09-input";
const EDITED: &str = "eoc-04.09-output";
const ODF: Encryption = OpenDocument { can_save: true };

fn object(app: DocumentApp, value: &str) -> Result<Object> {
    Ok(match app {
        Doc => Object::Paragraph(value.into()),
        Table => {
            let mut table = eoc_model::Table::new(1_048_576, 16_384)?;
            table.set(
                2,
                1,
                Cell {
                    text: value.into(),
                    ..Default::default()
                },
            )?;
            Object::Table(table)
        }
        Show => Object::Drawing(Drawing {
            left_emu: 360_000,
            top_emu: 720_000,
            width_emu: 3_600_000,
            height_emu: 1_440_000,
            shape: Shape::TextBox(value.into()),
        }),
    })
}

fn sample(format: FileFormat) -> Result<Vec<u8>> {
    let (package, document) = Package::create(format)?;
    let before = document.snapshot()?;
    let first = object(format.app(), ORIGINAL)?;
    let filled = document.edit(before.version(), |tx| {
        if format.app() == Show {
            tx.insert(first)?;
            Ok(())
        } else {
            tx.replace(before.model().order()[0], first)
        }
    })?;
    package.encode(&filled)
}

fn encrypt(plain: &[u8], kind: Encryption) -> Vec<u8> {
    match kind {
        OfficeAgile => {
            let params = EncryptParams {
                spin_count: 1000,
                ..EncryptParams::default()
            };
            encrypt_ooxml_with_params(plain, PASSWORD, params).unwrap()
        }
        OpenDocument { .. } => {
            let params = odf_crypto::Argon2Params::new(2, 128, 2).unwrap();
            odf_crypto::encrypt_with_params(plain, PASSWORD, params).unwrap()
        }
    }
}

fn salts(bytes: &[u8], kind: Encryption) -> Result<Vec<String>> {
    let mut xml = String::new();
    let (field, count) = match kind {
        OfficeAgile => {
            let mut file = CompoundFile::open(Cursor::new(bytes))?;
            let mut info = file.open_stream("/EncryptionInfo")?;
            info.read_exact(&mut [0; 8])?;
            info.read_to_string(&mut xml)?;
            ("saltValue", 2)
        }
        OpenDocument { .. } => {
            let mut zip = ZipArchive::new(Cursor::new(bytes))?;
            zip.by_name("META-INF/manifest.xml")?
                .read_to_string(&mut xml)?;
            ("salt", 1)
        }
    };
    let doc = roxmltree::Document::parse(&xml).map_err(|_| Error::InvalidXml)?;
    let values: Vec<_> = doc
        .descendants()
        .flat_map(|node| node.attributes())
        .filter(|attr| attr.name() == field)
        .map(|attr| attr.value().to_owned())
        .collect();
    assert_eq!(values.len(), count);
    assert!(values.iter().all(|value| !value.is_empty()));
    Ok(values)
}

fn open(bytes: &[u8], kind: Encryption) -> Result<(Package, Document)> {
    let required = Some(Error::CredentialRequired);
    assert_eq!(Package::open(bytes).err(), required);
    assert_eq!(Package::open_first_bytes(bytes, 1).err(), required);
    assert_eq!(probe(bytes, None).err(), required);
    assert_eq!(repair_copy(bytes).err(), required);
    assert_eq!(Package::open_bytes(bytes, Some(b""), None).err(), required);
    assert_eq!(
        Package::open_bytes(bytes, Some(b"test-only-unrelated"), None).err(),
        Some(Error::InvalidCredential)
    );
    let (package, document) = Package::open_bytes(bytes, Some(CREDENTIAL), None)?;
    assert_eq!(package.encryption(), Some(kind));
    Ok((package, document))
}

fn check_copy(
    source: &[u8],
    bytes: &[u8],
    kind: Encryption,
    format: FileFormat,
    value: &str,
) -> Result<()> {
    let before = salts(source, kind)?;
    let after = salts(bytes, kind)?;
    assert!(after.iter().all(|salt| !before.contains(salt)));
    for marker in [CREDENTIAL, value.as_bytes()] {
        assert!(!bytes.windows(marker.len()).any(|window| window == marker));
    }
    let plain = match kind {
        OfficeAgile => {
            let checked =
                decrypt_ooxml_with_policy(bytes, PASSWORD, IntegrityPolicy::Require).unwrap();
            assert_eq!(checked.integrity, IntegrityOutcome::Verified);
            checked.package
        }
        OpenDocument { .. } => odf_crypto::decrypt(bytes, PASSWORD).unwrap(),
    };
    for (package, document) in [open(bytes, kind)?, Package::open(&plain)?] {
        assert_eq!(package.input(), Input::Document(format));
        assert!(!document.is_read_only());
        let snapshot = document.snapshot()?;
        let model = snapshot.model();
        assert_eq!(model.order().len(), 1);
        assert_eq!(
            model.object(model.order()[0])?,
            &object(format.app(), value)?
        );
    }
    Ok(())
}

#[test]
fn protected_edits_and_profile_conversions_reopen_in_all_six_formats() -> Result<()> {
    for app in [Doc, Table, Show] {
        let office = app.ooxml(Transitional);
        let odf = app.odf(V1_4);
        for (kind, format, target, other) in [
            (OfficeAgile, office, app.ooxml(Strict), odf),
            (ODF, odf, app.odf(V1_3), office),
        ] {
            let plain = sample(format)?;
            assert_eq!(
                Package::open_bytes(&plain, Some(CREDENTIAL), None).err(),
                Some(Error::ProtectionRequired)
            );
            let source = encrypt(&plain, kind);
            let (package, document) = open(&source, kind)?;
            assert_eq!(package.input(), Input::Document(format));
            let before = document.snapshot()?;
            let id = before.model().order()[0];
            assert_eq!(before.model().object(id)?, &object(app, ORIGINAL)?);
            let replacement = object(app, EDITED)?;
            let edited = document.edit(before.version(), |tx| tx.replace(id, replacement))?;
            assert_eq!(
                package.plan_conversion(&edited, other).err(),
                Some(Error::ProtectionRequired)
            );
            let saved = package.encode(&edited)?;
            check_copy(&source, &saved, kind, format, EDITED)?;
            let converted = package.plan_conversion(&edited, target)?.encode()?;
            check_copy(&source, &converted, kind, target, EDITED)?;
            assert_eq!(document.snapshot()?.version(), edited.version());
            assert!(document.is_modified()?);
            assert_eq!(document.saved_revision()?, 0);
            let (_, original) = Package::open_bytes(&source, Some(CREDENTIAL), Some(1))?;
            let snapshot = original.snapshot()?;
            let model = snapshot.model();
            assert_eq!(model.object(model.order()[0])?, &object(app, ORIGINAL)?);
        }
    }
    Ok(())
}

fn rewrite_declarations(plain: Vec<u8>, from: &str, to: &str) -> Result<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(plain))?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut file = source.by_index(index)?;
        if matches!(
            file.name()?.as_ref(),
            "[Content_Types].xml" | "META-INF/manifest.xml"
        ) || (file.name()? == "mimetype" && from.starts_with("application/"))
        {
            let mut types = String::new();
            file.read_to_string(&mut types)?;
            assert!(types.contains(from));
            let options = SimpleFileOptions::default().compression_method(file.compression());
            out.start_file(file.name()?, options)?;
            out.write_all(types.replace(from, to).as_bytes())?;
        } else {
            out.raw_copy_file(file)?;
        }
    }
    Ok(out.finish()?.into_inner())
}

#[test]
fn unsupported_encryption_is_rejected_and_template_save_stays_encrypted() -> Result<()> {
    let plain = sample(Doc.ooxml(Transitional))?;
    let standard = msoffice_crypto::encrypt_ooxml_standard(&plain, PASSWORD).unwrap();
    assert_eq!(
        Package::open_bytes(&standard, Some(CREDENTIAL), None).err(),
        Some(Error::Unsupported)
    );
    let format = Doc.odf(V1_4);
    let template = rewrite_declarations(
        sample(format)?,
        "application/vnd.oasis.opendocument.text",
        "application/vnd.oasis.opendocument.text-template",
    )?;
    let source = encrypt(&template, ODF);
    let (package, document) = open(&source, ODF)?;
    assert_eq!(package.input(), Input::Template(format));
    let snapshot = document.snapshot()?;
    check_copy(&source, &package.encode(&snapshot)?, ODF, format, ORIGINAL)?;
    let target = Doc.odf(V1_3);
    let converted = package.plan_conversion(&snapshot, target)?.encode()?;
    check_copy(&source, &converted, ODF, target, ORIGINAL)?;
    assert_eq!(
        package.plan_conversion(&snapshot, Doc.ooxml(Strict)).err(),
        Some(Error::ProtectionRequired)
    );
    assert_eq!(document.snapshot()?.version(), snapshot.version());
    Ok(())
}

#[test]
fn confirmed_macro_free_copies_stay_encrypted_and_leave_sources_read_only() -> Result<()> {
    let docx = Doc.ooxml(Transitional);
    let docm = rewrite_declarations(
        sample(docx)?,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
        "application/vnd.ms-word.document.macroEnabled.main+xml",
    )?;
    let odt = Doc.odf(V1_4);
    let script = "Basic/Library/data.xml";
    let declared = rewrite_declarations(
        sample(odt)?,
        "</manifest:manifest>",
        &format!(
            r#"<manifest:file-entry manifest:full-path="{script}" manifest:media-type="text/xml"/></manifest:manifest>"#
        ),
    )?;
    let mut out = ZipWriter::new_append(Cursor::new(declared))?;
    out.start_file(script, SimpleFileOptions::default())?;
    out.write_all(b"<data/>")?;
    let active = out.finish()?.into_inner();
    for (kind, format, plain, part, action) in [
        (
            OfficeAgile,
            docx,
            docm,
            "[Content_Types].xml",
            CleanAction::Rewrite,
        ),
        (ODF, odt, active, script, CleanAction::Remove),
    ] {
        let encrypted = encrypt(&plain, kind);
        let (package, document) = open(&encrypted, kind)?;
        assert!(document.is_read_only());
        let snapshot = document.snapshot()?;
        assert_eq!(package.encode(&snapshot).err(), Some(Error::ReadOnly));
        let plan = package.plan_macro_free_copy(&snapshot)?;
        assert_eq!(plan.target(), Input::Document(format));
        assert!(
            plan.changes()
                .iter()
                .any(|c| c.part == part && c.action == action)
        );
        assert_eq!(plan.encode(false).err(), Some(Error::ConfirmationRequired));
        check_copy(&encrypted, &plan.encode(true)?, kind, format, ORIGINAL)?;
        assert!(document.is_read_only());
        assert_eq!(document.snapshot()?.version(), snapshot.version());
        assert_eq!(package.encode(&snapshot).err(), Some(Error::ReadOnly));
    }
    Ok(())
}
