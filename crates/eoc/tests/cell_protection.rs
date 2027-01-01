//! Locked cells and hidden formulas, against what Microsoft Excel reads from the same file.
use eoc::Session;
use eoc::model::{CellAddress, ObjectId, Snapshot};
use eoc::table::workbook;
use eoc_io::Result;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/protection.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/protection.tsv");

fn cell(table: ObjectId, row: u32) -> CellAddress {
    CellAddress {
        table,
        row,
        column: 0,
    }
}

fn state(state: &Snapshot, row: u32) -> Result<(bool, bool, bool)> {
    let id = state.model().order()[0];
    let grid = workbook::table(state.model(), id)?.grid();
    let locked = grid.is_none_or(|grid| grid.is_locked(row, 0));
    let hidden = grid.is_some_and(|grid| grid.is_concealed(row, 0));
    let kept = state.model().conceals_formula(cell(id, row));
    Ok((locked, hidden, kept))
}

#[test]
fn every_way_to_state_the_protection_of_a_cell_reads_as_in_excel() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let opened = session.document(file)?.snapshot()?;
    let mut compared = 0;
    for line in ANSWERS.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let row = fields[2].parse::<u32>().unwrap() - 1;
        let [locked, hidden] = [fields[5], fields[6]].map(|text| text == "True");
        // Excel gives no formula for the cells that hide it on this protected sheet.
        assert_eq!(hidden, fields[7].is_empty(), "{line}");
        assert_eq!(state(&opened, row)?, (locked, hidden, hidden), "{line}");
        compared += 1;
    }
    assert_eq!(compared, 36);
    Ok(())
}
