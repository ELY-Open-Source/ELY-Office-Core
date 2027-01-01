//! Worksheets with values that cannot be read still open, and those values stay in the file.
use std::io::{Cursor, Read, Write};

use eoc::model::{
    CellAddress, CellValue, CellVertical, DiagnosticKind, Location, ModelError, ObjectId,
    SheetPrintSettings, Snapshot, Table,
};
use eoc::table::{edit, print::set_settings, workbook};
use eoc::{SaveTarget, Session};
use eoc_io::{DocumentApp, Error, FileFormat, OdfVersion, Result};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const CONTENT: &str = "content.xml";
const STYLES: &str = "styles.xml";
const CM: u64 = 360_000;
const NS: &str = r##"xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0""##;
const CELL: &str = r##"<style:style style:name="odd" style:family="table-cell"><style:table-cell-properties fo:background-color="tomato" fo:border="1ell solid #000000" style:vertical-align="top" style:rotation-angle="2turn"/></style:style>"##;
const LOOK: &str = r##"<style:header-style><style:header-footer-properties fo:background-color="#ffeedd" fo:min-height="0.75cm" fo:margin-bottom="0.25cm"/></style:header-style>"##;
const HEADER: &str =
    r##"<style:header><text:p>Kept <text:title>Report</text:title></text:p></style:header>"##;

fn formats() -> [FileFormat; 4] {
    [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ]
    .map(|version| DocumentApp::Table.odf(version))
}

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn with_parts(bytes: &[u8], changes: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if changes.iter().all(|(path, _)| *path != name) {
            zip.raw_copy_file(file).unwrap();
        }
    }
    for (path, data) in changes {
        zip.start_file(*path, SimpleFileOptions::default()).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// One worksheet with this body, and a page style with these properties and header.
fn book(format: FileFormat, sheet: &str, page: &str, header: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let state = session.document(file)?.snapshot()?;
    let blank = session.encode(&state, SaveTarget::NewFile)?;
    let content = part(&blank, CONTENT);
    let start = content.find("<table:table ").unwrap();
    let end = content.rfind("</office:spreadsheet>").unwrap();
    let body = content.find("<office:body>").unwrap();
    let content = format!(
        "{}<office:automatic-styles {NS}>{CELL}</office:automatic-styles>{}{sheet}{}",
        &content[..body],
        &content[body..start],
        &content[end..]
    );
    let version = content.split_once("office:version=\"").unwrap().1;
    let version = version.split_once('"').unwrap().0;
    let styles = format!(
        r##"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" {NS} office:version="{version}"><office:automatic-styles><style:page-layout style:name="p1"><style:page-layout-properties fo:margin="1cm"{page}/>{LOOK}</style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="m1" style:page-layout-name="p1">{header}</style:master-page></office:master-styles></office:document-styles>"##
    );
    let index = "META-INF/manifest.xml";
    let manifest = part(&blank, index);
    let close = manifest.rfind("</").unwrap();
    let prefix = manifest[close + 2..].split_once("manifest>").unwrap().0;
    let entry = format!(
        r##"<{prefix}file-entry {prefix}full-path="styles.xml" {prefix}media-type="text/xml"/>"##
    );
    let manifest = if manifest.contains("\"styles.xml\"") {
        manifest
    } else {
        format!("{}{entry}{}", &manifest[..close], &manifest[close..])
    };
    Ok(with_parts(
        &blank,
        &[(CONTENT, &content), (STYLES, &styles), (index, &manifest)],
    ))
}

const SHEET: &str = r##"<table:table table:name="One"><table:table-column/><table:table-row><table:table-cell table:style-name="odd"/></table:table-row></table:table>"##;

fn table(state: &Snapshot, index: usize) -> &Table {
    workbook::table(state.model(), state.model().order()[index]).unwrap()
}

fn reported(state: &Snapshot, id: ObjectId) -> bool {
    state.model().diagnostics().any(|d| {
        d.kind == DiagnosticKind::UnknownLayoutOption && d.location == Location::Object(id)
    })
}

fn write_cell(format: FileFormat, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let at = CellAddress {
        table: state.model().order()[0],
        row: 4,
        column: 2,
    };
    let state = doc.edit(state.version(), |tx| {
        edit::set_value(tx, at, CellValue::Number(3.))
    })?;
    let saved = session.encode(&state, SaveTarget::NewFile)?;
    let file = session.open_bytes(&saved)?;
    let state = session.document(file)?.snapshot()?;
    let cell = table(&state, 0).cell(4, 2);
    assert_eq!(cell.map(|cell| &*cell.text), Some("3"), "{format:?}");
    Ok(saved)
}

#[test]
fn unreadable_colors_borders_and_page_options_open_and_stay() -> Result<()> {
    let page = r##" style:table-centering="sideways" style:first-page-number="x""##;
    let header = r##"<style:header><text:p><text:page-number text:page-adjust="x"/></text:p></style:header>"##;
    for format in formats() {
        let bytes = book(format, SHEET, page, header)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let state = session.document(file)?.snapshot()?;
        let id = state.model().order()[0];
        assert!(reported(&state, id), "{format:?}");
        let look = table(&state, 0).grid().unwrap().look(0, 0).unwrap();
        assert_eq!(look.alignment.vertical, CellVertical::Top);
        assert!(look.fill.is_none() && look.borders.top.is_none());
        let print = table(&state, 0).print_settings();
        assert_eq!((print.centered, print.first_page), ([false; 2], None));
        assert!(print.banners.is_empty());

        let saved = write_cell(format, &bytes)?;
        assert!(part(&saved, CONTENT).contains(CELL));
        assert_eq!(part(&saved, STYLES), part(&bytes, STYLES));
    }
    Ok(())
}

#[test]
fn a_worksheet_without_a_usable_name_opens_with_its_drawings() -> Result<()> {
    let shape = format!(
        r##"<table:shapes><draw:rect {NS} draw:name="Box" svg:x="1cm" svg:y="1cm" svg:width="1cm" svg:height="1cm"/></table:shapes>"##
    );
    let second = |name: &str| {
        format!(
            r##"{SHEET}<table:table{name}>{shape}<table:table-row><table:table-cell/></table:table-row></table:table>"##
        )
    };
    for format in formats() {
        for name in ["", r##" table:name="one""##] {
            let bytes = book(format, &second(name), "", "")?;
            let mut session = Session::default();
            let file = session.open_bytes(&bytes)?;
            let state = session.document(file)?.snapshot()?;
            let id = state.model().order()[1];
            assert!(state.model().sheet(id).is_none());
            let eoc::model::Object::Table(table) = state.model().object(id)? else {
                panic!("{id:?}");
            };
            assert_eq!(table.drawings()[0].name, "Box", "{format:?}");
            let saved = write_cell(format, &bytes)?;
            assert!(part(&saved, CONTENT).contains(&shape));
        }
    }
    Ok(())
}

#[test]
fn margins_move_a_stored_header_without_rewriting_it() -> Result<()> {
    for format in formats() {
        let bytes = book(format, SHEET, "", HEADER)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let print = table(&before, 0).print_settings().clone();
        assert_eq!(print.margins, [2 * CM, CM, CM, CM]);
        assert_eq!(print.banners.margins, [CM, CM]);
        // Room for a taller header, no room besides its spacing, and none at all.
        for (top, distance, height) in [
            (3 * CM, CM, "1.750000cm"),
            (CM + CM / 10, CM, "0.100000cm"),
            (CM / 2, CM / 2, "0.000000cm"),
        ] {
            let mut target = print.clone();
            target.margins[0] = top;
            target.margins[2] = CM / 4;
            let state = doc.edit(doc.snapshot()?.version(), |tx| {
                set_settings(tx, id, target.clone())
            })?;
            let saved = session.encode(&state, SaveTarget::NewFile)?;
            let styles = part(&saved, STYLES);
            assert_eq!(styles.matches(HEADER).count(), 2, "{styles}");
            assert_eq!(
                styles.matches(r##"fo:background-color="#ffeedd""##).count(),
                2
            );
            assert!(
                styles.contains(&format!(r##"fo:min-height="{height}""##)),
                "{styles}"
            );
            let mut other = Session::default();
            let copy = other.open_bytes(&saved)?;
            let reopened = other.document(copy)?.snapshot()?;
            let actual = table(&reopened, 0).print_settings();
            assert_eq!(actual.margins, target.margins, "{format:?}");
            assert_eq!(actual.banners.margins[0], distance);
            assert!(actual.equivalent(&target));
        }
        // A distance that the format cannot hold is refused when it is asked for.
        let mut target: SheetPrintSettings = print.clone();
        target.banners.margins[0] = 3 * CM;
        assert!(!target.equivalent(&print));
        let state = doc.edit(doc.snapshot()?.version(), |tx| set_settings(tx, id, target))?;
        let refused = session.encode(&state, SaveTarget::NewFile);
        assert!(matches!(refused, Err(Error::Unrepresentable)));
    }
    Ok(())
}

#[test]
fn a_worksheet_without_a_name_refuses_edits_of_its_own_structure() -> Result<()> {
    let format = DocumentApp::Table.odf(OdfVersion::V1_4);
    let sheet = format!("{SHEET}{}", SHEET.replace(r##" table:name="One""##, ""));
    let bytes = book(format, &sheet, "", "")?;
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let id = state.model().order()[1];
    let refused = doc.edit(state.version(), |tx| {
        edit::resize(tx, id, edit::Axis::Rows, 0, 1, edit::Resize::Insert)
    });
    assert!(matches!(refused, Err(ModelError::InvalidLocation)));
    Ok(())
}
