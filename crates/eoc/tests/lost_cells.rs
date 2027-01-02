//! Charts whose cells are deleted or cut. tests/fixtures/charts/lost.tsv holds what Excel 16.0.20625
//! stored after the same edits, made by bench/office/excel_lost.ps1.
#[path = "support/workbook.rs"]
mod support;

use std::collections::BTreeMap;

use eoc::Session;
use eoc::model::{
    CellAddress, CellRange, CellValue, LOST_REFERENCE, Model, ModelError, ObjectId, SheetGraphic,
    Snapshot, Transaction,
};
use eoc::table::{
    edit::{Axis, Resize, resize, set_value},
    remap::move_range,
    workbook,
};
use support::{open, parts, save, text};

const BOOK: &[u8] = include_bytes!("../../../tests/fixtures/charts/lost.xlsx");
const ANSWERS: &str = include_str!("../../../tests/fixtures/charts/lost.tsv");

type Edit = fn(&mut Transaction<'_>, ObjectId, ObjectId) -> Result<(), ModelError>;

fn columns(tx: &mut Transaction<'_>, id: ObjectId, at: u32, count: u32) -> Result<(), ModelError> {
    resize(tx, id, Axis::Columns, at, count, Resize::Delete)
}

fn rows(tx: &mut Transaction<'_>, id: ObjectId, at: u32, count: u32) -> Result<(), ModelError> {
    resize(tx, id, Axis::Rows, at, count, Resize::Delete)
}

/// Cuts rows and columns, each from the first one on and with their count.
fn cut(
    tx: &mut Transaction<'_>,
    from: ObjectId,
    [row, row_count, column, column_count]: [u32; 4],
    to: (ObjectId, u32, u32),
) -> Result<(), ModelError> {
    let source = CellRange {
        table: from,
        first_row: row,
        first_column: column,
        row_count,
        column_count,
    };
    let place = CellAddress {
        table: to.0,
        row: to.1,
        column: to.2,
    };
    move_range(tx, source, place).map(drop)
}

/// Puts other cells over the column of a series.
fn cover(tx: &mut Transaction<'_>, id: ObjectId, count: u32, row: u32) -> Result<(), ModelError> {
    for row in 0..count {
        let at = CellAddress {
            table: id,
            row,
            column: 7,
        };
        set_value(tx, at, CellValue::Number(9.))?;
    }
    cut(tx, id, [0, count, 7, 1], (id, row, 2))
}

const EDITS: [(&str, Edit); 19] = [
    ("none", |_, _, _| Ok(())),
    ("first-series", |tx, data, _| columns(tx, data, 1, 1)),
    ("middle-series", |tx, data, _| columns(tx, data, 2, 1)),
    ("two-series", |tx, data, _| columns(tx, data, 1, 2)),
    ("all-series", |tx, data, _| columns(tx, data, 1, 3)),
    ("categories", |tx, data, _| columns(tx, data, 0, 1)),
    ("names", |tx, data, _| rows(tx, data, 0, 1)),
    ("points", |tx, data, _| rows(tx, data, 1, 4)),
    ("amounts", |tx, data, _| columns(tx, data, 4, 1)),
    ("title", |tx, data, _| columns(tx, data, 5, 1)),
    ("everything", |tx, data, _| columns(tx, data, 0, 6)),
    ("cut-one-point", |tx, data, new| {
        cut(tx, data, [2, 1, 1, 1], (new, 1, 1))
    }),
    ("cut-half", |tx, data, new| {
        cut(tx, data, [0, 3, 0, 3], (new, 1, 1))
    }),
    ("cut-end", |tx, data, new| {
        cut(tx, data, [3, 2, 0, 3], (new, 1, 1))
    }),
    ("cut-series", |tx, data, new| {
        cut(tx, data, [0, 5, 1, 1], (new, 1, 1))
    }),
    ("cut-all", |tx, data, new| {
        cut(tx, data, [0, 5, 0, 6], (new, 1, 1))
    }),
    ("cut-over-series", |tx, data, _| cover(tx, data, 5, 0)),
    ("cut-over-half", |tx, data, _| cover(tx, data, 3, 0)),
    ("cut-over-middle", |tx, data, _| cover(tx, data, 2, 2)),
];

/// By chart, series and part the formula and the points, as in the table of answers.
fn stored(bytes: &[u8]) -> BTreeMap<[String; 3], [String; 2]> {
    let files = parts(bytes);
    let mut found = BTreeMap::new();
    for chart in 1..=6 {
        let part = text(&files, &format!("xl/charts/chart{chart}.xml"));
        let doc = roxmltree::Document::parse(part).unwrap();
        let named =
            |n: roxmltree::Node<'_, '_>, names: &[&str]| names.contains(&n.tag_name().name());
        let one = |node: roxmltree::Node<'_, '_>| -> [String; 2] {
            let all = || node.descendants();
            let find = |name: &str| all().find(|n| named(*n, &[name]));
            let formula = find("f").and_then(|n| n.text()).unwrap_or_default();
            let formula = if formula.ends_with(LOST_REFERENCE) {
                LOST_REFERENCE
            } else {
                formula
            };
            let count = find("ptCount").map_or(0, |n| n.attribute("val").unwrap().parse().unwrap());
            let mut points = vec![String::new(); count];
            for point in all().filter(|n| named(*n, &["pt"])) {
                let at: usize = point.attribute("idx").unwrap().parse().unwrap();
                let value = point.descendants().find(|n| named(*n, &["v"]));
                points[at] = value.and_then(|n| n.text()).unwrap_or_default().to_owned();
            }
            [formula.to_owned(), points.join(",")]
        };
        let charts = doc.root_element();
        for title in charts.descendants().filter(|n| named(*n, &["title"])) {
            let [formula, _] = one(title);
            if !formula.is_empty() {
                let key = [chart.to_string(), String::new(), "title".into()];
                found.insert(key, [formula, String::new()]);
            }
        }
        let series = charts.descendants().filter(|n| named(*n, &["ser"]));
        for (index, series) in series.enumerate() {
            const PARTS: [&str; 7] = ["tx", "plus", "minus", "cat", "xVal", "val", "yVal"];
            let own = series.descendants().filter(|n| named(*n, &PARTS));
            for node in own {
                let name = node.tag_name().name().to_owned();
                // The amount of other error bars is a plain number.
                if node.first_element_child().is_some() {
                    found.insert([chart.to_string(), index.to_string(), name], one(node));
                }
            }
        }
    }
    found
}

#[test]
fn charts_keep_what_excel_keeps_when_their_cells_go() {
    let mut answers = BTreeMap::<&str, BTreeMap<_, _>>::new();
    for line in ANSWERS.lines().skip(2) {
        let f: Vec<_> = line.split('\t').collect();
        let key = [f[1], f[2], f[3]].map(str::to_owned);
        let case = answers.entry(f[0]).or_default();
        case.insert(key, [f[4], f[5]].map(str::to_owned));
    }
    let mut wrong = Vec::new();
    for (name, edit) in EDITS {
        let mut ids = None;
        let (after, saved) = save(BOOK, |tx| {
            let order = tx.model().order().to_vec();
            let [data, new] = ["Data", "New"].map(|name| {
                let own = |id: &&ObjectId| tx.model().sheet(**id).is_some_and(|s| s.name == name);
                *order.iter().find(own).unwrap()
            });
            ids = Some((data, new));
            edit(tx, data, new)
        });
        let (ours, theirs) = (stored(&saved), &answers[name]);
        for key in ours
            .keys()
            .chain(theirs.keys().filter(|key| !ours.contains_key(*key)))
        {
            let (own, other) = (ours.get(key), theirs.get(key));
            if own != other {
                wrong.push(format!("{name} {key:?}: {own:?} / {other:?}"));
            }
        }
        // The saved file shows what the edited workbook shows.
        let reopened = open(&saved);
        let drawn = |state: &Snapshot| {
            let model = state.model();
            let view = model.order()[1];
            let drawings = workbook::table(model, view).unwrap().drawings();
            let charts = drawings.iter().map(|drawing| match &drawing.graphic {
                SheetGraphic::Chart(chart) => {
                    let data = state.chart_points(chart).unwrap().series;
                    let data = data.into_iter();
                    data.map(|row| (row.name, row.values, row.categories, row.errors))
                        .collect::<Vec<_>>()
                }
                other => panic!("{name}: {other:?}"),
            });
            charts.collect::<Vec<_>>()
        };
        assert_eq!(drawn(&after), drawn(&reopened), "{name}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The cells of the name, the categories and the values of every series in the newer chart.
fn newer(state: &Snapshot) -> Vec<String> {
    let model = state.model();
    let sheets = model.order().iter();
    let mut drawings = sheets.flat_map(|id| workbook::table(model, *id).unwrap().drawings());
    let chart = drawings.find_map(|drawing| match &drawing.graphic {
        SheetGraphic::Extended(chart) => Some(chart),
        _ => None,
    });
    let place = |range: Option<CellRange>| {
        range.map_or("-".into(), |r| {
            let sheet = &model.sheet(r.table).unwrap().name;
            let [row, column] = [r.first_row, r.first_column];
            format!("{sheet} {row} {column} {}", r.row_count)
        })
    };
    let series = chart.unwrap().series.iter();
    series
        .map(|series| {
            let [name, names, values] =
                [series.name_cells, series.categories, series.values].map(place);
            format!("{name} | {names} | {values}")
        })
        .collect()
}

/// The expected series are those of Excel, which empties the chart only with its last one.
#[test]
fn a_newer_chart_drops_single_series_and_refuses_to_lose_all() {
    const NEWER: &[u8] = include_bytes!("../../../tests/fixtures/charts/lost_newer.xlsx");
    let cases: [(&str, [&str; 3]); 5] = [
        (
            "first-series",
            [
                "Data 0 1 1 | Data 1 0 6 | Data 1 1 6",
                "Data 0 2 1 | Data 1 0 6 | Data 1 2 6",
                "",
            ],
        ),
        (
            "middle-series",
            [
                "Data 0 1 1 | Data 1 0 6 | Data 1 1 6",
                "Data 0 2 1 | Data 1 0 6 | Data 1 2 6",
                "",
            ],
        ),
        (
            "categories",
            [
                "Data 0 0 1 | - | Data 1 0 6",
                "Data 0 1 1 | - | Data 1 1 6",
                "Data 0 2 1 | - | Data 1 2 6",
            ],
        ),
        (
            "names",
            [
                "- | Data 0 0 6 | Data 0 1 6",
                "- | Data 0 0 6 | Data 0 2 6",
                "- | Data 0 0 6 | Data 0 3 6",
            ],
        ),
        (
            "cut-half",
            [
                "New 1 2 1 | Data 3 0 4 | Data 3 1 4",
                "New 1 3 1 | Data 3 0 4 | Data 3 2 4",
                "Data 0 3 1 | Data 3 0 4 | Data 1 3 6",
            ],
        ),
    ];
    let sheets = |model: &Model| -> [ObjectId; 2] {
        ["Data", "New"].map(|name| model.sheet_by_name(name).unwrap())
    };
    for (name, wanted) in cases {
        let edit = EDITS.iter().find(|(own, _)| *own == name).unwrap().1;
        let (after, saved) = save(NEWER, |tx| {
            let [data, new] = sheets(tx.model());
            edit(tx, data, new)
        });
        let wanted: Vec<_> = wanted.into_iter().filter(|text| !text.is_empty()).collect();
        assert_eq!(newer(&after), wanted, "{name}");
        assert_eq!(newer(&open(&saved)), wanted, "{name}");
    }
    let mut session = Session::default();
    let id = session.open_bytes(NEWER).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    for name in ["all-series", "points"] {
        let edit = EDITS.iter().find(|(own, _)| *own == name).unwrap().1;
        let [data, new] = sheets(base.model());
        // The sheet has two more rows of points than the other workbook.
        let refused = doc.edit(base.version(), |tx| {
            if name == "points" {
                rows(tx, data, 1, 2)?;
            }
            edit(tx, data, new)
        });
        let expected = ModelError::ChartInUse {
            sheet: data,
            drawing: 0,
        };
        assert_eq!(refused.err(), Some(expected), "{name}");
    }
}

/// Excel 16.0.20625 shows the default title again when the cell is gone, and follows a cut, see
/// bench/office/excel_title_newer.ps1.
#[test]
fn the_title_of_a_newer_chart_outlives_its_cell() {
    const TITLED: &[u8] = include_bytes!("../../../tests/fixtures/charts/title_newer.xlsx");
    let title = |state: &Snapshot| {
        let model = state.model();
        let sheet = workbook::table(model, model.order()[0]).unwrap();
        let SheetGraphic::Extended(chart) = &sheet.drawings()[0].graphic else {
            panic!("a newer chart")
        };
        let title = chart.title.clone().unwrap();
        let place = title.cell.map(|at| {
            let name = model.sheet(at.table).unwrap().name.clone();
            (name, at.row, at.column)
        });
        (title.text, place)
    };
    type Place = Option<(&'static str, u32, u32)>;
    let cases: [(Edit, Place); 4] = [
        (|_, _, _| Ok(()), Some(("Data", 0, 3))),
        (|tx, data, _| rows(tx, data, 0, 1), None),
        (|tx, data, _| columns(tx, data, 3, 1), None),
        (
            |tx, data, new| cut(tx, data, [0, 1, 3, 1], (new, 1, 1)),
            Some(("New", 1, 1)),
        ),
    ];
    for (edit, place) in cases {
        let (after, saved) = save(TITLED, |tx| {
            let [data, new] = ["Data", "New"].map(|name| tx.model().sheet_by_name(name).unwrap());
            edit(tx, data, new)
        });
        let wanted = (
            None,
            place.map(|(name, row, column)| (name.to_owned(), row, column)),
        );
        assert_eq!(title(&after), wanted);
        assert_eq!(title(&open(&saved)), wanted);
    }
}
