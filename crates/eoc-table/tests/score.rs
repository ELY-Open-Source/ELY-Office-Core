use eoc_model::{
    CellAddress, CellValue, Document, ModelError, ObjectId, SheetVisibility, Snapshot,
};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::eval::Context;
use eoc_table::format::Locale;
use eoc_table::score::{Error, Grant, MAX_COLUMNS, MAX_ROWS};
use eoc_table::{edit, workbook};

fn put(doc: &Document, sheet: ObjectId, cells: &[(u32, u32, CellValue)]) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        for (row, column, value) in cells {
            let at = CellAddress {
                table: sheet,
                row: *row,
                column: *column,
            };
            edit::set_value(tx, at, value.clone())?;
        }
        Ok(())
    })
    .unwrap()
}

fn text(value: &str) -> CellValue {
    CellValue::Text(value.into())
}

fn board() -> (Document, ObjectId) {
    let doc = workbook::new_workbook().unwrap();
    let sheet = doc.snapshot().unwrap().model().order()[0];
    put(
        &doc,
        sheet,
        &[
            (0, 0, text("Team")),
            (0, 1, text("secret")),
            (0, 2, text(" Points ")),
            (1, 0, text("Lions")),
            (1, 1, text("private")),
            (1, 2, CellValue::Number(3.)),
            (2, 0, text("Reserve")),
            (3, 0, text("Owls")),
            (3, 2, CellValue::Formula("=C2*2".into())),
            (5, 0, text("below the gap")),
            (0, 4, text("beyond the gap")),
        ],
    );
    let doc_version = doc.snapshot().unwrap().version();
    doc.edit(doc_version, |tx| {
        edit::configure(tx, sheet, |grid| {
            grid.columns.set_hidden(1..2, true)?;
            grid.rows.set_hidden(2..3, true)
        })?;
        let at = CellAddress {
            table: sheet,
            row: 1,
            column: 2,
        };
        edit::set_number_format(tx, at, Some("0.0".into()))
    })
    .unwrap();
    (doc, sheet)
}

#[test]
fn only_the_displayed_table_is_read_and_the_workbook_is_unchanged() {
    let (doc, _) = board();
    let base = doc.snapshot().unwrap();
    let grant = Grant::new(&base, "Sheet1").unwrap();
    assert!(!grant.read(&base, Locale::default()).unwrap().settled);
    let context = Context {
        now: 0.,
        seed: 0,
        cell_limit: 1000,
    };
    Calculator::default()
        .calculate(&doc, base.version(), Command::Full, context)
        .unwrap();
    let ready = doc.snapshot().unwrap();
    let read = grant.read(&ready, Locale::default()).unwrap();
    assert!(read.settled);
    assert_eq!(read.version, ready.version());
    assert_eq!(
        read.rows,
        [["Team", "Points"], ["Lions", "3.0"], ["Owls", "6"]]
    );
    let after = doc.snapshot().unwrap();
    assert_eq!(after.version(), ready.version());
    assert_eq!(after.content_id(), base.content_id());
}

#[test]
fn a_grant_covers_one_visible_sheet_of_one_workbook() {
    let (doc, sheet) = board();
    let base = doc.snapshot().unwrap();
    assert_eq!(Grant::new(&base, "Other"), Err(Error::MissingSheet));
    let grant = Grant::new(&base, "Sheet1").unwrap();
    assert_eq!(grant.sheet(), sheet);
    let (foreign, _) = board();
    assert_eq!(
        grant.read(&foreign.snapshot().unwrap(), Locale::default()),
        Err(Error::WrongDocument)
    );
    let mut added = None;
    let renamed = doc
        .edit(base.version(), |tx| {
            added = Some(workbook::add_sheet(tx, "Extra")?);
            workbook::rename_sheet(tx, sheet, "Final")
        })
        .unwrap();
    assert!(grant.read(&renamed, Locale::default()).is_ok());
    let empty = Grant::new(&renamed, "Extra").unwrap();
    let blank = empty.read(&renamed, Locale::default()).unwrap();
    assert!(blank.rows.is_empty() && blank.settled);
    let hidden = doc
        .edit(renamed.version(), |tx| {
            workbook::set_visibility(tx, sheet, SheetVisibility::Hidden)
        })
        .unwrap();
    assert_eq!(
        grant.read(&hidden, Locale::default()),
        Err(Error::HiddenSheet)
    );
    assert_eq!(Grant::new(&hidden, "Final"), Err(Error::HiddenSheet));
    let gone = doc
        .edit(hidden.version(), |tx| -> Result<(), ModelError> {
            tx.remove(sheet).map(drop)
        })
        .unwrap();
    assert_eq!(
        grant.read(&gone, Locale::default()),
        Err(Error::MissingSheet)
    );
}

#[test]
fn an_oversized_table_is_refused_instead_of_cut() {
    for (rows, columns) in [
        (MAX_ROWS as u32, MAX_COLUMNS as u32),
        (MAX_ROWS as u32 + 1, 1),
        (1, MAX_COLUMNS as u32 + 1),
    ] {
        let doc = workbook::new_workbook().unwrap();
        let sheet = doc.snapshot().unwrap().model().order()[0];
        let cells: Vec<_> = (0..rows)
            .flat_map(|r| (0..columns).map(move |c| (r, c, text("1"))))
            .collect();
        let snapshot = put(&doc, sheet, &cells);
        let read = Grant::new(&snapshot, "Sheet1")
            .unwrap()
            .read(&snapshot, Locale::default());
        if (rows as usize, columns as usize) == (MAX_ROWS, MAX_COLUMNS) {
            assert_eq!(read.unwrap().rows.len(), MAX_ROWS);
        } else {
            assert_eq!(read, Err(Error::TooLarge));
        }
    }
}
