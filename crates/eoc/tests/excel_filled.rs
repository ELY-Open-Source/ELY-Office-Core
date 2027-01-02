//! What Ctrl+D, Ctrl+R and the fill handle take along, compared with the workbooks that Excel 16.0.20625 saved before and
//! after it filled. bench/office/excel_filled.ps1 wrote them, each case on a worksheet of its own.
use std::path::Path;

use eoc::desk::{Basis, Clipboard, Command, Desk, Operation, Request};
use eoc::model::{
    CellAddress, CellRange, CellValue, Comment, CommentTarget, DocumentId, Format, Model, ObjectId,
    Script, Snapshot, Strike, Table, Underline,
};
use eoc::table::edit::fill;
use eoc::table::formula::shift;
use eoc::table::organize::extend;
use eoc::table::workbook::table;
use eoc::{DocumentApp, OdfVersion, SaveTarget, Session};

const ANSWERS: &str = include_str!("../../../tests/functions/excel-filled.tsv");
const ROWS: u32 = 6;
const COLUMNS: u32 = 4;

struct Case {
    sheet: &'static str,
    name: &'static str,
    way: &'static str,
    area: &'static str,
    accepted: bool,
}

/// A thread has no worksheet in the workbooks, because Excel keeps its author in a list of persons.
fn cases() -> impl Iterator<Item = Case> {
    ANSWERS.lines().filter_map(|line| {
        let fields: Vec<_> = line.split('\t').collect();
        let ["case", sheet, name, way, area, answer] = *fields else {
            return None;
        };
        (sheet != "-").then_some(Case {
            sheet,
            name,
            way,
            area,
            accepted: answer == "accepted",
        })
    })
}

fn open(session: &mut Session<'_>, file: &str) -> DocumentId {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/filled");
    let data = std::fs::read(folder.join(file)).unwrap();
    session.open_bytes(&data).unwrap()
}

fn place(cell: &str) -> (u32, u32) {
    let row: u32 = cell[1..].parse().unwrap();
    (row - 1, u32::from(cell.as_bytes()[0] - b'A'))
}

impl Case {
    /// The cells that Excel repeats and those that it fills.
    fn ranges(&self, sheet: &Table, id: ObjectId) -> (CellRange, CellRange) {
        let (first, last) = self.area.split_once(':').unwrap_or((self.area, self.area));
        let (mut first, last) = (place(first), place(last));
        // A single row takes the one above it.
        if self.way == "Down" && first.0 == last.0 {
            first.0 -= 1;
        }
        let anchor = sheet.cell(first.0, first.1);
        let (height, width) = anchor.map_or((1, 1), |cell| (cell.row_span, cell.column_span));
        let range = |rows: (u32, u32), columns: (u32, u32)| CellRange {
            table: id,
            first_row: rows.0,
            first_column: columns.0,
            row_count: rows.1 - rows.0,
            column_count: columns.1 - columns.0,
        };
        let (bottom, right) = (last.0 + 1, last.1 + 1);
        if self.way == "Right" {
            let middle = first.1 + width;
            (
                range((first.0, bottom), (first.1, middle)),
                range((first.0, bottom), (middle, right)),
            )
        } else {
            let middle = first.0 + height;
            (
                range((first.0, middle), (first.1, right)),
                range((middle, bottom), (first.1, right)),
            )
        }
    }
}

/// The font of every byte of a text, wherever it is stated.
fn fonts(model: &Model, at: CellAddress) -> Vec<Format> {
    let sheet = table(model, at.table).unwrap();
    let CellValue::Text(text) = sheet.value(at.row, at.column) else {
        return Vec::new();
    };
    let mut plain = Format {
        bold: Some(false),
        italic: Some(false),
        color_rgb: Some([0; 3]),
        script: Some(Script::Baseline),
        underline: Some(Underline::None),
        strike: Some(Strike::None),
        ..Format::default()
    };
    plain.overlay(&model.cell_format(at).unwrap());
    let runs = sheet.rich_text(at.row, at.column);
    (0..text.len())
        .map(|byte| {
            let mut font = plain.clone();
            for run in runs.iter().filter(|run| run.bytes.contains(&byte)) {
                font.overlay(&run.format);
            }
            font
        })
        .collect()
}

/// All that a fill can change in a cell.
fn cell(model: &Model, id: ObjectId, row: u32, column: u32) -> String {
    let sheet = table(model, id).unwrap();
    let plain = Default::default();
    let grid = sheet.grid().unwrap_or(&plain);
    let merged = sheet.cell(row, column).filter(|cell| cell.is_merged());
    let covers = |range: CellRange| {
        (range.first_row..range.first_row + range.row_count).contains(&row)
            && (range.first_column..range.first_column + range.column_count).contains(&column)
    };
    let rules = sheet.annotations().rules.iter();
    let rules = rules.filter(|rule| covers(rule.range)).map(|rule| {
        let (down, right) = (row - rule.range.first_row, column - rule.range.first_column);
        let formulas = rule.formulas.iter();
        let here = formulas.map(|text| shift(text, down.into(), right.into()).unwrap());
        format!("{:?} {:?}", rule.kind, here.collect::<Vec<_>>())
    });
    let mut rules: Vec<_> = rules.collect();
    rules.sort();
    let links = sheet.links().iter();
    let links = links.filter(|link| link.rows.contains(&row) && link.columns.contains(&column));
    let mut links: Vec<_> = links.map(|link| format!("{:?}", link.location)).collect();
    links.sort();
    format!(
        "{:?} number {:?} merged {:?} covered {} bold {} wrap {} {:?} locked {} hidden {} look {:?} fonts {:?} rules {rules:?} links {links:?}",
        sheet.value(row, column),
        sheet.number_format(row, column),
        merged.map(|cell| (cell.row_span, cell.column_span)),
        !sheet.is_anchor(row, column),
        grid.is_bold(row, column),
        grid.is_wrapped(row, column),
        grid.direction(row, column),
        grid.is_locked(row, column),
        grid.is_concealed(row, column),
        grid.look(row, column).cloned().unwrap_or_default(),
        fonts(
            model,
            CellAddress {
                table: id,
                row,
                column
            }
        ),
    )
}

fn cells(snapshot: &Snapshot, name: &str) -> Vec<String> {
    let model = snapshot.model();
    let id = model.sheet_by_name(name).unwrap();
    (0..ROWS)
        .flat_map(|row| (0..COLUMNS).map(move |column| (row, column)))
        .map(|(row, column)| cell(model, id, row, column))
        .collect()
}

fn differences(case: &Case, found: &[String], expected: &[String], wrong: &mut Vec<String>) {
    for (at, (a, b)) in found.iter().zip(expected).enumerate() {
        if a != b {
            let (row, column) = (at as u32 / COLUMNS, at as u32 % COLUMNS);
            let column = char::from(b'A' + column as u8);
            wrong.push(format!(
                "{} {column}{}\n  EOC   {a}\n  Excel {b}",
                case.name,
                row + 1
            ));
        }
    }
}

/// Fills as a host does, with the command behind Ctrl+D and Ctrl+R, and drags with the fill handle.
fn run(session: &Session<'_>, id: DocumentId, desk: &mut Desk, case: &Case) -> bool {
    let doc = session.document(id).unwrap();
    let before = doc.snapshot().unwrap();
    let sheet = before.model().sheet_by_name(case.sheet).unwrap();
    let (source, destination) = case.ranges(table(before.model(), sheet).unwrap(), sheet);
    if case.way == "Drag" {
        let whole = CellRange {
            row_count: source.row_count + destination.row_count,
            ..source
        };
        let dragged = doc.edit(before.version(), |tx| extend(tx, source, whole, 99));
        return dragged.is_ok();
    }
    let request = Request {
        basis: Basis::revision(before.version().revision),
        view: None,
        command: Command::Transaction(vec![Operation::FillCells {
            source,
            destination,
        }]),
    };
    let mut clipboard = Clipboard::default();
    desk.apply(session, id, &mut clipboard, &request, &|| false)
        .is_ok()
}

#[test]
fn a_fill_takes_along_what_excel_takes_and_a_saved_workbook_keeps_it() {
    let mut session = Session::default();
    let id = open(&mut session, "before.xlsx");
    let filled = open(&mut session, "after.xlsx");
    let excel = session.document(filled).unwrap().snapshot().unwrap();
    let mut desk = Desk::default();
    let (mut tested, mut wrong) = (0, Vec::new());
    for case in cases() {
        tested += 1;
        if run(&session, id, &mut desk, &case) != case.accepted {
            wrong.push(format!(
                "{}: accepted by Excel {}",
                case.name, case.accepted
            ));
        }
        let now = session.document(id).unwrap().snapshot().unwrap();
        let (found, expected) = (cells(&now, case.sheet), cells(&excel, case.sheet));
        differences(&case, &found, &expected, &mut wrong);
    }
    assert_eq!(tested, 54);
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));

    let now = session.document(id).unwrap().snapshot().unwrap();
    let saved = session.encode(&now, SaveTarget::NewFile).unwrap();
    let mut again = Session::default();
    let id = again.open_bytes(&saved).unwrap();
    let reopened = again.document(id).unwrap().snapshot().unwrap();
    for case in cases() {
        let (found, expected) = (cells(&reopened, case.sheet), cells(&now, case.sheet));
        differences(&case, &found, &expected, &mut wrong);
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn an_ods_workbook_keeps_what_a_fill_brought() {
    let mut session = Session::default();
    let id = open(&mut session, "before.xlsx");
    let start = session.document(id).unwrap().snapshot().unwrap();
    let target = DocumentApp::Table.odf(OdfVersion::V1_4);
    let plan = session.plan_conversion(&start, target).unwrap();
    let mut ods = Session::default();
    let id = ods.open_bytes(&plan.encode_confirmed().unwrap()).unwrap();
    let mut desk = Desk::default();
    // Options of a protection have no place in ODS, so those worksheets answer differently.
    let free = || {
        cases().filter(|case| {
            case.accepted && !case.name.contains(" only") && !case.name.contains("locked")
        })
    };
    for case in free() {
        assert!(run(&ods, id, &mut desk, &case), "{}", case.name);
    }
    let now = ods.document(id).unwrap().snapshot().unwrap();
    let look = |name| cells(&now, name)[COLUMNS as usize].clone();
    assert_eq!(look("C1"), cells(&now, "C1")[0]);
    assert!(
        look("C1").contains("bold true wrap true")
            && look("C1").contains("locked false hidden true")
    );
    let saved = ods.encode(&now, SaveTarget::NewFile).unwrap();
    let mut again = Session::default();
    let id = again.open_bytes(&saved).unwrap();
    let reopened = again.document(id).unwrap().snapshot().unwrap();
    let mut wrong = Vec::new();
    for case in free() {
        let (found, expected) = (cells(&reopened, case.sheet), cells(&now, case.sheet));
        differences(&case, &found, &expected, &mut wrong);
    }
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn notes_stay_where_they_are() {
    let mut session = Session::default();
    let id = open(&mut session, "before.xlsx");
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let sheet = start.model().sheet_by_name("C17").unwrap();
    let at = |row| CellAddress {
        table: sheet,
        row,
        column: 0,
    };
    let noted = doc
        .edit(start.version(), |tx| {
            for row in [0, 2] {
                tx.insert_comment(Comment {
                    target: CommentTarget::Cell(at(row)),
                    author: "EOC".into(),
                    created_unix_ms: 0,
                    text: format!("row {row}"),
                })?;
            }
            Ok(())
        })
        .unwrap();
    let notes = |snapshot: &Snapshot| -> Vec<_> {
        let all = snapshot.model().comments();
        all.map(|(_, note)| note.clone()).collect()
    };
    assert_eq!(notes(&noted).len(), 2);
    let area = |first_row, row_count| CellRange {
        table: sheet,
        first_row,
        first_column: 0,
        row_count,
        column_count: 1,
    };
    let filled = doc
        .edit(noted.version(), |tx| fill(tx, area(0, 1), area(1, 3), 99))
        .unwrap();
    assert_eq!(notes(&filled), notes(&noted));
}
