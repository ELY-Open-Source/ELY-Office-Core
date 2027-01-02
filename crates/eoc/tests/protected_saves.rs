//! Protection of a worksheet stops the edits of its user. It never stops a calculation or the saving of what was allowed.
use eoc::model::{
    CalculatedValue, CellAddress, CellValue, ModelError, SheetProtection, Snapshot, Transaction,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::eval::Context;
use eoc::table::{edit::set_value, workbook};
use eoc::{Conformance, DocumentApp, FileFormat, OdfVersion, SaveTarget, Session};

const CONTEXT: Context = Context {
    now: 46_387.75,
    seed: 57,
    cell_limit: 65_536,
};

fn cell(snapshot: &Snapshot, sheet: usize, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[sheet],
        row,
        column,
    }
}

fn formats() -> [FileFormat; 4] {
    [
        DocumentApp::Table.ooxml(Conformance::Transitional),
        DocumentApp::Table.ooxml(Conformance::Strict),
        DocumentApp::Table.odf(OdfVersion::V1_2),
        DocumentApp::Table.odf(OdfVersion::V1_4),
    ]
}

/// Two worksheets. The second adds up a cell of the first and is locked.
fn sample(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let first = base.model().sheet(base.model().order()[0]).unwrap();
    let name = first.name.clone();
    let edited = doc
        .edit(base.version(), |tx| {
            let input = cell(&base, 0, 0, 0);
            set_value(tx, input, CellValue::Number(4.0))?;
            let sheet = workbook::add_sheet(tx, "Sums")?;
            let at = |row, column| CellAddress {
                table: sheet,
                row,
                column,
            };
            let formula = CellValue::Formula(format!("={name}!A1*2"));
            set_value(tx, at(0, 0), formula)?;
            set_value(tx, at(1, 0), CellValue::Text("before".into()))?;
            workbook::protect_sheet(tx, sheet, true)
        })
        .unwrap();
    let report = Calculator::default()
        .calculate(doc, edited.version(), Command::Save, CONTEXT)
        .unwrap();
    session
        .encode(&report.snapshot, SaveTarget::NewFile)
        .unwrap()
}

fn open(bytes: &[u8]) -> (Session<'static>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

#[test]
fn new_results_reach_a_locked_worksheet() {
    for format in formats() {
        let (session, before) = open(&sample(format));
        let doc = session.document(before.version().document).unwrap();
        let sums = cell(&before, 1, 0, 0);
        assert_eq!(
            before.model().formula_cache(sums),
            Some(&CalculatedValue::Number(8.0))
        );
        let input = cell(&before, 0, 0, 0);
        let edited = doc
            .edit(before.version(), |tx| {
                set_value(tx, input, CellValue::Number(50.0))
            })
            .unwrap();
        let report = Calculator::default()
            .calculate(doc, edited.version(), Command::Save, CONTEXT)
            .unwrap();
        let bytes = session
            .encode(&report.snapshot, SaveTarget::NewFile)
            .unwrap();
        let (_, saved) = open(&bytes);
        let sheet = saved.model().order()[1];
        let shown = saved.model().formula_cache(cell(&saved, 1, 0, 0));
        assert_eq!(shown, Some(&CalculatedValue::Number(100.0)), "{format:?}");
        let protection = saved.model().sheet(sheet).unwrap().protection;
        assert_ne!(protection, SheetProtection::None, "{format:?}");
    }
}

#[test]
fn a_locked_or_opened_worksheet_changes_beside_a_new_one() {
    type Edit = fn(&mut Transaction<'_>) -> Result<(), ModelError>;
    let open_second: Edit = |tx| {
        let sheet = tx.model().order()[1];
        workbook::protect_sheet(tx, sheet, false)
    };
    let edits: [(&str, Option<Edit>, Edit); 3] = [
        ("opened and edited", Some(open_second), |tx| {
            let sheet = tx.model().order()[1];
            let at = CellAddress {
                table: sheet,
                row: 1,
                column: 0,
            };
            set_value(tx, at, CellValue::Text("after".into()))
        }),
        ("opened", None, open_second),
        ("locked", None, |tx| {
            let sheet = tx.model().order()[0];
            workbook::protect_sheet(tx, sheet, true)
        }),
    ];
    for format in formats() {
        for (name, first, edit) in edits {
            let (session, before) = open(&sample(format));
            let doc = session.document(before.version().document).unwrap();
            let ready = match first {
                Some(first) => doc.edit(before.version(), first).unwrap(),
                None => before,
            };
            let edited = doc
                .edit(ready.version(), |tx| {
                    edit(tx)?;
                    workbook::add_sheet(tx, "New").map(drop)
                })
                .unwrap();
            let bytes = session
                .encode(&edited, SaveTarget::NewFile)
                .unwrap_or_else(|error| panic!("{format:?} {name}: {error:?}"));
            let (_, saved) = open(&bytes);
            let sheets = |snapshot: &Snapshot| -> Vec<_> {
                let model = snapshot.model();
                let order = model.order().iter();
                order
                    .map(|&id| {
                        let sheet = model.sheet(id).unwrap();
                        let table = workbook::table(model, id).unwrap();
                        let locked = sheet.protection != SheetProtection::None;
                        (sheet.name.clone(), locked, table.value(1, 0))
                    })
                    .collect()
            };
            assert_eq!(sheets(&saved), sheets(&edited), "{format:?} {name}");
        }
    }
}
