use std::cmp::Ordering;

use eoc_model::{Cell, CellFill, CellLook, Document};

use super::*;
use crate::workbook::new_workbook;

const ROWS: u32 = 2_000;

/// A fixed sequence that visits every state once.
struct Sequence(u64);

impl Sequence {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(limit)) as u32
    }
}

fn area(id: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table: id,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

fn key(column: u32, descending: bool) -> SortKey {
    SortKey { column, descending }
}

fn book(fill: impl FnOnce(&mut Table)) -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let id = start.model().order()[0];
    doc.edit(start.version(), |tx| {
        let mut sheet = table(tx.model(), id)?.clone();
        fill(&mut sheet);
        tx.replace(id, Object::Table(sheet))
    })
    .unwrap();
    (doc, id)
}

/// Record number, group and two columns filled with formulas that read their own row.
fn records(sheet: &mut Table, rows: u32) {
    for row in 1..=rows {
        let record = row * 7_919 % (rows + 1);
        let n = row + 1;
        for (column, value) in [
            CellValue::Number(f64::from(record)),
            CellValue::Text(format!("K{:02}", record % 100)),
            CellValue::Formula(format!("=A{n}*2-$A$1")),
            CellValue::Formula(format!("=IF(A{n}>5,C{n}*Params!$A$1,0)")),
        ]
        .into_iter()
        .enumerate()
        {
            sheet.set_value(row, column as u32, value).unwrap();
        }
    }
    let grid = sheet.grid_mut();
    grid.set_number_format(0..rows + 1, 0..1, Some("0.00"))
        .unwrap();
    grid.set_wrap(0..rows + 1, 1..2, true).unwrap();
}

#[test]
fn a_sort_moves_whole_blocks_and_neither_parses_nor_writes_filled_formulas() {
    for rows in [ROWS, 2 * ROWS, 4 * ROWS] {
        let (doc, id) = book(|sheet| records(sheet, rows));
        let state = doc.snapshot().unwrap();
        let range = area(id, 1..rows + 1, 0..4);
        let order = order::sorted(state.model(), range, &[key(1, false), key(0, true)], None);
        let order = order.unwrap();
        let bound = f64::from(rows) * f64::from(rows).log2() * 1.5;
        assert!((order.comparisons as f64) < bound, "{}", order.comparisons);
        let source = table(state.model(), id).unwrap();
        let mut target = source.clone();
        let work = rows::reorder(source, &mut target, range, &order).unwrap();
        assert!(work.blocks <= (rows / 64 + 1) as usize);
        // Each filled column is parsed once, and once more for the row it was parsed from.
        assert!(work.parsed <= 4, "{work:?}");
        assert!(work.written <= 2, "{work:?}");
        assert!(work.kept >= 2 * rows as usize - 20, "{work:?}");
        assert_eq!(source.grid(), target.grid());

        let sorted = doc
            .edit(state.version(), |tx| {
                sort_rows(tx, range, &[key(1, false), key(0, true)])
            })
            .unwrap();
        assert_eq!(table(sorted.model(), id).unwrap(), &target);
        // Formulas that read their own row stay as they were and are no change.
        let changed = &sorted.changes().cells;
        assert!(changed.iter().all(|cell| cell.column < 2));
        assert!(!sorted.changes().workbook);
        let undone = doc.undo(sorted.version()).unwrap();
        assert_eq!(table(undone.model(), id).unwrap(), source);
        assert_eq!(&undone.changes().cells, changed);
        let again = doc.redo(undone.version()).unwrap();
        assert_eq!(table(again.model(), id).unwrap(), &target);
    }
}

#[test]
fn blocks_outside_the_moved_rows_stay_shared() {
    let (doc, id) = book(|sheet| records(sheet, ROWS));
    let state = doc.snapshot().unwrap();
    let mut rows: Vec<u32> = (1..=ROWS).collect();
    rows.swap(699, 1_199);
    let range = area(id, 1..ROWS + 1, 0..4);
    let next = doc
        .edit(state.version(), |tx| permute_rows(tx, range, &rows))
        .unwrap();
    let cells: Vec<_> = next
        .changes()
        .cells
        .iter()
        .map(|c| (c.row, c.column))
        .collect();
    let group = |row: u32| row * 7_919 % (ROWS + 1) % 100;
    let mut expected = vec![(700, 0), (1_200, 0)];
    if group(700) != group(1_200) {
        expected = vec![(700, 0), (700, 1), (1_200, 0), (1_200, 1)];
    }
    assert_eq!(cells, expected);
}

/// The ordering rule itself, cell by cell.
fn compare(a: &CellValue, b: &CellValue, descending: bool) -> Ordering {
    let rank = |v: &CellValue| match v {
        CellValue::Number(_) => 0,
        CellValue::Text(_) => 1,
        CellValue::Boolean(_) => 2,
        CellValue::Error(_) => 3,
        _ => 4,
    };
    let order = match (a, b) {
        (CellValue::Blank, _) | (_, CellValue::Blank) => return rank(a).cmp(&rank(b)),
        (CellValue::Number(a), CellValue::Number(b)) => a.partial_cmp(b).unwrap(),
        (CellValue::Text(a), CellValue::Text(b)) => {
            eoc_model::collation::key(a).cmp(&eoc_model::collation::key(b))
        }
        (CellValue::Boolean(a), CellValue::Boolean(b)) => a.cmp(b),
        _ => rank(a).cmp(&rank(b)),
    };
    if descending { order.reverse() } else { order }
}

fn random_value(random: &mut Sequence, row: u32, column: u32) -> Option<CellValue> {
    let n = row + 1;
    Some(match random.below(14) {
        0 => return None,
        1 => CellValue::Number(-0.),
        2..5 => CellValue::Number(f64::from(random.below(9)) - 4.),
        5 => CellValue::Number(f64::from(random.below(1_000)) * -1.5e300),
        6..9 => CellValue::Text(
            ["a", "B", "b", "\u{e9}", "\u{c9}", "10", ""][random.below(7) as usize].into(),
        ),
        9 => CellValue::Boolean(random.below(2) == 0),
        10 => CellValue::Error(["#N/A", "#REF!"][random.below(2) as usize].into()),
        _ if column < 3 => CellValue::Number(f64::from(random.below(3))),
        11 => CellValue::Formula(format!("=$A{n}+B$1+C2")),
        12 => CellValue::Formula(format!("=a{n}*2")),
        _ => CellValue::Formula(format!("=SUM(B{n}:C{n})")),
    })
}

#[test]
fn every_moved_row_carries_the_same_cells_formats_and_formulas_as_a_move_cell_by_cell() {
    for seed in 0..40 {
        let mut random = Sequence(seed);
        let (doc, id) = book(|sheet| {
            for row in 0..260 {
                for column in 0..7 {
                    if let Some(value) = random_value(&mut random, row, column) {
                        sheet.set_value(row, column, value).unwrap();
                    }
                    if random.below(9) == 0 {
                        let code = ["0.0", "0%"][random.below(2) as usize];
                        sheet
                            .set_number_format(row, column, Some(code.into()))
                            .unwrap();
                    }
                }
            }
            let grid = sheet.grid_mut();
            grid.set_number_format(0..300, 1..2, Some("0.000")).unwrap();
            grid.set_number_format(90..140, 3..5, Some("@")).unwrap();
            grid.set_bold(0..300, 0..2, true).unwrap();
            grid.set_bold(70..80, 2..6, true).unwrap();
            grid.set_wrap(100..101, 0..9, true).unwrap();
            grid.set_locked(20..200, 3..4, false).unwrap();
            grid.set_concealed(150..250, 2..4, true).unwrap();
            for (rows, columns, red) in [(0..300, 0..1, 1), (50..61, 0..4, 2), (120..121, 2..9, 3)]
            {
                let look = CellLook {
                    fill: Some(CellFill::Solid([red, 0, 0])),
                    ..CellLook::default()
                };
                grid.set_look(rows, columns, Some(look.into())).unwrap();
            }
        });
        let before = doc.snapshot().unwrap();
        let source = table(before.model(), id).unwrap();
        let range = area(id, 3..240, 1..6);
        let keys = [key(1, seed % 2 == 0), key(2, seed % 3 == 0)];
        let sorted = doc
            .edit(before.version(), |tx| sort_rows(tx, range, &keys))
            .unwrap();
        let mut rows: Vec<u32> = range.rows().collect();
        rows.sort_by(|&a, &b| {
            keys.iter().fold(Ordering::Equal, |order, k| {
                let values = (source.value(a, k.column), source.value(b, k.column));
                order.then_with(|| compare(&values.0, &values.1, k.descending))
            })
        });
        let result = table(sorted.model(), id).unwrap();
        for row in 0..300 {
            for column in 0..9 {
                let inside = contains(range, row, column);
                let old = if inside {
                    rows[(row - range.first_row) as usize]
                } else {
                    row
                };
                let mut value = source.value(old, column);
                if old != row
                    && let CellValue::Formula(text) = &mut value
                {
                    *text =
                        crate::formula::shift(text, i64::from(row) - i64::from(old), 0).unwrap();
                }
                let place = (seed, row, column, old);
                assert_eq!(result.value(row, column), value, "{place:?}");
                let cells = (result.cell(row, column), source.cell(old, column));
                assert_eq!(cells.0.is_some(), cells.1.is_some(), "{place:?}");
                if cells.1.is_some() {
                    assert_eq!(
                        result.number_format(row, column),
                        source.number_format(old, column),
                        "{place:?}"
                    );
                }
                let (new, grid) = (result.grid().unwrap(), source.grid().unwrap());
                assert_eq!(new.is_bold(row, column), grid.is_bold(old, column));
                assert_eq!(new.is_wrapped(row, column), grid.is_wrapped(old, column));
                assert_eq!(new.is_locked(row, column), grid.is_locked(old, column));
                assert_eq!(
                    new.is_concealed(row, column),
                    grid.is_concealed(old, column)
                );
                assert_eq!(new.look(row, column), grid.look(old, column), "{place:?}");
            }
        }
        // The change set names exactly the cells that differ.
        for row in 0..300 {
            for column in 0..9 {
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let cells =
                    [source, result].map(|t| (t.cell(row, column).cloned(), t.value(row, column)));
                if cells[0] != cells[1] {
                    assert!(
                        sorted.changes().cells.contains(&at),
                        "{seed} {row} {column}"
                    );
                }
            }
        }
        let undone = doc.undo(sorted.version()).unwrap();
        assert_eq!(table(undone.model(), id).unwrap(), source);
    }
}

#[test]
fn merged_cells_travel_with_their_rows() {
    let (doc, id) = book(|sheet| {
        for row in 0..200 {
            let value = CellValue::Number(f64::from(200 - row));
            sheet.set_value(row, 0, value).unwrap();
        }
        for row in [5, 70, 150] {
            let cell = Cell {
                column_span: 2,
                text: format!("m{row}"),
                ..Cell::default()
            };
            sheet.set(row, 2, cell).unwrap();
        }
    });
    let before = doc.snapshot().unwrap();
    let range = area(id, 0..200, 0..4);
    let sorted = doc
        .edit(before.version(), |tx| {
            sort_rows(tx, range, &[key(0, false)])
        })
        .unwrap();
    let merged: Vec<_> = table(sorted.model(), id)
        .unwrap()
        .merged_cells()
        .map(|(at, cell)| (at, cell.text.clone()))
        .collect();
    let expected = [(49, "m150"), (129, "m70"), (194, "m5")];
    assert_eq!(
        merged,
        expected.map(|(row, text)| ((row, 2), text.to_owned()))
    );
}
