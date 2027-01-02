//! Formulas typed into EOC reach the file in the form that Excel gives them. Excel 16.0.20625 answered in
//! tests/functions/excel-forms.tsv. With EOC_FORMS the workbooks are printed as hex with the formulas that belong into
//! each cell, and bench/office/excel_forms.ps1 compares them with the same formulas typed into Excel.
use std::io::{Cursor, Read, Write};
use std::ops::Range;

use eoc::model::{
    CalculatedValue, CellAddress, CellKind, CellRange, CellValue, ModelError, ObjectId, Transaction,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::{Axis, Resize, fill, merge, resize, set_value};
use eoc::table::eval::Context;
use eoc::table::organize::{Arriving, CopiedCells, PasteLimits, paste_cells};
use eoc::table::remap::{SortKey, copy_range, move_range, sort_rows};
use eoc::table::workbook::{add_sheet, copy_sheet, define_name, move_sheet, rename_sheet};
use eoc::table::{formula, structured};
use eoc::{Conformance, DocumentApp, SaveTarget, Session};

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
    let mut text = String::new();
    zip::ZipArchive::new(Cursor::new(saved))
        .unwrap()
        .by_name(&format!("xl/worksheets/sheet{index}.xml"))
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
