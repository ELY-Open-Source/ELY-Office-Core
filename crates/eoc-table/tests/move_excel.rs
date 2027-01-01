//! What becomes of references when their cells move or turn, answered by Excel.
use eoc_model::{
    CellAddress, CellRange, CellValue, DefinedName, Document, ModelError, ObjectId, Transaction,
};
use eoc_table::edit::set_value;
use eoc_table::formula::transpose;
use eoc_table::organize::{Paste, PasteOptions, paste_special};
use eoc_table::remap::move_range;
use eoc_table::workbook::{add_sheet, new_workbook, rename_sheet, table};

const MOVES: &str = include_str!("excel/moves.tsv");
const TRANSPOSED: &str = include_str!("excel/transposed.tsv");

fn rows<const N: usize>(text: &str) -> impl Iterator<Item = [&str; N]> {
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    lines.map(|line| {
        let fields: Vec<_> = line.split('\t').collect();
        fields.try_into().unwrap()
    })
}

fn place(name: &str) -> (u32, u32) {
    let digits = name.find(|c: char| c.is_ascii_digit()).unwrap();
    let letters = name[..digits].bytes();
    let column = letters.fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1);
    (name[digits..].parse::<u32>().unwrap() - 1, column - 1)
}

fn area(table: ObjectId, name: &str) -> CellRange {
    let (first, last) = name.split_once(':').unwrap_or((name, name));
    let (first, last) = (place(first), place(last));
    CellRange {
        table,
        first_row: first.0,
        first_column: first.1,
        row_count: last.0 - first.0 + 1,
        column_count: last.1 - first.1 + 1,
    }
}

fn at(table: ObjectId, name: &str) -> CellAddress {
    let (row, column) = place(name);
    CellAddress { table, row, column }
}

fn book(
    change: impl FnOnce(&mut Transaction<'_>, [ObjectId; 3]) -> Result<(), ModelError>,
) -> (Document, [ObjectId; 3]) {
    let doc = new_workbook().unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let mut ids = [first; 3];
    doc.edit(start.version(), |tx| {
        rename_sheet(tx, first, "S")?;
        ids = [first, add_sheet(tx, "O")?, add_sheet(tx, "Z")?];
        change(tx, ids)
    })
    .unwrap();
    (doc, ids)
}

#[test]
fn ranges_follow_moved_cells_as_in_excel() {
    let mut count = 0;
    for [moved, to, expected] in rows(MOVES) {
        let (doc, [source, other, reader]) = book(|tx, [_, _, reader]| {
            for (name, formula) in [("A1", "=SUM(S!J10:N15)"), ("A2", "=SUM(S!$J$10:$N$15)")] {
                set_value(tx, at(reader, name), CellValue::Formula(formula.into()))?;
            }
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "Whole".into(),
                formula: "=S!$J$10:$N$15".into(),
            })
        });
        let target = match to.strip_prefix("O!") {
            Some(to) => at(other, to),
            None => at(source, to),
        };
        let version = doc.snapshot().unwrap().version();
        let next = doc
            .edit(version, |tx| move_range(tx, area(source, moved), target))
            .unwrap();
        let plain = |text: &str| text.replace(['$', '\''], "").replace("S!", "");
        let cells = table(next.model(), reader).unwrap();
        for row in 0..2 {
            let found = plain(cells.formula(row, 0).unwrap());
            assert_eq!(found, format!("=SUM({expected})"), "{moved} to {to}");
        }
        let name = next.model().defined_name(None, "Whole").unwrap();
        assert_eq!(
            plain(&name.formula),
            format!("={expected}"),
            "{moved} to {to}"
        );
        // A move of empty cells that no edge belongs to leaves nothing to undo.
        if expected != "J10:N15" {
            let undone = doc.undo(next.version()).unwrap();
            let cells = table(undone.model(), reader).unwrap();
            assert_eq!(cells.formula(0, 0), Some("=SUM(S!J10:N15)"));
        }
        count += 1;
    }
    assert!(count > 200, "{count}");
}

#[test]
fn overwritten_cells_leave_an_error_and_the_moved_ones_their_references() {
    // D2:D13 holds amounts, and F reads D and E of its row.
    let sheet = |change: fn(&mut Transaction<'_>, ObjectId) -> Result<(), ModelError>| {
        let (doc, [id, ..]) = book(|tx, [id, ..]| {
            for row in 1..13 {
                let cell = |column| CellAddress {
                    table: id,
                    row,
                    column,
                };
                set_value(tx, cell(3), CellValue::Number(f64::from(row)))?;
                set_value(tx, cell(4), CellValue::Number(2.))?;
                let formula = format!("=D{0}*E{0}", row + 1);
                set_value(tx, cell(5), CellValue::Formula(formula))?;
            }
            for (name, formula) in [("K1", "=MAX($D$2:$D$13)"), ("K2", "=D5+$D$6")] {
                set_value(tx, at(id, name), CellValue::Formula(formula.into()))?;
            }
            Ok(())
        });
        let version = doc.snapshot().unwrap().version();
        let next = doc.edit(version, |tx| change(tx, id)).unwrap();
        ["F2", "F4", "F6", "F8", "K1", "K2"].map(|name| {
            let (row, column) = place(name);
            let cells = table(next.model(), id).unwrap();
            cells.formula(row, column).unwrap().to_owned()
        })
    };
    let over = sheet(|tx, id| move_range(tx, area(id, "E2:E13"), at(id, "D2")));
    let expected = [
        "=#REF!*D2",
        "=#REF!*D4",
        "=#REF!*D6",
        "=#REF!*D8",
        "=MAX(#REF!)",
        "=#REF!+#REF!",
    ];
    assert_eq!(over, expected);
    let down = sheet(|tx, id| move_range(tx, area(id, "D2:D5"), at(id, "D4")));
    let expected = [
        "=D4*E2",
        "=D6*E4",
        "=#REF!*E6",
        "=D8*E8",
        "=MAX($D$4:$D$13)",
        "=D7+#REF!",
    ];
    assert_eq!(down, expected);
}

#[test]
fn transposed_formulas_turn_their_relative_references_as_in_excel() {
    let mut count = 0;
    for [from, formula, to, expected] in rows(TRANSPOSED) {
        // Excel wraps an offset that is longer than the other axis, and the cell it then names has
        // nothing to do with the one that was meant.
        if formula == "=XFD1" || formula == "=A1048576" {
            continue;
        }
        let found = transpose(formula, place(from), place(to)).unwrap();
        let expected = expected
            .replace("O!#REF!", "#REF!")
            .replace("S!#REF!", "#REF!");
        assert_eq!(found, expected, "{formula} from {from} to {to}");
        count += 1;
    }
    assert!(count > 100, "{count}");

    let (doc, [id, ..]) = book(|tx, [id, ..]| {
        for (name, formula) in [("D10", "=A1"), ("E10", "=D10+1"), ("D11", "=D10*2")] {
            set_value(tx, at(id, name), CellValue::Formula(formula.into()))?;
        }
        set_value(
            tx,
            at(id, "E11"),
            CellValue::Formula("=SUM(D10:E10)".into()),
        )
    });
    let options = PasteOptions {
        paste: Paste::Formulas,
        transpose: true,
        skip_blanks: false,
    };
    let source = doc.snapshot().unwrap();
    let next = paste_special(
        &doc,
        &source,
        area(id, "D10:E11"),
        at(id, "J20"),
        options,
        4,
    )
    .unwrap();
    let cells = table(next.model(), id).unwrap();
    let found = ["J20", "K20", "J21", "K21"].map(|name| {
        let (row, column) = place(name);
        cells.formula(row, column).unwrap()
    });
    assert_eq!(found, ["=A17", "=J20*2", "=J20+1", "=SUM(J20:J21)"]);
}
