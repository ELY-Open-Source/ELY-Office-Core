//! Pastes answered by Excel 16.0.20625 through its `Worksheet.Paste`, on 2027-01-01.
use std::collections::BTreeMap;

use eoc_model::{
    CalculatedValue, CellAddress, CellFill, CellLook, CellRange, CellValue, DefinedName, Document,
    ModelError, ObjectId, Snapshot, Transaction,
};
use eoc_table::edit::{configure, merge, set_value};
use eoc_table::organize::{Arriving, CopiedCells, PasteLimits, paste_cells};
use eoc_table::workbook::{add_sheet, new_workbook, rename_sheet, table};

type Result<T = ()> = std::result::Result<T, ModelError>;

fn at(table: ObjectId, name: &str) -> CellAddress {
    let (column, row) = name.split_at(1);
    CellAddress {
        table,
        row: row.parse::<u32>().unwrap() - 1,
        column: u32::from(column.as_bytes()[0] - b'A'),
    }
}

fn area(table: ObjectId, name: &str) -> CellRange {
    let (first, last) = name.split_once(':').unwrap_or((name, name));
    let (first, last) = (at(table, first), at(table, last));
    CellRange {
        table,
        first_row: first.row,
        first_column: first.column,
        row_count: last.row - first.row + 1,
        column_count: last.column - first.column + 1,
    }
}

fn edit(doc: &Document, change: impl FnOnce(&mut Transaction<'_>) -> Result) -> Snapshot {
    let version = doc.snapshot().unwrap().version();
    doc.edit(version, change).unwrap()
}

fn sheets(names: &[&str]) -> (Document, Vec<ObjectId>) {
    let doc = new_workbook().unwrap();
    let first = doc.snapshot().unwrap().model().order()[0];
    let made = edit(&doc, |tx| {
        rename_sheet(tx, first, names[0])?;
        names[1..]
            .iter()
            .try_for_each(|n| add_sheet(tx, n).map(drop))
    });
    let ids = made.model().order().to_vec();
    (doc, ids)
}

fn name(row: u32, column: u32) -> String {
    format!("{}{}", char::from(b'A' + column as u8), row + 1)
}

/// Every cell with its merge, and a star for a filled one.
fn shown(snapshot: &Snapshot, sheet: ObjectId, name_of: &str) -> String {
    let content = table(snapshot.model(), sheet).unwrap();
    let range = area(sheet, name_of);
    let mut parts = Vec::new();
    for row in range.first_row..range.first_row + range.row_count {
        for column in range.first_column..range.first_column + range.column_count {
            let mut text = match content.value(row, column) {
                CellValue::Number(number) => number.to_string(),
                CellValue::Text(text) | CellValue::Formula(text) => text,
                _ => String::new(),
            };
            let merge = content.merged_cells().find(|((r, c), cell)| {
                (*r..r + cell.row_span).contains(&row)
                    && (*c..c + cell.column_span).contains(&column)
            });
            if let Some(((r, c), cell)) = merge {
                let last = name(r + cell.row_span - 1, c + cell.column_span - 1);
                text += &format!("{{{}:{last}}}", name(r, c));
            }
            let look = content.grid().and_then(|grid| grid.look(row, column));
            if look.is_some_and(|look| look.fill.is_some()) {
                text.push('*');
            }
            parts.push(text);
        }
    }
    parts.join("|")
}

const MERGED: &str = "can't do that to a merged cell";

/// What is copied, the merge in the target, the selection, and what Excel shows then.
const MERGES: [(&str, &str, &str, &str, &str); 21] = [
    (
        "G1",
        "B2:C3",
        "B2:C3",
        "||||||one{B2:C3}|{B2:C3}||||{B2:C3}|{B2:C3}||||||||||||",
        "B2:C3",
    ),
    (
        "G1",
        "B2:C3",
        "A1:D4",
        "one*|one*|one*|one*||one*|one*|one*|one*||one*|one*|one*|one*||one*|one*|one*|one*||||||",
        "A1:D4",
    ),
    (
        "G1",
        "B2:C3",
        "A1:C4",
        "one*|one*|one*|||one*|one*|one*|||one*|one*|one*|||one*|one*|one*|||||||",
        "A1:C4",
    ),
    (
        "Data!A1:B2",
        "B2:C3",
        "B2:C3",
        "||||||11|12||||21|22||||||||||||",
        "B2:C3",
    ),
    (
        "Data!A1:C3",
        "B2:C3",
        "A1",
        "11|12|13|||21|22|23|||31|32|33||||||||||||",
        "A1:C3",
    ),
    ("Data!A1:B2", "B2:C3", "A1", MERGED, ""),
    (
        "Data!A1",
        "B2:C2",
        "B2:C2",
        "||||||11{B2:C2}|{B2:C2}|||||||||||||||||",
        "B2:C2",
    ),
    (
        "Data!A1:B1",
        "B2:C3",
        "B2:C3",
        "||||||11|12||||11|12||||||||||||",
        "B2:C3",
    ),
    (
        "Data!A1:A2",
        "B2:C3",
        "B2:C3",
        "||||||11|11||||21|21||||||||||||",
        "B2:C3",
    ),
    ("Data!A1:A3", "B2:C3", "B2:C3", MERGED, ""),
    (
        "A1:B2",
        "B2:C3",
        "B2:C3",
        "||||||big{B2:C3}|{B2:C3}||||{B2:C3}|{B2:C3}||||||||||||",
        "B2:C3",
    ),
    ("A1:B2", "B2:D4", "B2:D4", MERGED, ""),
    ("A1:B2", "B2:C3", "A1", MERGED, ""),
    (
        "D1:E1",
        "B2:C3",
        "B2:C3",
        "||||||wide{B2:C2}|{B2:C2}||||wide{B3:C3}|{B3:C3}||||||||||||",
        "B2:C3",
    ),
    (
        "Data!A1",
        "",
        "B2:C4",
        "||||||11|11||||11|11||||11|11|||||||",
        "B2:C4",
    ),
    (
        "Data!A1:B1",
        "",
        "A1:D4",
        "11|12|11|12||11|12|11|12||11|12|11|12||11|12|11|12||||||",
        "A1:D4",
    ),
    (
        "Data!A1:B1",
        "",
        "A1:C2",
        "11|12|||||||||||||||||||||||",
        "A1:B1",
    ),
    (
        "Data!A1:B2",
        "",
        "B2",
        "||||||11|12||||21|22||||||||||||",
        "B2:C3",
    ),
    (
        "A1:B2",
        "",
        "A1:D4",
        "big{A1:B2}|{A1:B2}|big{C1:D2}|{C1:D2}||{A1:B2}|{A1:B2}|{C1:D2}|{C1:D2}||big{A3:B4}|{A3:B4}|big{C3:D4}|{C3:D4}||{A3:B4}|{A3:B4}|{C3:D4}|{C3:D4}||||||",
        "A1:D4",
    ),
    (
        "Data!A1:D4",
        "B2:C3",
        "A1",
        "11|12|13|14||21|22|23|24||31|32|33|34||41|42|43|44||||||",
        "A1:D4",
    ),
    (
        "Data!F12",
        "",
        "F12:G13",
        "=A1*2|=B1*2|=A2*2|=B2*2",
        "F12:G13",
    ),
];

/// A copied range, the selection and the cells that Excel 16.0.20625 fills, as rows and columns.
const SIZES: [[(u32, u32); 3]; 22] = [
    [(2, 3), (4, 1), (4, 3)],
    [(2, 3), (4, 2), (2, 3)],
    [(2, 3), (4, 3), (4, 3)],
    [(2, 3), (4, 4), (2, 3)],
    [(2, 3), (4, 5), (2, 3)],
    [(2, 3), (3, 1), (2, 3)],
    [(2, 3), (1, 6), (2, 6)],
    [(2, 3), (1, 4), (2, 3)],
    [(2, 3), (6, 6), (6, 6)],
    [(2, 3), (3, 6), (2, 3)],
    [(2, 3), (3, 3), (2, 3)],
    [(1, 3), (4, 1), (4, 3)],
    [(1, 3), (4, 2), (1, 3)],
    [(3, 1), (1, 4), (3, 4)],
    [(3, 1), (2, 4), (3, 1)],
    [(3, 2), (2, 4), (3, 2)],
    [(3, 2), (1, 4), (3, 4)],
    [(3, 2), (4, 4), (3, 2)],
    [(3, 2), (4, 1), (3, 2)],
    [(2, 2), (3, 3), (2, 2)],
    [(2, 2), (1, 3), (2, 2)],
    [(2, 2), (4, 3), (2, 2)],
];

#[test]
fn a_selection_takes_a_copied_range_as_often_as_in_excel() {
    for [(rows, columns), selected, filled] in SIZES {
        let (doc, ids) = sheets(&["Data"]);
        let source = edit(&doc, |tx| {
            set_value(tx, at(ids[0], "A1"), CellValue::Number(1.))
        });
        let range = |first, (row_count, column_count)| CellRange {
            table: ids[0],
            first_row: first,
            first_column: first,
            row_count,
            column_count,
        };
        let copied = CopiedCells {
            source: &source,
            range: range(0, (rows, columns)),
            address: None,
            above: Arriving::default(),
        };
        let limits = PasteLimits {
            cells: 100,
            links: false,
        };
        let pasted = paste_cells(&doc, source.version(), copied, range(9, selected), limits);
        assert_eq!(
            pasted.ok().unwrap().area,
            range(9, filled),
            "{rows}x{columns} on {selected:?}"
        );
    }
}

#[test]
fn merged_targets_and_larger_selections_take_cells_as_in_excel() {
    let (from, ids) = sheets(&["Data", "Guarded"]);
    let (data, guarded) = (ids[0], ids[1]);
    let source = edit(&from, |tx| {
        for row in 0..4 {
            for column in 0..4 {
                let value = CellValue::Number(f64::from(10 * (row + 1) + column + 1));
                let cell = CellAddress {
                    table: data,
                    row,
                    column,
                };
                set_value(tx, cell, value)?;
            }
        }
        set_value(tx, at(data, "F12"), CellValue::Formula("=A1*2".into()))?;
        for (cell, text) in [("A1", "big"), ("D1", "wide"), ("G1", "one")] {
            set_value(tx, at(guarded, cell), CellValue::Text(text.into()))?;
        }
        merge(tx, area(guarded, "A1:B2"))?;
        merge(tx, area(guarded, "D1:E1"))?;
        let look = CellLook {
            fill: Some(CellFill::Solid([255, 255, 0])),
            ..CellLook::default()
        };
        configure(tx, guarded, |grid| {
            grid.set_look(0..1, 6..7, Some(look.into()))
        })
    });
    for (copied, merged, selected, expected, place) in MERGES {
        let (to, ids) = sheets(&["Merge"]);
        let sheet = ids[0];
        let before = edit(&to, |tx| {
            if merged.is_empty() {
                return Ok(());
            }
            set_value(tx, at(sheet, &merged[..2]), CellValue::Text("old".into()))?;
            merge(tx, area(sheet, merged))
        });
        let range = match copied.strip_prefix("Data!") {
            Some(cells) => area(data, cells),
            None => area(guarded, copied),
        };
        let copied_cells = CopiedCells {
            source: &source,
            range,
            address: None,
            above: Arriving::default(),
        };
        let limits = PasteLimits {
            cells: 100,
            links: false,
        };
        let case = format!("{copied} on {selected} over {merged}");
        let pasted = paste_cells(
            &to,
            before.version(),
            copied_cells,
            area(sheet, selected),
            limits,
        );
        if expected == MERGED {
            assert_eq!(
                pasted.err(),
                Some(ModelError::InvalidRange(area(sheet, merged))),
                "{case}"
            );
            assert_eq!(to.snapshot().unwrap().version(), before.version());
            continue;
        }
        let pasted = pasted.ok().unwrap();
        let (next, filled) = (pasted.snapshot, pasted.area);
        let window = if selected.starts_with('F') {
            "F12:G13"
        } else {
            "A1:E5"
        };
        assert_eq!(shown(&next, sheet, window), expected, "{case}");
        assert_eq!(filled, area(sheet, place), "{case}");
        let undone = to.undo(next.version()).unwrap();
        assert_eq!(undone.content_id(), before.content_id(), "{case}");
    }
}

/// A formula in F12 of the source, the cell of the paste, and what Excel writes there. The source
/// workbook is the link 1.
const FOREIGN: [(&str, &str, &str); 23] = [
    ("=A1*2", "F12", "=A1*2"),
    ("=A1*2", "E14", "=#REF!*2"),
    ("=$A$1*2", "E14", "=$A$1*2"),
    ("='Other Sheet'!B3", "F12", "='[1]Other Sheet'!B3"),
    ("='Other Sheet'!B3", "E14", "='[1]Other Sheet'!A5"),
    ("=Data!A1", "F12", "=[1]Data!A1"),
    (
        "=SUM(A1:B2)+'Other Sheet'!$B$3",
        "F12",
        "=SUM(A1:B2)+'[1]Other Sheet'!$B$3",
    ),
    (
        "=SUM(A1:B2)+'Other Sheet'!$B$3",
        "E14",
        "=SUM(#REF!)+'[1]Other Sheet'!$B$3",
    ),
    ("=F1", "E14", "=E3"),
    ("=D12", "E14", "=C14"),
    ("=LAMBDA(a,a+1)(2)", "E14", "=LAMBDA(a,a+1)(2)"),
    ("=SUM(A:A)", "F12", "=SUM(A:A)"),
    ("=SUM(A:A)", "E14", "=SUM(#REF!)"),
    ("=INDIRECT(\"A1\")", "E14", "=INDIRECT(\"A1\")"),
    ("=SUM(Data!$A$1:$A$2)", "G12", "=SUM([1]Data!$A$1:$A$2)"),
    ("=Data!1:1", "G12", "=[1]Data!1:1"),
    ("=Nm", "G12", "=Nm"),
    ("=Far", "G12", "=Far"),
    ("=Num", "G12", "=Num"),
    ("=Chain", "G12", "=Chain"),
    ("=Loc", "G12", "=Loc"),
    ("=Has", "G12", "=Has"),
    ("=Missing1", "G12", "=Missing1"),
];

#[test]
fn foreign_formulas_keep_their_cells_and_link_to_other_sheets_as_in_excel() {
    for (formula, place, expected) in FOREIGN {
        let (from, ids) = sheets(&["Data", "Other Sheet"]);
        let data = ids[0];
        let source = edit(&from, |tx| {
            for (sheet, name, formula) in [
                (None, "Nm", "=Data!$A$1"),
                (None, "Far", "='Other Sheet'!$B$3"),
                (None, "Num", "=5"),
                (None, "Chain", "=Nm+Num"),
                (None, "Has", "=Data!$A$1"),
                (Some(data), "Loc", "=Data!$A$2"),
            ] {
                tx.set_defined_name(DefinedName {
                    sheet,
                    name: name.into(),
                    formula: formula.into(),
                })?;
            }
            set_value(tx, at(data, "F12"), CellValue::Formula(formula.into()))
        });
        let (to, ids) = sheets(&["Sheet9"]);
        let sheet = ids[0];
        let before = edit(&to, |tx| {
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: "Has".into(),
                formula: "=99".into(),
            })
        });
        let copied = CopiedCells {
            source: &source,
            range: area(data, "F12"),
            address: Some("Src%20one.xlsx"),
            above: Arriving::default(),
        };
        let limits = PasteLimits {
            cells: 1,
            links: true,
        };
        let pasted = paste_cells(&to, before.version(), copied, area(sheet, place), limits);
        let next = pasted.ok().unwrap().snapshot;
        let model = next.model();
        let content = table(model, sheet).unwrap();
        let cell = at(sheet, place);
        assert_eq!(
            content.formula(cell.row, cell.column),
            Some(expected),
            "{formula}"
        );

        let names = model.defined_names().map(|entry| {
            let scope = if entry.sheet == Some(sheet) {
                "Sheet9!"
            } else {
                ""
            };
            format!("{scope}{} {}", entry.name, entry.formula)
        });
        let mut names: Vec<_> = names.filter(|name| name != "Has =99").collect();
        names.sort();
        let wanted: &[&str] = match formula {
            "=Nm" => &["Nm =Sheet9!$A$1"],
            "=Far" => &["Far ='[1]Other Sheet'!$B$3"],
            "=Num" => &["Num =5"],
            "=Chain" => &["Chain =Nm+Num", "Nm =Sheet9!$A$1", "Num =5"],
            "=Loc" => &["Sheet9!Loc =Sheet9!$A$2"],
            _ => &[],
        };
        assert_eq!(names, wanted, "{formula}");
        let links: Vec<_> = model.workbook_links().collect();
        let linked = expected.contains("[1]") || formula == "=Far";
        assert_eq!(
            links,
            if linked {
                vec![("1", "Src%20one.xlsx")]
            } else {
                vec![]
            }
        );
    }
}

/// The values that Excel stores in the link of its own file after these pastes.
#[test]
fn a_link_keeps_the_cells_that_pasted_formulas_read() {
    let (from, ids) = sheets(&["Data", "Other Sheet"]);
    let (data, other) = (ids[0], ids[1]);
    let number = |n: f64| CellValue::Number(n);
    let source = edit(&from, |tx| {
        set_value(tx, at(data, "A1"), number(11.))?;
        set_value(tx, at(data, "A2"), number(21.))?;
        set_value(tx, at(data, "C9"), number(99.))?;
        set_value(tx, at(other, "B3"), number(7.))?;
        tx.set_defined_name(DefinedName {
            sheet: None,
            name: "Far".into(),
            formula: "='other sheet'!$B$3".into(),
        })?;
        let formulas = ["=SUM(Data!$A$1:$A$2)", "=Far", "=Data!A1:A2"];
        for (row, formula) in (20..).zip(formulas) {
            let cell = CellAddress {
                table: data,
                row,
                column: 5,
            };
            set_value(tx, cell, CellValue::Formula(formula.into()))?;
        }
        Ok(())
    });
    let (to, ids) = sheets(&["Sheet9"]);
    let sheet = ids[0];
    let paste = |source: &Snapshot, range, place: &str| {
        let copied = CopiedCells {
            source,
            range,
            address: Some("Src%20one.xlsx"),
            above: Arriving::default(),
        };
        let limits = PasteLimits {
            cells: 9,
            links: true,
        };
        let version = to.snapshot().unwrap().version();
        paste_cells(&to, version, copied, area(sheet, place), limits)
            .ok()
            .unwrap()
            .snapshot
    };
    let next = paste(&source, area(data, "F21:F23"), "G21");
    let cells = next.model().linked_cells("1").unwrap();
    let n = CalculatedValue::Number;
    let expected = BTreeMap::from([
        (
            "Data".to_owned(),
            BTreeMap::from([((0, 0), n(11.)), ((1, 0), n(21.))]),
        ),
        ("Other Sheet".to_owned(), BTreeMap::from([((2, 1), n(7.))])),
    ]);
    assert_eq!(**cells, expected);

    // A cell without a known result would look empty, so this link keeps no copy of it.
    let late = edit(&from, |tx| {
        set_value(tx, at(other, "D1"), CellValue::Formula("=1+1".into()))?;
        let formula = CellValue::Formula("='Other Sheet'!$D$1".into());
        set_value(tx, at(data, "F21"), formula)
    });
    let next = paste(&late, area(data, "F21"), "A1");
    assert_eq!(**next.model().linked_cells("1").unwrap(), expected);
    let undone = to.undo(next.version()).unwrap();
    let undone = to.undo(undone.version()).unwrap();
    assert!(undone.model().linked_cells("1").is_none());
}
