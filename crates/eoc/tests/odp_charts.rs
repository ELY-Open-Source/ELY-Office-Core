//! Decks with charts that PowerPoint saved as ODP. It writes neither a version nor the address of the chart's own cells.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use eoc_io::{Package, Result};
use eoc_model::{
    CellValue, Chart, ChartKind, Document, LegendPosition, Model, Object, ObjectId, Snapshot,
    Stacking, Table, Trendline,
};
use zip::ZipArchive;

const PART: &str = "Object 1/content.xml";
const FIRST: [f64; 3] = [11., 21., 31.];
const SECOND: [f64; 3] = [12., 22., 32.];
const THIRD: [f64; 3] = [13., 23., 33.];

macro_rules! file {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!(
                "../../../tests/fixtures/odp_charts/",
                $name,
                ".odp"
            ))
            .as_slice(),
        )
    };
}

const FILES: [(&str, &[u8]); 13] = [
    file!("area-labels"),
    file!("area-percent"),
    file!("axes"),
    file!("bar-stacked"),
    file!("column-percent"),
    file!("doughnut-labels"),
    file!("legend-topright"),
    file!("line"),
    file!("pie"),
    file!("scatter"),
    file!("secondary"),
    file!("trend-movingaverage-2"),
    file!("trend-polynomial-2"),
];

struct Open {
    package: Package,
    document: Document,
    state: Snapshot,
    id: ObjectId,
}

impl Open {
    fn new(name: &str, bytes: &[u8]) -> Result<Self> {
        let (package, document) = Package::open(bytes)?;
        let state = document.snapshot()?;
        let model = state.model();
        let id = model
            .order()
            .iter()
            .copied()
            .find(|&id| matches!(model.object(id), Ok(Object::Chart(_))))
            .unwrap_or_else(|| {
                let text = String::from_utf8(parts(bytes)[PART].clone()).unwrap();
                let cells = Model::default().insert(Object::Table(Table::new(1, 1).unwrap()));
                let error = eoc_io::chart::read_odf(&text, &[(cells.unwrap(), "local-table")]);
                panic!("{name}: the chart is not read: {error:?}")
            });
        Ok(Self {
            package,
            document,
            state,
            id,
        })
    }

    fn chart(&self) -> Chart {
        let Ok(Object::Chart(chart)) = self.state.model().object(self.id) else {
            panic!()
        };
        chart.clone()
    }

    fn cells(&self) -> (ObjectId, Table) {
        let id = self.chart().series[0].values.unwrap().table;
        let Ok(Object::Table(table)) = self.state.model().object(id) else {
            panic!()
        };
        (id, table.clone())
    }
}

fn parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..source.len())
        .map(|index| {
            let mut file = source.by_index(index).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

#[test]
fn charts_in_files_of_powerpoint_show_their_series() -> Result<()> {
    for (name, bytes) in FILES {
        let open = Open::new(name, bytes)?;
        let chart = open.chart();
        let (kind, rows) = match name {
            "area-labels" | "area-percent" => (ChartKind::Area, 2),
            "bar-stacked" => (ChartKind::Bar, 3),
            "column-percent" => (ChartKind::Column, 3),
            "doughnut-labels" => (ChartKind::Doughnut, 2),
            "line" => (ChartKind::Line, 2),
            "pie" => (ChartKind::Pie, 1),
            "scatter" => (ChartKind::Scatter, 2),
            name if name.starts_with("trend") => (ChartKind::Scatter, 1),
            _ => (ChartKind::Column, 2),
        };
        let data = open.state.chart_data(open.id)?;
        let mut wanted = [
            ("Series 1", FIRST),
            ("Series 2", SECOND),
            ("Series 3", THIRD),
        ];
        if name == "area-percent" {
            // PowerPoint itself reads the two in the other order than it wrote them.
            wanted.swap(0, 1);
        }
        let actual: Vec<_> = data
            .series
            .iter()
            .map(|s| (s.name.as_str(), s.values.clone()))
            .collect();
        let wanted: Vec<_> = wanted[..rows]
            .iter()
            .map(|(name, values)| (*name, values.map(Some).to_vec()))
            .collect();
        assert_eq!(actual, wanted, "{name}");
        assert_eq!(chart.series[0].kind, kind, "{name}");
        let stacking = match name {
            "bar-stacked" => Stacking::Stacked,
            "area-percent" | "column-percent" => Stacking::Percent,
            _ => Stacking::None,
        };
        assert_eq!(chart.series[0].stacking, stacking, "{name}");
        let trend = match name {
            "trend-movingaverage-2" => Some(Trendline::MovingAverage(2)),
            "trend-polynomial-2" => Some(Trendline::Polynomial(2)),
            _ => None,
        };
        assert_eq!(chart.series[0].trendline, trend, "{name}");
        let second = chart.series.last().unwrap();
        assert_eq!(second.secondary, name == "secondary", "{name}");
    }
    Ok(())
}

#[test]
fn a_change_of_such_a_chart_touches_its_part_only_and_undo_brings_it_back() -> Result<()> {
    for (name, bytes) in FILES {
        let open = Open::new(name, bytes)?;
        let before = parts(bytes);
        assert_eq!(parts(&open.package.encode(&open.state)?), before, "{name}");
        let (sheet, mut cells) = open.cells();
        let mut chart = open.chart();
        let first = chart.series[0].values.unwrap();
        cells.set_value(
            first.first_row + 1,
            first.first_column,
            CellValue::Number(47.5),
        )?;
        chart.title = "Changed".into();
        chart.legend = Some(LegendPosition::Left);
        let next = open.document.edit(open.state.version(), |tx| {
            tx.replace(sheet, Object::Table(cells.clone()))?;
            tx.replace(open.id, Object::Chart(chart.clone()))
        })?;
        let saved = open
            .package
            .encode(&next)
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let again = Open::new(name, &saved)?;
        assert_eq!(again.cells().1, cells, "{name}");
        assert_eq!(again.chart().title, "Changed", "{name}");
        assert_eq!(again.chart().legend, chart.legend, "{name}");
        let values = &again.state.chart_data(again.id)?.series[0].values;
        assert_eq!(values[1], Some(47.5), "{name}");
        let mut after = parts(&saved);
        assert_ne!(after.remove(PART), before.get(PART).cloned(), "{name}");
        let others = before.iter().filter(|(path, _)| *path != PART);
        assert!(after.iter().eq(others), "{name}");
        let undone = open.document.undo(next.version())?;
        assert_eq!(parts(&open.package.encode(&undone)?), before, "{name}");
    }
    Ok(())
}

#[test]
fn hidden_areas_keep_their_order_when_they_become_lines_or_a_stack() -> Result<()> {
    let (name, bytes) = FILES[0];
    for (kind, stacking) in [
        (ChartKind::Line, Stacking::None),
        (ChartKind::Area, Stacking::Stacked),
        (ChartKind::Area, Stacking::Percent),
    ] {
        let open = Open::new(name, bytes)?;
        let mut chart = open.chart();
        for series in &mut chart.series {
            series.kind = kind;
            series.stacking = stacking;
        }
        let next = open.document.edit(open.state.version(), |tx| {
            tx.replace(open.id, Object::Chart(chart.clone()))
        })?;
        let again = Open::new(name, &open.package.encode(&next)?)?;
        let data = again.state.chart_data(again.id)?;
        let values: Vec<_> = data.series.iter().map(|s| s.values[0]).collect();
        assert_eq!(values, [Some(11.), Some(12.)], "{kind:?} {stacking:?}");
        let read = again.chart();
        assert!(
            read.series
                .iter()
                .all(|s| (s.kind, s.stacking) == (kind, stacking))
        );
    }
    Ok(())
}
