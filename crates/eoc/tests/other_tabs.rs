//! Chart, dialog and macro sheets in workbooks written by Excel 16.0.20625.
#[path = "support/workbook.rs"]
mod support;

use eoc::model::{
    CalculatedValue, CellAddress, CellValue, DiagnosticKind, Location, Model, ModelError,
    SheetVisibility, Tab, TabKind, Transaction,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{Axis, Resize, resize, set_value},
    eval::Context,
    workbook,
};
use eoc::{FileError, SaveTarget, Session};
use support::{open, parts, save, sheet};

const CHART: &[u8] = include_bytes!("../../../tests/fixtures/tabs/chart.xlsx");
const DIALOG: &[u8] = include_bytes!("../../../tests/fixtures/tabs/dialog.xlsx");
const MACRO: &[u8] = include_bytes!("../../../tests/fixtures/tabs/macro.xlsm");
const ENDS: &[u8] = include_bytes!("../../../tests/fixtures/tabs/ends.xlsx");
const BOOK: &str = "xl/workbook.xml";

/// Tab names in order. A tab without cells has its kind in front.
fn tabs(model: &Model) -> Vec<String> {
    model
        .tabs()
        .map(|tab| match tab {
            Tab::Sheet(id) => model.sheet(id).unwrap().name.clone(),
            Tab::Other(tab) => format!("{:?}:{}", tab.kind, tab.name),
        })
        .collect()
}

/// Tab names, the selected tab, and each scoped name with the tab it belongs to, as the file states them.
fn stored(package: &[u8]) -> (Vec<String>, String, Vec<(String, String)>) {
    let parts = parts(package);
    let text = std::str::from_utf8(&parts[BOOK]).unwrap();
    let doc = roxmltree::Document::parse(text).unwrap();
    let all = |name: &'static str| {
        doc.descendants()
            .filter(move |n| n.tag_name().name() == name)
            .collect::<Vec<_>>()
    };
    let names: Vec<_> = all("sheet")
        .iter()
        .map(|n| n.attribute("name").unwrap().to_owned())
        .collect();
    let active = all("workbookView")[0]
        .attribute("activeTab")
        .map_or(0, |n| n.parse::<usize>().unwrap());
    let scoped = all("definedName")
        .iter()
        .filter_map(|n| {
            let at: usize = n.attribute("localSheetId")?.parse().unwrap();
            Some((n.attribute("name").unwrap().to_owned(), names[at].clone()))
        })
        .collect();
    (names.clone(), names[active].clone(), scoped)
}

fn type_into(tx: &mut Transaction<'_>, name: &str) -> Result<(), ModelError> {
    let at = CellAddress {
        table: sheet(tx.model(), name),
        row: 20,
        column: 0,
    };
    set_value(tx, at, CellValue::Number(5.0))
}

fn shift(tx: &mut Transaction<'_>, name: &str, index: usize) -> Result<(), ModelError> {
    let id = sheet(tx.model(), name);
    workbook::move_sheet(tx, id, index)
}

fn rename(tx: &mut Transaction<'_>, name: &str) -> Result<(), ModelError> {
    let third = sheet(tx.model(), "Third");
    workbook::rename_sheet(tx, third, name)
}

const KEPT: [&str; 6] = [
    "xl/chartsheets/",
    "xl/dialogsheets/",
    "xl/macrosheets/",
    "xl/drawings/",
    "xl/charts/",
    "xl/theme/",
];

/// Every part of the other tabs and of what they show is the same, byte for byte.
fn kept(before: &[u8], after: &[u8]) {
    let (before, after) = (parts(before), parts(after));
    let mut count = 0;
    for (name, bytes) in &before {
        if KEPT.iter().any(|folder| name.starts_with(folder)) {
            assert!(after.get(name) == Some(bytes), "{name}");
            count += 1;
        }
    }
    assert!(count > 2, "{count}");
}

#[test]
fn a_chart_sheet_counts_among_the_sheets() {
    let mut session = Session::default();
    let id = session.open_bytes(CHART).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let cells = [0, 1, 2].map(|column| CellAddress {
        table: sheet(start.model(), "Second"),
        row: 30,
        column,
    });
    let sources = ["=SHEET()", "=SHEET(Third!A1)", "=SHEETS()"];
    let typed = doc
        .edit(start.version(), |tx| {
            for (at, source) in cells.into_iter().zip(sources) {
                set_value(tx, at, CellValue::Formula(source.into()))?;
            }
            Ok(())
        })
        .unwrap();
    let context = Context {
        now: 46_387.75,
        seed: 1,
        cell_limit: 1 << 20,
    };
    let report = Calculator::default()
        .calculate(doc, typed.version(), Command::Full, context)
        .unwrap();
    let results = cells.map(|at| report.snapshot.confirmed_result(at).cloned());
    let expected = [3., 4., 4.].map(|number| Some(CalculatedValue::Number(number)));
    assert_eq!(results, expected);
}

#[test]
fn every_kind_of_tab_opens_in_its_place_and_is_reported() {
    for (source, expected, kind, part) in [
        (
            CHART,
            ["Data", "Chart:Diagram", "Second", "Third"],
            TabKind::Chart,
            "xl/chartsheets/sheet1.xml",
        ),
        (
            DIALOG,
            ["Data", "Dialog:Dialog", "Second", "Third"],
            TabKind::Dialog,
            "xl/dialogsheets/sheet1.xml",
        ),
        (
            MACRO,
            ["Data", "Macro:Macro", "Second", "Third"],
            TabKind::Macro,
            "xl/macrosheets/sheet1.xml",
        ),
    ] {
        let snapshot = open(source);
        let model = snapshot.model();
        assert_eq!(tabs(model), expected);
        assert_eq!(model.order().len(), 3);
        let [tab] = model.other_tabs() else {
            panic!("{:?}", model.other_tabs());
        };
        assert_eq!((tab.kind, tab.part.as_str()), (kind, part));
        let found = model.diagnostics().filter(|issue| {
            issue.kind == DiagnosticKind::UnsupportedObject
                && matches!(&issue.location, Location::Source { part: p, .. } if **p == *part)
        });
        assert_eq!(found.count(), 1);
        let second = sheet(model, "Second");
        assert_eq!(model.tab_index(second), Some(2));
        let name = model.defined_name(Some(second), "local_name").unwrap();
        assert_eq!(name.formula, "=Second!$B$1:$B$5");
        let printed = workbook::table(model, second).unwrap().print_settings();
        assert_eq!(printed.repeat_rows, Some(0..1));
        assert_eq!(printed.areas.len(), 1);
    }
}

#[test]
fn a_cell_edit_keeps_the_other_tabs_and_the_workbook_part_byte_for_byte() {
    for (source, active) in [(CHART, "Second"), (DIALOG, "Second"), (ENDS, "First")] {
        let (_, saved) = save(source, |tx| type_into(tx, "Third"));
        kept(source, &saved);
        assert_eq!(stored(&saved), stored(source));
        assert_eq!(stored(&saved).1, active);
        assert!(parts(&saved)[BOOK] == parts(source)[BOOK]);
        assert_eq!(tabs(open(&saved).model()), tabs(open(source).model()));
    }
}

#[test]
fn moved_renamed_added_and_removed_worksheets_leave_the_other_tabs_in_place() {
    type Edit = fn(&mut Transaction<'_>) -> Result<(), ModelError>;
    let cases: [(&[u8], Edit, &[&str]); 8] = [
        (
            CHART,
            |tx| shift(tx, "Third", 0),
            &["Third", "Data", "Chart:Diagram", "Second"],
        ),
        (
            CHART,
            |tx| shift(tx, "Data", 2),
            &["Chart:Diagram", "Second", "Third", "Data"],
        ),
        (
            CHART,
            |tx| rename(tx, "Renamed"),
            &["Data", "Chart:Diagram", "Second", "Renamed"],
        ),
        (
            CHART,
            |tx| workbook::add_sheet(tx, "Added").map(drop),
            &["Data", "Chart:Diagram", "Second", "Third", "Added"],
        ),
        (
            DIALOG,
            |tx| {
                let third = sheet(tx.model(), "Third");
                tx.remove(third).map(drop)
            },
            &["Data", "Dialog:Dialog", "Second"],
        ),
        (
            ENDS,
            |tx| shift(tx, "Third", 0),
            &["Chart:First", "Third", "Data", "Second", "Chart:Last"],
        ),
        (
            ENDS,
            |tx| shift(tx, "Second", 0),
            &["Chart:First", "Second", "Data", "Chart:Last", "Third"],
        ),
        (
            ENDS,
            |tx| workbook::add_sheet(tx, "Added").map(drop),
            &[
                "Chart:First",
                "Data",
                "Second",
                "Chart:Last",
                "Third",
                "Added",
            ],
        ),
    ];
    for (step, (source, edit, expected)) in cases.into_iter().enumerate() {
        let (after, saved) = save(source, edit);
        assert_eq!(tabs(after.model()), expected, "{step}");
        assert_eq!(tabs(open(&saved).model()), expected, "{step}");
        kept(source, &saved);
        let (names, active, scoped) = stored(&saved);
        let plain: Vec<_> = expected
            .iter()
            .map(|name| name.rsplit(':').next().unwrap())
            .collect();
        assert_eq!(names, plain, "{step}");
        assert_eq!(active, stored(source).1, "{step}");
        assert_eq!(scoped, stored(source).2, "{step}");
        let text = String::from_utf8(parts(&saved)[BOOK].clone()).unwrap();
        assert!(text.contains("xr:revisionPtr") && text.contains("xlwcv:version"));
    }
}

#[test]
fn a_removed_worksheet_takes_its_own_parts_with_it() {
    let source = parts(CHART);
    assert!(source.contains_key("xl/printerSettings/printerSettings1.bin"));
    let (_, saved) = save(CHART, |tx| {
        let second = sheet(tx.model(), "Second");
        let third = sheet(tx.model(), "Third");
        tx.remove(third)?;
        tx.remove(second).map(drop)
    });
    let after = parts(&saved);
    let gone: Vec<_> = source
        .keys()
        .filter(|name| !after.contains_key(*name))
        .map(String::as_str)
        .collect();
    assert_eq!(
        gone,
        [
            "xl/calcChain.xml",
            "xl/printerSettings/printerSettings1.bin",
            "xl/worksheets/_rels/sheet2.xml.rels",
            "xl/worksheets/sheet2.xml",
            "xl/worksheets/sheet3.xml",
        ]
    );
    assert_eq!(stored(&saved).1, "Data");
    let types = String::from_utf8(after["[Content_Types].xml"].clone()).unwrap();
    assert!(!types.contains("worksheets/sheet2.xml") && !types.contains("calcChain"));
    kept(CHART, &saved);
}

#[test]
fn no_worksheet_can_take_the_name_of_another_tab() {
    let mut session = Session::default();
    let id = session.open_bytes(CHART).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    for name in ["Diagram", "DIAGRAM"] {
        let result = doc.edit(base.version(), |tx| rename(tx, name));
        assert_eq!(result.err(), Some(ModelError::NameConflict));
        let result = doc.edit(base.version(), |tx| workbook::add_sheet(tx, name).map(drop));
        assert_eq!(result.err(), Some(ModelError::NameConflict));
    }
}

#[test]
fn a_workbook_with_macro_sheets_stays_read_only() {
    let mut session = Session::default();
    let id = session.open_bytes(MACRO).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let kinds: Vec<_> = base.model().diagnostics().map(|d| d.kind).collect();
    assert!(kinds.contains(&DiagnosticKind::MacroEnabled));
    assert!(
        doc.edit(base.version(), |tx| type_into(tx, "Data"))
            .is_err()
    );
    assert_eq!(
        session.encode(&base, SaveTarget::NewFile),
        Err(FileError::ReadOnly)
    );
}

#[test]
fn a_hidden_chart_sheet_keeps_its_state() {
    let snapshot = open(ENDS);
    let states: Vec<_> = snapshot
        .model()
        .other_tabs()
        .iter()
        .map(|tab| (tab.name.as_str(), tab.visibility))
        .collect();
    assert_eq!(
        states,
        [
            ("First", SheetVisibility::Visible),
            ("Last", SheetVisibility::Hidden)
        ]
    );
    let (_, saved) = save(ENDS, |tx| shift(tx, "Third", 1));
    let again = open(&saved);
    assert_eq!(
        again.model().other_tabs()[1].visibility,
        SheetVisibility::Hidden
    );
}

#[test]
fn the_chart_of_a_chart_sheet_follows_its_cells_and_loses_a_removed_sheet() {
    let chart = "xl/charts/chart1.xml";
    let (_, saved) = save(CHART, |tx| {
        let id = sheet(tx.model(), "Data");
        resize(tx, id, Axis::Rows, 2, 3, Resize::Insert)?;
        resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)?;
        workbook::rename_sheet(tx, id, "New data")
    });
    let files = parts(&saved);
    let text = support::text(&files, chart);
    assert!(text.contains("New data&apos;!$B$1:$B$8"));
    assert!(text.contains("New data&apos;!$C$1:$C$8"));
    assert!(!text.contains("Data!$A"));

    let mut session = Session::default();
    let id = session.open_bytes(CHART).unwrap();
    let document = session.document(id).unwrap();
    let base = document.snapshot().unwrap();
    let data = sheet(base.model(), "Data");
    let removal = workbook::removal(&base, data).unwrap();
    let after = removal.confirm(document).unwrap();
    let saved = session.encode(&after, SaveTarget::NewFile).unwrap();
    let files = parts(&saved);
    let text = support::text(&files, chart);
    // Excel writes the same and keeps one point of the values only.
    assert_eq!(text.matches("<c:f>#REF!</c:f>").count(), 2);
    assert!(!text.contains("strCache>") && text.contains(r#"<ptCount val="1"/>"#));
    let names = tabs(open(&saved).model());
    assert_eq!(names.len(), 3);
}

/// The file without one part. Everything that names the part stays.
fn without(package: &[u8], gone: &str) -> Vec<u8> {
    let mut left = parts(package);
    left.remove(gone).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in left {
        out.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut out, &data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn a_tab_whose_part_is_missing_keeps_its_place_and_the_worksheets_stay_editable() {
    for (package, part) in [
        (CHART, "xl/chartsheets/sheet1.xml"),
        (DIALOG, "xl/dialogsheets/sheet1.xml"),
    ] {
        let broken = without(package, part);
        assert_eq!(tabs(open(&broken).model()), tabs(open(package).model()));
        let (_, saved) = save(&broken, |tx| type_into(tx, "Data"));
        assert!(!parts(&saved).contains_key(part));
        assert_eq!(tabs(open(&saved).model()), tabs(open(package).model()));
    }
    let broken = without(MACRO, "xl/macrosheets/sheet1.xml");
    assert_eq!(tabs(open(&broken).model()), tabs(open(MACRO).model()));
}
