//! GETPIVOTDATA on three pivot tables that Excel 16.0.20625 made, each formula with Excel's answer.
//! bench/office/excel_getpivot.ps1 wrote both.
use eoc::Session;
use eoc::model::{CalculatedValue as Value, CellAddress, CellValue};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::{edit, eval::Context};

const ANSWERS: &str = include_str!("../../../tests/functions/excel-getpivot.tsv");
const FILE: &[u8] = include_bytes!("../../../tests/fixtures/getpivot/getpivot.xlsx");
const MADE: &[u8] = include_bytes!("../../../tests/fixtures/pivots/made_field.xlsx");
/// Answers of the same Excel for the calculated field Sales, which the report shows as Made.
const MADE_ANSWERS: &str = r##"=GETPIVOTDATA("Sales",$A$1)	n:18550
=GETPIVOTDATA("Made",$A$1)	n:18550
=GETPIVOTDATA("sales",$A$1,"Region","North")	n:1475
=GETPIVOTDATA("Sales",$A$1,"Region","North","Product","Pen")	n:352
=GETPIVOTDATA("Units",$A$1)	e:#REF!
=GETPIVOTDATA("Sales",$A$1,"Sales",1)	e:#REF!"##;

fn shown(value: Option<&Value>) -> String {
    match value {
        Some(Value::Number(n)) => format!("n:{n}"),
        Some(Value::Error(code)) => format!("e:{code}"),
        other => format!("{other:?}"),
    }
}

#[test]
fn every_formula_reads_the_total_that_excel_reads() {
    compare(FILE, "P", ANSWERS);
}

#[test]
fn a_calculated_field_is_found_by_its_name_and_by_its_caption() {
    compare(MADE, "Report", MADE_ANSWERS);
}

fn compare(file: &[u8], sheet: &str, answers: &str) {
    let mut session = Session::default();
    let id = session.open_bytes(file).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let sheet = start.model().sheet_by_name(sheet).unwrap();
    // Every formula gets a row of its own far below the reports, with room for two lines.
    let at = |index: usize, row: u32, column: u32| CellAddress {
        table: sheet,
        row: 100 + 3 * index as u32 + row,
        column: 25 + column,
    };
    document
        .edit(start.version(), |tx| {
            for (index, line) in answers.lines().enumerate() {
                let (formula, _) = line.split_once('\t').unwrap();
                edit::set_value(tx, at(index, 0, 0), CellValue::Formula(formula.into()))?;
            }
            Ok(())
        })
        .unwrap();
    let context = Context {
        now: 46_388.0,
        seed: 1,
        cell_limit: 4096,
    };
    let version = document.snapshot().unwrap().version();
    let report = Calculator::default()
        .calculate(document, version, Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let mut wrong = Vec::new();
    for (index, line) in answers.lines().enumerate() {
        let (formula, answer) = line.split_once('\t').unwrap();
        let values = answer.split('|').collect::<Vec<_>>();
        let down = u32::from(formula.contains("\";\""));
        for (step, expected) in values.iter().enumerate() {
            let step = step as u32;
            let place = at(index, step * down, step * (1 - down));
            let found = shown(report.snapshot.confirmed_result(place));
            if found != *expected {
                wrong.push(format!("{formula} Excel {expected}, EOC {found}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
