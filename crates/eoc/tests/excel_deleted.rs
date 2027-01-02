//! What names and formulas become when a row and then a whole sheet of their cells is deleted, next to the answers and
//! the file of Excel 16.0.20625. bench/office/excel_deleted.ps1 wrote both.
use std::collections::BTreeMap;

use eoc::model::{CellAddress, CellValue, Snapshot};
use eoc::table::edit::{Axis, Resize, resize, set_value};
use eoc::table::workbook::{add_sheet, define_name, removal, rename_sheet, table};
use eoc::{Conformance::Transitional, FileFormat, SaveTarget, Session};

const ANSWERS: &str = include_str!("../../../tests/functions/excel-deleted.tsv");
const FILE: &[u8] = include_bytes!("../../../tests/fixtures/deleted/deleted.xlsx");

type Formulas = BTreeMap<String, String>;

/// Excel's formulas at one moment, by name or cell.
fn excel(moment: &str) -> Formulas {
    let lines = ANSWERS
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>());
    lines
        .filter(|fields| fields[0] == moment)
        .map(|fields| (fields[2].to_owned(), fields[3].to_owned()))
        .collect()
}

fn ours(snapshot: &Snapshot) -> Formulas {
    let model = snapshot.model();
    let keep = model.sheet_by_name("Keep").unwrap();
    let names = model
        .defined_names()
        .map(|name| (name.name.clone(), name.formula.clone()));
    let cells = (0..7).map(|row| {
        let formula = table(model, keep).unwrap().formula(row, 0).unwrap();
        (format!("A{}", row + 1), formula.to_owned())
    });
    names.chain(cells).collect()
}

#[test]
fn deleted_cells_keep_the_name_of_their_sheet_and_a_deleted_sheet_leaves_none() {
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(Transitional)).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let keep = start.model().order()[0];
    let before = document
        .edit(start.version(), |tx| {
            rename_sheet(tx, keep, "Keep")?;
            for name in ["Gone", "My S", "Last"] {
                add_sheet(tx, name)?;
            }
            for (place, formula) in excel("before") {
                match place.strip_prefix('A') {
                    Some(row) => {
                        let at = CellAddress {
                            table: keep,
                            row: row.parse::<u32>().unwrap() - 1,
                            column: 0,
                        };
                        set_value(tx, at, CellValue::Formula(formula))?;
                    }
                    None => define_name(tx, None, &place, &formula)?,
                }
            }
            Ok(())
        })
        .unwrap();
    let sheet = before.model().sheet_by_name("My S").unwrap();
    let row = document
        .edit(before.version(), |tx| {
            resize(tx, sheet, Axis::Rows, 4, 1, Resize::Delete)
        })
        .unwrap();
    assert_eq!(ours(&row), excel("row"));
    let gone = row.model().sheet_by_name("Gone").unwrap();
    let after = removal(&row, gone).unwrap().confirm(document).unwrap();
    // Excel stores a deleted sheet without a trace, so its own file is the answer here.
    let mut other = Session::default();
    let id = other.open_bytes(FILE).unwrap();
    let stored = ours(&other.document(id).unwrap().snapshot().unwrap());
    assert_eq!(stored.len(), 15);
    assert_eq!(ours(&after), stored);
    let saved = session.encode(&after, SaveTarget::NewFile).unwrap();
    let id = other.open_bytes(&saved).unwrap();
    assert_eq!(
        ours(&other.document(id).unwrap().snapshot().unwrap()),
        stored
    );
}
