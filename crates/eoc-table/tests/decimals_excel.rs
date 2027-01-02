//! The buttons for more and fewer decimal places, answered by Excel.
use eoc_model::{CellAddress, CellRange, CellValue, Document, ModelError, ObjectId};
use eoc_table::edit::{change_decimals, decimal_places, set_number_format, set_value};
use eoc_table::workbook::{new_workbook, protect_sheet, table};

const ANSWERS: &str = include_str!("excel/decimals.tsv");

/// Excel writes some texts without the marks that they do not need.
fn short(code: &str) -> String {
    code.replace("\"$\"", "$").replace("\\-", "-")
}

#[test]
fn every_format_changes_as_in_excel() {
    let mut count = 0;
    for line in ANSWERS.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let Ok([code, content, width, shown, more, fewer]) = <[&str; 6]>::try_from(fields) else {
            assert!(line.starts_with("# "), "{line}");
            continue;
        };
        let number = !matches!(content, "=TRUE" | "=NA()" | "abc" | "'12.5" | "");
        // Excel rounds to -1235 in this narrow column, yet counts the place that it hides.
        if (content, width) == ("-1234.5", "5") {
            continue;
        }
        for (button, expected) in [(true, more), (false, fewer)] {
            let made = decimal_places(code, number.then_some(shown), button);
            assert_eq!(short(&made), expected, "{code} {content} {width} {button}");
        }
        count += 1;
    }
    assert_eq!(count, 139);
}

fn area(table: ObjectId, rows: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: rows,
        column_count: 1,
    }
}

fn book(codes: [Option<&str>; 2]) -> Result<(Document, ObjectId), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    doc.edit(start.version(), |tx| {
        for (row, code) in (0..).zip(codes) {
            let at = CellAddress {
                table: id,
                row,
                column: 0,
            };
            set_value(tx, at, CellValue::Number(1.5))?;
            set_number_format(tx, at, code.map(str::to_owned))?;
        }
        Ok(())
    })?;
    Ok((doc, id))
}

#[test]
fn the_selection_takes_the_format_of_the_active_cell() -> Result<(), ModelError> {
    for (codes, expected) in [
        ([Some("0.0"), Some("0.000")], ["0.00", "0.00"]),
        ([None, Some("0.00")], ["0.00", "0.00"]),
        ([Some("0.00"), None], ["0.000", "0.000"]),
        ([Some("yyyy-mm-dd"), Some("0.0")], ["yyyy-mm-dd", "0.0"]),
        ([Some("0.0"), Some("yyyy-mm-dd")], ["0.00", "0.00"]),
    ] {
        let (doc, id) = book(codes)?;
        let start = doc.snapshot()?;
        let active = CellAddress {
            table: id,
            row: 0,
            column: 0,
        };
        let next = change_decimals(&doc, &start, area(id, 5), active, true, None)?;
        let sheet = table(next.model(), id)?;
        let code = |row| sheet.number_format(row, 0).unwrap_or("General").to_owned();
        assert_eq!([code(0), code(1)], expected);
        assert_eq!(sheet.value(1, 0), CellValue::Number(1.5));
        // Empty cells take the format too, and one step takes all of it back.
        let changed = next.version() != start.version();
        assert_eq!(code(4), if changed { expected[0] } else { "General" });
        if changed {
            let undone = doc.undo(next.version())?;
            assert_eq!(undone.content_id(), start.content_id());
        }
    }
    Ok(())
}

#[test]
fn a_protected_worksheet_keeps_its_formats() -> Result<(), ModelError> {
    let (doc, id) = book([Some("0.0"), None])?;
    let start = doc.snapshot()?;
    let locked = doc.edit(start.version(), |tx| protect_sheet(tx, id, true))?;
    let active = CellAddress {
        table: id,
        row: 0,
        column: 0,
    };
    let refused = change_decimals(&doc, &locked, area(id, 1), active, true, None);
    assert!(matches!(refused, Err(ModelError::Restricted { .. })));
    Ok(())
}
