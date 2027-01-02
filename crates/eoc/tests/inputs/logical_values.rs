use eoc::delimited::Dialect;
use eoc::export::sheet::{FormulaOutput, TextOptions, export_text};
use eoc::model::{CellAddress, CellValue, Document, Snapshot};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    grid::shown_text,
    workbook::table,
};
use eoc::{Conformance, FileFormat, OdfVersion, SaveTarget, Session};

const WORDS: [&str; 4] = ["TRUE", "FALSE", "TRUE", "FALSE"];

fn at(snapshot: &Snapshot, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column,
    }
}

/// Logical inputs and results, as the cell and the grid show them.
fn check(snapshot: &Snapshot, stage: &str) {
    let sheet = table(snapshot.model(), at(snapshot, 0).table).unwrap();
    for (column, word) in (0..).zip(WORDS) {
        let shown = shown_text(snapshot, at(snapshot, column)).unwrap();
        assert_eq!(shown, word, "{stage} {column}");
    }
    for (column, word) in (0..2).zip(WORDS) {
        assert_eq!(sheet.cell(0, column).unwrap().text, word, "{stage}");
        assert_eq!(sheet.value(0, column), CellValue::Boolean(word == "TRUE"));
    }
}

/// A text file takes confirmed results only, so a file that was just opened is calculated first.
fn check_text(document: &Document, stage: &str) {
    let context = Context {
        now: 45_613.5,
        seed: 1,
        cell_limit: 65_536,
    };
    let version = document.snapshot().unwrap().version();
    let report = Calculator::default()
        .calculate(document, version, Command::Recalculate, context)
        .unwrap();
    let snapshot = &report.snapshot;
    check(snapshot, stage);
    let options = TextOptions::new(Dialect::CSV, FormulaOutput::Values);
    let id = at(snapshot, 0).table;
    let text = export_text(snapshot, id, &options, 1024, &mut || false).unwrap();
    assert_eq!(text.bytes, b"TRUE,FALSE,TRUE,FALSE\r\n", "{stage}");
}

/// Excel shows TRUE and FALSE, whatever word or digit a file stores.
#[test]
fn logical_values_and_results_show_the_words_of_excel_before_and_after_saving() {
    for format in [
        FileFormat::Xlsx(Conformance::Transitional),
        FileFormat::Xlsx(Conformance::Strict),
        FileFormat::Ods(OdfVersion::V1_4),
    ] {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let document = session.document(id).unwrap();
        let blank = document.snapshot().unwrap();
        let values = [
            CellValue::Boolean(true),
            CellValue::Boolean(false),
            CellValue::Formula("=1=1".into()),
            CellValue::Formula("=1=2".into()),
        ];
        let entered = document.edit(blank.version(), |tx| {
            for (column, value) in (0..).zip(values.clone()) {
                set_value(tx, at(&blank, column), value)?;
            }
            Ok(())
        });
        entered.unwrap();
        check_text(document, "entered");
        let calculated = document.snapshot().unwrap();
        let mut bytes = session.encode(&calculated, SaveTarget::NewFile).unwrap();
        for round in ["saved", "saved twice"] {
            let mut session = Session::default();
            let id = session.open_bytes(&bytes).unwrap();
            let document = session.document(id).unwrap();
            let snapshot = document.snapshot().unwrap();
            let stage = format!("{format:?} {round}");
            check(&snapshot, &stage);
            bytes = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
            check_text(document, &stage);
        }
    }
}
