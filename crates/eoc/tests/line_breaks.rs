//! Entered line breaks, after Microsoft Excel 16.0.20625 (bench/office/excel_break.ps1).
use eoc::model::{CellAddress, CellRange, CellValue, Document, ObjectId, Snapshot};
use eoc::table::organize::{Find, Paste, PasteOptions, SearchIn, paste_special, replace_all};
use eoc::table::{edit, workbook};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, DocumentApp, OdfVersion, Result};
use std::io::{Cursor, Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const SHEET: &str = "xl/worksheets/sheet1.xml";

fn wrapped(state: &Snapshot, row: u32, column: u32) -> bool {
    let id = state.model().order()[0];
    let table = workbook::table(state.model(), id).unwrap();
    table
        .grid()
        .is_some_and(|grid| grid.is_wrapped(row, column))
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn enter(doc: &Document, cell: CellAddress, value: CellValue) -> Result<Snapshot> {
    let version = doc.snapshot()?.version();
    Ok(doc.edit(version, |tx| edit::set_value(tx, cell, value))?)
}

fn text(value: &str) -> CellValue {
    CellValue::Text(value.into())
}

fn one(cell: CellAddress) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count: 1,
        column_count: 1,
    }
}

#[test]
fn an_entry_with_a_line_break_wraps_its_cell_in_the_same_step() -> Result<()> {
    let app = DocumentApp::Table;
    for format in [
        app.ooxml(Conformance::Strict),
        app.ooxml(Conformance::Transitional),
        app.odf(OdfVersion::V1_2),
        app.odf(OdfVersion::V1_4),
    ] {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let cell = at(blank.model().order()[0], 5, 3);
        let state = enter(doc, cell, text("line\n next"))?;
        assert!(
            wrapped(&state, 5, 3) && !wrapped(&state, 5, 4),
            "{format:?}"
        );
        let undone = doc.undo(state.version())?;
        assert!(!wrapped(&undone, 5, 3));
        let again = doc.redo(undone.version())?;
        let saved = session.encode(&again, SaveTarget::NewFile)?;
        let mut other = Session::default();
        let copy = other.open_bytes(&saved)?;
        let reopened = other.document(copy)?.snapshot()?;
        assert!(wrapped(&reopened, 5, 3), "{format:?}");

        // Another text without a break leaves the wrapping, and a new break returns it.
        let doc = session.document(file)?;
        let single = enter(doc, cell, text("one"))?;
        assert!(wrapped(&single, 5, 3));
        let plain = doc.edit(single.version(), |tx| {
            let mut next = workbook::table(tx.model(), cell.table)?.clone();
            next.grid_mut().set_wrap(5..6, 3..4, false).unwrap();
            tx.replace(cell.table, eoc::model::Object::Table(next))
        })?;
        assert!(!wrapped(&plain, 5, 3));
        assert!(wrapped(&enter(doc, cell, text("x\r\ny"))?, 5, 3));
    }
    Ok(())
}

#[test]
fn formulas_pasted_values_and_carriage_returns_do_not_wrap() -> Result<()> {
    let doc = workbook::new_workbook()?;
    let id = doc.snapshot()?.model().order()[0];
    enter(&doc, at(id, 0, 0), text("a\rb"))?;
    let formula = CellValue::Formula("=\"a\nb\"".into());
    enter(&doc, at(id, 1, 0), formula)?;
    let state = enter(&doc, at(id, 2, 0), text("a\nb"))?;
    assert!(!wrapped(&state, 0, 0) && !wrapped(&state, 1, 0) && wrapped(&state, 2, 0));
    let paste = |paste| PasteOptions {
        paste,
        transpose: false,
        skip_blanks: false,
    };
    let source = one(at(id, 2, 0));
    let values = paste(Paste::Values);
    let state = paste_special(&doc, &state, source, at(id, 3, 0), values, 64)?;
    assert!(!wrapped(&state, 3, 0));
    let formats = paste(Paste::Formats);
    let state = paste_special(&doc, &state, source, at(id, 4, 0), formats, 64)?;
    assert!(wrapped(&state, 4, 0));

    let state = enter(&doc, at(id, 5, 0), text("a-b"))?;
    let query = Find {
        text: "-",
        search_in: SearchIn::Values,
        whole_cell: false,
        case_sensitive: false,
    };
    let (state, count) = replace_all(&doc, &state, one(at(id, 5, 0)), query, "\n", 64)?;
    assert_eq!((count, wrapped(&state, 5, 0)), (1, true));
    Ok(())
}

#[test]
fn a_protected_sheet_takes_the_wrapping_of_an_entry_and_no_other_format() -> Result<()> {
    let doc = workbook::new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        let mut next = workbook::table(tx.model(), id)?.clone();
        next.grid_mut().set_locked(0..2, 0..2, false).unwrap();
        tx.replace(id, eoc::model::Object::Table(next))?;
        workbook::protect_sheet(tx, id, true)
    })?;
    let state2 = enter(&doc, at(id, 0, 0), text("a\nb"))?;
    assert!(wrapped(&state2, 0, 0));
    let undone = doc.undo(state2.version())?;
    assert!(!wrapped(&undone, 0, 0) && undone.version() != state.version());
    assert!(enter(&doc, at(id, 3, 3), text("a\nb")).is_err());
    // Cutting brings the formats of a cell along with its contents in Excel, so both together are taken. Wrapping
    // beside the entry, or without new contents, stays refused.
    for (column, value, taken) in [(1, "a\nb", false), (0, "", false), (0, "ab", true)] {
        let result = doc.edit(doc.snapshot()?.version(), |tx| {
            let mut next = workbook::table(tx.model(), id)?.clone();
            if !value.is_empty() {
                next.set_value(0, 0, text(value)).unwrap();
            }
            next.grid_mut()
                .set_wrap(0..1, column..column + 1, true)
                .unwrap();
            tx.replace(id, eoc::model::Object::Table(next))
        });
        assert_eq!(result.is_ok(), taken, "{column} {value:?}");
    }
    Ok(())
}

fn sheet_xml(bytes: &[u8]) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(SHEET).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn with_rows(bytes: &[u8], rows: &str) -> Vec<u8> {
    let sheet = sheet_xml(bytes).replace("<sheetData/>", &format!("<sheetData>{rows}</sheetData>"));
    assert!(sheet.contains(rows));
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let file = archive.by_index(index).unwrap();
        if file.name().unwrap() != SHEET {
            zip.raw_copy_file(file).unwrap();
        }
    }
    zip.start_file(SHEET, SimpleFileOptions::default()).unwrap();
    zip.write_all(sheet.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

/// The start tag of a row.
fn tag(xml: &str, row: u32) -> &str {
    let start = xml.find(&format!(r#"<row r="{row}""#)).unwrap();
    &xml[start..start + xml[start..].find('>').unwrap()]
}

#[test]
fn a_fitted_row_height_is_dropped_by_a_new_line_and_a_chosen_one_stays() -> Result<()> {
    let mut session = Session::default();
    let app = DocumentApp::Table;
    let file = session.create(app.ooxml(Conformance::Transitional))?;
    let blank = session.document(file)?.snapshot()?;
    let plain = session.encode(&blank, SaveTarget::NewFile)?;
    let rows = r#"<row r="1" ht="45"/><row r="2" ht="45" customHeight="1"/><row r="3" ht="20"/><row r="4" ht="20"/>"#;
    let file = session.open_bytes(&with_rows(&plain, rows))?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let id = first.model().order()[0];
    let heights = |state: &Snapshot| {
        let table = workbook::table(state.model(), id).unwrap();
        let rows = &table.grid().unwrap().rows;
        [0, 1, 2, 3].map(|row| rows.own_size(row).map(|size| size / 12_700))
    };
    assert_eq!(heights(&first), [Some(45), Some(45), Some(20), Some(20)]);
    for row in 0..2 {
        enter(doc, at(id, row, 0), text("one\ntwo"))?;
    }
    let typed = enter(doc, at(id, 2, 0), text("one"))?;
    assert_eq!(heights(&typed), [None, Some(45), Some(20), Some(20)]);
    let larger = doc.edit(typed.version(), |tx| {
        let font = eoc::model::Format {
            font_size_hundredths_pt: std::num::NonZeroU32::new(2400),
            ..Default::default()
        };
        edit::set_font(tx, one(at(id, 3, 0)), &font)
    })?;
    assert_eq!(heights(&larger), [None, Some(45), Some(20), None]);
    let saved = sheet_xml(&session.encode(&larger, SaveTarget::NewFile)?);
    assert!(!tag(&saved, 1).contains("ht="), "{saved}");
    assert!(tag(&saved, 2).contains(r#"ht="45" customHeight="1""#));
    assert!(tag(&saved, 3).contains(r#"ht="20""#) && !tag(&saved, 3).contains("custom"));
    assert!(!tag(&saved, 4).contains("ht="));
    Ok(())
}
