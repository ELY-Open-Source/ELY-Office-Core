//! Two sheets that Excel 16.0.20625 protected, one of them with a password. Its answers before and after an unlocked
//! input changes show that a lock stops typing but no formula. bench/office/excel_locked.ps1 wrote them.
use std::path::Path;

use eoc::model::{CalculatedValue as Value, CellAddress, CellValue, Snapshot};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::{edit, eval::Context, workbook};
use eoc::{SaveTarget, Session};

const ANSWERS: &str = include_str!("../../../tests/functions/excel-locked.tsv");
const CONTEXT: Context = Context {
    now: 46_000.0,
    seed: 1,
    cell_limit: 4096,
};

fn place(sheet: eoc::model::ObjectId, name: &str) -> CellAddress {
    let (column, row) = name.split_at(1);
    CellAddress {
        table: sheet,
        row: row.parse::<u32>().unwrap() - 1,
        column: u32::from(column.as_bytes()[0] - b'A'),
    }
}

fn shown(snapshot: &Snapshot, at: CellAddress) -> String {
    let value = match snapshot.checked_result(at).unwrap() {
        Some(value) => value.clone(),
        None => match workbook::table(snapshot.model(), at.table)
            .unwrap()
            .value(at.row, at.column)
        {
            CellValue::Number(n) => Value::Number(n),
            CellValue::Text(s) => Value::Text(s),
            _ => Value::Blank,
        },
    };
    match value {
        Value::Number(n) => format!("n:{n}"),
        Value::Text(s) => format!("t:{s}"),
        Value::Blank => "-".into(),
        other => format!("{other:?}"),
    }
}

fn compare(snapshot: &Snapshot, file: &str, moment: &str) {
    let sheet = snapshot.model().sheet_by_name("Locked").unwrap();
    let mut count = 0;
    for line in ANSWERS.lines() {
        let fields = line.split('\t').collect::<Vec<_>>();
        if fields[..2] == [file, moment] {
            let ours = shown(snapshot, place(sheet, fields[2]));
            assert_eq!(ours, fields[3], "{file} {moment} {}", fields[2]);
            count += 1;
        }
    }
    assert_eq!(count, 18);
}

#[test]
fn formulas_spills_tables_and_reports_follow_their_inputs_on_a_protected_sheet() {
    for file in ["plain", "keyed"] {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/locked");
        let data = std::fs::read(folder.join(format!("{file}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&data).unwrap();
        let document = session.document(id).unwrap();
        let mut calculator = Calculator::default();
        let mut calculate = |command| {
            let version = document.snapshot().unwrap().version();
            let report = calculator
                .calculate(document, version, command, CONTEXT)
                .unwrap();
            assert!(report.failures.is_empty(), "{:?}", report.failures);
            report.snapshot
        };
        let before = calculate(Command::Full);
        compare(&before, file, "before");
        let sheet = before.model().sheet_by_name("Locked").unwrap();
        document
            .edit(before.version(), |tx| {
                edit::set_value(tx, place(sheet, "A1"), CellValue::Number(4.0))
            })
            .unwrap();
        let after = calculate(Command::Edit);
        compare(&after, file, "after");
        for line in ANSWERS
            .lines()
            .filter(|l| l.starts_with(&format!("{file}\ttyping")))
        {
            let fields = line.split('\t').collect::<Vec<_>>();
            let at = place(sheet, fields[2]);
            let typed = document.edit(after.version(), |tx| {
                edit::set_value(tx, at, CellValue::Number(1.0))
            });
            assert_eq!(fields[3], "refused");
            assert!(typed.is_err(), "{file} {}", fields[2]);
        }
        let saved = session.encode(&after, SaveTarget::NewFile).unwrap();
        let mut again = Session::default();
        let id = again.open_bytes(&saved).unwrap();
        let snapshot = again.document(id).unwrap().snapshot().unwrap();
        let sheet = snapshot.model().sheet_by_name("Locked").unwrap();
        for (cell, expected) in [("B1", 12.0), ("D3", 12.0), ("H3", 24.0)] {
            let cached = snapshot.model().formula_cache(place(sheet, cell));
            assert_eq!(cached, Some(&Value::Number(expected)), "{file} {cell}");
        }
    }
}
