//! Edits other than typing on a protected sheet, as Excel 16.0.20625 answered them on 2027-01-01, on sheets
//! that Excel protected and on one that EOC protected. bench/office/excel_locked_edits.ps1 wrote them.
use std::io::{Cursor, Read};
use std::path::Path;

use eoc::{ConversionSubject, DocumentApp, OdfVersion, SaveTarget, Session};

use eoc::model::{
    CellAddress, CellRange, CellValue, Document, DocumentId, ModelError, ObjectId,
    SheetPermissions, Snapshot, Transaction,
};
use eoc::table::edit::{
    Axis, Resize, configure, fill, merge, resize, set_number_format, set_value,
};
use eoc::table::organize::{Arriving, CopiedCells, PasteLimits, extend, paste_cells};
use eoc::table::remap::{SortKey, copy_range, move_range, sort_rows};
use eoc::table::workbook::{add_sheet, new_workbook, protect_sheet, rename_sheet, table};

type Result<T = ()> = std::result::Result<T, ModelError>;

const ANSWERS: &str = include_str!("../../../tests/functions/excel-locked-edits.tsv");
/// EOC does not insert rows and columns into a protected worksheet yet, also where its options allow it.
const REFUSED_BY_EOC: [&str; 2] = ["insert row", "insert column"];

/// The protection of EOC and the three that Excel wrote, each with the answers that count for it.
const BOOKS: [(&str, &str); 4] = [
    ("EOC", "default"),
    ("edits-default.xlsx", "default"),
    ("edits-all.xlsx", "all"),
    ("edits-keyed.xlsx", "keyed"),
];

fn area(table: ObjectId, name: &str) -> CellRange {
    let (first, last) = name.split_once(':').unwrap_or((name, name));
    let place = |cell: &str| {
        let row: u32 = cell[1..].parse().unwrap();
        (row - 1, u32::from(cell.as_bytes()[0] - b'A'))
    };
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
    let area = area(table, name);
    CellAddress {
        table,
        row: area.first_row,
        column: area.first_column,
    }
}

fn value(text: &str) -> CellValue {
    match text.parse() {
        Ok(number) => CellValue::Number(number),
        Err(_) if text.starts_with('=') => CellValue::Formula(text.into()),
        Err(_) => CellValue::Text(text.into()),
    }
}

fn embolden(tx: &mut Transaction<'_>, cell: CellAddress) -> Result {
    let (row, column) = (cell.row, cell.column);
    configure(tx, cell.table, |grid| {
        grid.set_bold(row..row + 1, column..column + 1, true)
    })
}

fn format(tx: &mut Transaction<'_>, cell: CellAddress) -> Result {
    embolden(tx, cell)?;
    set_number_format(tx, cell, Some("0.00".into()))
}

fn opened(file: &str, styled: bool) -> (Session<'static>, DocumentId, ObjectId, ObjectId) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/locked");
    let data = std::fs::read(folder.join(file)).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&data).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let sheet = |name| snapshot.model().sheet_by_name(name).unwrap();
    let ids = (
        sheet(if styled { "Styled" } else { "Plain" }),
        sheet("Free"),
    );
    (session, id, ids.0, ids.1)
}

fn book(styled: bool) -> Result<(Document, ObjectId, ObjectId)> {
    let doc = new_workbook()?;
    let first = doc.snapshot()?;
    let free = first.model().order()[0];
    let mut sheet = free;
    doc.edit(first.version(), |tx| {
        rename_sheet(tx, free, "Free")?;
        sheet = add_sheet(tx, "Locked")?;
        set_value(tx, at(free, "A1"), value("5"))?;
        format(tx, at(free, "A1"))?;
        set_value(tx, at(free, "E1"), value("8"))?;
        merge(tx, area(free, "E1:F1"))?;
        for (cell, text) in [
            ("A1", "1"),
            ("A2", "2"),
            ("A3", "4"),
            ("A4", "3"),
            ("B1", "=A1*10"),
            ("B2", "b"),
            ("B3", "c"),
            ("B4", "d"),
            ("C1", "=A1+100"),
            ("C2", "21"),
            ("C3", "31"),
            ("C4", "41"),
        ] {
            set_value(tx, at(sheet, cell), value(text))?;
        }
        if styled {
            format(tx, at(sheet, "A1"))?;
        }
        configure(tx, sheet, |grid| grid.set_locked(0..4, 0..2, false))?;
        protect_sheet(tx, sheet, true)
    })?;
    Ok((doc, sheet, free))
}

fn shown(snapshot: &Snapshot, sheet: ObjectId) -> Vec<String> {
    let table = table(snapshot.model(), sheet).unwrap();
    let grid = table.grid().unwrap();
    (0..4)
        .flat_map(|row| (0..4).map(move |column| (row, column)))
        .map(|(row, column)| {
            let mut text = match table.value(row, column) {
                _ if grid.is_concealed(row, column) => String::new(),
                CellValue::Blank => String::new(),
                CellValue::Number(number) => number.to_string(),
                CellValue::Formula(text) | CellValue::Text(text) => text,
                other => panic!("{other:?}"),
            };
            text.push_str(if grid.is_locked(row, column) {
                "|locked"
            } else {
                "|open"
            });
            if grid.is_bold(row, column) {
                text.push_str("|bold");
            }
            if grid
                .look(row, column)
                .is_some_and(|look| look.fill.is_some())
            {
                text.push_str("|red");
            }
            if let Some(format) = table.number_format(row, column) {
                text.push('|');
                text.push_str(format);
            }
            if grid.is_wrapped(row, column) {
                text.push_str("|wrap");
            }
            if grid.is_concealed(row, column) {
                text.push_str("|hidden");
            }
            text
        })
        .collect()
}

fn blank(tx: &mut Transaction<'_>, range: CellRange) -> Result {
    for row in 0..range.row_count {
        for column in 0..range.column_count {
            let cell = CellAddress {
                table: range.table,
                row: range.first_row + row,
                column: range.first_column + column,
            };
            set_value(tx, cell, CellValue::Blank)?;
        }
    }
    Ok(())
}

/// None for an action that EOC has no counterpart for.
fn act(tx: &mut Transaction<'_>, name: &str, s: ObjectId, d: ObjectId) -> Option<Result> {
    let sort = |tx: &mut Transaction<'_>, range| {
        let key = SortKey {
            column: 0,
            descending: true,
        };
        sort_rows(tx, range, &[key])
    };
    Some(match name {
        "cut open to open" | "styled cut" => move_range(tx, area(s, "A1"), at(s, "B2")),
        "cut locked to open" => move_range(tx, area(s, "C1"), at(s, "A1")),
        "cut open to locked" => move_range(tx, area(s, "A1"), at(s, "C1")),
        "styled cut free sheet" => move_range(tx, area(d, "A1"), at(s, "B2")),
        "styled cut to free sheet" => move_range(tx, area(s, "A1"), at(d, "C1")),
        "fill right into locked" => fill(tx, area(s, "B1:B2"), area(s, "C1:C2"), 99),
        "fill down open" => fill(tx, area(s, "A1:B1"), area(s, "A2:B4"), 99),
        "fill down open and locked" => fill(tx, area(s, "A1:C1"), area(s, "A2:C4"), 99),
        "styled fill down" => fill(tx, area(s, "A1"), area(s, "A2:A4"), 99),
        "sort open" | "styled sort" => sort(tx, area(s, "A1:B4")),
        "sort open and locked" => sort(tx, area(s, "A1:C4")),
        "clear open" => blank(tx, area(s, "A1:B2")),
        "clear open and locked" => blank(tx, area(s, "B1:C2")),
        "clear empty locked" => blank(tx, area(s, "D3:D4")),
        "bold open" => embolden(tx, at(s, "A1")),
        "bold locked" => embolden(tx, at(s, "C1")),
        "insert row" => resize(tx, s, Axis::Rows, 1, 1, Resize::Insert),
        "delete locked row" => resize(tx, s, Axis::Rows, 1, 1, Resize::Delete),
        "insert column" => resize(tx, s, Axis::Columns, 1, 1, Resize::Insert),
        _ => return None,
    })
}

/// What a copy takes and where it goes.
fn copy(name: &str, s: ObjectId, d: ObjectId) -> Option<(CellRange, CellRange)> {
    Some(match name {
        "copy locked to open" => (area(s, "C1"), area(s, "A1")),
        "copy open to open" => (area(s, "A1"), area(s, "B1")),
        "copy open to locked" => (area(s, "A1"), area(s, "C1")),
        "copy to open and locked" => (area(s, "A1:A2"), area(s, "B1:C2")),
        "copy free sheet to open" => (area(d, "A1"), area(s, "A1")),
        "copy free sheet to locked" => (area(d, "A1"), area(s, "C1")),
        "styled copy" => (area(s, "A1"), area(s, "B2")),
        "copy merged to open" => (area(d, "E1:F1"), area(s, "A3")),
        _ => return None,
    })
}

#[test]
fn a_protected_sheet_takes_the_edits_that_excel_takes() {
    let mut tested = 0;
    let mut wrong = Vec::new();
    for (file, options) in BOOKS {
        for line in ANSWERS.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            if fields[0] != options {
                continue;
            }
            let (name, accepted) = (fields[1], fields[2] == "accepted");
            let styled = name.starts_with("styled");
            let own = file == "EOC";
            // The workbook that EOC makes here has neither fills nor wrapped or hidden cells.
            let plain = |cell: &str| {
                let shown = if cell.ends_with("|hidden") { "5" } else { "" };
                ["|red", "|wrap", "|hidden"]
                    .iter()
                    .fold(format!("{shown}{cell}"), |cell, mark| {
                        cell.replace(mark, "")
                    })
            };
            let expected: Vec<_> = fields[3..19]
                .iter()
                .map(|cell| if own { plain(cell) } else { (*cell).to_owned() })
                .collect();
            for way in ["edit", "extend", "copy_range", "paste_cells"] {
                let (made, session);
                let (doc, sheet, free) = if own {
                    made = book(styled).unwrap();
                    (&made.0, made.1, made.2)
                } else {
                    session = opened(file, styled);
                    let doc = session.0.document(session.1).unwrap();
                    (doc, session.2, session.3)
                };
                let Some(result) = attempt(way, name, doc, sheet, free) else {
                    continue;
                };
                tested += 1;
                let found = shown(&doc.snapshot().unwrap(), sheet);
                if options == "all" && REFUSED_BY_EOC.contains(&name) {
                    assert!(
                        matches!(result, Err(ModelError::Restricted { .. })),
                        "{name}"
                    );
                    continue;
                }
                let refusal = result
                    .as_ref()
                    .err()
                    .is_none_or(|error| matches!(error, ModelError::Restricted { .. }));
                if result.is_ok() != accepted || found != expected || !refusal {
                    let cells: Vec<_> = found
                        .iter()
                        .zip(&expected)
                        .filter(|(a, b)| a != b)
                        .map(|(a, b)| format!("{a} for {b}"))
                        .collect();
                    wrong.push(format!(
                        "{file}\t{name}\t{way}\tExcel {}\t{result:?}\t{}",
                        fields[2],
                        cells.join(", ")
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {tested}\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// None for an action that this way has no counterpart for.
fn attempt(
    way: &str,
    name: &str,
    doc: &Document,
    sheet: ObjectId,
    free: ObjectId,
) -> Option<Result> {
    let source = doc.snapshot().unwrap();
    if way == "edit" {
        let mut known = true;
        let result = doc.edit(source.version(), |tx| {
            act(tx, name, sheet, free).unwrap_or_else(|| {
                known = false;
                Ok(())
            })
        });
        return known.then(|| result.map(drop));
    }
    if way == "extend" {
        let (from, whole) = (area(sheet, "A1"), area(sheet, "A1:A4"));
        let change = |tx: &mut Transaction<'_>| extend(tx, from, whole, 99);
        return (name == "styled fill down").then(|| doc.edit(source.version(), change).map(drop));
    }
    let (range, to) = copy(name, sheet, free)?;
    if way == "copy_range" {
        let first = CellAddress {
            table: to.table,
            row: to.first_row,
            column: to.first_column,
        };
        let change = |tx: &mut Transaction<'_>| copy_range(tx, range, first);
        return (to.row_count == 1).then(|| doc.edit(source.version(), change).map(drop));
    }
    let copied = CopiedCells {
        source: &source,
        range,
        address: None,
        above: Arriving::default(),
    };
    let limits = PasteLimits {
        cells: 99,
        excel: false,
    };
    Some(paste_cells(doc, source.version(), copied, to, limits).map(drop))
}

fn first_sheet(bytes: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name("xl/worksheets/sheet1.xml").unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

/// Options that were changed have to reach the file, and a file that cannot hold them has to say so.
#[test]
fn changed_options_are_saved_or_refused_but_never_lost() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/locked");
    let all = SheetPermissions {
        format_cells: true,
        format_columns: true,
        format_rows: true,
        insert_columns: true,
        insert_rows: true,
        insert_links: true,
        delete_columns: true,
        delete_rows: true,
        sort: true,
        filter: true,
        pivots: true,
        objects: true,
        scenarios: true,
    };
    let some = SheetPermissions {
        sort: true,
        format_rows: true,
        scenarios: true,
        ..SheetPermissions::default()
    };
    for file in ["edits-default.xlsx", "edits-all.xlsx"] {
        for wanted in [SheetPermissions::default(), some, all] {
            let mut session = Session::default();
            let data = std::fs::read(folder.join(file)).unwrap();
            let id = session.open_bytes(&data).unwrap();
            let doc = session.document(id).unwrap();
            let start = doc.snapshot().unwrap();
            let sheet = start.model().order()[0];
            let changed = doc
                .edit(start.version(), |tx| {
                    tx.set_sheet_permissions(sheet, wanted)
                })
                .unwrap();
            let saved = session.encode(&changed, SaveTarget::NewFile).unwrap();
            let mut again = Session::default();
            let id = again.open_bytes(&saved).unwrap();
            let reopened = again.document(id).unwrap().snapshot().unwrap();
            let order = reopened.model().order();
            assert_eq!(
                reopened.model().sheet_permissions(order[0]),
                wanted,
                "{file}"
            );
            // The neighbor keeps what it had.
            let other = start.model().order()[1];
            assert_eq!(
                reopened.model().sheet_permissions(order[1]),
                start.model().sheet_permissions(other)
            );
            let text = first_sheet(&saved);
            assert_eq!(text.contains(r#" sort="0""#), wanted.sort, "{text}");
            // Without a password the protection can be taken off, before and after saving.
            let doc = again.document(id).unwrap();
            let free = doc
                .edit(reopened.version(), |tx| protect_sheet(tx, order[0], false))
                .unwrap();
            assert!(again.encode(&free, SaveTarget::NewFile).is_ok());
        }
    }

    let (session, id, sheet, _) = opened("edits-keyed.xlsx", false);
    let doc = session.document(id).unwrap();
    let refused = doc.edit(doc.snapshot().unwrap().version(), |tx| {
        tx.set_sheet_permissions(sheet, all)
    });
    assert!(matches!(refused.err(), Some(ModelError::Restricted { .. })));

    let mut session = Session::default();
    let data = std::fs::read(folder.join("edits-all.xlsx")).unwrap();
    let id = session.open_bytes(&data).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let plan = session
        .plan_conversion(&state, DocumentApp::Table.odf(OdfVersion::V1_4))
        .unwrap();
    for &sheet in &state.model().order()[..2] {
        assert!(
            plan.differences()
                .iter()
                .any(|change| change.subject == ConversionSubject::SheetPermissions(sheet))
        );
    }
    let mut open = Session::default();
    let id = open.open_bytes(&plan.encode_confirmed().unwrap()).unwrap();
    let doc = open.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().order()[0];
    // What nobody changed is no reason to refuse, and protecting a worksheet is none either.
    let typed = doc
        .edit(start.version(), |tx| {
            protect_sheet(tx, sheet, false)?;
            protect_sheet(tx, sheet, true)?;
            set_value(tx, at(sheet, "A1"), value("9"))
        })
        .unwrap();
    assert!(open.encode(&typed, SaveTarget::NewFile).is_ok());
    let changed = doc
        .edit(typed.version(), |tx| tx.set_sheet_permissions(sheet, some))
        .unwrap();
    assert!(matches!(
        open.encode(&changed, SaveTarget::NewFile),
        Err(eoc::FileError::UnsupportedPermission {
            option: "format_rows",
            ..
        })
    ));
}
