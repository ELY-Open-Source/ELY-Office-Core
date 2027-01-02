//! The block of cells around a cell, answered by Excel.
use eoc_model::{CellAddress, CellRange, CellValue, ModelError};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::edit::{set_value, update_look};
use eoc_table::eval::Context;
use eoc_table::organize::region;
use eoc_table::workbook::new_workbook;

const ANSWERS: &str = include_str!("excel/region.tsv");

fn place(name: &str) -> (u32, u32) {
    let column = u32::from(name.as_bytes()[0] - b'A');
    (name[1..].parse::<u32>().unwrap() - 1, column)
}

#[test]
fn the_block_around_a_cell_is_that_of_excel() -> Result<(), ModelError> {
    let context = Context {
        now: 46_022.5,
        seed: 1,
        cell_limit: 1 << 16,
    };
    let mut count = 0;
    for line in ANSWERS.lines().filter(|line| !line.starts_with('#')) {
        let (plan, answers) = line.split_once('\t').unwrap();
        let doc = new_workbook()?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let range = |first: (u32, u32), last: (u32, u32)| CellRange {
            table: id,
            first_row: first.0,
            first_column: first.1,
            row_count: last.0 - first.0 + 1,
            column_count: last.1 - first.1 + 1,
        };
        let filled = doc.edit(start.version(), |tx| {
            for (row, cells) in (0..).zip(plan.split('|')) {
                for (column, mark) in (0..).zip(cells.chars()) {
                    let at = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    match mark {
                        'x' => set_value(tx, at, CellValue::Text("x".into()))?,
                        'f' => set_value(tx, at, CellValue::Formula("=\"\"".into()))?,
                        'm' => update_look(tx, range((row, column), (row, column)), |look| {
                            look.alignment.indent_emu = 9_525;
                        })?,
                        _ => {}
                    }
                }
            }
            Ok(())
        })?;
        let report = Calculator::default()
            .calculate(&doc, filled.version(), Command::Edit, context)
            .unwrap();
        for answer in answers.split('\t') {
            let (cell, block) = answer.split_once('=').unwrap();
            let (row, column) = place(cell);
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            let (first, last) = block.split_once(':').unwrap_or((block, block));
            let expected = range(place(first), place(last));
            assert_eq!(region(&report.snapshot, at)?, expected, "{plan} {answer}");
            count += 1;
        }
    }
    assert_eq!(count, 360);
    Ok(())
}

#[test]
fn a_spilled_result_belongs_to_the_block() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let filled = doc.edit(start.version(), |tx| {
        set_value(tx, at(2, 2), CellValue::Formula("=SEQUENCE(3,2)".into()))
    })?;
    let context = Context {
        now: 46_022.5,
        seed: 1,
        cell_limit: 1 << 16,
    };
    let report = Calculator::default()
        .calculate(&doc, filled.version(), Command::Edit, context)
        .unwrap();
    let block = region(&report.snapshot, at(4, 3))?;
    assert_eq!(
        (
            block.first_row,
            block.first_column,
            block.row_count,
            block.column_count
        ),
        (2, 2, 3, 2)
    );
    assert!(region(&report.snapshot, at(1 << 20, 0)).is_err());
    Ok(())
}
