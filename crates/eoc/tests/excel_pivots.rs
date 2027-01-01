//! One workbook per pivot table feature, built by Excel 16.0.20625. The cells it shows are the expected answers.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, DiagnosticKind, ObjectId, Snapshot,
};
use eoc::table::{edit, pivot, structured, workbook};
use eoc::{SaveTarget, Session};
use zip::ZipArchive;

/// Reports that are still kept as they are and named as unsupported.
const KEPT: &[&str] = &[
    "blank_lines",
    "calculated_field",
    "calculated_item",
    "captions",
    "empty_as_zero",
    "empty_items",
    "form_compact_repeat",
    "form_outline_repeat",
    "form_tabular_repeat",
    "format_cell",
    "format_column",
    "grow_blank_date",
    "page_over",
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

/// The number formats of the cells around the reports.
fn formats(snapshot: &Snapshot) -> BTreeMap<(u32, u32), String> {
    let sheet = workbook::table(snapshot.model(), report(snapshot)).unwrap();
    (0..90)
        .flat_map(|row| (0..30).map(move |column| (row, column)))
        .filter_map(|at| Some((at, sheet.number_format(at.0, at.1)?.to_owned())))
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
    if formats(&first) != formats(&start) {
        return Err("number formats".into());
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
    let mut wrong = Vec::new();
    for (name, edits) in cases {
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
