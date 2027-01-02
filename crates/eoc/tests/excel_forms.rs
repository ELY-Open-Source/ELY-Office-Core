//! Formulas typed into EOC reach the file in the form that Excel gives them. Excel 16.0.20625 answered in
//! tests/functions/excel-forms.tsv. With EOC_FORMS the workbooks are printed as hex with the formulas that belong into
//! each cell, and bench/office/excel_forms.ps1 compares them with the same formulas typed into Excel.
use std::io::{Cursor, Read, Write};
use std::ops::Range;

use eoc::model::{
    CalculatedValue, CellAddress, CellKind, CellRange, CellValue, Condition, ConditionalRule,
    ConditionalStyle, Document, Format, Model, ModelError, ObjectId, RuleKind, SheetRule, Snapshot,
    TableTotal, Transaction, ValidationKind, ValidationRule,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::{Axis, Resize, fill, merge, resize, set_value};
use eoc::table::eval::Context;
use eoc::table::organize::{Arriving, CopiedCells, PasteLimits, paste_cells};
use eoc::table::remap::{SortKey, copy_range, move_range, sort_rows};
use eoc::table::rules::{insert, replace};
use eoc::table::workbook::{add_sheet, copy_sheet, define_name, move_sheet, rename_sheet};
use eoc::table::{formula, structured};
use eoc::{Conformance, DocumentApp, OdfVersion, SaveTarget, Session};

const ANSWERS: &str = include_str!("../../../tests/functions/excel-forms.tsv");
const CONTEXT: Context = Context {
    now: 46_000.0,
    seed: 1,
    cell_limit: 65_536,
};

fn print(name: &str, saved: &[u8], cells: impl Iterator<Item = (CellAddress, String)>) {
    if std::env::var_os("EOC_FORMS").is_none() {
        return;
    }
    let hex: String = saved.iter().map(|byte| format!("{byte:02x}")).collect();
    println!("BOOK\t{name}\t{hex}");
    for (at, source) in cells {
        println!("CELL\t{name}\t{}\t{}\t{source}", at.row + 1, at.column + 1);
    }
}

fn sheet_text(saved: &[u8], index: usize) -> String {
    part(saved, &format!("xl/worksheets/sheet{index}.xml"))
}

fn part(saved: &[u8], path: &str) -> String {
    let mut text = String::new();
    zip::ZipArchive::new(Cursor::new(saved))
        .unwrap()
        .by_name(path)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

const ARRAYS: [&str; 6] = [
    "=SUM($A$1:$A$3*$B$1:$B$3)",
    "=MAX(IF($A$1:$A$3<3,$B$1:$B$3))",
    "=SUM(1/COUNTIF($A$1:$A$3,$A$1:$A$3))",
    "=LAMBDA(x,y,x*10+y)(2,3)",
    "=INDEX($B$1:$B$3,MATCH(1,($A$1:$A$3=2)*($B$1:$B$3=20),0))",
    "=SUM(LEN($A$1:$A$3))",
];
const PLAIN: [&str; 2] = ["=SUM($A$1:$A$3)", "=SUMPRODUCT($A$1:$A$3,$B$1:$B$3)"];

/// The element of a cell, whatever the order of its attributes is.
fn cell(text: &str, name: &str) -> Range<usize> {
    let named = text.find(&format!(r#" r="{name}""#)).unwrap();
    let start = text[..named].rfind('<').unwrap();
    start..start + text[start..].find("</c>").unwrap() + 4
}

/// Each formula is stored as an array wherever an edit puts it, and the formulas in between stay plain.
#[test]
fn moved_copied_filled_and_sorted_formulas_keep_their_form() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let sheet = doc.snapshot().unwrap().model().order()[0];
    let at = |row: u32, column: u32| CellAddress {
        table: sheet,
        row,
        column,
    };
    let area = |row: u32, column: u32, rows: u32, columns: u32| CellRange {
        table: sheet,
        first_row: row,
        first_column: column,
        row_count: rows,
        column_count: columns,
    };
    let change = |apply: &dyn Fn(&mut Transaction<'_>) -> Result<(), ModelError>| {
        let version = doc.snapshot().unwrap().version();
        doc.edit(version, apply).unwrap()
    };
    let formula = |source: &str| CellValue::Formula(source.into());
    change(&|tx| {
        for row in 0..3 {
            let number = f64::from(row + 1);
            set_value(tx, at(row, 0), CellValue::Number(number))?;
            set_value(tx, at(row, 1), CellValue::Number(number * 10.0))?;
        }
        // Column D is typed and then filled, copied, pasted and moved.
        for (row, source) in (0..).zip(ARRAYS.iter().chain(&PLAIN)) {
            set_value(tx, at(row, 3), formula(source))?;
            set_value(tx, at(row, 7), formula(source))?;
            // For sorting, with the largest key first.
            set_value(tx, at(20 + row, 3), CellValue::Number(f64::from(row)))?;
            set_value(tx, at(20 + row, 4), formula(source))?;
        }
        fill(tx, area(0, 3, 8, 1), area(0, 4, 8, 1), 99)?;
        copy_range(tx, area(0, 3, 8, 1), at(0, 5))?;
        move_range(tx, area(0, 7, 8, 1), at(0, 8))?;
        let key = SortKey {
            column: 3,
            descending: true,
        };
        sort_rows(tx, area(20, 3, 8, 2), &[key])?;
        // A merged cell and the column of a table.
        merge(tx, area(10, 3, 1, 2))?;
        set_value(tx, at(10, 3), formula(ARRAYS[0]))?;
        for (column, title) in [(10, "n"), (11, "m")] {
            set_value(tx, at(0, column), CellValue::Text(title.into()))?;
        }
        for row in 1..4 {
            set_value(tx, at(row, 10), CellValue::Number(row.into()))?;
        }
        structured::create(tx, area(0, 10, 4, 2), "Rows")?;
        set_value(tx, at(1, 11), formula(ARRAYS[0]))
    });
    let before = doc.snapshot().unwrap();
    let copied = CopiedCells {
        source: &before,
        range: area(0, 3, 8, 1),
        address: None,
        above: Arriving::default(),
    };
    let limits = PasteLimits {
        cells: 99,
        excel: false,
    };
    paste_cells(doc, before.version(), copied, area(0, 6, 1, 1), limits).unwrap();
    // One row below the numbers and one between them, which the references follow.
    change(&|tx| resize(tx, sheet, Axis::Rows, 15, 1, Resize::Insert));
    let edited = change(&|tx| resize(tx, sheet, Axis::Columns, 2, 1, Resize::Insert));
    let calculated = Calculator::default()
        .calculate(doc, edited.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let saved = session.encode(&calculated, SaveTarget::NewFile).unwrap();
    let table = eoc::table::workbook::table(calculated.model(), sheet).unwrap();
    let cells: Vec<_> = table
        .indexed_cells(CellKind::Formula)
        .map(|(row, column)| {
            let source = table.formula(row, column).unwrap().to_owned();
            (at(row, column), source)
        })
        .collect();
    print("moved", &saved, cells.iter().cloned());
    assert_eq!(cells.len(), 6 * 8 + 1 + 3);
    let text = sheet_text(&saved, 1);
    for (at, source) in &cells {
        let name = format!("{}{}", char::from(b'A' + at.column as u8), at.row + 1);
        let cell = &text[cell(&text, &name)];
        let stored = cell.contains(r#" cm=""#) && cell.contains(r#"t="array""#);
        assert_eq!(stored, !PLAIN.contains(&source.as_str()), "{name} {cell}");
        let result = calculated.confirmed_result(*at);
        let expected = match source.as_str() {
            source if source == ARRAYS[0] => 140.0,
            source if source == ARRAYS[3] => 23.0,
            _ => continue,
        };
        assert_eq!(result, Some(&CalculatedValue::Number(expected)), "{name}");
    }
    // What Excel finds in an older file stays as it is when nobody changes the formula.
    let old = br#"<f>SUM(A1:A3*B1:B3)</f>"#;
    let opened = replaced(&saved, "xl/worksheets/sheet1.xml", &|text: &str| {
        let Range { start, end } = cell(text, "E1");
        let plain = std::str::from_utf8(old).unwrap();
        format!(
            r#"{}<c r="E1">{plain}<v>10</v></c>{}"#,
            &text[..start],
            &text[end..]
        )
    });
    let mut again = Session::default();
    let id = again.open_bytes(&opened).unwrap();
    let doc = again.document(id).unwrap();
    let state = doc.snapshot().unwrap();
    let sheet = state.model().order()[0];
    let typed = doc
        .edit(state.version(), |tx| {
            let other = CellAddress {
                table: sheet,
                row: 30,
                column: 0,
            };
            set_value(tx, other, CellValue::Number(1.0))
        })
        .unwrap();
    let state = Calculator::default()
        .calculate(doc, typed.version(), Command::Full, CONTEXT)
        .unwrap()
        .snapshot;
    let text = sheet_text(&again.encode(&state, SaveTarget::NewFile).unwrap(), 1);
    let cell = &text[cell(&text, "E1")];
    assert!(
        cell.contains("<f>SUM(A1:A3*B1:B3)</f>") && !cell.contains("cm="),
        "{cell}"
    );
}

/// A workbook with such formulas takes every change of its worksheets, and the formulas keep their form.
#[test]
fn arrays_stay_arrays_when_worksheets_are_moved_added_copied_renamed_and_removed() {
    type Edit = fn(&mut Transaction<'_>, ObjectId, ObjectId) -> Result<(), ModelError>;
    const CHANGES: [(&str, usize, Edit); 5] = [
        ("moved", 1, |tx, first, _| move_sheet(tx, first, 1)),
        ("added", 1, |tx, _, _| add_sheet(tx, "More").map(drop)),
        ("copied", 2, |tx, first, _| {
            copy_sheet(tx, first, "Copy").map(drop)
        }),
        ("renamed", 1, |tx, first, _| {
            rename_sheet(tx, first, "Other name")
        }),
        ("removed", 1, |tx, _, second| tx.remove(second).map(drop)),
    ];
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut session = Session::default();
        let id = session.create(DocumentApp::Table.ooxml(class)).unwrap();
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let sheet = start.model().order()[0];
        let made = doc
            .edit(start.version(), |tx| {
                add_sheet(tx, "Second")?;
                let at = |row: u32, column: u32| CellAddress {
                    table: sheet,
                    row,
                    column,
                };
                for row in 0..3 {
                    let number = f64::from(row + 1);
                    set_value(tx, at(row, 0), CellValue::Number(number))?;
                    set_value(tx, at(row, 1), CellValue::Number(number * 10.0))?;
                }
                for (row, source) in (0..).zip(ARRAYS.iter().chain(&PLAIN)) {
                    set_value(tx, at(row, 3), CellValue::Formula((*source).into()))?;
                }
                Ok(())
            })
            .unwrap();
        let state = Calculator::default()
            .calculate(doc, made.version(), Command::Rebuild, CONTEXT)
            .unwrap()
            .snapshot;
        let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
        for (name, sheets, change) in CHANGES {
            let mut next = Session::default();
            let id = next.open_bytes(&saved).unwrap();
            let doc = next.document(id).unwrap();
            let opened = doc.snapshot().unwrap();
            let order = opened.model().order().to_vec();
            let changed = doc
                .edit(opened.version(), |tx| change(tx, order[0], order[1]))
                .unwrap();
            let state = Calculator::default()
                .calculate(doc, changed.version(), Command::Rebuild, CONTEXT)
                .unwrap()
                .snapshot;
            let bytes = next.encode(&state, SaveTarget::NewFile).unwrap();
            let mut arrays = 0;
            let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
            for index in 0..archive.len() {
                let mut file = archive.by_index(index).unwrap();
                let path = file.name().unwrap().into_owned();
                if path.starts_with("xl/worksheets/sheet") {
                    let mut text = String::new();
                    file.read_to_string(&mut text).unwrap();
                    arrays += text.matches(r#"t="array""#).count();
                    assert_eq!(
                        text.matches(" cm=").count(),
                        text.matches(r#"t="array""#).count()
                    );
                }
            }
            assert_eq!(arrays, 6 * sheets, "{name}");
            let mut last = Session::default();
            let id = last.open_bytes(&bytes).unwrap();
            let doc = last.document(id).unwrap();
            let opened = doc.snapshot().unwrap();
            let state = Calculator::default()
                .calculate(doc, opened.version(), Command::Rebuild, CONTEXT)
                .unwrap()
                .snapshot;
            let mut found = 0;
            for &sheet in state.model().order() {
                let at = CellAddress {
                    table: sheet,
                    row: 0,
                    column: 3,
                };
                if let Some(result) = state.confirmed_result(at) {
                    assert_eq!(result, &CalculatedValue::Number(140.0), "{name}");
                    found += 1;
                }
            }
            assert_eq!(found, sheets, "{name}");
        }
    }
}

/// A plain formula of ODS picks single values too, so the same formulas are stored as a matrix of one cell.
#[test]
fn an_ods_file_holds_the_same_formulas_as_matrices_and_keeps_them_editable() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.odf(OdfVersion::V1_4))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let edited = doc
        .edit(start.version(), |tx| {
            let at = |row: u32, column: u32| CellAddress {
                table: sheet,
                row,
                column,
            };
            for row in 0..3 {
                let number = f64::from(row + 1);
                set_value(tx, at(row, 0), CellValue::Number(number))?;
                set_value(tx, at(row, 1), CellValue::Number(number * 10.0))?;
            }
            // LAMBDA has no form in ODS.
            let sources = ARRAYS.iter().filter(|source| !source.contains("LAMBDA"));
            for (row, source) in (0..).zip(sources.chain(&PLAIN)) {
                set_value(tx, at(row, 3), CellValue::Formula((*source).into()))?;
            }
            let merged = CellRange {
                table: sheet,
                first_row: 9,
                first_column: 3,
                row_count: 1,
                column_count: 2,
            };
            merge(tx, merged)?;
            set_value(tx, at(9, 3), CellValue::Formula(ARRAYS[0].into()))
        })
        .unwrap();
    let calculate = |doc: &Document, version| {
        Calculator::default()
            .calculate(doc, version, Command::Rebuild, CONTEXT)
            .unwrap()
            .snapshot
    };
    let calculated = calculate(doc, edited.version());
    let saved = session.encode(&calculated, SaveTarget::NewFile).unwrap();
    let book = |name: &str, state: &Snapshot, saved: &[u8]| {
        let table = eoc::table::workbook::table(state.model(), state.model().order()[0]).unwrap();
        let cells = table.indexed_cells(CellKind::Formula).map(|(row, column)| {
            let at = CellAddress {
                table: state.model().order()[0],
                row,
                column,
            };
            (at, table.formula(row, column).unwrap().to_owned())
        });
        print(name, saved, cells.collect::<Vec<_>>().into_iter());
    };
    book("typed.ods", &calculated, &saved);
    let matrices = |saved: &[u8]| {
        let text = part(saved, "content.xml");
        let cells = text.split("<table:table-cell").filter(|cell| {
            let tag = cell.split('>').next().unwrap();
            tag.contains("number-matrix-columns-spanned=\"1\"")
        });
        cells.count()
    };
    assert_eq!(matrices(&saved), 6);

    let mut again = Session::default();
    let id = again.open_bytes(&saved).unwrap();
    let doc = again.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let at = |row: u32, column: u32| CellAddress {
        table: sheet,
        row,
        column,
    };
    let state = calculate(doc, opened.version());
    for row in [0, 9] {
        let result = state.confirmed_result(at(row, 3));
        assert_eq!(result, Some(&CalculatedValue::Number(140.0)), "{row}");
    }
    // Typing over such a cell works like over any other, also where it is merged.
    let typed = doc
        .edit(state.version(), |tx| {
            set_value(tx, at(0, 3), CellValue::Formula(ARRAYS[1].into()))?;
            set_value(tx, at(1, 3), CellValue::Number(5.0))?;
            set_value(tx, at(9, 3), CellValue::Formula(PLAIN[0].into()))
        })
        .unwrap();
    // Another merge makes EOC write all rows anew.
    let typed = doc
        .edit(typed.version(), |tx| {
            let other = CellRange {
                table: sheet,
                first_row: 12,
                first_column: 0,
                row_count: 2,
                column_count: 2,
            };
            merge(tx, other)
        })
        .unwrap();
    let state = calculate(doc, typed.version());
    let saved = again.encode(&state, SaveTarget::NewFile).unwrap();
    assert_eq!(matrices(&saved), 4);
    book("edited.ods", &state, &saved);

    // Both ways between the formats the values and the form stay.
    let target = DocumentApp::Table.ooxml(Conformance::Transitional);
    let plan = again.plan_conversion(&state, target).unwrap();
    let converted = plan.encode_confirmed().unwrap();
    let text = sheet_text(&converted, 1);
    for name in ["D1", "D3", "D4", "D5"] {
        let cell = &text[cell(&text, name)];
        assert!(
            cell.contains(r#"t="array""#) && cell.contains(" cm="),
            "{name} {cell}"
        );
    }
    let mut third = Session::default();
    let id = third.open_bytes(&converted).unwrap();
    let state = third.document(id).unwrap().snapshot().unwrap();
    let target = DocumentApp::Table.odf(OdfVersion::V1_4);
    let back = third.plan_conversion(&state, target).unwrap();
    let back = back.encode_confirmed().unwrap();
    assert_eq!(matrices(&back), 4);
    book("converted.ods", &state, &back);
}

/// An array in a merged cell, taken from ODS to XLSX and back.
#[test]
fn a_merged_array_survives_the_way_to_xlsx_and_back() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.odf(OdfVersion::V1_4))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let edited = doc
        .edit(start.version(), |tx| {
            let at = |row: u32, column: u32| CellAddress {
                table: sheet,
                row,
                column,
            };
            for row in 0..3 {
                let number = f64::from(row + 1);
                set_value(tx, at(row, 0), CellValue::Number(number))?;
                set_value(tx, at(row, 1), CellValue::Number(number * 10.0))?;
            }
            for (row, height, width) in [(0, 1, 2), (4, 2, 1), (7, 2, 3)] {
                let merged = CellRange {
                    table: sheet,
                    first_row: row,
                    first_column: 3,
                    row_count: height,
                    column_count: width,
                };
                merge(tx, merged)?;
                set_value(tx, at(row, 3), CellValue::Formula(ARRAYS[0].into()))?;
            }
            Ok(())
        })
        .unwrap();
    let state = Calculator::default()
        .calculate(doc, edited.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let mut bytes = session.encode(&state, SaveTarget::NewFile).unwrap();
    for (name, target) in [
        (
            "merged.xlsx",
            DocumentApp::Table.ooxml(Conformance::Transitional),
        ),
        ("merged.ods", DocumentApp::Table.odf(OdfVersion::V1_4)),
    ] {
        let mut next = Session::default();
        let id = next.open_bytes(&bytes).unwrap();
        let state = next.document(id).unwrap().snapshot().unwrap();
        let plan = next.plan_conversion(&state, target).unwrap();
        bytes = plan.encode_confirmed().unwrap();

        let mut last = Session::default();
        let id = last.open_bytes(&bytes).unwrap();
        let doc = last.document(id).unwrap();
        let opened = doc.snapshot().unwrap();
        let sheet = opened.model().order()[0];
        let table = eoc::table::workbook::table(opened.model(), sheet).unwrap();
        let spans: Vec<_> = table
            .merged_cells()
            .map(|(at, cell)| (at, cell.row_span, cell.column_span))
            .collect();
        assert_eq!(
            spans,
            [((0, 3), 1, 2), ((4, 3), 2, 1), ((7, 3), 2, 3)],
            "{name}"
        );
        let text = if name == "merged.ods" {
            part(&bytes, "content.xml")
        } else {
            sheet_text(&bytes, 1)
        };
        let mark = if name == "merged.ods" {
            r#"number-matrix-columns-spanned="1""#
        } else {
            r#"t="array""#
        };
        assert_eq!(text.matches(mark).count(), 3, "{name}");
        let state = Calculator::default()
            .calculate(doc, opened.version(), Command::Rebuild, CONTEXT)
            .unwrap()
            .snapshot;
        let cells = [0, 4, 7].map(|row| CellAddress {
            table: sheet,
            row,
            column: 3,
        });
        for at in cells {
            let result = state.confirmed_result(at);
            assert_eq!(
                result,
                Some(&CalculatedValue::Number(140.0)),
                "{name} {at:?}"
            );
        }
        print(
            name,
            &bytes,
            cells.into_iter().map(|at| (at, ARRAYS[0].to_owned())),
        );
    }
}

fn first_table(model: &Model, sheet: ObjectId) -> u32 {
    let table = eoc::table::workbook::table(model, sheet).unwrap();
    table.structured_tables()[0].id
}

/// References to the own row, in cells beside the table, in its columns and in its totals.
#[test]
fn references_to_the_own_row_are_saved_as_excel_reads_them() {
    const SPECIAL: &str = "a'b [x]#@";
    const BESIDE: [(&str, f64); 7] = [
        ("=Sales[@Amount]*2", 4.0),
        ("=SUM(Sales[@])", 246.0),
        ("=SUM(Sales[@[Amount]:[Units]])", 22.0),
        ("=SUM(Sales[@Amount]:Sales[@Units])", 22.0),
        ("=Sales[@[a''b '[x']'#'@]]", 200.0),
        ("=SUM(Sales[Amount])", 14.0),
        ("=XLOOKUP(Sales[@Amount],Sales[Amount],Sales[Units])", 20.0),
    ];
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let at = |row: u32, column: u32| CellAddress {
        table: sheet,
        row,
        column,
    };
    let edited = doc
        .edit(start.version(), |tx| {
            for (column, title) in ["Amount", "Units", SPECIAL, "Double", "Found"]
                .into_iter()
                .enumerate()
            {
                set_value(tx, at(0, column as u32), CellValue::Text(title.into()))?;
            }
            for row in 1..5 {
                for (column, factor) in [(0, 1), (1, 10), (2, 100)] {
                    let number = f64::from((row + 1) * factor);
                    set_value(tx, at(row, column), CellValue::Number(number))?;
                }
            }
            let range = CellRange {
                table: sheet,
                first_row: 0,
                first_column: 0,
                row_count: 5,
                column_count: 5,
            };
            let id = structured::create(tx, range, "Sales")?;
            for (column, source) in [
                (4, "=[@Amount]*2"),
                (5, "=XLOOKUP([@Amount],[Amount],Sales[Units])"),
            ] {
                structured::set_calculated(tx, sheet, id, column, Some(source.into()))?;
            }
            let total = "=SUM([Amount])+XMATCH(3,[Amount])";
            structured::set_total(tx, sheet, id, 1, TableTotal::Formula(total.into()))?;
            for (index, (source, _)) in BESIDE.iter().enumerate() {
                let value = CellValue::Formula((*source).into());
                set_value(tx, at(1, 6 + index as u32), value)?;
            }
            Ok(())
        })
        .unwrap();
    let calculate = |doc: &Document, version| {
        Calculator::default()
            .calculate(doc, version, Command::Rebuild, CONTEXT)
            .unwrap()
            .snapshot
    };
    let calculated = calculate(doc, edited.version());
    let mut expected = vec![
        (at(1, 3), "=[@Amount]*2", 4.0),
        (at(4, 3), "=[@Amount]*2", 10.0),
        (at(2, 4), "=XLOOKUP([@Amount],[Amount],Sales[Units])", 30.0),
        (at(5, 0), "=SUM([Amount])+XMATCH(3,[Amount])", 16.0),
    ];
    for (index, (source, value)) in BESIDE.into_iter().enumerate() {
        expected.push((at(1, 6 + index as u32), source, value));
    }
    let check = |state: &Snapshot, sheet| {
        for (at, source, value) in &expected {
            let at = CellAddress {
                table: sheet,
                ..*at
            };
            let result = state.confirmed_result(at);
            assert_eq!(result, Some(&CalculatedValue::Number(*value)), "{source}");
        }
    };
    check(&calculated, sheet);
    let saved = session.encode(&calculated, SaveTarget::NewFile).unwrap();
    let list = expected.iter().map(|(at, text, _)| (*at, (*text).into()));
    print("own-row", &saved, list);
    let table = part(&saved, "xl/tables/table1.xml");
    for text in [sheet_text(&saved, 1), table.clone()] {
        assert!(!text.contains("[@"), "{text}");
        assert!(
            text.contains("_xlfn.XLOOKUP([[#This Row],[Amount]]"),
            "{text}"
        );
    }
    assert!(table.contains("_xlfn.XMATCH(3"), "{table}");

    let mut next = Session::default();
    let id = next.open_bytes(&saved).unwrap();
    let doc = next.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let state = calculate(doc, opened.version());
    check(&state, sheet);
    let again = next.encode(&state, SaveTarget::NewFile).unwrap();
    assert_eq!(part(&again, "xl/tables/table1.xml"), table);
    let renamed = doc
        .edit(state.version(), |tx| {
            let id = first_table(tx.model(), sheet);
            structured::rename_column(tx, sheet, id, 1, "Sum @ 1")
        })
        .unwrap();
    let state = calculate(doc, renamed.version());
    let saved = next.encode(&state, SaveTarget::NewFile).unwrap();
    for text in [sheet_text(&saved, 1), part(&saved, "xl/tables/table1.xml")] {
        assert!(!text.contains("[@"), "{text}");
        let stored = "[[#This Row],[Sum &apos;@ 1]]";
        assert!(text.contains(stored), "{text}");
    }
    let cells = expected.iter().map(|(at, text, _)| {
        let text = text.replace("@Amount", "@[Sum '@ 1]");
        (*at, text.replace("[Amount]", "[Sum '@ 1]"))
    });
    print("own-row-renamed", &saved, cells);
}

/// Formulas typed into a table column, which also go into the definition of the column, one of them as an array.
/// Excel does not open a workbook whose definition holds the short form.
#[test]
fn typed_columns_with_the_own_row_reach_the_definition_of_the_table() {
    const TYPED: [(&str, f64, f64); 3] = [
        ("=[@Amount]*2", 4.0, 10.0),
        ("=SUM([@Amount]*Sales[Units])", 280.0, 700.0),
        ("=[@Amount]/SUM([Amount])", 2.0 / 14.0, 5.0 / 14.0),
    ];
    const CHANGED: (&str, f64, f64) = ("=SUM([@Units]*[Amount])", 280.0, 700.0);
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let place = |table, row, column| CellAddress { table, row, column };
    let edited = doc
        .edit(start.version(), |tx| {
            for (column, title) in (0..).zip(["Amount", "Units", "Double", "Product", "Share"]) {
                set_value(tx, place(sheet, 0, column), CellValue::Text(title.into()))?;
            }
            for row in 1..5 {
                let number = f64::from(row + 1);
                set_value(tx, place(sheet, row, 0), CellValue::Number(number))?;
                set_value(tx, place(sheet, row, 1), CellValue::Number(number * 10.0))?;
            }
            let range = CellRange {
                table: sheet,
                first_row: 0,
                first_column: 0,
                row_count: 5,
                column_count: 5,
            };
            structured::create(tx, range, "Sales")?;
            for (column, (source, _, _)) in (2..).zip(TYPED) {
                let value = CellValue::Formula(source.into());
                set_value(tx, place(sheet, 1, column), value)?;
            }
            Ok(())
        })
        .unwrap();
    let save = |session: &Session, doc: &Document, version, sheet, name, columns: &[_]| {
        let state = Calculator::default()
            .calculate(doc, version, Command::Rebuild, CONTEXT)
            .unwrap()
            .snapshot;
        let mut cells = Vec::new();
        for (column, &(source, first, last)) in (2..).zip(columns) {
            for (row, value) in [(1, first), (4, last)] {
                let at: CellAddress = place(sheet, row, column);
                let result = state.confirmed_result(at);
                assert_eq!(result, Some(&CalculatedValue::Number(value)), "{source}");
                cells.push((at, str::to_owned(source)));
            }
        }
        let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
        print(name, &saved, cells.into_iter());
        saved
    };
    let columns = |saved: &[u8]| {
        let table = part(saved, "xl/tables/table1.xml");
        for text in [&table, &sheet_text(saved, 1)] {
            assert!(!text.contains("[@"), "{text}");
        }
        let arrays = table.matches(r#"array="1""#).count();
        (table.matches("</calculatedColumnFormula>").count(), arrays)
    };
    let saved = save(&session, doc, edited.version(), sheet, "own-typed", &TYPED);
    assert_eq!(columns(&saved), (3, 1));

    let mut next = Session::default();
    let id = next.open_bytes(&saved).unwrap();
    let doc = next.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let edited = doc
        .edit(opened.version(), |tx| {
            let id = first_table(tx.model(), sheet);
            structured::set_calculated(tx, sheet, id, 3, Some(CHANGED.0.into()))
        })
        .unwrap();
    let changed = [CHANGED, TYPED[1], TYPED[2]];
    let saved = save(&next, doc, edited.version(), sheet, "own-changed", &changed);
    assert_eq!(columns(&saved), (3, 2));
}

/// A rule whose formula lacks the prefix of a newer function has no effect in Excel.
#[test]
fn rules_hold_newer_functions_as_cells_do() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let column = |first_column| CellRange {
        table: sheet,
        first_row: 0,
        first_column,
        row_count: 3,
        column_count: 1,
    };
    let bold = ConditionalRule {
        priority: 1,
        stop_if_true: false,
        condition: Condition::Expression,
        style: ConditionalStyle {
            fill: None,
            font: Format {
                bold: Some(true),
                ..Default::default()
            },
            ..ConditionalStyle::default()
        },
    };
    let custom = ValidationRule {
        kind: ValidationKind::Custom,
        ..Default::default()
    };
    let edited = doc
        .edit(start.version(), |tx| {
            for row in 0..3 {
                let at = CellAddress {
                    table: sheet,
                    row,
                    column: 0,
                };
                set_value(tx, at, CellValue::Number(f64::from(row + 1)))?;
            }
            let source = "=XLOOKUP(A1,$A$1:$A$3,$A$1:$A$3)>1".into();
            insert(tx, SheetRule::conditional(column(0), bold, vec![source]))?;
            let source = "=IFS(B1>0,TRUE)".into();
            insert(tx, SheetRule::validation(column(1), custom, vec![source]))?;
            Ok(())
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let text = sheet_text(&saved, 1);
    assert!(text.contains(">_xlfn.XLOOKUP(A1,"), "{text}");
    assert!(text.contains(">_xlfn.IFS(B1&gt;0,TRUE)<"), "{text}");

    let mut next = Session::default();
    let id = next.open_bytes(&saved).unwrap();
    let doc = next.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let changed = doc
        .edit(opened.version(), |tx| {
            let rules = &eoc::table::workbook::table(tx.model(), sheet)?
                .annotations()
                .rules;
            let place = |kind| rules.iter().position(|rule| rule.kind == kind).unwrap();
            let index = place(RuleKind::ConditionalFormat);
            let mut rule = rules[index].clone();
            rule.formulas = vec!["=XMATCH(A1,$A$1:$A$3)>2".into()];
            replace(tx, sheet, index, rule)
        })
        .unwrap();
    let saved = next.encode(&changed, SaveTarget::NewFile).unwrap();
    let text = sheet_text(&saved, 1);
    assert!(text.contains(">_xlfn.XMATCH(A1,$A$1:$A$3)&gt;2<"), "{text}");
    assert!(text.contains(">_xlfn.IFS(B1&gt;0,TRUE)<"), "{text}");
    print("rules", &saved, std::iter::empty());
}

/// Plain formulas of older files pick single values, which Excel shows with an @. Excel gave these values in row 2.
const OLDER: [(&str, &str, f64); 9] = [
    ("SUM(A1:A3*B1:B3)", "=SUM(@A1:A3*@B1:B3)", 40.0),
    ("A:A*2", "=@A:A*2", 4.0),
    ("SUM(A1:A3)", "=SUM(A1:A3)", 6.0),
    ("SUMPRODUCT(A1:A3*B1:B3)", "=SUMPRODUCT(A1:A3*B1:B3)", 140.0),
    ("IF(A1:A3>1,B1:B3,0)", "=@IF(@A1:A3>1,B1:B3,0)", 20.0),
    ("ROW(A1:A3)", "=@ROW(A1:A3)", 1.0),
    (
        "SUM(Sales[Amount]*Sales[Units])",
        "=SUM(Sales[@Amount]*Sales[@Units])",
        40.0,
    ),
    ("SUM(Sales[Amount])", "=SUM(Sales[Amount])", 5.0),
    ("_xlfn.IFS(A2&gt;1,7,TRUE,8)", "=@IFS(A2>1,7,TRUE,8)", 7.0),
];

#[test]
fn plain_formulas_of_older_files_keep_their_meaning() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let edited = doc
        .edit(start.version(), |tx| {
            let at = |row: u32, column: u32| CellAddress {
                table: sheet,
                row,
                column,
            };
            for row in 0..3 {
                let number = f64::from(row + 1);
                set_value(tx, at(row, 0), CellValue::Number(number))?;
                set_value(tx, at(row, 1), CellValue::Number(number * 10.0))?;
                set_value(tx, at(row, 20), CellValue::Number(number))?;
                set_value(tx, at(row, 21), CellValue::Number(number * 10.0))?;
            }
            set_value(tx, at(0, 20), CellValue::Text("Amount".into()))?;
            set_value(tx, at(0, 21), CellValue::Text("Units".into()))?;
            let rows = CellRange {
                table: sheet,
                first_row: 0,
                first_column: 20,
                row_count: 3,
                column_count: 2,
            };
            structured::create(tx, rows, "Sales")?;
            for (column, _) in (3..).zip(OLDER) {
                set_value(tx, at(1, column), CellValue::Formula("=A1".into()))?;
            }
            Ok(())
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let names = ["D2", "E2", "F2", "G2", "H2", "I2", "J2", "K2", "L2"];
    let older = replaced(&saved, "xl/worksheets/sheet1.xml", &|text: &str| {
        let mut text = text.to_owned();
        for (name, (source, _, _)) in names.into_iter().zip(OLDER) {
            let place = cell(&text, name);
            text.replace_range(place, &format!(r#"<c r="{name}"><f>{source}</f></c>"#));
        }
        text
    });

    let mut next = Session::default();
    let id = next.open_bytes(&older).unwrap();
    let doc = next.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let check = |state: &Snapshot, sheet: ObjectId, row: u32| {
        let table = eoc::table::workbook::table(state.model(), sheet).unwrap();
        for (column, (_, shown, value)) in (3..).zip(OLDER) {
            let source = table.formula(row, column).unwrap();
            if row == 1 {
                assert_eq!(formula::from_excel_formula(source).unwrap(), shown);
            }
            let at = CellAddress {
                table: sheet,
                row,
                column,
            };
            // ROW counts the rows that have come in above.
            let value = value + f64::from(row - 1) * f64::from(u8::from(shown == "=@ROW(A1:A3)"));
            let result = state.confirmed_result(at);
            assert_eq!(result, Some(&CalculatedValue::Number(value)), "{source}");
        }
    };
    let calculate = |doc: &Document, version| {
        Calculator::default()
            .calculate(doc, version, Command::Rebuild, CONTEXT)
            .unwrap()
            .snapshot
    };
    let state = calculate(doc, opened.version());
    check(&state, sheet, 1);
    let list = |row: u32| {
        move |(column, (_, shown, _)): (u32, (&str, &str, f64))| {
            let at = CellAddress {
                table: sheet,
                row,
                column,
            };
            (at, shown.to_owned())
        }
    };
    let text = sheet_text(&next.encode(&state, SaveTarget::NewFile).unwrap(), 1);
    for (source, _, _) in OLDER {
        assert!(
            text.contains(&format!("<f>{source}</f>")),
            "{source}\n{text}"
        );
    }
    print(
        "older-same",
        &next.encode(&state, SaveTarget::NewFile).unwrap(),
        (3..).zip(OLDER).map(list(1)),
    );

    // Rows come in above, so every formula is written anew. None needs a newer Excel, and where a sign stands none
    // becomes an array. Without a sign both forms mean the same.
    let moved = doc
        .edit(state.version(), |tx| {
            resize(tx, sheet, Axis::Rows, 0, 1, Resize::Insert)
        })
        .unwrap();
    let state = calculate(doc, moved.version());
    check(&state, sheet, 2);
    let saved = next.encode(&state, SaveTarget::NewFile).unwrap();
    let text = sheet_text(&saved, 1);
    let places = ["D3", "E3", "F3", "G3", "H3", "I3", "J3", "K3", "L3"];
    for (name, (_, shown, _)) in places.into_iter().zip(OLDER) {
        let cell = &text[cell(&text, name)];
        assert!(!cell.contains("SINGLE"), "{cell}");
        assert!(!shown.contains('@') || !cell.contains("array"), "{cell}");
    }
    print("older-moved", &saved, std::iter::empty());

    // The same in ODS, where a plain formula means the same.
    let mut last = Session::default();
    let id = last.open_bytes(&older).unwrap();
    let doc = last.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let plain = doc
        .edit(opened.version(), |tx| {
            for column in [9, 10] {
                let at = CellAddress {
                    table: sheet,
                    row: 1,
                    column,
                };
                set_value(tx, at, CellValue::Blank)?;
            }
            let id = first_table(tx.model(), sheet);
            structured::remove(tx, sheet, id)
        })
        .unwrap();
    let state = calculate(doc, plain.version());
    let target = DocumentApp::Table.odf(OdfVersion::V1_4);
    let plan = last.plan_conversion(&state, target).unwrap();
    let saved = plan.encode_confirmed().unwrap();
    let text = part(&saved, "content.xml");
    assert!(
        !text.contains("SINGLE") && !text.contains("matrix"),
        "{text}"
    );
    print("older.ods", &saved, std::iter::empty());
    let mut ods = Session::default();
    let id = ods.open_bytes(&saved).unwrap();
    let doc = ods.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let state = calculate(doc, opened.version());
    let table = eoc::table::workbook::table(state.model(), sheet).unwrap();
    for (column, (_, shown, value)) in (3..).zip(OLDER) {
        if [9, 10].contains(&column) {
            continue;
        }
        let at = CellAddress {
            table: sheet,
            row: 1,
            column,
        };
        assert_eq!(table.formula(1, column), Some(shown));
        let result = state.confirmed_result(at);
        assert_eq!(result, Some(&CalculatedValue::Number(value)), "{shown}");
    }
}

/// Typed in Excel, this formula is #SPILL! in every row. As a plain formula of a file it takes the own row.
#[test]
fn a_plain_formula_of_whole_columns_takes_the_own_row_of_an_older_file() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let edited = doc
        .edit(start.version(), |tx| {
            let at = |row: u32, column: u32| CellAddress {
                table: sheet,
                row,
                column,
            };
            for (column, title) in (0..).zip(["Qty", "Price", "Amount"]) {
                set_value(tx, at(0, column), CellValue::Text(title.into()))?;
            }
            for (row, qty, price) in [(1, 2.0, 5.0), (2, 3.0, 7.0)] {
                set_value(tx, at(row, 0), CellValue::Number(qty))?;
                set_value(tx, at(row, 1), CellValue::Number(price))?;
            }
            let range = CellRange {
                table: sheet,
                first_row: 0,
                first_column: 0,
                row_count: 3,
                column_count: 3,
            };
            let id = structured::create(tx, range, "Sales")?;
            let source = "=[@Qty]*Sales[@Price]";
            structured::set_calculated(tx, sheet, id, 3, Some(source.into()))?;
            let total = "=SUM([Amount])";
            structured::set_total(tx, sheet, id, 3, TableTotal::Formula(total.into()))
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let plain = |text: &str| {
        let long = "[[#This Row],[Qty]]*Sales[[#This Row],[Price]]";
        assert!(text.contains(long), "{text}");
        text.replace(long, "[Qty]*Sales[Price]")
    };
    let older = replaced(&saved, "xl/worksheets/sheet1.xml", &plain);
    let older = replaced(&older, "xl/tables/table1.xml", &plain);

    let mut next = Session::default();
    let id = next.open_bytes(&older).unwrap();
    let doc = next.document(id).unwrap();
    let opened = doc.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let state = Calculator::default()
        .calculate(doc, opened.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let table = eoc::table::workbook::table(state.model(), sheet).unwrap();
    let mut cells = Vec::new();
    for (row, value) in [(1, 10.0), (2, 21.0), (3, 31.0)] {
        let at = CellAddress {
            table: sheet,
            row,
            column: 2,
        };
        let result = state.confirmed_result(at);
        assert_eq!(result, Some(&CalculatedValue::Number(value)), "{row}");
        let source = table.formula(row, 2).unwrap();
        cells.push((at, formula::from_excel_formula(source).unwrap()));
    }
    assert_eq!(cells[0].1, "=[@Qty]*Sales[@Price]");
    let saved = next.encode(&state, SaveTarget::NewFile).unwrap();
    assert!(sheet_text(&saved, 1).contains(">[Qty]*Sales[Price]</f>"));
    print("older-column", &older, cells.into_iter());
}

/// A sign that a reader would not set itself is written, and arrays keep theirs.
#[test]
fn signs_that_matter_reach_the_file() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let typed = [
        ("=SUM(@A1:A3)", ">SUM(_xlfn.SINGLE(A1:A3))</f>"),
        ("=@A1:A3*2", ">A1:A3*2</f>"),
        ("=SUM(@A1:A3*B1:B3)", ">SUM(_xlfn.SINGLE(A1:A3)*B1:B3)</f>"),
    ];
    let edited = doc
        .edit(start.version(), |tx| {
            for (row, (source, _)) in (0..).zip(typed) {
                let at = CellAddress {
                    table: sheet,
                    row,
                    column: 3,
                };
                set_value(tx, at, CellValue::Formula(source.into()))?;
            }
            Ok(())
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let text = sheet_text(&saved, 1);
    for (source, stored) in typed {
        assert!(text.contains(stored), "{source}\n{text}");
    }
    let mut next = Session::default();
    let id = next.open_bytes(&saved).unwrap();
    let opened = next.document(id).unwrap().snapshot().unwrap();
    let sheet = opened.model().order()[0];
    let table = eoc::table::workbook::table(opened.model(), sheet).unwrap();
    for (row, (source, _)) in (0..).zip(typed) {
        let stored = table.formula(row, 3).unwrap();
        assert_eq!(formula::from_excel_formula(stored).unwrap(), source);
    }
}

fn replaced(source: &[u8], path: &str, change: &dyn Fn(&str) -> String) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(source)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        let name = file.name().unwrap().into_owned();
        if name == path {
            data = change(std::str::from_utf8(&data).unwrap()).into_bytes();
        }
        let options = zip::write::SimpleFileOptions::default();
        output.start_file(name, options).unwrap();
        output.write_all(&data).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn typed_formulas_are_saved_in_the_form_of_excel() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    let at = |row: u32, column: u32| CellAddress {
        table: sheet,
        row,
        column,
    };
    let title = start.model().sheet(sheet).unwrap().name.clone();
    let mut typed = Vec::new();
    let edited = doc
        .edit(start.version(), |tx| {
            for row in 0..3 {
                let number = f64::from(row + 1);
                set_value(tx, at(row, 0), CellValue::Number(number))?;
                set_value(tx, at(row, 1), CellValue::Number(number * 10.0))?;
                set_value(tx, at(row, 2), CellValue::Text(format!("t{number}")))?;
            }
            for (column, title, first) in [(4, "n", 5.0), (5, "m", 7.0)] {
                set_value(tx, at(0, column), CellValue::Text(title.into()))?;
                set_value(tx, at(1, column), CellValue::Number(first))?;
                set_value(tx, at(2, column), CellValue::Number(first + 1.0))?;
            }
            let rows = CellRange {
                table: sheet,
                first_row: 0,
                first_column: 4,
                row_count: 3,
                column_count: 2,
            };
            structured::create(tx, rows, "Rows")?;
            set_value(tx, at(0, 3), CellValue::Formula("=SEQUENCE(2)".into()))?;
            define_name(tx, None, "Area", &format!("={title}!$A$1:$A$3"))?;
            define_name(tx, None, "One", &format!("={title}!$A$2"))?;
            define_name(tx, None, "Plus", "=LAMBDA(a,b,a+b)")?;
            define_name(tx, None, "Pair", "={1,2}")?;
            let mut row = 4;
            for line in ANSWERS.lines().skip(1) {
                let mut fields = line.split('\t');
                let (source, form) = (fields.next().unwrap(), fields.next().unwrap());
                if formula::to_excel_formula(source).is_ok()
                    && set_value(tx, at(row, 7), CellValue::Formula(source.into())).is_ok()
                {
                    typed.push((row, source, form == "array"));
                    row += 5;
                }
            }
            Ok(())
        })
        .unwrap();
    assert!(typed.len() > 2_400, "{}", typed.len());
    let calculated = Calculator::default()
        .calculate(doc, edited.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let saved = session.encode(&calculated, SaveTarget::NewFile).unwrap();
    print(
        "typed",
        &saved,
        typed
            .iter()
            .map(|(row, source, _)| (at(*row, 7), (*source).to_owned())),
    );
    let text = sheet_text(&saved, 1);
    let mut plain = Vec::new();
    for (row, source, array) in typed {
        let cell = &text[cell(&text, &format!("H{}", row + 1))];
        let stored = cell.contains(r#" cm=""#) && cell.contains(r#"t="array""#);
        if array && !stored {
            plain.push(format!("{source}\t{cell}"));
        }
    }
    assert!(plain.is_empty(), "{}\n{}", plain.len(), plain.join("\n"));
}

/// Excel 16.0.20625 refuses a workbook with a name over sheets such as Q1:Q4 without quotes.
#[test]
fn spans_of_sheets_with_names_like_cells_stand_in_quotes() {
    let mut session = Session::default();
    let id = session
        .create(DocumentApp::Table.ooxml(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().order()[0];
    let source = "=SUM(Q1:Q4!$C$1)";
    let at = CellAddress {
        table: first,
        row: 0,
        column: 0,
    };
    let edited = doc
        .edit(start.version(), |tx| {
            rename_sheet(tx, first, "Q1")?;
            let mut sheets = vec![first];
            for name in ["Q2", "Q3", "Q4"] {
                sheets.push(add_sheet(tx, name)?);
            }
            for (table, number) in sheets.into_iter().zip([1.0, 2.0, 3.0, 4.0]) {
                let cell = CellAddress {
                    table,
                    row: 0,
                    column: 2,
                };
                set_value(tx, cell, CellValue::Number(number))?;
            }
            define_name(tx, None, "Total", source)?;
            set_value(tx, at, CellValue::Formula(source.into()))?;
            let plain = CellValue::Formula("=Q1:Q4!$C$1".into());
            set_value(tx, CellAddress { row: 1, ..at }, plain)?;
            let named = CellValue::Formula("=Total*2".into());
            set_value(tx, CellAddress { row: 2, ..at }, named)
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let names = part(&saved, "xl/workbook.xml");
    assert!(names.contains(">SUM(&apos;Q1:Q4&apos;!$C$1)<"), "{names}");
    let sheet = sheet_text(&saved, 1);
    let quoted = sheet.contains(">SUM(&apos;Q1:Q4&apos;!$C$1)<") && !sheet.contains(">Q1:Q4!");
    assert!(quoted, "{sheet}");
    let cells = [(at, source), (CellAddress { row: 2, ..at }, "=Total*2")];
    print(
        "sheet-spans",
        &saved,
        cells.into_iter().map(|(at, text)| (at, text.to_owned())),
    );
}
