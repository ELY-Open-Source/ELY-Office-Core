//! What CELL tells about the file of a workbook. The results are those of Excel 16.0.20625.
use std::sync::Arc;

use eoc_model::{CalculatedValue as Value, CellAddress, CellValue, Document, ObjectId};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::edit::set_value;
use eoc_table::eval::{BookFile, Context};
use eoc_table::workbook::{add_sheet, new_workbook, rename_sheet};

const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 16_384,
};

const FORMULAS: [&str; 9] = [
    "=CELL(\"address\",One!A2)",
    "=CELL(\"address\",'My sheet''s'!B3)",
    "=CELL(\"address\",Two!B3:C4)",
    "=CELL(\"address\",'R1C1'!B3)",
    "=CELL(\"address\",(A1,B2))",
    "=CELL(\"filename\",A2)",
    "=CELL(\"filename\",'My sheet''s'!A1)",
    "=CELL(\"coord\",B3:C4)",
    "=CELL(\"coord\",'My sheet''s'!B3)",
];

fn file(name: &str, folder: Option<&str>) -> Option<Arc<BookFile>> {
    Some(Arc::new(BookFile {
        name: name.into(),
        folder: folder.map(Into::into),
    }))
}

/// The result of each formula, or nothing where it was not calculated.
fn results(
    calculator: &mut Calculator,
    document: &Document,
    sheet: ObjectId,
) -> Vec<Option<String>> {
    let version = document.snapshot().unwrap().version();
    let report = calculator
        .calculate(document, version, Command::Recalculate, CONTEXT)
        .unwrap();
    (0_u32..)
        .zip(FORMULAS)
        .map(|(row, _)| {
            let at = CellAddress {
                table: sheet,
                row,
                column: 5,
            };
            if report.failures.contains_key(&at) {
                return None;
            }
            match report.snapshot.confirmed_result(at) {
                Some(Value::Text(text)) => Some(text.clone()),
                other => panic!("{row} {other:?}"),
            }
        })
        .collect()
}

#[test]
fn cell_names_the_file_as_excel_does_and_follows_a_new_name() {
    let document = new_workbook().unwrap();
    let blank = document.snapshot().unwrap();
    let sheet = blank.model().order()[0];
    document
        .edit(blank.version(), |tx| {
            rename_sheet(tx, sheet, "One")?;
            for name in ["My sheet's", "Two", "R1C1"] {
                add_sheet(tx, name)?;
            }
            for (row, formula) in (0_u32..).zip(FORMULAS) {
                let at = CellAddress {
                    table: sheet,
                    row,
                    column: 5,
                };
                set_value(tx, at, CellValue::Formula(formula.into()))?;
            }
            Ok(())
        })
        .unwrap();
    let mut calculator = Calculator::default();
    let some = |text: &str| Some(text.to_owned());
    let unknown = results(&mut calculator, &document, sheet);
    assert_eq!(
        unknown,
        [
            some("$A$2"),
            None,
            None,
            None,
            some("$A$1,$B$2"),
            None,
            None,
            some("$A:$B$3"),
            some("$A:$B$3"),
        ]
    );
    calculator.file = file("Book1", None);
    let unsaved = results(&mut calculator, &document, sheet);
    assert_eq!(unsaved[1], some("'[Book1]My sheet''s'!$B$3"));
    assert_eq!(unsaved[2], some("[Book1]Two!$B$3"));
    assert_eq!(unsaved[3], some("[Book1]R1C1!$B$3"));
    assert_eq!(unsaved[5..7], [some(""), some("")]);
    // The name stays for the next calculation, which need not build anything again.
    let version = document.snapshot().unwrap().version();
    let again = calculator
        .calculate(&document, version, Command::Recalculate, CONTEXT)
        .unwrap();
    assert!(!again.rebuilt);
    assert_eq!(results(&mut calculator, &document, sheet), unsaved);
    calculator.file = file("it's.xlsx", Some("C:\\a b\\"));
    let saved = results(&mut calculator, &document, sheet);
    assert_eq!(saved[1], some("'[it''s.xlsx]My sheet''s'!$B$3"));
    assert_eq!(saved[2], some("'[it''s.xlsx]Two'!$B$3"));
    assert_eq!(saved[5], some("C:\\a b\\[it's.xlsx]One"));
    assert_eq!(saved[6], some("C:\\a b\\[it's.xlsx]My sheet's"));
}

#[test]
fn an_error_output_never_shows_the_path() {
    let shown = format!("{:?}", file("secret.xlsx", Some("/home/somebody/")));
    assert!(
        !shown.contains("secret") && !shown.contains("somebody"),
        "{shown}"
    );
}
