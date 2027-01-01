//! One workbook per pivot table feature, built by Excel 16.0.20625. The cells it shows are the expected answers.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use eoc::model::{CellAddress, CellRange, CellValue, DiagnosticKind, ObjectId, Snapshot};
use eoc::table::{edit, pivot, workbook};
use eoc::{SaveTarget, Session};
use zip::ZipArchive;

/// Reports that are still kept as they are and named as unsupported.
const KEPT: &[&str] = &[
    "blank_lines",
    "calculated_field",
    "calculated_item",
    "captions",
    "collapsed",
    "empty_as_zero",
    "empty_items",
    "filter_bottom_percent",
    "filter_date_between",
    "filter_label_between",
    "filter_label_contains",
    "filter_top3",
    "filter_top_sum",
    "filter_value_between",
    "form_compact_repeat",
    "form_outline_repeat",
    "form_tabular_repeat",
    "group_days",
    "group_items",
    "group_months",
    "group_numbers",
    "group_numbers_auto",
    "group_quarters",
    "group_years",
    "group_years_quarters_months",
    "number_formats",
    "page_over",
    "show_difference",
    "show_index",
    "show_percent_column",
    "show_percent_difference",
    "show_percent_of",
    "show_percent_parent",
    "show_percent_parent_column",
    "show_percent_parent_row",
    "show_percent_row",
    "show_percent_running",
    "show_percent_total",
    "show_rank_down",
    "show_rank_up",
    "show_running",
    "sort_by_value",
    "subtotal_functions",
    "values_rows",
];

type Cells = BTreeMap<(u32, u32), CellValue>;

fn files() -> Vec<PathBuf> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "xlsx"))
        .collect();
    files.sort();
    files
}

fn report(snapshot: &Snapshot) -> ObjectId {
    snapshot.model().sheet_by_name("Report").unwrap()
}

fn cells(snapshot: &Snapshot) -> Cells {
    let sheet = workbook::table(snapshot.model(), report(snapshot)).unwrap();
    sheet
        .cells()
        .map(|(at, _)| (at, sheet.value(at.0, at.1)))
        .filter(|(_, value)| *value != CellValue::Blank)
        .collect()
}

/// The first cells that differ, as Excel shows them and as EOC does.
fn differences(excel: &Cells, ours: &Cells) -> Vec<String> {
    let same = |a: Option<&CellValue>, b: Option<&CellValue>| match (a, b) {
        // Excel stores 17 digits, and the last one depends on the order of additions.
        (Some(CellValue::Number(a)), Some(CellValue::Number(b))) => {
            (a - b).abs() <= 1e-14 * a.abs().max(b.abs())
        }
        (a, b) => a == b,
    };
    let mut places: Vec<_> = excel.keys().chain(ours.keys()).collect();
    places.sort_unstable();
    places.dedup();
    places
        .into_iter()
        .filter(|at| !same(excel.get(at), ours.get(at)))
        .map(|at| format!("{at:?} Excel {:?}, EOC {:?}", excel.get(at), ours.get(at)))
        .collect()
}

fn check(path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).unwrap();
    let mut session = Session::default();
    let id = session
        .open_bytes(&data)
        .map_err(|e| format!("open {e:?}"))?;
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let excel = cells(&start);
    let table = report(&start);
    let sheet = workbook::table(start.model(), table).unwrap();
    let Some(stored) = sheet.pivots().first() else {
        let named = start
            .model()
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject);
        return Err(if named { "kept" } else { "lost" }.into());
    };
    let anchor: CellAddress = stored.layout.anchor;
    let output: CellRange = stored.output;
    let first = pivot::refresh(document, &start, anchor).map_err(|e| format!("refresh {e:?}"))?;
    let found = differences(&excel, &cells(&first));
    if !found.is_empty() {
        return Err(format!(
            "{} cells: {}",
            found.len(),
            found[..found.len().min(3)].join("; ")
        ));
    }
    let sheet = workbook::table(first.model(), table).unwrap();
    if sheet.pivots()[0].output != output {
        return Err(format!("range {:?}", sheet.pivots()[0].output));
    }
    let saved = session
        .encode(&first, SaveTarget::NewFile)
        .map_err(|e| format!("save {e:?}"))?;
    if let Ok(dir) = std::env::var("EOC_KEEP") {
        std::fs::write(Path::new(&dir).join(path.file_name().unwrap()), &saved).unwrap();
    }
    let mut other = Session::default();
    let id = other
        .open_bytes(&saved)
        .map_err(|e| format!("reopen {e:?}"))?;
    let reopened = other.document(id).unwrap().snapshot().unwrap();
    let found = differences(&excel, &cells(&reopened));
    if !found.is_empty() {
        return Err(format!("saved: {}", found[..found.len().min(3)].join("; ")));
    }
    Ok(())
}

#[test]
fn every_report_of_excel_has_the_same_cells_after_a_refresh_and_a_save() {
    let mut wrong = Vec::new();
    let mut kept = Vec::new();
    let files = files();
    for path in &files {
        let name = path.file_stem().unwrap().to_str().unwrap();
        match check(path) {
            Ok(()) => println!("same {name}"),
            Err(reason) if reason == "kept" => kept.push(name.to_owned()),
            Err(reason) => wrong.push(format!("{name}: {reason}")),
        }
    }
    println!(
        "{} files, {} kept, {} wrong",
        files.len(),
        kept.len(),
        wrong.len()
    );
    println!("kept: {}", kept.join(" "));
    println!("wrong:\n{}", wrong.join("\n"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(kept, KEPT);
}

fn parts(bytes: &[u8], wanted: impl Fn(&str) -> bool) -> BTreeMap<String, String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut found = BTreeMap::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        if wanted(&name) {
            let mut text = String::new();
            file.read_to_string(&mut text).unwrap();
            found.insert(name, text);
        }
    }
    found
}

fn edits_beside(path: &Path) -> Result<(), String> {
    let data = std::fs::read(path).unwrap();
    let mut session = Session::default();
    let id = session
        .open_bytes(&data)
        .map_err(|e| format!("open {e:?}"))?;
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let excel = cells(&start);
    // Every value Excel stored on the sheet is shown.
    let stored = parts(&data, |name| name == "xl/worksheets/sheet1.xml");
    let stored = stored.values().next().unwrap().matches("<v>").count();
    if excel.len() != stored {
        return Err(format!("{} of {stored} values shown", excel.len()));
    }
    let data_sheet = start.model().sheet_by_name("Data").unwrap();
    let at = |table, row, column| CellAddress { table, row, column };
    let places = [
        at(report(&start), 0, 25),
        at(data_sheet, 1, 2),
        at(data_sheet, 60, 9),
    ];
    let text = CellValue::Text("edited".into());
    let edited = document
        .edit(start.version(), |tx| {
            places
                .iter()
                .try_for_each(|&place| edit::set_value(tx, place, text.clone()))
        })
        .map_err(|e| format!("edit {e:?}"))?;
    let saved = session
        .encode(&edited, SaveTarget::NewFile)
        .map_err(|e| format!("save {e:?}"))?;
    let pivots = |bytes: &[u8]| parts(bytes, |name| name.starts_with("xl/pivot"));
    if pivots(&data) != pivots(&saved) {
        return Err("the parts of the report changed".into());
    }
    let mut other = Session::default();
    let id = other
        .open_bytes(&saved)
        .map_err(|e| format!("reopen {e:?}"))?;
    let reopened = other.document(id).unwrap().snapshot().unwrap();
    let mut expected = excel;
    expected.insert((0, 25), text.clone());
    if cells(&reopened) != expected {
        return Err("the cells of the report sheet changed".into());
    }
    let source = reopened.model().sheet_by_name("Data").unwrap();
    let source = workbook::table(reopened.model(), source).unwrap();
    if [source.value(1, 2), source.value(60, 9)] != [text.clone(), text] {
        return Err("an edit of the source is missing".into());
    }
    Ok(())
}

#[test]
fn a_workbook_can_be_edited_beside_every_report_whether_it_is_understood_or_not() {
    let files = files();
    let wrong: Vec<_> = files
        .iter()
        .filter_map(|path| Some(format!("{}: {}", path.display(), edits_beside(path).err()?)))
        .collect();
    println!(
        "{} files edited beside the report, {} wrong",
        files.len(),
        wrong.len()
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
