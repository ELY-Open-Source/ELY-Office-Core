//! Charts on worksheets of ODS files follow their cells into the file.
use std::io::{Cursor, Read, Write};

use eoc::model::{
    Cell, CellAddress, CellRange, CellValue, Chart, ChartKind, Document, DrawingAnchor,
    LegendPosition, Model, ModelError, Object, ObjectId, Series, SheetDrawing, SheetGraphic,
    Snapshot, Table,
};
use eoc::table::edit::{
    Axis::{self, Columns, Rows},
    Resize::{self, Delete, Insert},
};
use eoc::table::{edit, remap, workbook};
use eoc_io::{OdfVersion, Package, Result};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const VALUES: [[&str; 3]; 5] = [
    ["Region", "May", "June"],
    ["North", "12", "5"],
    ["East", "7", "8"],
    ["South", "15", "6"],
    ["West", "9", "11"],
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// In the cell E2 beside the data.
    Cell,
    /// On the page of the same worksheet.
    Page,
    /// In a cell of another worksheet.
    Apart,
}

fn area(table: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

/// Two columns of values with their names, as the part of a chart.
fn chart_part(version: OdfVersion) -> String {
    let mut model = Model::default();
    let mut table = Table::new(20, 10).unwrap();
    for (row, cells) in VALUES.iter().enumerate() {
        for (column, text) in cells.iter().enumerate() {
            let cell = Cell {
                text: (*text).into(),
                ..Cell::default()
            };
            table.set(row as u32, column as u32, cell).unwrap();
        }
    }
    let data = model.insert(Object::Table(table)).unwrap();
    let series = [1, 2].map(|column| {
        let values = area(data, 1..5, column..column + 1);
        let mut series = Series::new(VALUES[0][column as usize].into(), ChartKind::Column, values);
        series.name_cell = Some(CellAddress {
            table: data,
            row: 0,
            column,
        });
        series.categories = Some(area(data, 1..5, 0..1));
        series
    });
    let mut chart = Chart::new("Sales".into(), series.to_vec());
    chart.legend = Some(LegendPosition::Bottom);
    let id = model.insert(Object::Chart(chart)).unwrap();
    let state = Document::new(model).unwrap().snapshot().unwrap();
    eoc_io::chart::write_odf(&state, id, &[(data, "Data")], version).unwrap()
}

fn ods(place: Place) -> Vec<u8> {
    let size = r#"svg:width="8cm" svg:height="5cm""#;
    let object = r#"<draw:object xlink:href="./Object 1" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad" draw:notify-on-update-of-ranges="Data.A1:Data.C5"/>"#;
    let frame = |at: &str| {
        format!(
            r#"<draw:frame draw:name="Chart 1" draw:z-index="0" {size} {at}>{object}</draw:frame>"#
        )
    };
    let held = frame(
        r#"svg:x="0.2cm" svg:y="0.1cm" table:end-cell-address="Data.H12" table:end-x="1cm" table:end-y="0.2cm""#,
    );
    let cell = |text: &str| {
        if text.parse::<f64>().is_ok() {
            format!(
                r#"<table:table-cell office:value-type="float" office:value="{text}"><text:p>{text}</text:p></table:table-cell>"#
            )
        } else {
            format!(
                r#"<table:table-cell office:value-type="string"><text:p>{text}</text:p></table:table-cell>"#
            )
        }
    };
    let mut data = String::from(r#"<table:table table:name="Data">"#);
    if place == Place::Page {
        data += &format!(
            "<table:shapes>{}</table:shapes>",
            frame(r#"svg:x="9cm" svg:y="1cm""#)
        );
    }
    data += r#"<table:table-column table:number-columns-repeated="10"/>"#;
    for (row, cells) in VALUES.iter().enumerate() {
        data += "<table:table-row>";
        cells.iter().for_each(|text| data += &cell(text));
        if row == 1 && place == Place::Cell {
            data += &format!("<table:table-cell/><table:table-cell>{held}</table:table-cell>");
        }
        data += "</table:table-row>";
    }
    data += "</table:table>";
    data += r#"<table:table table:name="Other"><table:table-column table:number-columns-repeated="10"/><table:table-row>"#;
    data += &cell("Overview");
    data += "</table:table-row><table:table-row><table:table-cell/>";
    if place == Place::Apart {
        data += &format!(
            "<table:table-cell>{}</table:table-cell>",
            held.replace("Data.H12", "Other.H12")
        );
    }
    data += "</table:table-row></table:table>";
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" office:version="1.4"><office:body><office:spreadsheet>{data}</office:spreadsheet></office:body></office:document-content>"#
    );
    let manifest = r#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.4"><manifest:file-entry manifest:full-path="/" manifest:version="1.4" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="Object 1/" manifest:version="1.4" manifest:media-type="application/vnd.oasis.opendocument.chart"/><manifest:file-entry manifest:full-path="Object 1/content.xml" manifest:media-type="text/xml"/><manifest:file-entry manifest:full-path="Object 1/styles.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;
    // Excel leaves a chart out that has no such part.
    let styles = r#"<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" office:version="1.4"/>"#;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let plain = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, text) in [
        ("mimetype", "application/vnd.oasis.opendocument.spreadsheet"),
        ("META-INF/manifest.xml", manifest),
        ("content.xml", &content),
        ("Object 1/content.xml", &chart_part(OdfVersion::V1_4)),
        ("Object 1/styles.xml", styles),
    ] {
        zip.start_file(name, plain).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn part(bytes: &[u8], path: &str) -> Option<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name(path)
        .ok()?
        .read_to_string(&mut text)
        .unwrap();
    Some(text)
}

/// Every chart with its worksheet, its cell and the cells it reads, as a user would name them.
fn charts(state: &Snapshot) -> Vec<String> {
    let name = |id| {
        state
            .model()
            .sheet(id)
            .map_or("?", |sheet| sheet.name.as_str())
    };
    let cells = |area: CellRange| {
        let (row, column) = (area.first_row + 1, area.first_column);
        let (bottom, right) = (
            area.first_row + area.row_count,
            column + area.column_count - 1,
        );
        let letter = |column: u32| char::from(b'A' + column as u8);
        format!(
            "{}!{}{row}:{}{bottom}",
            name(area.table),
            letter(column),
            letter(right)
        )
    };
    let mut found = Vec::new();
    for &id in state.model().order() {
        for drawing in workbook::table(state.model(), id).unwrap().drawings() {
            let SheetGraphic::Chart(chart) = &drawing.graphic else {
                panic!("{drawing:?}")
            };
            let place = match &drawing.anchor {
                DrawingAnchor::Cells([from, to]) => {
                    format!("{}:{} to {}:{}", from.row, from.column, to.row, to.column)
                }
                DrawingAnchor::Cell { from, .. } => format!("{}:{}", from.row, from.column),
                DrawingAnchor::Sheet { at, .. } => format!("{at:?}"),
            };
            let shown = chart.series.iter().map(|series| {
                let at = series.name_cell.map_or(0, |cell| cell.column);
                let values = series.values.unwrap();
                assert_eq!(at, values.first_column, "{}", drawing.name);
                let names = series.categories.map(cells).unwrap_or_default();
                format!("{} by {names}", cells(values))
            });
            let shown: Vec<_> = shown.collect();
            found.push(format!(
                "{} {} {place} {}",
                name(id),
                drawing.name,
                shown.join(", ")
            ));
        }
    }
    found
}

type Edited = std::result::Result<Snapshot, ModelError>;
type Change = fn(&Document, &Snapshot, [ObjectId; 2]) -> Edited;

fn tracks(
    doc: &Document,
    state: &Snapshot,
    id: ObjectId,
    axis: Axis,
    at: u32,
    op: Resize,
) -> Edited {
    doc.edit(state.version(), |tx| edit::resize(tx, id, axis, at, 1, op))
}

/// Changes the drawings of the worksheet that has some.
fn redraw(doc: &Document, state: &Snapshot, change: impl Fn(&mut Vec<SheetDrawing>)) -> Edited {
    let held = |id: &ObjectId| {
        !workbook::table(state.model(), *id)
            .unwrap()
            .drawings()
            .is_empty()
    };
    let id = *state.model().order().iter().find(|id| held(id)).unwrap();
    let mut next = workbook::table(state.model(), id)?.clone();
    let mut drawings = next.drawings().to_vec();
    change(&mut drawings);
    next.set_drawings(drawings).unwrap();
    doc.edit(state.version(), |tx| tx.replace(id, Object::Table(next)))
}

const CHANGES: [(&str, Change); 20] = [
    ("value", |doc, state, [data, _]| {
        let at = CellAddress {
            table: data,
            row: 2,
            column: 1,
        };
        doc.edit(state.version(), |tx| {
            edit::set_value(tx, at, CellValue::Number(70.))
        })
    }),
    ("value-in-the-cell-of-the-chart", |doc, state, ids| {
        let at = ids.iter().find_map(|&table| {
            let all = workbook::table(state.model(), table).unwrap().drawings();
            match &all.first()?.anchor {
                DrawingAnchor::Cells([at, _]) | DrawingAnchor::Cell { from: at, .. } => {
                    Some(CellAddress {
                        table,
                        row: at.row,
                        column: at.column,
                    })
                }
                DrawingAnchor::Sheet { .. } => Some(CellAddress {
                    table,
                    row: 9,
                    column: 9,
                }),
            }
        });
        doc.edit(state.version(), |tx| {
            edit::set_value(tx, at.unwrap(), CellValue::Number(3.))
        })
    }),
    ("row-in-the-range", |d, s, [data, _]| {
        tracks(d, s, data, Rows, 2, Insert)
    }),
    ("row-above", |d, s, [data, _]| {
        tracks(d, s, data, Rows, 0, Insert)
    }),
    ("row-below", |d, s, [data, _]| {
        tracks(d, s, data, Rows, 9, Insert)
    }),
    ("row-deleted", |d, s, [data, _]| {
        tracks(d, s, data, Rows, 2, Delete)
    }),
    ("column-before", |d, s, [data, _]| {
        tracks(d, s, data, Columns, 0, Insert)
    }),
    ("column-between", |d, s, [data, _]| {
        tracks(d, s, data, Columns, 2, Insert)
    }),
    ("column-beside", |d, s, [data, _]| {
        tracks(d, s, data, Columns, 3, Insert)
    }),
    ("row-on-the-other", |d, s, [_, other]| {
        tracks(d, s, other, Rows, 0, Insert)
    }),
    ("range-moved", |doc, state, [data, _]| {
        let to = CellAddress {
            table: data,
            row: 20,
            column: 0,
        };
        doc.edit(state.version(), |tx| {
            remap::move_range(tx, area(data, 0..5, 0..3), to)
        })
    }),
    ("data-renamed", |doc, state, [data, _]| {
        doc.edit(state.version(), |tx| {
            workbook::rename_sheet(tx, data, "It's new")
        })
    }),
    ("other-renamed", |doc, state, [_, other]| {
        doc.edit(state.version(), |tx| {
            workbook::rename_sheet(tx, other, "New other")
        })
    }),
    ("data-removed", |doc, state, [data, _]| {
        workbook::removal(state, data)?.confirm(doc)
    }),
    ("other-removed", |doc, state, [_, other]| {
        workbook::removal(state, other)?.confirm(doc)
    }),
    ("sheets-swapped", |doc, state, [data, _]| {
        doc.edit(state.version(), |tx| workbook::move_sheet(tx, data, 1))
    }),
    ("sheet-copied", |doc, state, ids| {
        let held = |id: &&ObjectId| {
            !workbook::table(state.model(), **id)
                .unwrap()
                .drawings()
                .is_empty()
        };
        let id = *ids.iter().find(held).unwrap();
        doc.edit(state.version(), |tx| {
            workbook::copy_sheet(tx, id, "Copy").map(|_| ())
        })
    }),
    ("chart-moved", |doc, state, _| {
        redraw(doc, state, |drawings| match &mut drawings[0].anchor {
            DrawingAnchor::Cells([from, to]) => {
                (from.row, to.row) = (from.row + 3, to.row + 3);
                from.offset[1] += 90_000;
            }
            DrawingAnchor::Cell { from, size } => {
                from.row += 3;
                size[0] += 360_000;
            }
            DrawingAnchor::Sheet { at, .. } => at[1] += 720_000,
        })
    }),
    ("chart-deleted", |d, s, _| {
        redraw(d, s, |drawings| drop(drawings.remove(0)))
    }),
    ("all-at-once", |doc, state, [data, other]| {
        let next = tracks(doc, state, data, Rows, 2, Insert)?;
        let next = tracks(doc, &next, data, Columns, 0, Insert)?;
        let next = tracks(doc, &next, other, Rows, 0, Insert)?;
        let next = doc.edit(next.version(), |tx| {
            workbook::rename_sheet(tx, data, "Sales 2026")
        })?;
        redraw(doc, &next, |drawings| drop(drawings.remove(0)))
    }),
];

fn files() -> Vec<(String, Vec<u8>)> {
    let own = [Place::Cell, Place::Page, Place::Apart]
        .map(|place| (format!("own-{place:?}").to_lowercase(), ods(place)));
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/ods_charts/"
    );
    let excel = ["excel-beside", "excel-apart"].map(|name| {
        (
            name.to_owned(),
            std::fs::read(format!("{folder}{name}.ods")).unwrap(),
        )
    });
    own.into_iter().chain(excel).collect()
}

/// The first and the second worksheet, or the first one twice.
fn two(state: &Snapshot) -> [ObjectId; 2] {
    let order = state.model().order();
    [order[0], *order.get(1).unwrap_or(&order[0])]
}

fn names(bytes: &[u8]) -> Vec<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut found = Vec::new();
    for at in 0..archive.len() {
        found.push(archive.by_index(at).unwrap().name().unwrap().into_owned());
    }
    found
}

/// The markup without the addresses of cells, which are all that a save may change.
fn without_cells(xml: &str) -> String {
    let mut left = xml;
    let mut kept = String::new();
    for name in ["cell-range-address=\"", "label-cell-address=\""] {
        kept.clear();
        while let Some((head, tail)) = left.split_once(name) {
            kept.push_str(head);
            left = tail.split_once('"').unwrap().1;
        }
        kept.push_str(left);
        left = Box::leak(kept.clone().into_boxed_str());
    }
    left.to_owned()
}

/// The markup without the elements of single points, whose number a shorter range changes.
fn without_points(xml: &str) -> String {
    let mut parts = xml.split("<chart:data-point");
    let first = parts.next().unwrap().to_owned();
    parts.fold(first, |kept, part| kept + part.split_once("/>").unwrap().1)
}

#[test]
fn charts_follow_every_change_of_their_cells_and_worksheets_into_the_file() -> Result<()> {
    for (file, bytes) in files() {
        let (_, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        let single = start.model().order().len() == 1;
        for (name, change) in CHANGES {
            let case = format!("{file} {name}");
            let (package, doc) = Package::open(&bytes)?;
            let state = doc.snapshot()?;
            let ids = two(&state);
            if single && ["data-removed", "other-removed", "sheets-swapped"].contains(&name) {
                continue;
            }
            let next = match change(&doc, &state, ids) {
                Ok(next) => next,
                // Another worksheet shows these cells.
                Err(ModelError::SheetInUse(_)) if name == "data-removed" => continue,
                Err(error) => panic!("{case}: {error:?}"),
            };
            let saved = package
                .encode(&next)
                .unwrap_or_else(|error| panic!("{case}: {error:?}"));
            let again = Package::open(&saved)?.1.snapshot()?;
            assert_eq!(charts(&again), charts(&next), "{case}");
            for path in names(&bytes).iter().filter(|name| name.contains('/')) {
                let (old, new) = (part(&bytes, path), part(&saved, path));
                if let (Some(old), Some(new)) = (old, new)
                    && path != "META-INF/manifest.xml"
                {
                    let [old, new] = [old, new].map(|xml| match name {
                        "row-deleted" => without_points(&without_cells(&xml)),
                        _ => without_cells(&xml),
                    });
                    assert_eq!(new, old, "{case} {path}");
                }
            }
            // Every part is announced, and nothing is left of a chart that is gone.
            let manifest = part(&saved, "META-INF/manifest.xml").unwrap();
            let parts = names(&saved);
            let objects = parts.iter().filter(|name| name.ends_with("/content.xml"));
            assert_eq!(objects.clone().count(), charts(&next).len(), "{case}");
            for path in objects {
                assert!(manifest.contains(&format!("\"{path}\"")), "{case} {path}");
            }
            for line in manifest.split("full-path=\"Object").skip(1) {
                let path = format!("Object{}", line.split_once('"').unwrap().0);
                assert!(
                    parts.iter().any(|name| name.starts_with(&path)),
                    "{case} {path}"
                );
            }
            // Undo gives the first file again, and a second save of the new one changes nothing.
            // An empty row below everything is no change.
            if name != "all-at-once" && doc.can_undo(next.version()).unwrap() {
                let back = doc.undo(next.version()).unwrap();
                assert_eq!(charts(&back), charts(&state), "{case}");
                let same = package.encode(&back)?;
                for path in names(&bytes) {
                    assert_eq!(part(&same, &path), part(&bytes, &path), "{case} {path}");
                }
            }
            let (package, doc) = Package::open(&saved)?;
            let twice = package.encode(&doc.snapshot()?)?;
            assert_eq!(
                part(&twice, "content.xml"),
                part(&saved, "content.xml"),
                "{case}"
            );
        }
    }
    Ok(())
}

/// Files for a look with Excel and with another program.
#[test]
#[ignore = "writes workbooks for a check with other programs"]
fn write_the_workbooks() -> Result<()> {
    let folder = std::path::PathBuf::from(std::env::var_os("EOC_CHART_CASES").unwrap());
    let mut wanted = String::new();
    for (file, bytes) in files() {
        for (name, change) in CHANGES {
            let (package, doc) = Package::open(&bytes)?;
            let state = doc.snapshot()?;
            let single = state.model().order().len() == 1;
            if single && ["data-removed", "other-removed", "sheets-swapped"].contains(&name) {
                continue;
            }
            let Ok(next) = change(&doc, &state, two(&state)) else {
                continue;
            };
            let path = folder.join(format!("{file}-{name}.ods"));
            std::fs::write(path, package.encode(&next)?).unwrap();
            for chart in charts(&next) {
                wanted += &format!("{file}-{name}\t{chart}\n");
            }
        }
    }
    std::fs::write(folder.join("wanted.txt"), wanted).unwrap();
    Ok(())
}

/// Excel leaves the version of ODF out of the parts of its charts.
#[test]
fn charts_in_files_of_excel_are_read() -> Result<()> {
    for name in ["excel-beside", "excel-apart"] {
        let files = files();
        let (_, bytes) = files.iter().find(|(file, _)| file == name).unwrap();
        for path in ["Object 1/content.xml", "Object 2/content.xml"] {
            let id = Model::default()
                .insert(Object::Paragraph(String::new()))
                .unwrap();
            let read = eoc_io::chart::read_odf(&part(bytes, path).unwrap(), &[(id, "Data")]);
            assert!(read.is_ok(), "{name} {path}: {read:?}");
        }
        let state = Package::open(bytes)?.1.snapshot()?;
        let on = if name == "excel-beside" {
            "Data"
        } else {
            "Charts"
        };
        assert_eq!(
            charts(&state),
            [
                format!("{on} Columns 2:5 Data!B2:B5 by Data!A2:A5, Data!C2:C5 by Data!A2:A5"),
                format!("{on} Pie 2:11 Data!B2:B5 by Data!A2:A5"),
            ]
        );
    }
    Ok(())
}
