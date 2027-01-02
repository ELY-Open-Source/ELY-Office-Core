//! Worksheets and workbook structures that are protected with a key. The stored values are those
//! that Excel 16.0.20625 wrote for an invented key.
use std::cell::Cell;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use eoc::model::{
    Capability, CellAddress, CellValue, DiagnosticKind, ModelError, ObjectId, SheetProtection,
    Snapshot,
};
use eoc::table::{edit, workbook};
use eoc::{
    Conformance, Credential, FileError, FileFormat, OdfVersion, Protected, SaveTarget, Session,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);
const ODS: FileFormat = FileFormat::Ods(OdfVersion::V1_4);
const CONTENT: &str = "content.xml";
/// What LibreOffice 24.2.7.2 wrote for these invented keys, with and without the name of the method.
const LIBREOFFICE: [(&str, &str); 2] = [
    ("Test-only 1", "nYJ26F+lvjaar0WxgqW/rFUchio="),
    ("Prüfung中文", "XsIUSpwEiADxawu5oULIOAiJo+U="),
];
const SHA1: &str =
    r#" table:protection-key-digest-algorithm="http://www.w3.org/2000/09/xmldsig#sha1""#;
const SHEET: &str = "xl/worksheets/sheet1.xml";
const BOOK: &str = "xl/workbook.xml";
const KEY: &str = "Test-only 1";
const HASH: &str =
    "McEvfxHwuz0XGnDBZWFEtZcP4K9FLR65wiQn+HM5u3lbfj1CHSnLn3tX+SlID/ddykc0pTHIlqi3I3yXGUrOfA==";
const SALT: &str = "Eg+XJnt4SGjBd7Gcf5ivJQ==";
const SHORT: &str = "F4C7";

/// The attributes of a key, with these letters before each name.
fn salted(prefix: &str, rounds: u32) -> String {
    let name = |name: &str| match prefix {
        "" => name.to_owned(),
        _ => format!("{prefix}{}{}", name[..1].to_uppercase(), &name[1..]),
    };
    format!(
        r#"{}="SHA-512" {}="{HASH}" {}="{SALT}" {}="{rounds}""#,
        name("algorithmName"),
        name("hashValue"),
        name("saltValue"),
        name("spinCount"),
    )
}

fn parts(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|index| {
            let mut file = archive.by_index(index).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn part(bytes: &[u8], name: &str) -> String {
    let found = parts(bytes).into_iter().find(|(path, _)| path == name);
    String::from_utf8(found.unwrap().1).unwrap()
}

/// A workbook of one sheet with these attributes in its two protections.
fn book(sheet: &str, structure: &str) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(XLSX).unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let blank = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts(&blank) {
        let mut text = String::from_utf8(data).unwrap();
        if name == SHEET && !sheet.is_empty() {
            let rule = format!("<sheetData/><sheetProtection {sheet}/>");
            let data = ["<sheetData/>", "<sheetData></sheetData>"];
            let found = data.into_iter().find(|data| text.contains(data)).unwrap();
            text = text.replace(found, &rule);
        }
        if name == BOOK && !structure.is_empty() {
            let rule = format!("<workbookProtection {structure}/>");
            let at = ["<bookViews", "<sheets"];
            let at = at.into_iter().find_map(|tag| text.find(tag)).unwrap();
            text.insert_str(at, &rule);
        }
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> (Session<'_>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn protect(
    session: &Session<'_>,
    of: &Snapshot,
    sheet: Option<ObjectId>,
    protect: bool,
    key: Option<&str>,
) -> Result<Snapshot, FileError> {
    let key = key.map(|key| Credential::new(key.as_bytes().to_vec()));
    let part = sheet.map_or(Protected::Structure, Protected::Sheet);
    let failed = Cell::new(None);
    let input = session.input(of.version().document).ok();
    let document = session.document(of.version().document).unwrap();
    let done = document.edit(of.version(), |tx| {
        eoc::protect(tx, input, part, protect, key.as_ref(), &|| false).map_err(|error| {
            failed.set(Some(error));
            ModelError::Cancelled
        })
    });
    done.map_err(|error| failed.get().unwrap_or(FileError::Model(error)))
}

fn write(session: &Session<'_>, of: &Snapshot, text: &str) -> Result<Snapshot, ModelError> {
    let at = CellAddress {
        table: of.model().order()[0],
        row: 0,
        column: 0,
    };
    let document = session.document(of.version().document).unwrap();
    document.edit(of.version(), |tx| {
        edit::set_value(tx, at, CellValue::Text(text.into()))
    })
}

fn add(session: &Session<'_>, of: &Snapshot) -> Result<Snapshot, ModelError> {
    let name = format!("More {}", of.model().order().len());
    let document = session.document(of.version().document).unwrap();
    document.edit(of.version(), |tx| workbook::add_sheet(tx, &name).map(drop))
}

fn refused(object: Option<ObjectId>) -> ModelError {
    ModelError::Restricted {
        object,
        level: Capability::ReadOnly,
        reason: match object {
            Some(_) => DiagnosticKind::ProtectedRegion,
            None => DiagnosticKind::ProtectedStructure,
        },
    }
}

#[test]
fn a_sheet_opens_with_the_key_that_excel_set() {
    let short = format!(r#"password="{SHORT}""#);
    for key in [salted("", 100_000), short] {
        let bytes = book(&format!(r#"{key} sheet="1" objects="1" scenarios="1""#), "");
        let (session, start) = open(&bytes);
        let sheet = start.model().order()[0];
        assert_eq!(
            write(&session, &start, "x").err(),
            Some(refused(Some(sheet)))
        );
        for (key, error) in [
            (None, FileError::CredentialRequired),
            (Some("Test-only 2"), FileError::InvalidCredential),
            (Some(""), FileError::InvalidCredential),
        ] {
            let lifted = protect(&session, &start, Some(sheet), false, key);
            assert_eq!(lifted.err(), Some(error));
        }
        // A new key needs the old one first.
        let again = protect(&session, &start, Some(sheet), true, Some("other"));
        assert_eq!(again.err(), Some(FileError::Model(refused(Some(sheet)))));

        let lifted = protect(&session, &start, Some(sheet), false, Some(KEY)).unwrap();
        let written = write(&session, &lifted, "written").unwrap();
        let saved = session.encode(&written, SaveTarget::NewFile).unwrap();
        let xml = part(&saved, SHEET);
        for name in ["hashValue", "saltValue", "password=", HASH, SHORT] {
            assert!(!xml.contains(name), "{name}: {xml}");
        }
        let (other, state) = open(&saved);
        assert!(write(&other, &state, "free").is_ok());

        // The key is back with the protection, and goes again.
        let document = session.document(start.version().document).unwrap();
        let back = document.undo(written.version()).unwrap();
        let back = document.undo(back.version()).unwrap();
        assert_eq!(
            write(&session, &back, "x").err(),
            Some(refused(Some(sheet)))
        );
        let wrong = protect(&session, &back, Some(sheet), false, None);
        assert_eq!(wrong.err(), Some(FileError::CredentialRequired));
        let next = document.redo(back.version()).unwrap();
        assert!(write(&session, &next, "x").is_ok());
    }
}

/// bench/office/excel_keys.ps1 wrote these files.
#[test]
fn whole_files_of_excel_open_with_their_key_alone() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/keys");
    for (name, key) in [
        ("ascii", KEY),
        ("wide", "Prüfung中文"),
        ("long", "twenty-letters-long!"),
    ] {
        for kind in ["new", "old"] {
            let bytes = std::fs::read(folder.join(format!("{kind}-{name}.xlsx"))).unwrap();
            let (session, mut state) = open(&bytes);
            let sheet = state.model().order()[0];
            assert!(write(&session, &state, "x").is_err() && add(&session, &state).is_err());
            for part in [Some(sheet), None] {
                for wrong in ["wrong", &key[1..], &key.to_uppercase()] {
                    let lifted = protect(&session, &state, part, false, Some(wrong));
                    let expected = Some(FileError::InvalidCredential);
                    assert_eq!(lifted.err(), expected, "{kind} {name} {wrong}");
                }
                state = protect(&session, &state, part, false, Some(key)).unwrap();
            }
            let state = add(&session, &write(&session, &state, "open").unwrap()).unwrap();
            let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
            let (other, state) = open(&saved);
            assert_eq!(state.model().order().len(), 2);
            assert!(write(&other, &state, "free").is_ok());
        }
    }
}

#[test]
fn the_list_of_sheets_opens_with_its_key_and_takes_a_new_one() {
    let short = format!(r#"workbookPassword="{SHORT}""#);
    for key in [salted("workbook", 100_000), short, String::new()] {
        let bytes = book("", &format!(r#"{key} lockStructure="1""#));
        let (session, start) = open(&bytes);
        assert_eq!(add(&session, &start).err(), Some(refused(None)));
        if !key.is_empty() {
            let lifted = protect(&session, &start, None, false, None);
            assert_eq!(lifted.err(), Some(FileError::CredentialRequired));
            let lifted = protect(&session, &start, None, false, Some("wrong"));
            assert_eq!(lifted.err(), Some(FileError::InvalidCredential));
        }
        // The protection of a worksheet is no matter of the structure.
        let sheet = start.model().order()[0];
        let state = protect(&session, &start, Some(sheet), true, None).unwrap();
        let state = protect(&session, &state, Some(sheet), false, None).unwrap();

        let state = protect(&session, &state, None, false, Some(KEY)).unwrap();
        let state = add(&session, &state).unwrap();
        let open_file = session.encode(&state, SaveTarget::NewFile).unwrap();
        assert!(!part(&open_file, BOOK).contains("Value="));
        let (other, loaded) = open(&open_file);
        assert_eq!(loaded.model().order().len(), 2);
        assert_eq!(loaded.model().structure_protection(), SheetProtection::None);

        let shut = protect(&other, &loaded, None, true, Some("Prüfung中文")).unwrap();
        assert_eq!(add(&other, &shut).err(), Some(refused(None)));
        let saved = other.encode(&shut, SaveTarget::NewFile).unwrap();
        let xml = part(&saved, BOOK);
        for text in [
            r#"workbookAlgorithmName="SHA-512""#,
            r#"workbookSpinCount="100000""#,
            r#"lockStructure="1""#,
        ] {
            assert!(xml.contains(text), "{text}: {xml}");
        }
        assert!(xml.find("<workbookProtection") < xml.find("<sheets"));
        let (last, state) = open(&saved);
        let old = protect(&last, &state, None, false, Some(KEY));
        assert_eq!(old.err(), Some(FileError::InvalidCredential));
        let state = protect(&last, &state, None, false, Some("Prüfung中文")).unwrap();
        assert!(add(&last, &state).is_ok());
    }
}

#[test]
fn a_new_key_of_a_sheet_is_stored_as_excel_stores_it_and_kept_by_later_edits() {
    let bytes = book("", "");
    let (session, start) = open(&bytes);
    let sheet = start.model().order()[0];
    let shut = protect(&session, &start, Some(sheet), true, Some(KEY)).unwrap();
    let saved = session.encode(&shut, SaveTarget::NewFile).unwrap();
    let xml = part(&saved, SHEET);
    for text in [
        r#"algorithmName="SHA-512""#,
        r#"spinCount="100000""#,
        r#"sheet="1""#,
    ] {
        assert!(xml.contains(text), "{text}: {xml}");
    }
    // Another salt gives another hash for the same key.
    assert!(!xml.contains(HASH) && !xml.contains(SALT));
    let (session, start) = open(&saved);
    let sheet = start.model().order()[0];
    let document = session.document(start.version().document).unwrap();
    let renamed = document
        .edit(start.version(), |tx| {
            workbook::rename_sheet(tx, sheet, "Other")
        })
        .unwrap();
    let again = session.encode(&renamed, SaveTarget::NewFile).unwrap();
    assert_eq!(part(&again, SHEET), xml);
    let (session, start) = open(&again);
    let sheet = start.model().order()[0];
    assert!(protect(&session, &start, Some(sheet), false, Some(KEY)).is_ok());
}

#[test]
fn hostile_and_unknown_protections_stay_closed_with_the_right_key() {
    let (rounds, known) = (salted("", u32::MAX), salted("", 100_000));
    let cases = [
        (rounds, Some(FileError::Limit)),
        (known.replace("SHA-512", "WHIRLPOOL"), None),
        (known.replace(SALT, "?"), None),
        (format!(r#"{known} password="{SHORT}""#), None),
        (format!(r#"{known} selectLockedCells="1""#), None),
    ];
    for (key, error) in cases {
        let bytes = book(&format!(r#"{key} sheet="1""#), "");
        let (session, start) = open(&bytes);
        let sheet = start.model().order()[0];
        let lifted = protect(&session, &start, Some(sheet), false, Some(KEY));
        let error = error.unwrap_or(FileError::Model(refused(Some(sheet))));
        assert_eq!(lifted.err(), Some(error), "{key}");
    }
    let revisions = format!(
        r#"{} lockStructure="1" lockRevision="1""#,
        salted("workbook", 100_000)
    );
    let bytes = book("", &revisions);
    let (session, start) = open(&bytes);
    let lifted = protect(&session, &start, None, false, Some(KEY));
    assert_eq!(lifted.err(), Some(FileError::Model(refused(None))));
}

#[test]
fn a_key_is_not_lost_on_the_way_to_another_format() {
    let bytes = book(&format!(r#"{} sheet="1""#, salted("", 100_000)), "");
    let (session, start) = open(&bytes);
    let sheet = start.model().order()[0];
    let plan = session.plan_conversion(&start, ODS).map(drop);
    assert_eq!(plan, Err(FileError::Model(refused(Some(sheet)))));
    let open_sheet = protect(&session, &start, Some(sheet), false, Some(KEY)).unwrap();
    assert!(session.plan_conversion(&open_sheet, ODS).is_ok());
}

#[test]
fn neither_files_nor_answers_hold_the_key() {
    let bytes = book("", "");
    let (session, start) = open(&bytes);
    let sheet = start.model().order()[0];
    let state = protect(&session, &start, Some(sheet), true, Some(KEY)).unwrap();
    let state = protect(&session, &state, None, true, Some(KEY)).unwrap();
    let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
    let wide: Vec<u8> = KEY.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for (name, data) in parts(&saved) {
        for secret in [KEY.as_bytes(), &wide] {
            let found = data.windows(secret.len()).any(|window| window == secret);
            assert!(!found, "{name}");
        }
    }
    let credential = Credential::new(KEY.as_bytes().to_vec());
    let operation = eoc::desk::Operation::ProtectSheet {
        sheet,
        protect: false,
        key: Some(credential),
    };
    let stored = state.model().protection_key(Some(sheet));
    let printed = format!("{operation:?} {stored:?}");
    assert!(!printed.contains("Test"), "{printed}");
    assert!(printed.contains("StoredKey(..)"), "{printed}");
}

/// An ODS of one sheet with these attributes at the sheet and at the workbook.
fn ods(sheet: &str, structure: &str) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(ODS).unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let blank = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts(&blank) {
        let mut text = String::from_utf8(data).unwrap();
        if name == CONTENT {
            text = text.replacen("<table:table ", &format!("<table:table {sheet} "), 1);
            let book = format!("<office:spreadsheet {structure}>");
            text = text.replacen("<office:spreadsheet>", &book, 1);
            assert!(text.contains(sheet) && text.contains(&book), "{text}");
        }
        let plain = zip::CompressionMethod::Stored;
        let options = SimpleFileOptions::default().compression_method(plain);
        zip.start_file(name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn an_ods_opens_with_the_key_that_libreoffice_set_and_takes_a_new_one() {
    for (key, hash) in LIBREOFFICE {
        for method in ["", SHA1] {
            let stored = format!(r#"table:protection-key="{hash}"{method}"#);
            let bytes = ods(
                &format!(r#"table:protected="true" {stored}"#),
                &format!(r#"table:structure-protected="true" {stored}"#),
            );
            let (session, start) = open(&bytes);
            let sheet = start.model().order()[0];
            assert_eq!(
                write(&session, &start, "x").err(),
                Some(refused(Some(sheet)))
            );
            assert_eq!(add(&session, &start).err(), Some(refused(None)));
            let mut state = start;
            for part in [Some(sheet), None] {
                for (wrong, error) in [
                    (None, FileError::CredentialRequired),
                    (Some("wrong"), FileError::InvalidCredential),
                ] {
                    let lifted = protect(&session, &state, part, false, wrong);
                    assert_eq!(lifted.err(), Some(error));
                }
                state = protect(&session, &state, part, false, Some(key)).unwrap();
            }
            let state = write(&session, &state, "written").unwrap();
            let state = add(&session, &state).unwrap();
            let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
            assert!(!part(&saved, CONTENT).contains("protect"));

            let (other, state) = open(&saved);
            assert_eq!(state.model().order().len(), 2);
            let sheet = state.model().order()[0];
            let state = protect(&other, &state, Some(sheet), true, Some(key)).unwrap();
            let state = protect(&other, &state, None, true, Some(key)).unwrap();
            let shut = other.encode(&state, SaveTarget::NewFile).unwrap();
            let text = part(&shut, CONTENT);
            let written = format!(r#"table:protection-key="{hash}""#);
            assert_eq!(text.matches(&written).count(), 2, "{text}");
            assert_eq!(text.matches(SHA1).count(), 2, "{text}");
            let (last, state) = open(&shut);
            let sheet = state.model().order()[0];
            assert!(write(&last, &state, "x").is_err() && add(&last, &state).is_err());
            assert!(protect(&last, &state, Some(sheet), false, Some(key)).is_ok());
        }
    }
}

#[test]
fn an_ods_key_of_an_unknown_kind_stays_closed() {
    let hash = LIBREOFFICE[0].1;
    for more in [
        r#" table:protection-key-digest-algorithm="urn:other""#,
        r#" table:protection-key-digest-algorithm-2="urn:other""#,
        r#" table:protection-key-digest-algorithm="http://www.w3.org/2001/04/xmlenc#sha256""#,
    ] {
        let stored = format!(r#"table:protection-key="{hash}"{more}"#);
        let bytes = ods(
            &format!(r#"table:protected="true" {stored}"#),
            &format!(r#"table:structure-protected="true" {stored}"#),
        );
        let (session, start) = open(&bytes);
        let sheet = start.model().order()[0];
        for part in [Some(sheet), None] {
            let lifted = protect(&session, &start, part, false, Some(KEY));
            assert_eq!(
                lifted.err(),
                Some(FileError::Model(refused(part))),
                "{more}"
            );
        }
    }
}
