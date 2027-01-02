//! One workbook per pivot table feature, built by Excel 16.0.20625. The cells it shows are the expected answers.
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eoc::model::{
    CalculatedValue, CellAddress, CellFill, CellHorizontal, CellKind, CellPoint, CellRange,
    CellValue, DiagnosticKind, Document, ModelError, Object, ObjectId, PivotAxis, PivotForm,
    PivotFunction, PivotGroup, PivotItem, PivotLayout, PivotMeasure, SheetGraphic, Snapshot,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::eval::Context;
use eoc::table::{edit, pivot, slicers, structured, workbook};
use eoc::{SaveTarget, Session};
use zip::ZipArchive;

/// Reports that are still kept as they are and named as unsupported.
const KEPT: &[&str] = &[
    "blank_lines",
    "calculated_item",
    "empty_as_zero",
    "empty_items",
    "grow_blank_date",
];

/// Several values among the row fields, or before the last column field.
const STACKED: [&str; 24] = [
    "across_first",
    "across_first_two",
    "across_middle",
    "stacked_closed",
    "stacked_first",
    "stacked_first_columns",
    "stacked_last",
    "stacked_last_columns",
    "stacked_no_subtotals",
    "stacked_no_totals",
    "stacked_only",
    "stacked_only_columns",
    "stacked_outline_below",
    "stacked_outline_first",
    "stacked_outline_last",
    "stacked_outline_middle",
    "stacked_share",
    "stacked_tabular_first",
    "stacked_tabular_last",
    "stacked_tabular_middle",
    "stacked_two_below",
    "stacked_two_first",
    "stacked_two_last",
    "stacked_two_middle",
];

/// Fields with chosen or several subtotal functions.
const TOTALS: [&str; 30] = [
    "totals_all",
    "totals_both",
    "totals_closed",
    "totals_columns",
    "totals_cross",
    "totals_grouped",
    "totals_inner",
    "totals_inner_closed",
    "totals_inner_columns",
    "totals_inner_cross",
    "totals_inner_default",
    "totals_inner_no_grand",
    "totals_inner_outer",
    "totals_inner_stacked",
    "totals_inner_three",
    "totals_inner_values",
    "totals_one",
    "totals_one_tabular",
    "totals_only_field",
    "totals_same",
    "totals_share",
    "totals_sorted",
    "totals_stacked",
    "totals_stacked_first",
    "totals_three",
    "totals_two",
    "totals_two_outline",
    "totals_two_tabular",
    "totals_usual_cross",
    "totals_values",
];

/// Items, groups, fields and subtotals with captions of their own.
const RENAMED: [&str; 21] = [
    "renamed_column",
    "renamed_date",
    "renamed_field",
    "renamed_filter",
    "renamed_filter_old",
    "renamed_get",
    "renamed_gone",
    "renamed_group",
    "renamed_group_shared",
    "renamed_hidden",
    "renamed_item",
    "renamed_item_descending",
    "renamed_item_shared",
    "renamed_item_sorted",
    "renamed_month",
    "renamed_number",
    "renamed_page",
    "renamed_range",
    "renamed_subtotal",
    "renamed_tabular",
    "renamed_taken",
];

/// Filters in several columns.
const PAGES: [&str; 14] = [
    "pages_down_1",
    "pages_down_2",
    "pages_down_2_four",
    "pages_down_3_four",
    "pages_down_9",
    "pages_down_several",
    "pages_over_0",
    "pages_over_1",
    "pages_over_2",
    "pages_over_2_four",
    "pages_over_3_four",
    "pages_over_one",
    "pages_over_single",
    "pages_over_wide",
];

/// Texts that differ only in capitals or are long.
const TEXTS: [&str; 17] = [
    "text_case",
    "text_case_absent",
    "text_case_get",
    "text_case_group",
    "text_case_hidden",
    "text_case_inner",
    "text_case_label",
    "text_case_page",
    "text_case_renamed",
    "text_case_slicer",
    "text_case_slicer_out",
    "text_case_sorted",
    "text_case_top",
    "text_letters",
    "text_long",
    "text_long_absent",
    "text_long_column",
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

/// The number formats of the cells around the reports.
fn formats(snapshot: &Snapshot) -> BTreeMap<(u32, u32), String> {
    let sheet = workbook::table(snapshot.model(), report(snapshot)).unwrap();
    (0..90)
        .flat_map(|row| (0..30).map(move |column| (row, column)))
        .filter_map(|at| Some((at, sheet.number_format(at.0, at.1)?.to_owned())))
        .collect()
}

/// Alignment, indent, bold text and filling.
type Look = (CellHorizontal, u32, bool, Option<CellFill>);

/// Cells with a look of their own.
fn alignments(snapshot: &Snapshot) -> BTreeMap<(u32, u32), Look> {
    let sheet = workbook::table(snapshot.model(), report(snapshot)).unwrap();
    let Some(grid) = sheet.grid() else {
        return BTreeMap::new();
    };
    (0..90)
        .flat_map(|row| (0..30).map(move |column| (row, column)))
        .filter_map(|at| {
            let look = grid.look(at.0, at.1).cloned().unwrap_or_default();
            let (alignment, bold) = (look.alignment, grid.is_bold(at.0, at.1));
            let own = (alignment.horizontal, alignment.indent_emu, bold, look.fill);
            (own != (CellHorizontal::General, 0, false, None)).then_some((at, own))
        })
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

/// A refresh reads only results that EOC calculated itself, so formulas in the source come first.
fn calculated(document: &Document, state: &Snapshot) -> Snapshot {
    let formulas = state.model().order().iter().any(|&id| {
        let sheet = workbook::table(state.model(), id).unwrap();
        sheet.indexed_cells(CellKind::Formula).next().is_some()
    });
    if !formulas {
        return state.clone();
    }
    let context = Context {
        now: 46_388.0,
        seed: 1,
        cell_limit: 4_096,
    };
    let report = Calculator::default()
        .calculate(document, state.version(), Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    report.snapshot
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
    let current = calculated(document, &start);
    let first = pivot::refresh(document, &current, anchor).map_err(|e| format!("refresh {e:?}"))?;
    let found = differences(&excel, &cells(&first));
    if !found.is_empty() {
        return Err(format!(
            "{} cells: {}",
            found.len(),
            found[..found.len().min(3)].join("; ")
        ));
    }
    if formats(&first) != formats(&start) {
        return Err("number formats".into());
    }
    if alignments(&first) != alignments(&start) {
        return Err("alignments".into());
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
    let caches = |bytes: &[u8]| {
        let found = parts(bytes, |name| {
            name.starts_with("xl/pivotCache/pivotCacheDefinition")
        });
        found.len()
    };
    if caches(&saved) != caches(&data) {
        return Err(format!("{} cache parts", caches(&saved)));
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

/// The same edit of the source and the same refresh, done by Excel in one file and by EOC in the other.
#[test]
fn groups_follow_a_growing_source_as_in_excel() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let number = CellValue::Number;
    let text = |s: &str| CellValue::Text(s.into());
    let painted = vec![
        ((1, 0), text("Centre")),
        ((2, 0), text("East")),
        ((6, 0), text("East")),
        ((10, 0), text("East")),
    ];
    let cases = [
        (
            "source_table",
            vec![
                ((12, 0), text("Centre")),
                ((12, 1), text("Pen")),
                ((12, 2), number(14.)),
            ],
        ),
        (
            "source_name",
            vec![
                ((13, 0), text("North")),
                ((13, 1), text("Pen")),
                ((13, 2), number(14.)),
            ],
        ),
        (
            "source_columns",
            vec![
                ((13, 0), text("North")),
                ((13, 1), text("Pen")),
                ((13, 2), number(14.)),
            ],
        ),
        (
            "source_long",
            vec![((24, 4), number(1.)), ((19, 2), number(5.))],
        ),
        ("closed_field_new", vec![((1, 0), text("Centre"))]),
        ("closed_each_new", vec![((1, 0), text("Centre"))]),
        ("closed_one_new", vec![((1, 0), text("Centre"))]),
        (
            "source_shared",
            vec![((1, 0), text("Centre")), ((2, 2), number(100.))],
        ),
        ("format_grow", vec![((1, 0), text("Centre"))]),
        (
            "format_shrink",
            vec![
                ((2, 0), text("East")),
                ((6, 0), text("East")),
                ((10, 0), text("East")),
            ],
        ),
        ("format_two", vec![((1, 0), text("Centre"))]),
        ("format_source", vec![((1, 0), text("Centre"))]),
        ("format_dates", vec![((1, 2), number(45_100.))]),
        ("format_dates_own", vec![((1, 2), number(45_100.))]),
        ("format_dates_column", vec![((1, 2), number(45_100.))]),
        ("format_dates_inner", vec![((1, 2), number(45_100.))]),
        ("format_dates_total", vec![((1, 2), number(45_100.))]),
        ("format_dates_page", vec![((1, 0), text("Centre"))]),
        (
            "limit_top_outer",
            vec![((1, 4), number(40.)), ((2, 4), number(1.))],
        ),
        (
            "limit_value_above",
            vec![((1, 4), number(40.)), ((2, 4), number(1.))],
        ),
        ("limit_label_not", vec![((1, 0), text("Centre"))]),
        (
            "sorted_inner",
            vec![((1, 4), number(40.)), ((2, 4), number(1.))],
        ),
        (
            "sorted_outer",
            vec![((1, 4), number(40.)), ((2, 4), number(1.))],
        ),
        (
            "sorted_empty",
            vec![((1, 4), text("x")), ((9, 4), number(-5.))],
        ),
        ("painted_cell", painted.clone()),
        ("painted_column", painted.clone()),
        ("painted_heading", painted.clone()),
        ("painted_item_group", painted.clone()),
        ("painted_item_row", painted.clone()),
        ("painted_labels", painted.clone()),
        ("painted_table", painted.clone()),
        ("painted_total_column", painted.clone()),
        ("painted_total_row", painted.clone()),
        ("painted_values", painted.clone()),
        (
            "made_field",
            vec![((1, 2), number(30.)), ((2, 0), text("Centre"))],
        ),
        (
            "made_field_functions",
            vec![((1, 2), number(30.)), ((2, 0), text("Centre"))],
        ),
        (
            "made_field_nested",
            vec![((1, 2), number(30.)), ((2, 0), text("Centre"))],
        ),
        (
            "made_field_zero",
            vec![((1, 2), number(30.)), ((2, 0), text("Centre"))],
        ),
        ("source_shared_group", vec![((2, 2), number(30.))]),
        ("source_renamed", vec![((2, 2), number(100.))]),
        ("source_unlisted", vec![((2, 2), number(100.))]),
        (
            "grow_months",
            vec![((1, 3), number(46_400.)), ((2, 3), number(44_000.5))],
        ),
        (
            "grow_days",
            vec![((1, 3), number(45_940.)), ((2, 3), number(44_990.))],
        ),
        ("grow_fixed", vec![((1, 3), number(46_400.))]),
        (
            "grow_numbers",
            vec![((1, 4), number(30.)), ((2, 4), number(-3.))],
        ),
        (
            "grow_numbers_fixed",
            vec![((1, 4), number(30.)), ((2, 4), number(-3.))],
        ),
        (
            "grow_numbers_fraction",
            vec![((1, 5), number(20.25)), ((2, 5), number(10.))],
        ),
        (
            "select_numbers",
            vec![
                ((1, 4), number(30.)),
                ((2, 4), number(6.)),
                ((3, 4), number(10.)),
            ],
        ),
        (
            "select_months",
            vec![
                ((1, 3), number(45_148.)),
                ((2, 3), number(45_035.)),
                ((3, 3), number(45_070.5)),
            ],
        ),
        (
            "select_years",
            vec![
                ((1, 3), number(46_400.)),
                ((2, 3), number(44_500.)),
                ((3, 3), number(45_400.5)),
            ],
        ),
        (
            "select_page",
            vec![((1, 3), number(45_148.)), ((2, 3), number(45_070.5))],
        ),
        (
            "select_pages",
            vec![
                ((1, 3), number(45_148.)),
                ((2, 3), number(45_070.5)),
                ((3, 3), number(45_010.)),
            ],
        ),
        (
            "grow_items",
            vec![((1, 0), CellValue::Text("Centre".into()))],
        ),
    ];
    let change = |name| (name, vec![((1, 3), number(30.)), ((2, 0), text("Centre"))]);
    let stacked = STACKED.into_iter().chain(TOTALS).chain(RENAMED).map(change);
    let wide = |name| (name, vec![((1, 5), number(30.)), ((2, 0), text("Centre"))]);
    let stacked = stacked.chain(PAGES.into_iter().map(wide));
    let texts = TEXTS.into_iter().map(|name| {
        let (name, mut edits) = change(name);
        if name.starts_with("text_case") {
            edits.push(((1, 0), text("NORTH")));
        }
        (name, edits)
    });
    let stacked = stacked.chain(texts);
    let mut wrong = Vec::new();
    for (name, edits) in cases.into_iter().chain(stacked) {
        let check = || -> Result<(), String> {
            let open = |path: PathBuf| std::fs::read(path).unwrap();
            let mut session = Session::default();
            let id = session
                .open_bytes(&open(fixtures.join(format!("{name}.xlsx"))))
                .map_err(|e| format!("open {e:?}"))?;
            let after = session.document(id).unwrap().snapshot().unwrap();
            let excel = cells(&after);
            let mut session = Session::default();
            let id = session
                .open_bytes(&open(fixtures.join(format!("before/{name}.xlsx"))))
                .map_err(|e| format!("open before {e:?}"))?;
            let document = session.document(id).unwrap();
            let start = document.snapshot().unwrap();
            let data = start.model().sheet_by_name("Data").unwrap();
            let edited = document
                .edit(start.version(), |tx| {
                    match name {
                        // A row inside the table makes it longer, as a row typed below it does in Excel.
                        "source_table" => {
                            edit::resize(tx, data, edit::Axis::Rows, 12, 1, edit::Resize::Insert)?;
                        }
                        "source_name" => {
                            let mut lines = tx.model().defined_name(None, "Lines").unwrap().clone();
                            lines.formula = "=Data!$A$1:$C$14".into();
                            tx.set_defined_name(lines)?;
                        }
                        "source_renamed" | "source_unlisted" => {
                            let sheet = workbook::table(tx.model(), data)?;
                            let id = sheet.structured_tables()[0].id;
                            if name == "source_renamed" {
                                structured::rename(tx, data, id, "Orders")?;
                            } else {
                                structured::remove(tx, data, id)?;
                            }
                        }
                        _ => {}
                    }
                    edits.iter().try_for_each(|((row, column), value)| {
                        let at = CellAddress {
                            table: data,
                            row: *row,
                            column: *column,
                        };
                        edit::set_value(tx, at, value.clone())
                    })
                })
                .map_err(|e| format!("edit {e:?}"))?;
            let sheet = workbook::table(edited.model(), report(&edited)).unwrap();
            let anchor = sheet.pivots().first().ok_or("kept")?.layout.anchor;
            let fresh =
                pivot::refresh(document, &edited, anchor).map_err(|e| format!("refresh {e:?}"))?;
            let found = differences(&excel, &cells(&fresh));
            if !found.is_empty() {
                return Err(format!(
                    "{} cells: {}",
                    found.len(),
                    found[..found.len().min(4)].join("; ")
                ));
            }
            if formats(&fresh) != formats(&after) {
                return Err(format!(
                    "formats {:?}, Excel {:?}",
                    formats(&fresh),
                    formats(&after)
                ));
            }
            if alignments(&fresh) != alignments(&after) {
                let (ours, excel) = (alignments(&fresh), alignments(&after));
                let other = excel.iter().filter(|(at, own)| ours.get(at) != Some(own));
                let more = ours.keys().filter(|at| !excel.contains_key(at));
                return Err(format!(
                    "alignments, Excel {:?}, more {:?}",
                    other.take(3).collect::<Vec<_>>(),
                    more.take(3).collect::<Vec<_>>()
                ));
            }
            let saved = session
                .encode(&fresh, SaveTarget::NewFile)
                .map_err(|e| format!("save {e:?}"))?;
            if let Ok(dir) = std::env::var("EOC_KEEP") {
                std::fs::write(Path::new(&dir).join(format!("after_{name}.xlsx")), &saved).unwrap();
            }
            let mut other = Session::default();
            let id = other
                .open_bytes(&saved)
                .map_err(|e| format!("reopen {e:?}"))?;
            let reopened = other.document(id).unwrap().snapshot().unwrap();
            let sheet = workbook::table(reopened.model(), report(&reopened)).unwrap();
            if sheet.pivots().is_empty() || !differences(&excel, &cells(&reopened)).is_empty() {
                return Err("differs after saving".into());
            }
            Ok(())
        };
        if let Err(reason) = check() {
            wrong.push(format!("{name}: {reason}"));
        }
    }
    println!("grown:\n{}", wrong.join("\n"));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Excel closed the items in one file. EOC closes them in the other, saves, and opens them again.
#[test]
fn closing_and_opening_items_gives_the_cells_of_excel() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let load = |name: &str| {
        let bytes = std::fs::read(folder.join(name)).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        (session, id)
    };
    let cases: [(&str, bool, usize, &[&str]); 8] = [
        ("closed_compact", true, 0, &["South"]),
        ("closed_tabular", true, 0, &["South"]),
        ("closed_bottom", true, 0, &["South"]),
        ("closed_middle", true, 1, &["Ink"]),
        ("closed_columns", false, 0, &["Ink"]),
        ("closed_values", true, 0, &["South"]),
        ("closed_both", true, 0, &["East", "West"]),
        ("closed_field", true, 0, &["North", "South", "East", "West"]),
    ];
    let mut wrong = Vec::new();
    for (name, rows, level, items) in cases {
        let shown =
            |session: &Session, id| cells(&session.document(id).unwrap().snapshot().unwrap());
        let (excel, id) = load(&format!("{name}.xlsx"));
        let closed = shown(&excel, id);
        let (session, id) = load(&format!("before/{name}.xlsx"));
        let open = shown(&session, id);
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let change = |from: &Snapshot, items: &[&str]| {
            let sheet = workbook::table(from.model(), report(from)).unwrap();
            let mut layout = sheet.pivots()[0].layout.clone();
            let axis = if rows {
                &mut layout.rows
            } else {
                &mut layout.columns
            };
            axis[level].closed = items
                .iter()
                .map(|item| CalculatedValue::Text((*item).into()).try_into().unwrap())
                .collect();
            pivot::update(document, from, layout).unwrap()
        };
        let mut compare = |step: &str, expected: &Cells, actual: &Cells| {
            let found = differences(expected, actual);
            if !found.is_empty() {
                let first = found[..found.len().min(4)].join("; ");
                wrong.push(format!("{name} {step}: {} cells: {first}", found.len()));
            }
        };
        let next = change(&start, items);
        compare("closed", &closed, &cells(&next));
        let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        compare("saved", &closed, &shown(&other, second));
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        let sheet = workbook::table(reopened.model(), report(&reopened)).unwrap();
        let layout = &sheet.pivots()[0].layout;
        let axis = if rows { &layout.rows } else { &layout.columns };
        assert_eq!(axis[level].closed.len(), items.len(), "{name}");
        compare("opened", &open, &cells(&change(&next, &[])));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A caption belongs to one report, and another one on the same records keeps the old label.
#[test]
fn a_caption_changes_one_report_and_cannot_be_the_label_of_another_item() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let shown = |state: &Snapshot, name: &str| -> Cells {
        let sheet = state.model().sheet_by_name(name).unwrap();
        let sheet = workbook::table(state.model(), sheet).unwrap();
        let cells = sheet.cells().map(|(at, _)| (at, sheet.value(at.0, at.1)));
        cells
            .filter(|(_, value)| *value != CellValue::Blank)
            .collect()
    };
    let text = |text: &str| CellValue::Text(text.into());
    for (name, old, new) in [
        ("renamed_item_shared", "East", "Zone"),
        ("renamed_group_shared", "Group1", "Coast"),
    ] {
        let bytes = std::fs::read(folder.join(format!("before/{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let has = |state: &Snapshot, sheet: &str, label: &str| {
            shown(state, sheet)
                .values()
                .any(|value| *value == text(label))
        };
        assert!(
            has(&start, "Report", new) && !has(&start, "Report", old),
            "{name}"
        );
        assert!(
            has(&start, "Second", old) && !has(&start, "Second", new),
            "{name}"
        );
        let sheet = start.model().sheet_by_name("Second").unwrap();
        let sheet = workbook::table(start.model(), sheet).unwrap();
        let second = sheet.pivots()[0].layout.clone();
        let item = PivotItem::try_from(CalculatedValue::Text(old.into())).unwrap();
        let caption = |caption: &str| {
            let mut layout = second.clone();
            layout.rows[0].captions = vec![(item.clone(), caption.into())];
            pivot::update(document, &start, layout)
        };
        let taken = pivot::Error::Conflict(second.anchor);
        assert_eq!(caption("west").err(), Some(taken), "{name}");
        let next = caption("Other").unwrap();
        assert!(
            has(&next, "Second", "Other") && !has(&next, "Second", old),
            "{name}"
        );
        assert_eq!(shown(&next, "Report"), shown(&start, "Report"), "{name}");
        let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let reopened = other.document(id).unwrap().snapshot().unwrap();
        for sheet in ["Report", "Second"] {
            assert_eq!(shown(&reopened, sheet), shown(&next, sheet), "{name}");
        }
    }
}

/// Excel lists a renamed item in a slicer by its caption.
#[test]
fn a_slicer_shows_and_sorts_an_item_by_its_caption() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let bytes = std::fs::read(folder.join("renamed_item.xlsx")).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let sheet = report(&start);
    let pivots = workbook::table(start.model(), sheet).unwrap().pivots();
    let anchor = pivots[0].layout.anchor;
    let corner = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    let place = (sheet, [corner(1, 8), corner(12, 10)]);
    let next = slicers::insert_for_pivot(document, &start, place, anchor, "Region").unwrap();
    let table = workbook::table(next.model(), sheet).unwrap();
    let SheetGraphic::Slicer(slicer) = &table.drawings()[0].graphic else {
        panic!();
    };
    let items = slicers::items(&next, slicer).unwrap();
    let texts: Vec<_> = items.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(texts, ["Centre", "North", "South", "West", "Zone"]);
}

/// Without the version of Excel, records may only have short texts, and Excel opens no file with longer ones.
#[test]
fn a_plain_report_over_long_texts_has_records_with_a_version() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots/before");
    for (name, versioned) in [("text_long", true), ("text_case", false)] {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let sheet = workbook::table(start.model(), report(&start)).unwrap();
        let old = &sheet.pivots()[0].layout;
        let mut layout = PivotLayout::new("Plain", old.source, old.anchor);
        layout.place(0, PivotAxis::Rows, 0).unwrap();
        layout.place(2, PivotAxis::Columns, 0).unwrap();
        layout.values = vec![PivotMeasure::new(3, PivotFunction::Sum, "Sum")];
        let empty = pivot::delete(document, &start, old.anchor).unwrap();
        let plain = pivot::create(document, &empty, layout).unwrap();
        let saved = session.encode(&plain, SaveTarget::NewFile).unwrap();
        let stored = |folder: &str| {
            let found = parts(&saved, |part| {
                part.starts_with(folder) && !part.contains("_rels") && !part.contains("Records")
            });
            assert_eq!(found.len(), 1, "{name} {folder}");
            found.into_values().next().unwrap()
        };
        let records = stored("xl/pivotCache/");
        assert_eq!(
            records.contains("createdVersion=\"6\""),
            versioned,
            "{name}"
        );
        assert!(!stored("xl/pivotTables/").contains("createdVersion"));
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let reopened = other.document(id).unwrap().snapshot().unwrap();
        let sheet = workbook::table(reopened.model(), report(&reopened)).unwrap();
        assert_eq!(sheet.pivots()[0].layout.report, None, "{name}");
        let found = differences(&cells(&plain), &cells(&reopened));
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// A group made by hand without its source field, built from nothing. Excel keeps one like this only
/// when the group has a name and the items of the field are in the file.
#[test]
fn a_group_made_by_hand_gets_a_name_and_keeps_its_source_field() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let bytes = std::fs::read(folder.join("order_hand_alone.xlsx")).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let excel = workbook::table(start.model(), report(&start))
        .unwrap()
        .pivots()[0]
        .clone();
    let empty = pivot::delete(document, &start, excel.layout.anchor).unwrap();
    let empty = calculated(document, &empty);
    let item = |text: &str| PivotItem::try_from(CalculatedValue::Text(text.into())).unwrap();
    let mut layout = PivotLayout::new("Made", excel.layout.source, excel.layout.anchor);
    layout.place(0, PivotAxis::Rows, 0).unwrap();
    layout.rows[0].group = Some(PivotGroup::Items(vec![(
        "Group1".into(),
        vec![item("Pen"), item("Cap")],
    )]));
    layout.values = vec![PivotMeasure::new(1, PivotFunction::Sum, "Sum")];
    layout.report.clone_from(&excel.layout.report);
    let made = pivot::create(document, &empty, layout).unwrap();
    assert!(differences(&cells(&start), &cells(&made)).is_empty());
    let saved = session.encode(&made, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let id = other.open_bytes(&saved).unwrap();
    for state in [made, other.document(id).unwrap().snapshot().unwrap()] {
        let layout = &workbook::table(state.model(), report(&state))
            .unwrap()
            .pivots()[0]
            .layout;
        assert_eq!(layout.rows[0].name(), Some("Flag2"));
        assert_eq!(layout.filters.len(), 1);
        assert_eq!(
            (layout.filters[0].field, layout.filters[0].name()),
            (0, None)
        );
        assert!(differences(&cells(&start), &cells(&state)).is_empty());
    }
}

/// A new report beside one of Excel. Without these settings Excel shows other headings or one row more
/// after its next refresh.
#[test]
fn a_new_report_says_how_excel_shows_its_headings() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    for (name, form, several) in [
        ("renamed_tabular", PivotForm::Tabular, false),
        ("form_outline", PivotForm::Outline, false),
        ("text_case_inner", PivotForm::Compact, true),
    ] {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = calculated(document, &document.snapshot().unwrap());
        let sheet = workbook::table(start.model(), report(&start)).unwrap();
        let mut layout = sheet.pivots()[0].layout.clone();
        assert!(layout.rows.iter().all(|row| row.form == form), "{name}");
        layout.name = "Fresh".into();
        layout.anchor.row += 200;
        if several {
            let mut count = PivotMeasure::new(1, PivotFunction::Count, "Number");
            count.format = None;
            layout.values.push(count);
        }
        let next = pivot::create(document, &start, layout).unwrap();
        let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
        let tables = parts(&saved, |part| {
            part.starts_with("xl/pivotTables/pivotTable") && part.ends_with(".xml")
        });
        let fresh = tables.values().find(|xml| xml.contains("name=\"Fresh\""));
        let fresh = fresh.unwrap();
        let fields: Vec<_> = fresh.split("<pivotField ").skip(1).collect();
        let marked = |key: &str| {
            let on = format!("{key}=\"0\"");
            fields
                .iter()
                .all(|field| field.split('>').next().unwrap().contains(&on))
        };
        assert_eq!(marked("compact"), form != PivotForm::Compact, "{name}");
        assert_eq!(marked("outline"), form == PivotForm::Tabular, "{name}");
        assert_eq!(fresh.contains("hideValuesRow=\"1\""), several, "{name}");
    }
}

/// A column of the source is gone. Until the next refresh the records keep its field.
#[test]
fn a_source_with_fewer_columns_than_the_records_is_shown_saved_and_refreshed() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let bytes = std::fs::read(folder.join("group_items.xlsx")).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let reports = |state: &Snapshot| {
        let sheet = workbook::table(state.model(), report(state)).unwrap();
        sheet.pivots().to_vec()
    };
    let mut changed = reports(&start);
    let fields = changed[0].cache.fields().to_vec();
    assert_eq!(fields.last().unwrap(), "Price");
    changed[0].layout.source.column_count -= 1;
    let sheet = report(&start);
    let narrow = document
        .edit(start.version(), |tx| {
            let mut table = workbook::table(tx.model(), sheet)?.clone();
            table.set_pivots(changed.clone())?;
            tx.replace(sheet, Object::Table(table))
        })
        .unwrap();
    let layout = reports(&narrow)[0].layout.clone();
    let same = pivot::update(document, &narrow, layout.clone()).unwrap();
    assert!(differences(&cells(&start), &cells(&same)).is_empty());
    let saved = session.encode(&same, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let id = other.open_bytes(&saved).unwrap();
    let document = other.document(id).unwrap();
    let reopened = document.snapshot().unwrap();
    let pivot = &reports(&reopened)[0];
    let [wide, narrow] = [&pivot.layout.width, &pivot.layout.source.column_count].map(|n| *n);
    assert_eq!((wide, narrow), (6, 5));
    assert_eq!(pivot.cache.fields(), fields);
    assert!(differences(&cells(&start), &cells(&reopened)).is_empty());
    let fresh = pivot::refresh(document, &reopened, layout_anchor(&reopened)).unwrap();
    let pivot = &reports(&fresh)[0];
    assert_eq!(pivot.cache.fields(), &fields[..5]);
    assert_eq!(pivot.layout.width, 5);
    assert!(differences(&cells(&start), &cells(&fresh)).is_empty());
}

fn layout_anchor(state: &Snapshot) -> CellAddress {
    let sheet = workbook::table(state.model(), report(state)).unwrap();
    sheet.pivots()[0].layout.anchor
}

/// A slicer has one item for all spellings, and the letters that Excel keeps apart stay apart.
#[test]
fn a_slicer_has_the_items_that_its_pivot_table_has() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let load = |name: &str| {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        (session, id)
    };
    let items = |state: &Snapshot| {
        let sheet = workbook::table(state.model(), report(state)).unwrap();
        let SheetGraphic::Slicer(slicer) = &sheet.drawings()[0].graphic else {
            panic!();
        };
        let items = slicers::items(state, slicer).unwrap().into_iter();
        items
            .map(|item| (item.text, item.chosen))
            .collect::<Vec<_>>()
    };
    for (name, expected) in [
        (
            "before/text_case_slicer",
            vec![("North", true), ("south", true)],
        ),
        (
            "before/text_case_slicer_out",
            vec![("North", false), ("south", true)],
        ),
        (
            "text_case_slicer",
            vec![("Centre", true), ("NORTH", true), ("south", true)],
        ),
    ] {
        let (session, id) = load(name);
        let state = session.document(id).unwrap().snapshot().unwrap();
        let expected = expected.into_iter().map(|(text, on)| (text.to_owned(), on));
        assert_eq!(items(&state), expected.collect::<Vec<_>>(), "{name}");
    }
    let (session, id) = load("text_letters");
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let sheet = report(&start);
    let anchor = workbook::table(start.model(), sheet).unwrap().pivots()[0]
        .layout
        .anchor;
    let corner = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    let place = (sheet, [corner(1, 8), corner(12, 10)]);
    let next = slicers::insert_for_pivot(document, &start, place, anchor, "Region").unwrap();
    let pivot = &workbook::table(next.model(), sheet).unwrap().pivots()[0];
    let in_report: HashSet<PivotItem> = pivot.cache.column(0).cloned().collect();
    assert_eq!(items(&next).len(), in_report.len());
    assert!(items(&next).iter().any(|(text, _)| text == "straße"));
    assert!(items(&next).iter().any(|(text, _)| text == "STRASSE"));
}

/// Filters can be wider than the table below them. What somebody typed beside the table stays.
#[test]
fn cells_beside_a_table_below_wider_filters_are_not_touched() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let bytes = std::fs::read(folder.join("before/pages_over_0.xlsx")).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let sheet = report(&start);
    let pivot = workbook::table(start.model(), sheet).unwrap().pivots()[0].clone();
    assert_eq!((pivot.output.column_count, pivot.body_columns), (8, 2));
    let note = CellAddress {
        table: sheet,
        row: pivot.output.first_row + 4,
        column: 5,
    };
    let typed = document
        .edit(start.version(), |tx| {
            edit::set_value(tx, note, CellValue::Text("note".into()))?;
            let joined = CellRange {
                table: sheet,
                first_row: note.row + 1,
                first_column: 4,
                row_count: 1,
                column_count: 3,
            };
            edit::merge(tx, joined)
        })
        .unwrap();
    // A filter, and the empty cell between two of them, still belong to the report.
    for column in [2, 3] {
        let row = pivot.output.first_row;
        let at = CellAddress {
            row,
            column,
            ..note
        };
        let text = CellValue::Text("lost".into());
        let edit = document.edit(typed.version(), |tx| edit::set_value(tx, at, text));
        assert!(edit.is_err(), "{column}");
    }
    let saved = session.encode(&typed, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let id = other.open_bytes(&saved).unwrap();
    let reopened = other.document(id).unwrap().snapshot().unwrap();
    assert!(reopened.model().kept_pivots().is_empty());
    assert_eq!(cells(&reopened), cells(&typed));
    let shown = |state: &Snapshot| {
        let table = workbook::table(state.model(), sheet).unwrap();
        table.value(note.row, note.column)
    };
    let mut narrow = pivot.layout.clone();
    narrow.pages_across = false;
    let narrow = pivot::update(document, &typed, narrow).unwrap();
    let output = workbook::table(narrow.model(), sheet).unwrap().pivots()[0].output;
    assert_eq!(
        (output.column_count, output.row_count),
        (2, pivot.output.row_count + 2)
    );
    assert_eq!(shown(&narrow), CellValue::Text("note".into()));
    let wide = pivot::update(document, &narrow, pivot.layout.clone()).unwrap();
    assert_eq!(shown(&wide), CellValue::Text("note".into()));
    assert_eq!(cells(&wide), cells(&typed));
    let again = pivot::refresh(document, &wide, pivot.layout.anchor).unwrap();
    assert_eq!(cells(&again), cells(&typed));
    let gone = pivot::delete(document, &again, pivot.layout.anchor).unwrap();
    assert_eq!(cells(&gone).len(), 1);
    assert_eq!(shown(&gone), CellValue::Text("note".into()));
}

/// Moving the values to another place gives the report that Excel made there.
#[test]
fn values_move_to_another_place_as_in_excel() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots/before");
    let load = |name: &str| {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        (session, id)
    };
    let layout = |state: &Snapshot| {
        let sheet = workbook::table(state.model(), report(state)).unwrap();
        sheet.pivots()[0].layout.clone()
    };
    for (from, to) in [
        ("stacked_last", "stacked_first"),
        ("stacked_first_columns", "stacked_last_columns"),
        ("stacked_two_last", "stacked_two_middle"),
        ("stacked_two_middle", "stacked_two_first"),
        ("stacked_outline_first", "stacked_outline_last"),
        ("stacked_tabular_last", "stacked_tabular_middle"),
    ] {
        let (excel, id) = load(to);
        let wanted = excel.document(id).unwrap().snapshot().unwrap();
        let (session, id) = load(from);
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let mut moved = layout(&start);
        assert_ne!(moved.stack, layout(&wanted).stack, "{from}");
        moved.stack = layout(&wanted).stack;
        let next = pivot::update(document, &start, moved.clone()).unwrap();
        let found = differences(&cells(&wanted), &cells(&next));
        assert!(found.is_empty(), "{from} {to}: {}", found.join("; "));
        let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let reopened = other.document(id).unwrap().snapshot().unwrap();
        assert_eq!(cells(&reopened), cells(&next), "{from} {to}");
        assert_eq!(layout(&reopened).stack, moved.stack, "{from} {to}");
        // One value alone has no place, and the next one gets it back.
        let last = moved.values.pop().unwrap();
        let single = pivot::update(document, &next, moved.clone()).unwrap();
        let saved = session.encode(&single, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let reopened = other.document(id).unwrap().snapshot().unwrap();
        assert_eq!(cells(&reopened), cells(&single), "{from} {to}");
        moved.values.push(last);
        let back = pivot::update(document, &single, moved).unwrap();
        assert_eq!(cells(&back), cells(&next), "{from} {to}");
    }
}

/// The records stay when the worksheet with the source is removed, and everything but a refresh goes on.
#[test]
fn a_report_without_its_source_sheet_works_from_its_records() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let layout = |state: &Snapshot| {
        let sheet = workbook::table(state.model(), report(state)).unwrap();
        sheet.pivots()[0].layout.clone()
    };
    for name in [
        "form_compact",
        "source_table",
        "source_name",
        "format_dates",
    ] {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let data = start.model().sheet_by_name("Data").unwrap();
        let first = layout(&start);
        let anchor = first.anchor;
        // What the report shows without its first item, as long as the source is there.
        let less = |layout: &PivotLayout, state: &Snapshot| {
            let sheet = workbook::table(state.model(), anchor.table).unwrap();
            let cache = &sheet.pivots()[0].cache;
            let mut items: Vec<_> = cache.column(layout.rows[0].field).cloned().collect();
            items.sort_by_key(|item| format!("{item:?}"));
            items.dedup();
            items.remove(0);
            let mut less = layout.clone();
            less.rows[0].include = Some(items);
            less
        };
        let filtered = pivot::update(document, &start, less(&first, &start)).unwrap();
        let expected = cells(&filtered);
        assert_ne!(expected, cells(&start), "{name}");
        let back = document.undo(filtered.version()).unwrap();

        assert_eq!(back.model().order(), start.model().order());
        let plan = workbook::removal(&back, data).unwrap();
        let gone = plan.confirm(document).unwrap();
        assert_eq!(cells(&gone), cells(&start), "{name}");
        let lost = layout(&gone).lost.unwrap();
        assert_eq!(lost.sheet.as_deref(), Some("Data"), "{name}");
        assert_eq!(lost.formats.len(), first.source.column_count as usize);
        let missing = pivot::Error::MissingSource(anchor);
        assert_eq!(
            pivot::refresh(document, &gone, anchor).err(),
            Some(missing),
            "{name}"
        );
        assert_eq!(pivot::status(&gone, anchor).err(), Some(missing), "{name}");
        let filtered = pivot::update(document, &gone, less(&layout(&gone), &gone)).unwrap();
        assert_eq!(cells(&filtered), expected, "{name}");

        let saved = session.encode(&filtered, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        assert!(reopened.model().kept_pivots().is_empty(), "{name}");
        assert_eq!(cells(&reopened), expected, "{name}");
        let again = layout(&reopened);
        assert_eq!(again.source_name, first.source_name, "{name}");
        if first.source_name.is_none() {
            assert_eq!(again.lost.as_ref().unwrap().sheet, lost.sheet, "{name}");
        }
        let other = other.document(second).unwrap();
        let missing = pivot::Error::MissingSource(again.anchor);
        assert_eq!(
            pivot::refresh(other, &reopened, again.anchor).err(),
            Some(missing),
            "{name}"
        );

        let back = document.undo(filtered.version()).unwrap();
        let back = document.undo(back.version()).unwrap();
        assert_eq!(layout(&back), first, "{name}");
        pivot::refresh(document, &back, anchor).unwrap();
    }
}

/// Excel deleted the source worksheet and then changed the report without it.
#[test]
fn a_report_that_lost_its_source_in_excel_is_read_changed_and_saved() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots/gone");
    let load = |path: PathBuf| {
        let bytes = std::fs::read(path).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        (session, id, bytes)
    };
    let layout = |state: &Snapshot| {
        let sheet = workbook::table(state.model(), report(state)).unwrap();
        assert_eq!(sheet.pivots().len(), 1);
        sheet.pivots()[0].layout.clone()
    };
    let origin = |bytes: &[u8]| {
        let found = parts(bytes, |part| {
            part == "xl/pivotCache/pivotCacheDefinition1.xml"
        });
        let cache = found.values().next().unwrap().clone();
        let end = "</cacheSource>";
        let (first, last) = (
            cache.find("<cacheSource").unwrap(),
            cache.find(end).unwrap(),
        );
        cache[first..last + end.len()].to_owned()
    };
    for name in ["gone_range", "gone_table", "gone_name"] {
        let (excel, id, _) = load(folder.join(format!("{name}.xlsx")));
        let after = excel.document(id).unwrap().snapshot().unwrap();
        let (session, id, bytes) = load(folder.join(format!("before/{name}.xlsx")));
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let first = layout(&start);
        let lost = first.lost.clone().unwrap();
        // Only a source by range has a worksheet, and Excel links it to the workbook as last saved.
        let range = name == "gone_range";
        assert_eq!(lost.sheet.as_deref(), range.then_some("Data"), "{name}");
        assert_eq!(lost.linked, range, "{name}");
        assert_eq!(lost.formats[2].as_deref(), Some("yyyy\\-mm\\-dd"), "{name}");
        let missing = pivot::Error::MissingSource(first.anchor);
        let refreshed = pivot::refresh(document, &start, first.anchor);
        assert_eq!(refreshed.err(), Some(missing), "{name}");

        let wanted = layout(&after);
        let changed = PivotLayout {
            rows: wanted.rows,
            columns: wanted.columns,
            report: wanted.report,
            ..first.clone()
        };
        let next = pivot::update(document, &start, changed).unwrap();
        let found = differences(&cells(&after), &cells(&next));
        assert!(found.is_empty(), "{name}: {}", found.join("; "));
        let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
        assert_eq!(origin(&saved), origin(&bytes), "{name}");
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        assert_eq!(cells(&reopened), cells(&next), "{name}");
        assert_eq!(layout(&reopened).lost, first.lost, "{name}");

        // A new worksheet with the old name is the source again, unless the file links elsewhere.
        let named = document
            .edit(next.version(), |tx| {
                workbook::add_sheet(tx, "Data").map(drop)
            })
            .unwrap();
        let found = pivot::refresh(document, &named, first.anchor).err();
        assert_eq!(found, Some(missing), "{name}");
    }
}

/// Excel writes the new name of a sheet into the source of every report, also of those that are only kept.
#[test]
fn a_renamed_source_sheet_is_saved_with_its_reports() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let known = [
        "form_compact",
        "group_months",
        "source_shared",
        "source_table",
    ];
    for name in known.into_iter().chain(KEPT.iter().copied()) {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let data = start.model().sheet_by_name("Data").unwrap();
        let renamed = document
            .edit(start.version(), |tx| {
                workbook::rename_sheet(tx, data, "All values")
            })
            .unwrap();
        let saved = session.encode(&renamed, SaveTarget::NewFile).unwrap();
        let caches = parts(&saved, |part| {
            part.starts_with("xl/pivotCache/pivotCacheDefinition")
        });
        assert!(!caches.is_empty(), "{name}");
        for cache in caches.values() {
            assert!(!cache.contains(r#"sheet="Data""#), "{name}");
        }
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        assert_eq!(cells(&reopened), cells(&start), "{name}");
        let sources = |state: &Snapshot| -> Vec<_> {
            let sheets = state.model().order().iter();
            let read = sheets.flat_map(|&id| workbook::table(state.model(), id).unwrap().pivots());
            let read = read.map(|pivot| pivot.layout.source);
            let kept = state.model().kept_pivots().iter().map(|pivot| pivot.source);
            let all = read.chain(kept).map(|source| {
                let sheet = state.model().sheet(source.table).unwrap();
                (sheet.name.clone(), source.row_count, source.column_count)
            });
            all.collect()
        };
        assert!(!sources(&reopened).is_empty(), "{name}");
        let moved = |own: &(String, u32, u32)| own.0 == "All values";
        assert!(sources(&reopened).iter().all(moved), "{name}");
        assert_eq!(sources(&reopened), sources(&renamed), "{name}");
    }
}

/// The sheets of both reports are loaded before the one with their source.
#[test]
fn reports_on_one_cache_part_share_their_records_whichever_sheet_comes_first() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots/joint");
    for name in ["joint_items", "joint_months", "joint_numbers"] {
        let bytes = std::fs::read(folder.join(format!("before/{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let names: Vec<_> = state
            .model()
            .order()
            .iter()
            .map(|&id| state.model().sheet(id).unwrap().name.as_str())
            .collect();
        assert_eq!(names, ["Report", "Second", "Data"], "{name}");
        let [one, two] = ["Report", "Second"].map(|name| {
            let sheet = state.model().sheet_by_name(name).unwrap();
            let sheet = workbook::table(state.model(), sheet).unwrap();
            assert_eq!(sheet.pivots().len(), 1, "{name}");
            Arc::clone(&sheet.pivots()[0].cache)
        });
        assert!(Arc::ptr_eq(&one, &two), "{name}");
    }
}

/// Two reports on one cache. In Excel somebody grouped a field or changed a calculated one in the first report.
#[test]
fn groups_and_calculated_fields_reach_every_report_on_the_same_cache() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots/joint");
    let load = |path: PathBuf| {
        let bytes = std::fs::read(path).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        (session, id)
    };
    let layout = |state: &Snapshot, name: &str| {
        let sheet = state.model().sheet_by_name(name).unwrap();
        let pivots = workbook::table(state.model(), sheet).unwrap().pivots();
        assert_eq!(pivots.len(), 1, "{name}");
        pivots[0].layout.clone()
    };
    let shown = |state: &Snapshot, name: &str| -> Cells {
        let sheet = state.model().sheet_by_name(name).unwrap();
        let sheet = workbook::table(state.model(), sheet).unwrap();
        let cells = sheet
            .cells()
            .map(|(at, _)| (at, sheet.value(at.0, at.1)))
            .filter(|(_, value)| *value != CellValue::Blank);
        cells.collect()
    };
    let mut wrong = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "xlsx"))
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 23);
    for name in names {
        let (excel, id) = load(folder.join(&name));
        let after = excel.document(id).unwrap().snapshot().unwrap();
        let (session, id) = load(folder.join("before").join(&name));
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let kept = [&after, &start].map(|state| state.model().kept_pivots().len());
        if kept != [0, 0] {
            wrong.push(format!("{name}: {kept:?} reports are only kept"));
            continue;
        }
        let wanted = layout(&after, "Report");
        let mut first = layout(&start, "Report");
        let result = if name.contains("joint_field") {
            first.calculated = wanted.calculated;
            first.values = wanted.values;
            pivot::update(document, &start, first)
        } else {
            let field = ["item", "numbers"].map(|part| name.contains(part));
            let field = match field {
                [true, _] => 0,
                [_, true] => 4,
                _ => 2,
            };
            let groups = wanted.placed().filter(|own| own.field == field);
            let groups = groups.filter(|own| own.group.is_some()).cloned().collect();
            pivot::group(document, &start, first.anchor, field, groups)
        };
        let next = match result {
            Ok(next) => next,
            Err(error) => {
                wrong.push(format!("{name}: {error:?}"));
                continue;
            }
        };
        let mut compare = |step: &str, state: &Snapshot| {
            for sheet in ["Report", "Second"] {
                let found = differences(&shown(&after, sheet), &shown(state, sheet));
                if !found.is_empty() {
                    let first = found[..found.len().min(3)].join("; ");
                    wrong.push(format!(
                        "{name} {step} {sheet}: {} cells: {first}",
                        found.len()
                    ));
                }
            }
        };
        compare("changed", &next);
        let saved = match session.encode(&next, SaveTarget::NewFile) {
            Ok(saved) => saved,
            Err(error) => {
                wrong.push(format!("{name}: save {error:?}"));
                continue;
            }
        };
        let caches = parts(&saved, |part| {
            part.starts_with("xl/pivotCache/pivotCacheDefinition")
        });
        assert_eq!(caches.len(), 1, "{name}");
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        compare("saved", &other.document(id).unwrap().snapshot().unwrap());
        let back = document.undo(next.version()).unwrap();
        for sheet in ["Report", "Second"] {
            assert_eq!(shown(&back, sheet), shown(&start, sheet), "{name}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A report that is only kept must not point at other cells than before, and it says when it is out of date.
#[test]
fn kept_reports_follow_their_source_and_say_when_it_has_changed() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    for name in KEPT {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let [pivot] = start.model().kept_pivots() else {
            panic!("{name}: {} kept", start.model().kept_pivots().len());
        };
        let source = pivot.source;
        let known = pivot.cache.is_some();
        let found = pivot::outdated(&start).unwrap();
        assert_eq!(found.is_empty(), known, "{name}: {found:?}");
        let data = source.table;
        let at = CellAddress {
            table: data,
            row: 2,
            column: 0,
        };
        let text = CellValue::Text("Centre".into());
        let changed = document
            .edit(start.version(), |tx| edit::set_value(tx, at, text))
            .unwrap();
        let found = pivot::outdated(&changed).unwrap();
        assert_eq!(found.len(), 1, "{name}");
        assert_eq!(found[0].output, pivot.output);
        if known {
            assert_eq!(
                found[0].status,
                Ok(pivot::Status::SourceChanged(at)),
                "{name}"
            );
        }
        let insert = |from: &Snapshot, table, row| {
            document.edit(from.version(), |tx| {
                edit::resize(tx, table, edit::Axis::Rows, row, 1, edit::Resize::Insert)
            })
        };
        // The report itself cannot move, because its part would not.
        assert!(insert(&changed, report(&changed), 0).is_err(), "{name}");
        let longer = insert(&changed, data, 5).unwrap();
        let saved = session.encode(&longer, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        let [after] = reopened.model().kept_pivots() else {
            panic!("{name}");
        };
        assert_eq!(after.source.row_count, source.row_count + 1, "{name}");
        let sheet = reopened.model().sheet(after.source.table).unwrap();
        assert_eq!(sheet.name, "Data", "{name}");
        // Nothing but the source changed in the parts of the report.
        let pivots = |bytes: &[u8]| parts(bytes, |part| part.starts_with("xl/pivotT"));
        assert_eq!(pivots(&bytes), pivots(&saved), "{name}");
        let back = document.undo(longer.version()).unwrap();
        assert_eq!(back.model().kept_pivots(), start.model().kept_pivots());
    }
}

/// A report that EOC only keeps stays in the file byte for byte when its source goes.
#[test]
fn the_source_of_a_kept_report_can_be_deleted() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    for name in KEPT {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let kept = start.model().kept_pivots()[0].clone();
        assert_ne!(kept.source.table, kept.output.table, "{name}");
        let plan = workbook::removal(&start, kept.source.table).unwrap();
        let after = plan.confirm(document).unwrap();
        assert!(after.model().kept_pivots()[0].lost, "{name}");
        let saved = session.encode(&after, SaveTarget::NewFile).unwrap();
        let reports = |bytes: &[u8]| parts(bytes, |part| part.starts_with("xl/pivot"));
        assert!(reports(&saved).len() > 2, "{name}");
        assert_eq!(reports(&saved), reports(&bytes), "{name}");
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        assert_eq!(reopened.model().kept_pivots().len(), 1, "{name}");
        assert_eq!(cells(&reopened), cells(&start), "{name}");
        let back = document.undo(after.version()).unwrap();
        assert_eq!(back.model().kept_pivots(), start.model().kept_pivots());
    }
}

/// A report that is only kept goes with its worksheet, as in Excel, and its cache leaves the file.
#[test]
fn a_worksheet_with_a_kept_report_can_be_deleted_and_comes_back() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    for name in KEPT {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        assert_eq!(start.model().kept_pivots().len(), 1, "{name}");
        let plan = workbook::removal(&start, report(&start)).unwrap();
        let after = plan.confirm(document).unwrap();
        assert!(after.model().kept_pivots().is_empty(), "{name}");
        assert!(pivot::outdated(&after).unwrap().is_empty(), "{name}");
        let saved = session.encode(&after, SaveTarget::NewFile).unwrap();
        let parts = ZipArchive::new(Cursor::new(&saved)).unwrap();
        for part in parts.file_names() {
            let part = part.unwrap();
            assert!(!part.to_lowercase().contains("pivot"), "{name} {part}");
        }
        let mut other = Session::default();
        let second = other.open_bytes(&saved).unwrap();
        let reopened = other.document(second).unwrap().snapshot().unwrap();
        assert_eq!(
            reopened.model().order().len(),
            start.model().order().len() - 1
        );
        let back = document.undo(after.version()).unwrap();
        assert_eq!(
            back.model().kept_pivots(),
            start.model().kept_pivots(),
            "{name}"
        );
    }
}

/// A column of the source comes or goes. The report stays until the refresh, which takes the fields of
/// deleted columns out as Excel does.
#[test]
fn a_refresh_after_source_columns_came_or_went_shows_what_excel_shows() {
    use eoc::table::edit::{Axis, Resize, resize, set_value};
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots");
    let answers = std::fs::read_to_string(folder.join("columns.tsv")).unwrap();
    let mut excel = BTreeMap::<(&str, u32), Cells>::new();
    for line in answers.lines().skip(2) {
        let f: Vec<_> = line.split('\t').collect();
        let number = |text: &str| text.parse::<u32>().unwrap();
        let (kind, text) = f[4].split_once(':').unwrap();
        let value = match kind {
            "n" => CellValue::Number(text.parse().unwrap()),
            "e" => CellValue::Error(text.into()),
            _ => CellValue::Text(text.into()),
        };
        let own = excel.entry((f[0], number(f[1]))).or_default();
        own.insert((number(f[2]), number(f[3])), value);
    }
    let layout = |state: &Snapshot| {
        let sheet = workbook::table(state.model(), report(state)).unwrap();
        sheet.pivots()[0].clone()
    };
    // Excel goes on without the only row field or value. Here the refresh is refused.
    let refused = [
        ("calculated_field", 1),
        ("form_compact", 5),
        ("format_dates", 3),
        ("format_dates", 4),
        ("page_over", 1),
        ("page_over", 5),
        ("source_name", 1),
        ("source_name", 3),
        ("source_table", 1),
        ("source_table", 3),
    ];
    // The fields that each report shows, filters by or calculates with.
    let used: BTreeMap<&str, &[u32]> = BTreeMap::from([
        ("calculated_field", &[1, 5, 6][..]),
        ("form_compact", &[1, 2, 3, 5]),
        ("format_dates", &[3, 4]),
        ("page_over", &[1, 2, 3, 5]),
        ("source_name", &[1, 3]),
        ("source_table", &[1, 3]),
    ]);
    let mut wrong = Vec::new();
    for ((name, column), wanted) in &excel {
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        for how in ["delete", "insert", "rename", "swap", "empty"] {
            let step = format!("{name} {how} {column}");
            let mut session = Session::default();
            let id = session.open_bytes(&bytes).unwrap();
            let document = session.document(id).unwrap();
            let start = document.snapshot().unwrap();
            let fields = layout(&start).cache.fields().to_vec();
            let data = start.model().sheet_by_name("Data").unwrap();
            // A structured table gives an empty heading a name in Excel. EOC does not take one there.
            let table = layout(&start).layout.source_name.as_deref() == Some("Sales");
            if table && how == "empty" {
                let refused = document.edit(start.version(), |tx| {
                    let at = CellAddress {
                        table: data,
                        row: 0,
                        column: column - 1,
                    };
                    set_value(tx, at, CellValue::Blank)
                });
                assert!(matches!(refused, Err(ModelError::InvalidCell(_))), "{step}");
                continue;
            }
            let edited = document
                .edit(start.version(), |tx| {
                    let head = |column| CellAddress {
                        table: data,
                        row: 0,
                        column,
                    };
                    let extra = CellValue::Text("Extra".into());
                    match how {
                        "delete" => resize(tx, data, Axis::Columns, column - 1, 1, Resize::Delete),
                        "insert" => resize(tx, data, Axis::Columns, column - 1, 1, Resize::Insert),
                        "rename" => set_value(tx, head(column - 1), extra),
                        "empty" => set_value(tx, head(column - 1), CellValue::Blank),
                        _ => {
                            resize(tx, data, Axis::Columns, column - 1, 1, Resize::Delete)?;
                            resize(tx, data, Axis::Columns, 1, 1, Resize::Insert)?;
                            set_value(tx, head(1), extra)
                        }
                    }
                })
                .unwrap();
            assert_eq!(cells(&edited), cells(&start), "{step}");
            assert_eq!(layout(&edited).cache.fields(), fields, "{step}");
            let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
            let mut other = Session::default();
            let id = other.open_bytes(&saved).unwrap();
            let second = other.document(id).unwrap();
            let reopened = second.snapshot().unwrap();
            assert!(reopened.model().kept_pivots().is_empty(), "{step}");
            assert_eq!(cells(&reopened), cells(&start), "{step}");
            // Without its heading the field is as lost as without its column.
            let deleted = how != "insert";
            let mut left = fields.clone();
            let at = *column as usize - 1;
            if deleted {
                left.remove(at);
            }
            // A structured table names its new column itself.
            let unnamed = if table {
                "Column1".into()
            } else {
                format!("Field{column}")
            };
            match how {
                "insert" if at > 0 => left.insert(at, unnamed),
                "rename" => left.insert(at, "Extra".into()),
                "swap" => left.insert(1, "Extra".into()),
                "empty" => left.insert(at, unnamed),
                _ => {}
            }
            for (document, state) in [(document, &edited), (second, &reopened)] {
                let anchor = layout(state).layout.anchor;
                if deleted && refused.contains(&(*name, *column)) {
                    let result = pivot::refresh(document, state, anchor);
                    assert!(
                        matches!(result, Err(pivot::Error::HeaderChanged(_))),
                        "{step}"
                    );
                    continue;
                }
                let fresh = match pivot::refresh(document, state, anchor) {
                    Ok(fresh) => fresh,
                    Err(error) => {
                        wrong.push(format!("{step}: {error:?}"));
                        continue;
                    }
                };
                assert_eq!(layout(&fresh).cache.fields(), left, "{step}");
                let lost = pivot::lost_fields(state.model(), fresh.model()).unwrap();
                let lost: Vec<_> = lost.iter().map(|lost| (lost.report, &lost.name)).collect();
                let gone = deleted && used[*name].contains(column);
                let expected = gone.then(|| (anchor, &fields[at]));
                assert_eq!(lost, Vec::from_iter(expected), "{step}");
                // Excel refuses to work with a formula that names a field which is not there.
                if *name == "calculated_field" {
                    let formula = match (deleted, column) {
                        (true, 5) => "#NAME?*Price",
                        (true, 6) => "Units*#NAME?",
                        _ => "Units*Price",
                    };
                    assert_eq!(layout(&fresh).layout.calculated[0].formula, formula);
                }
                let before = cells(&start);
                let expected = if deleted { wanted } else { &before };
                let found = differences(expected, &cells(&fresh));
                if !found.is_empty() {
                    wrong.push(format!("{step}: {}", found.join("; ")));
                }
                assert_eq!(
                    pivot::status(&fresh, layout(&fresh).layout.anchor),
                    Ok(pivot::Status::Current),
                    "{step}"
                );
            }
            let fresh = second.snapshot().unwrap();
            let saved = other.encode(&fresh, SaveTarget::NewFile).unwrap();
            let mut last = Session::default();
            let id = last.open_bytes(&saved).unwrap();
            let reopened = last.document(id).unwrap().snapshot().unwrap();
            assert_eq!(cells(&reopened), cells(&fresh), "{step}");
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
