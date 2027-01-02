//! Radar charts of Excel, and those of EOC in all formats.
use eoc::model::{
    CellRange, CellValue, Chart, ChartKind, Document, MarkerSymbol, Object, ObjectId, Series,
    SheetGraphic, SlideRect, Snapshot, Table,
};
use eoc::table::{edit, workbook};
use eoc_io::{Conformance, FileFormat, OdfVersion, Package, Result};

const FILES: [(&str, &[u8]); 2] = [
    (
        "xlsx",
        include_bytes!("../../../tests/fixtures/radar_charts/excel.xlsx"),
    ),
    (
        "ods",
        include_bytes!("../../../tests/fixtures/radar_charts/excel.ods"),
    ),
];

fn drawn(state: &Snapshot) -> Vec<(String, Chart)> {
    let id = state.model().order()[0];
    let drawings = workbook::table(state.model(), id).unwrap().drawings();
    let charts = drawings.iter().map(|drawing| match &drawing.graphic {
        SheetGraphic::Chart(chart) => (drawing.name.clone(), chart.clone()),
        other => panic!("{}: {other:?}", drawing.name),
    });
    charts.collect()
}

#[test]
fn the_three_forms_of_excel_are_read_and_follow_their_cells() -> Result<()> {
    for (format, bytes) in FILES {
        let (package, doc) = Package::open(bytes)?;
        let state = doc.snapshot()?;
        let charts = drawn(&state);
        let names: Vec<_> = charts.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["Lines", "Markers", "Filled"], "{format}");
        for (name, chart) in &charts {
            let kind = match name.as_str() {
                "Filled" => ChartKind::FilledRadar,
                _ => ChartKind::Radar,
            };
            assert!(
                chart.series.iter().all(|s| s.kind == kind),
                "{format} {name}"
            );
            assert_eq!(&chart.title, name, "{format}");
            let data = state.chart_points(chart)?;
            let first: Vec<_> = data.series.iter().map(|row| row.values[0]).collect();
            assert_eq!(first, [Some(8.), Some(3.)], "{format} {name}");
        }
        let marker = |place: usize| charts[place].1.series[0].look.marker.symbol;
        assert_eq!(marker(0), Some(MarkerSymbol::None), "{format}");
        assert_ne!(marker(1), Some(MarkerSymbol::None), "{format}");
        // A row between the points, and the file again.
        let table = state.model().order()[0];
        let next = doc.edit(state.version(), |tx| {
            edit::resize(tx, table, edit::Axis::Rows, 3, 1, edit::Resize::Insert)
        })?;
        let saved = Package::open(&package.encode(&next)?)?.1.snapshot()?;
        for (name, chart) in drawn(&saved) {
            let values = chart.series[1].values.unwrap();
            let place = (values.first_row, values.row_count, values.first_column);
            assert_eq!(place, (1, 6, 2), "{format} {name}");
        }
    }
    Ok(())
}

fn area(table: ObjectId, column: u32) -> CellRange {
    CellRange {
        table,
        first_row: 1,
        first_column: column,
        row_count: 3,
        column_count: 1,
    }
}

fn first_chart(doc: &Document) -> Result<(ObjectId, Chart)> {
    let state = doc.snapshot()?;
    let model = state.model();
    let found = model.order().iter().find_map(|&id| match model.object(id) {
        Ok(Object::Chart(chart)) => Some((id, chart.clone())),
        _ => None,
    });
    Ok(found.expect("the chart is read"))
}

#[test]
fn both_kinds_are_stored_read_and_changed_in_every_slide_format() -> Result<()> {
    for format in [
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_4),
    ] {
        for (kind, other) in [
            (ChartKind::Radar, ChartKind::FilledRadar),
            (ChartKind::FilledRadar, ChartKind::Line),
        ] {
            let (package, doc) = Package::create(format)?;
            let start = doc.snapshot()?;
            let mut cells = Table::new(4, 3)?;
            for row in 1..4 {
                cells.set_value(row, 0, CellValue::Text(format!("Ray {row}")))?;
                cells.set_value(row, 1, CellValue::Number(f64::from(row)))?;
                cells.set_value(row, 2, CellValue::Number(f64::from(row * row)))?;
            }
            let state = doc.edit(start.version(), |tx| {
                let table = tx.insert(Object::Table(cells))?;
                let series = [1, 2].map(|column| {
                    let values = area(table, column);
                    let mut series = Series::new(format!("S{column}"), kind, values);
                    series.categories = Some(area(table, 0));
                    series
                });
                let chart = Chart::new("Web".into(), series.to_vec());
                let frame = SlideRect {
                    left_emu: 360_000,
                    top_emu: 360_000,
                    width_emu: 5_400_000,
                    height_emu: 3_600_000,
                };
                let page = start.model().slides()[0];
                tx.insert_slide_structure(page, frame, Object::Chart(chart))?;
                Ok(())
            })?;
            let (package, doc) = Package::open(&package.encode(&state)?)?;
            let (id, mut chart) = first_chart(&doc)?;
            assert!(chart.series.iter().all(|s| s.kind == kind), "{format:?}");
            for series in &mut chart.series {
                series.kind = other;
            }
            let state = doc.snapshot()?;
            let next = doc.edit(state.version(), |tx| {
                tx.replace(id, Object::Chart(chart.clone()))
            })?;
            let (_, doc) = Package::open(&package.encode(&next)?)?;
            let (_, chart) = first_chart(&doc)?;
            assert!(chart.series.iter().all(|s| s.kind == other), "{format:?}");
        }
    }
    Ok(())
}
