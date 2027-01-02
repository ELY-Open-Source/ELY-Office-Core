//! Chart parts in the form that Office writes them, inside a real presentation.
#[path = "../../eoc-export/tests/support/plain.rs"]
mod plain;
use std::io::{Cursor, Read, Write};

use eoc_export::show::{Options, Output};
use eoc_io::{Conformance, Error, FileFormat, OdfVersion, Package, Result};
use eoc_model::{
    BarShape, Blanks, CellRange, CellValue, Chart, ChartColor, ChartDetail, ChartFill, ChartKind,
    ChartLine, ChartNumberFormat, ChartShape, ColorChange, Crossing, DataTable, DiagnosticKind,
    Document, ErrorAmount, ErrorBars, ErrorSides, LabelPosition, LegendPosition, LineDash,
    Location, MarkerSymbol, ModelError, Object, ObjectId, PointLook, Scalar, Series, SlideRect,
    Snapshot, Stacking, Table, TickLabels, TickMark, TimeUnit, View3d,
};
use eoc_render::chart::{self, ChartLayout, LabelKind, Shape};
use eoc_text::{Fonts, TextStyle};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const COMBO: &str = include_str!("../../../tests/fixtures/charts/combo.xml");
const DATES: &str = include_str!("../../../tests/fixtures/charts/dates.xml");
const RING: &str = include_str!("../../../tests/fixtures/charts/ring.xml");
const SCATTER: &str = include_str!("../../../tests/fixtures/charts/scatter.xml");
const MISSING: &str = include_str!("../../../tests/fixtures/charts/missing.xml");
const PPTX: FileFormat = FileFormat::Pptx(Conformance::Transitional);
const FRAME: SlideRect = SlideRect {
    left_emu: 0,
    top_emu: 0,
    width_emu: 6_096_000,
    height_emu: 4_064_000,
};

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    fonts
}

fn parts(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn part(bytes: &[u8], found: impl Fn(&str) -> bool) -> (String, String) {
    let (name, data) = parts(bytes)
        .into_iter()
        .find(|(name, _)| found(name))
        .unwrap();
    (name, String::from_utf8(data).unwrap())
}

fn chart_part(bytes: &[u8]) -> (String, String) {
    part(bytes, |name| {
        name.contains("/chart") && name.ends_with(".xml") && !name.contains("_rels")
    })
}

fn sheet() -> Result<Table> {
    let mut table = Table::new(5, 5)?;
    for (column, name) in [(1, "North"), (2, "South"), (3, "Share"), (4, "Month")] {
        table.set_value(0, column, CellValue::Text(name.into()))?;
    }
    for (row, (name, numbers)) in [
        ("Q1", [Some(4.5), Some(2.5), Some(0.2), Some(45_292.)]),
        ("Q2", [Some(2.5), Some(4.5), None, Some(45_323.)]),
        ("Q3", [Some(3.5), Some(1.5), Some(0.35), Some(45_352.)]),
        ("Q4", [Some(4.25), Some(2.75), Some(0.5), Some(45_413.)]),
    ]
    .into_iter()
    .enumerate()
    {
        let row = row as u32 + 1;
        table.set_value(row, 0, CellValue::Text(name.into()))?;
        for (column, number) in (1..).zip(numbers) {
            if let Some(number) = number {
                table.set_value(row, column, CellValue::Number(number))?;
            }
        }
    }
    Ok(table)
}

/// A presentation whose only chart has the given part.
fn deck(xml: &str) -> Result<Vec<u8>> {
    let (package, document) = Package::create(PPTX)?;
    let start = document.snapshot()?;
    let cells = sheet()?;
    let state = document.edit(start.version(), |tx| {
        let table = tx.insert(Object::Table(cells))?;
        let range = |first_column| CellRange {
            table,
            first_row: 1,
            first_column,
            row_count: 4,
            column_count: 1,
        };
        let mut series = Series::new("North".into(), ChartKind::Column, range(1));
        series.categories = Some(range(0));
        let chart = Object::Chart(Chart::new(String::new(), vec![series]));
        tx.insert_slide_structure(start.model().slides()[0], FRAME, chart)?;
        Ok(())
    })?;
    let bytes = package.encode(&state)?;
    let (path, own) = chart_part(&bytes);
    let relation = own
        .split("r:id=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts(&bytes) {
        out.start_file(&name, SimpleFileOptions::default()).unwrap();
        if name == path {
            let xml = xml.replace("r:id=\"rId1\"", &format!("r:id=\"{relation}\""));
            out.write_all(xml.as_bytes()).unwrap();
        } else {
            out.write_all(&data).unwrap();
        }
    }
    Ok(out.finish().unwrap().into_inner())
}

/// The chart with its ranges on another table, to compare charts of two documents.
fn on(mut chart: Chart, table: ObjectId) -> Chart {
    for series in &mut chart.series {
        series.values.as_mut().unwrap().table = table;
        series.categories.as_mut().unwrap().table = table;
        if let Some(name) = &mut series.name_cell {
            name.table = table;
        }
    }
    chart
}

#[track_caller]
fn assert_same_text(actual: &str, expected: &str) {
    let same = actual.bytes().zip(expected.bytes());
    let at = same.take_while(|(a, b)| a == b).count();
    let near = |text: &str| -> String {
        let bytes = &text.as_bytes()[at.saturating_sub(80).min(text.len())..];
        String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).into_owned()
    };
    assert!(
        actual == expected,
        "at {at}\n{}\n{}",
        near(actual),
        near(expected)
    );
}

struct Open {
    package: Package,
    document: Document,
    state: Snapshot,
    id: ObjectId,
}

impl Open {
    fn new(bytes: &[u8]) -> Result<Self> {
        let (package, document) = Package::open(bytes)?;
        let state = document.snapshot()?;
        let id = *state
            .model()
            .order()
            .iter()
            .find(|&&id| matches!(state.model().object(id), Ok(Object::Chart(_))))
            .expect("the chart is read");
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

    fn save(&self, change: impl FnOnce(&mut Chart)) -> Result<Vec<u8>> {
        let mut chart = self.chart();
        change(&mut chart);
        // An earlier save has been undone, which is a revision of its own.
        let current = self.document.snapshot()?;
        let next = self.document.edit(current.version(), |tx| {
            tx.replace(self.id, Object::Chart(chart))
        })?;
        let bytes = self.package.encode(&next);
        self.document.undo(next.version())?;
        bytes
    }

    fn draw(&self) -> ChartLayout {
        let style = TextStyle::default();
        let layout = chart::layout(&self.state, self.id, &mut fonts(), &style, 640, 427).unwrap();
        layout.paint().unwrap();
        layout
    }

    /// The markup of every reported place in the chart part.
    fn reported(&self, xml: &str) -> Vec<String> {
        let model = self.state.model();
        model
            .diagnostics()
            .filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
            .filter_map(|d| match &d.location {
                Location::Source {
                    part,
                    bytes,
                    object,
                } if part.contains("chart") => {
                    assert_eq!(*object, Some(self.id));
                    Some(xml[bytes.clone()].to_owned())
                }
                _ => None,
            })
            .collect()
    }
}

fn ticks(layout: &ChartLayout, secondary: bool, x: bool) -> Vec<&str> {
    let kind = LabelKind::Tick { secondary, x };
    let labels = layout.labels().iter().filter(|label| label.kind == kind);
    labels.map(|label| label.text.as_str()).collect()
}

fn data_labels(layout: &ChartLayout) -> Vec<&str> {
    let labels = layout.labels().iter();
    let labels = labels.filter(|label| matches!(label.kind, LabelKind::Data(_)));
    labels.map(|label| label.text.as_str()).collect()
}

#[test]
fn a_formatted_combination_is_read_reported_and_drawn() -> Result<()> {
    let bytes = deck(COMBO)?;
    let open = Open::new(&bytes)?;
    let chart = open.chart();
    let look = &chart.look;
    assert_eq!(chart.title, "Sales by quarter");
    assert_eq!(look.title.text.size_hundredths_pt, Some(1862));
    assert_eq!(chart.legend, Some(LegendPosition::Bottom));
    assert_eq!(look.blanks, Blanks::Span);
    assert_eq!((look.gap_width[0], look.overlap[0]), (Some(150), None));
    assert_eq!(look.area.fill, Some(ChartFill::None));
    assert!(matches!(&look.plot.fill, Some(ChartFill::Linear { stops, .. }) if stops.len() == 2));
    let [north, south, share] = &chart.series[..] else {
        panic!()
    };
    assert_eq!(
        (north.kind, north.stacking),
        (ChartKind::Column, Stacking::Stacked)
    );
    assert_eq!(south.stacking, Stacking::Stacked);
    assert!(north.labels.value && !south.labels.value);
    let labels = &north.look.labels;
    assert_eq!(labels.position, Some(LabelPosition::Center));
    assert_eq!(labels.number_format.as_ref().unwrap().code, "0.0");
    assert_eq!(labels.text.bold, Some(true));
    assert_eq!((share.kind, share.secondary), (ChartKind::Line, true));
    let line = share.look.shape.line.as_ref().unwrap();
    assert_eq!(
        (line.width_emu, line.dash),
        (Some(28_575), Some(LineDash::ShortDash))
    );
    assert_eq!(share.look.marker.symbol, Some(MarkerSymbol::Diamond));
    assert_eq!(share.look.marker.size, Some(8));
    let values = &chart.primary.y;
    assert_eq!(values.title, "Units");
    assert_eq!(values.look.title.text.angle, Some(-5_400_000));
    let scale = &values.look.scale;
    let number = |value| Some(Scalar::new(value).unwrap());
    assert_eq!(
        (scale.minimum, scale.maximum, scale.major),
        (number(0.), number(10.), number(2.5))
    );
    assert!(values.look.major_grid.is_some() && values.look.minor_grid.is_none());
    assert_eq!(values.look.major_tick, TickMark::Outside);
    assert!(chart.secondary.x.hidden && !chart.secondary.y.hidden);
    assert_eq!(chart.secondary.x.look.crossing, Crossing::Origin);
    assert_eq!(chart.secondary.y.look.crossing, Crossing::Automatic);

    // Only what is missing from the picture is reported, with its place.
    let (_, xml) = chart_part(&bytes);
    let reported = open.reported(&xml);
    assert_eq!(reported.len(), 1, "{reported:?}");
    let errors: Vec<_> = chart.series.iter().map(|s| s.look.errors.len()).collect();
    assert_eq!(errors.iter().sum::<usize>(), 1);
    let bars = chart.series.iter().find_map(|s| s.look.errors.first());
    assert_eq!(
        bars.unwrap().amount,
        ErrorAmount::Fixed(Scalar::new(0.5).unwrap())
    );
    assert!(
        reported
            .iter()
            .any(|markup| markup.starts_with("<c:layout>"))
    );

    let layout = open.draw();
    assert!(!layout.white());
    assert_eq!(
        ticks(&layout, false, false),
        ["0.0", "2.5", "5.0", "7.5", "10.0"]
    );
    assert_eq!(ticks(&layout, false, true), ["Q1", "Q2", "Q3", "Q4"]);
    assert!(ticks(&layout, true, true).is_empty());
    assert!(
        ticks(&layout, true, false)
            .iter()
            .all(|text| text.ends_with('%'))
    );
    assert_eq!(data_labels(&layout), ["4.5", "2.5", "3.5", "4.3"]);
    let points = |series| layout.points().iter().filter(move |p| p.series == series);
    let theme = open.state.model().chart_theme(open.id)?.unwrap();
    let accent = theme.colors[&eoc_model::ThemeColor::Accent1];
    assert!(points(0).all(|p| p.rgba[..3] == accent));
    // The second series stands on the first one and shares its place.
    for (lower, upper) in points(0).zip(points(1)) {
        assert!((lower.anchor.x - upper.anchor.x).abs() < 1e-6);
        assert!(upper.position.y < lower.anchor.y && upper.anchor.y < upper.position.y);
    }
    // The missing share is bridged.
    let dashed = |shape: &Shape| matches!(shape, Shape::Stroke { dash, .. } if !dash.is_empty());
    let segments = layout.marks().iter().filter(|mark| {
        mark.hit
            .is_some_and(|hit| hit.series == 2 && hit.point.is_none())
            && mark.step.is_some()
    });
    assert_eq!(segments.filter(|mark| dashed(&mark.shape)).count(), 2);

    let page = open.state.model().slides()[0];
    let mut fonts = fonts();
    let output = Output::new(&open.state, &[page], &mut fonts, &Options::default());
    let mut output = output.expect("the slide with the chart is exported");
    output.image(0, 96, [255; 4], &mut || false).unwrap();
    let pdf = output.pdf(&mut || false).unwrap();
    let pdf = plain::plain(&pdf);
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.contains("/ShadingType 2") && pdf.contains("W* n") && pdf.contains("0 d"));
    Ok(())
}

#[test]
fn an_edit_changes_only_its_own_markup_and_keeps_what_is_not_understood() -> Result<()> {
    let bytes = deck(COMBO)?;
    let (_, original) = chart_part(&bytes);
    let open = Open::new(&bytes)?;
    let titled = open.save(|chart| chart.title = "Sales & costs".into())?;
    let (_, xml) = chart_part(&titled);
    assert_same_text(
        &xml,
        &original.replace("Sales by quarter", "Sales &amp; costs"),
    );

    let edited = open.save(|chart| {
        chart.primary.y.look.scale.maximum = Some(Scalar::new(12.).unwrap());
        chart.primary.y.look.major_grid = None;
        chart.series[2].look.marker.symbol = Some(MarkerSymbol::Square);
        chart.series[1].look.shape.fill = Some(ChartFill::None);
        chart.series[1].labels.value = true;
        chart.legend = Some(LegendPosition::Right);
    })?;
    let (_, xml) = chart_part(&edited);
    let grid = original.find("<c:majorGridlines>").unwrap()
        ..original.find("</c:majorGridlines>").unwrap() + "</c:majorGridlines>".len();
    assert!(!xml.contains("<c:majorGridlines>"));
    for kept in [
        "<c:errBars>",
        "<c:manualLayout>",
        "mc:AlternateContent",
        "c16:uniqueId",
    ] {
        assert_eq!(
            xml.matches(kept).count(),
            original.matches(kept).count(),
            "{kept}"
        );
    }
    // Everything before the first change is the original text.
    let same = xml
        .bytes()
        .zip(original.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    assert!(same > original.find("<c:ser>").unwrap(), "{same}");
    assert!(xml.len() < original.len() + 1200 - grid.len());
    let table = open.chart().series[0].values.unwrap().table;
    let again = on(Open::new(&edited)?.chart(), table);
    assert_eq!(
        again.series[2].look.marker.symbol,
        Some(MarkerSymbol::Square)
    );
    assert_eq!(again.series[1].look.shape.fill, Some(ChartFill::None));
    assert!(again.series[1].labels.value);
    assert_eq!(again.primary.y.look.major_grid, None);
    assert_eq!(again.legend, Some(LegendPosition::Right));
    // Settings that nobody touched read as before.
    assert_eq!(again.series[0], open.chart().series[0]);
    assert_eq!(again.secondary, open.chart().secondary);
    Ok(())
}

#[test]
fn removed_added_and_moved_series_keep_the_rest_or_refuse() -> Result<()> {
    let bytes = deck(COMBO)?;
    let open = Open::new(&bytes)?;
    let table = open.chart().series[0].values.unwrap().table;
    let removed = open.save(|chart| {
        chart.series.remove(0);
    })?;
    let (_, xml) = chart_part(&removed);
    assert!(xml.contains("<c:errBars>") && !xml.contains("$B$2:$B$5"));
    let again = on(Open::new(&removed)?.chart(), table);
    assert_eq!(again.series.len(), 2);
    assert_eq!(again.series[0], open.chart().series[1]);

    let added = open.save(|chart| {
        let mut more = chart.series[1].clone();
        more.values.as_mut().unwrap().first_column = 1;
        more.name_cell = None;
        more.name = "More".into();
        chart.series.insert(2, more);
    })?;
    let again = Open::new(&added)?.chart();
    assert_eq!(again.series.len(), 4);
    assert_eq!(again.series[2].name, "More");
    assert_eq!(again.series[3].look, open.chart().series[2].look);

    // Error bars follow a series into another kind of plot. Those with amounts from another
    // workbook, which are only kept in the file, cannot.
    let errors = open.chart().series[1].look.errors.clone();
    assert_eq!(errors.len(), 1);
    let change = |chart: &mut Chart| {
        chart.series[1].kind = ChartKind::Line;
        chart.series[1].stacking = Stacking::None;
    };
    let moved = on(Open::new(&open.save(change)?)?.chart(), table);
    let followed = moved.series.iter().find(|s| !s.look.errors.is_empty());
    let followed = followed.expect("the error bars are still there");
    assert_eq!(
        (followed.kind, &followed.look.errors),
        (ChartKind::Line, &errors)
    );
    let kept = COMBO.replace(
        r#"<c:errValType val="fixedVal"/><c:noEndCap val="0"/>"#,
        r#"<c:errValType val="cust"/><c:noEndCap val="0"/><c:plus><c:numRef><c:f>[1]Far!$A$1:$A$4</c:f></c:numRef></c:plus>"#,
    );
    assert_ne!(kept, COMBO);
    let bytes = deck(&kept)?;
    let other = Open::new(&bytes)?;
    assert!(other.chart().series[1].look.errors.is_empty());
    let moved = other.save(change);
    assert_eq!(moved.err(), Some(eoc_io::Error::Unrepresentable));
    let moved = open.save(|chart| {
        chart.series[0].kind = ChartKind::Line;
        chart.series[0].stacking = Stacking::None;
    })?;
    let again = on(Open::new(&moved)?.chart(), table);
    assert_eq!(again.series[0].kind, ChartKind::Line);
    assert_eq!(again.series[1], open.chart().series[1]);
    Ok(())
}

#[test]
fn a_column_before_the_cells_leaves_every_series_with_its_own_markup() -> Result<()> {
    let bytes = deck(COMBO)?;
    let (_, original) = chart_part(&bytes);
    let open = Open::new(&bytes)?;
    let table = open.chart().series[0].values.unwrap().table;
    let marks = |xml: &str| -> Vec<String> {
        let found = xml.split("uniqueId val=\"").skip(1);
        found.map(|text| text[..38].to_owned()).collect()
    };
    assert_eq!(marks(&original).len(), 3);
    for (first, references) in [(0, ["$C$2", "$D$2", "$E$2"]), (1, ["$B$2", "$D$2", "$E$2"])] {
        // The last column has room, no series reads it.
        let Object::Table(old) = open.state.model().object(table)?.clone() else {
            panic!()
        };
        let mut cells = old.clone();
        for row in 0..5 {
            for column in first + 1..4 {
                cells.set_value(row, column + 1, old.value(row, column))?;
            }
            cells.set_value(row, first + 1, CellValue::Blank)?;
        }
        let mut chart = open.chart();
        for series in &mut chart.series[first as usize..] {
            series.values.as_mut().unwrap().first_column += 1;
            series.name_cell.as_mut().unwrap().column += 1;
        }
        let current = open.document.snapshot()?;
        let next = open.document.edit(current.version(), |tx| {
            tx.replace(table, Object::Table(cells))?;
            tx.replace(open.id, Object::Chart(chart.clone()))
        })?;
        let saved = open.package.encode(&next)?;
        open.document.undo(next.version())?;
        let (_, xml) = chart_part(&saved);
        assert_eq!(marks(&xml), marks(&original));
        for (series, reference) in xml.split("<c:ser>").skip(1).zip(references) {
            assert!(series.contains(&format!("!{reference}:")), "{series}");
        }
        assert_eq!(on(Open::new(&saved)?.chart(), table), chart);
    }
    Ok(())
}

#[test]
fn the_amount_of_error_bars_changes_in_the_original_part() -> Result<()> {
    let bytes = deck(COMBO)?;
    let (_, original) = chart_part(&bytes);
    let open = Open::new(&bytes)?;
    let saved = open.save(|chart| {
        let amount = Scalar::new(0.75).unwrap();
        chart.series[1].look.errors[0].amount = ErrorAmount::Fixed(amount);
    })?;
    let (_, xml) = chart_part(&saved);
    let wanted = original.replace(r#"<c:val val="0.5"/>"#, r#"<c:val val="0.75"/>"#);
    assert_ne!(wanted, original);
    assert_same_text(&xml, &wanted);
    Ok(())
}

#[test]
fn changed_cells_update_the_caches_of_the_original_part() -> Result<()> {
    let bytes = deck(COMBO)?;
    let (_, original) = chart_part(&bytes);
    let open = Open::new(&bytes)?;
    let table = open.chart().series[0].values.unwrap().table;
    let Object::Table(mut cells) = open.state.model().object(table)?.clone() else {
        panic!()
    };
    cells.set_value(2, 1, CellValue::Number(7.25))?;
    let next = open.document.edit(open.state.version(), |tx| {
        tx.replace(table, Object::Table(cells))
    })?;
    let saved = open.package.encode(&next)?;
    let (_, xml) = chart_part(&saved);
    assert_eq!(xml.matches("<c:v>7.25</c:v>").count(), 1);
    assert_same_text(&xml.replacen("7.25", "2.5", 1), &original);
    Ok(())
}

#[test]
fn dates_percentages_and_blank_policies_are_drawn_as_stored() -> Result<()> {
    let open = Open::new(&deck(DATES)?)?;
    let chart = open.chart();
    assert!(chart.series.iter().all(|s| s.stacking == Stacking::Percent));
    assert_eq!(chart.legend, Some(LegendPosition::TopRight));
    let dates = chart.primary.x.look.scale.dates.unwrap();
    assert_eq!(
        (dates.base, dates.major),
        (Some(TimeUnit::Months), Some(TimeUnit::Months))
    );
    assert_eq!(chart.primary.y.look.between, Some(false));
    let layout = open.draw();
    // January to May, with room for the month without data.
    let months = ticks(&layout, false, true);
    assert_eq!(months, ["Jan-24", "Feb-24", "Mar-24", "Apr-24", "May-24"]);
    let x: Vec<_> = layout.points()[..4].iter().map(|p| p.anchor.x).collect();
    assert!((x[3] - x[2] - 2. * (x[1] - x[0])).abs() < 1e-6);
    let axes = layout.axes(false).unwrap();
    assert_eq!((axes.y_min, axes.y_max), (0., 1.));
    assert!(ticks(&layout, false, false).contains(&"100%"));
    // The upper series fills up to the whole.
    assert!(
        layout.points()[4..]
            .iter()
            .all(|p| (p.anchor.y - layout.plot().top).abs() < 1e-6)
    );
    let turned = layout
        .labels()
        .iter()
        .find(|label| label.text == "Jan-24")
        .unwrap();
    assert_eq!(turned.angle, -45.);
    Ok(())
}

#[test]
fn rings_and_scattered_lines_follow_their_points_labels_and_scales() -> Result<()> {
    let open = Open::new(&deck(RING)?)?;
    let chart = open.chart();
    assert_eq!(
        (chart.look.first_angle, chart.look.hole_size),
        (90, Some(60))
    );
    let look = &chart.series[0].look;
    assert_eq!(look.points[&1].explosion, Some(12));
    assert!(look.points[&2].label.as_ref().unwrap().deleted);
    assert_eq!(chart.look.legend.hidden, [3]);
    let layout = open.draw();
    assert_eq!(data_labels(&layout), ["Q1; 30.5%", "Q2; 16.9%", "last"]);
    let entries = layout.labels().iter();
    let entries = entries.filter(|label| matches!(label.kind, LabelKind::Legend(_)));
    assert_eq!(entries.count(), 3);
    // The first slice starts on the right.
    assert!(layout.points()[0].position.y > layout.plot().top.midpoint(layout.plot().bottom));

    let open = Open::new(&deck(SCATTER)?)?;
    let chart = open.chart();
    assert!(chart.look.title.automatic && chart.title.is_empty());
    let series = &chart.series[0];
    assert!(series.look.connected && series.look.smooth);
    assert_eq!(series.look.trend_name.as_deref(), Some("Trend"));
    let x = &chart.primary.x.look;
    assert_eq!(
        (x.major_tick, x.minor_tick),
        (TickMark::Cross, TickMark::Inside)
    );
    assert_eq!(x.labels, TickLabels::Low);
    assert_eq!(x.crossing, Crossing::At(Scalar::new(1.).unwrap()));
    let layout = open.draw();
    let title = layout
        .labels()
        .iter()
        .find(|label| label.kind == LabelKind::Title);
    assert_eq!(title.unwrap().text, "South");
    assert!(layout.axes(false).unwrap().y_logarithmic);
    assert_eq!(ticks(&layout, false, false), ["1", "10"]);
    let curves = layout.marks().iter().filter(
        |mark| matches!(&mark.shape, Shape::Stroke { points, dash, .. } if points.len() > 2 && dash.is_empty()),
    );
    assert_eq!(curves.count(), 3);
    Ok(())
}

#[test]
fn missing_elements_have_one_stated_meaning() -> Result<()> {
    let open = Open::new(&deck(MISSING)?)?;
    let chart = open.chart();
    let values = &chart.primary.x.look;
    assert_eq!(
        (values.major_tick, values.minor_tick),
        (TickMark::Cross, TickMark::Cross)
    );
    assert!(chart.look.rounded && chart.look.title.automatic);
    assert_eq!(chart.look.blanks, Blanks::Gap);
    assert_eq!(chart.look.vary_colors, None);
    // Reversed categories move the value axis to the top.
    let layout = open.draw();
    let tick = LabelKind::Tick {
        secondary: false,
        x: true,
    };
    let labels = layout.labels().iter().filter(|label| label.kind == tick);
    assert!(labels.clone().count() > 1);
    assert!(
        labels
            .into_iter()
            .all(|label| label.bounds.bottom <= layout.plot().top)
    );
    Ok(())
}

#[test]
fn every_stored_setting_survives_a_new_package_in_both_namespaces() -> Result<()> {
    for (name, xml) in [
        ("combo", COMBO),
        ("dates", DATES),
        ("ring", RING),
        ("scatter", SCATTER),
        ("missing", MISSING),
    ] {
        let open = Open::new(&deck(xml)?)?;
        let chart = open.chart();
        for class in [Conformance::Strict, Conformance::Transitional] {
            let (package, document) = Package::create(FileFormat::Pptx(class))?;
            let start = document.snapshot()?;
            let mut copy = chart.clone();
            let cells = sheet()?;
            let state = document.edit(start.version(), |tx| {
                let table = tx.insert(Object::Table(cells))?;
                copy = on(chart.clone(), table);
                let page = start.model().slides()[0];
                tx.insert_slide_structure(page, FRAME, Object::Chart(copy.clone()))?;
                Ok(())
            })?;
            let saved = Open::new(&package.encode(&state)?)?.chart();
            let saved = on(saved, copy.series[0].values.unwrap().table);
            assert_eq!(saved, copy, "{name} {class:?}");
        }
    }
    Ok(())
}

#[test]
fn an_unknown_option_is_reported_and_kept_and_does_not_hide_the_chart() -> Result<()> {
    let option = r#"<c:unknown val="3"/>"#;
    let foreign = r#"<u:mark xmlns:u="urn:later"><u:deep/></u:mark>"#;
    let changed = COMBO
        .replacen(
            r#"<c:barDir val="col"/>"#,
            &format!(r#"<c:barDir val="col"/>{option}"#),
            1,
        )
        .replacen("<c:plotArea>", &format!("<c:plotArea>{foreign}"), 1);
    let bytes = deck(&changed)?;
    let open = Open::new(&bytes)?;
    let plain = Open::new(&deck(COMBO)?)?;
    let table = plain.chart().series[0].values.unwrap().table;
    assert_eq!(on(open.chart(), table), plain.chart());
    let (_, xml) = chart_part(&bytes);
    let reported = open.reported(&xml);
    for place in [option, foreign] {
        assert!(
            reported.iter().any(|markup| markup == place),
            "{reported:?}"
        );
    }
    assert_eq!(open.draw().points().len(), plain.draw().points().len());
    let saved = open.save(|chart| {
        chart.title = "Edited".into();
        chart.series[0].stacking = Stacking::Percent;
        chart.series[1].stacking = Stacking::Percent;
    })?;
    let (_, xml) = chart_part(&saved);
    assert!(xml.contains(option) && xml.contains(foreign));
    assert_eq!(
        Open::new(&saved)?.chart().series[0].stacking,
        Stacking::Percent
    );
    Ok(())
}

#[test]
fn a_chart_with_another_meaning_stays_as_it_is_and_says_where() -> Result<()> {
    for (from, to, place) in [
        ("c:lineChart", "c:line3DChart", "<c:line3DChart>"),
        (
            "<c:catAx><c:axId val=\"111111111\"/>",
            "<c:serAx/><c:catAx><c:axId val=\"111111111\"/>",
            "<c:serAx/>",
        ),
    ] {
        let bytes = deck(&COMBO.replace(from, to))?;
        let (package, document) = Package::open(&bytes)?;
        let state = document.snapshot()?;
        let (_, xml) = chart_part(&bytes);
        let charts = state.model().order().iter();
        let mut charts = charts.map(|&id| state.model().object(id));
        assert!(!charts.any(|object| matches!(object, Ok(Object::Chart(_)))));
        let mut reasons = state
            .model()
            .diagnostics()
            .filter_map(|d| match &d.location {
                Location::Source { part, bytes, .. } if part.contains("chart") => {
                    Some(&xml[bytes.clone()])
                }
                _ => None,
            });
        assert!(reasons.next().unwrap().starts_with(place), "{place}");
        let next = document.edit(state.version(), |tx| tx.insert_slide(1).map(drop))?;
        assert_eq!(chart_part(&package.encode(&next)?).1, xml);
    }
    Ok(())
}

fn rgb(value: [u8; 3]) -> Option<ChartFill> {
    Some(ChartFill::Solid(ChartColor::rgb(value)))
}

fn outline(width_emu: u32, value: [u8; 3]) -> Option<ChartLine> {
    Some(ChartLine {
        width_emu: Some(width_emu),
        fill: rgb(value),
        dash: None,
    })
}

/// Stacked columns with every setting that ODF has words for.
fn odf_chart(table: ObjectId) -> Chart {
    let range = |first_column| CellRange {
        table,
        first_row: 1,
        first_column,
        row_count: 4,
        column_count: 1,
    };
    let number = |value| Some(Scalar::new(value).unwrap());
    let series = |column| {
        let mut series = Series::new(String::new(), ChartKind::Column, range(column));
        series.name_cell = Some(eoc_model::CellAddress {
            table,
            row: 0,
            column,
        });
        series.categories = Some(range(0));
        series.stacking = Stacking::Stacked;
        series
    };
    let mut north = series(1);
    north.name = "North".into();
    north.look.shape.fill = Some(ChartFill::Solid(
        ChartColor::rgb([10, 120, 200]).with(&[ColorChange::Alpha(80_000)]),
    ));
    north.look.shape.line = outline(9525, [1, 2, 3]);
    north.labels.value = true;
    north.look.labels.position = Some(LabelPosition::InsideEnd);
    north.look.labels.separator = Some("; ".into());
    north.look.labels.number_format = Some(ChartNumberFormat {
        code: "0.00".into(),
        linked: false,
    });
    north.look.labels.text.bold = Some(true);
    let point = PointLook {
        shape: ChartShape {
            fill: rgb([200, 30, 30]),
            line: None,
        },
        ..PointLook::default()
    };
    north.look.points.insert(2, point);
    let mut south = series(2);
    south.name = "South".into();
    south.look.shape.fill = rgb([90, 160, 60]);
    let mut chart = Chart::new("Totals".into(), vec![north, south]);
    chart.legend = Some(LegendPosition::TopRight);
    let look = &mut chart.look;
    look.gap_width[0] = Some(80);
    look.overlap[0] = Some(60);
    look.blanks = Blanks::Zero;
    look.area.fill = rgb([250, 250, 240]);
    look.plot.fill = Some(ChartFill::None);
    look.title.text.size_hundredths_pt = Some(1800);
    look.title.text.color = rgb([60, 60, 60]);
    look.legend.text.italic = Some(true);
    let values = &mut chart.primary.y;
    values.title = "Units".into();
    values.look.title.text.angle = Some(-5_400_000);
    values.look.scale.minimum = number(0.);
    values.look.scale.maximum = number(10.);
    values.look.scale.major = number(2.5);
    values.look.scale.minor = number(0.5);
    values.look.major_tick = TickMark::Cross;
    values.look.minor_tick = TickMark::Inside;
    values.look.major_grid = outline(6350, [210, 210, 210]);
    values.look.minor_grid = Some(ChartLine::default());
    values.look.number_format = Some(ChartNumberFormat {
        code: "#,##0.0".into(),
        linked: false,
    });
    chart.primary.x.look.labels = TickLabels::Low;
    chart.primary.x.look.crossing = Crossing::Minimum;
    chart.primary.x.look.text.size_hundredths_pt = Some(900);
    chart
}

fn odp(version: OdfVersion, change: impl FnOnce(&mut Chart)) -> Result<(Vec<u8>, Chart)> {
    let (package, document) = Package::create(FileFormat::Odp(version))?;
    let start = document.snapshot()?;
    let cells = sheet()?;
    let mut stored = None;
    let state = document.edit(start.version(), |tx| {
        let table = tx.insert(Object::Table(cells))?;
        let mut chart = odf_chart(table);
        change(&mut chart);
        stored = Some(chart.clone());
        tx.insert_slide_structure(start.model().slides()[0], FRAME, Object::Chart(chart))?;
        Ok(())
    })?;
    Ok((package.encode(&state)?, stored.unwrap()))
}

fn odf_part(bytes: &[u8]) -> (String, String) {
    part(bytes, |name| {
        name.starts_with("Object") && name.ends_with("content.xml")
    })
}

#[test]
fn an_open_document_chart_stores_draws_and_changes_its_formatting() -> Result<()> {
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let (bytes, stored) = odp(version, |_| ())?;
        let open = Open::new(&bytes)?;
        let table = open.chart().series[0].values.unwrap().table;
        assert_eq!(open.chart(), on(stored, table), "{version:?}");
        let layout = open.draw();
        assert_eq!(
            ticks(&layout, false, false),
            ["0.0", "2.5", "5.0", "7.5", "10.0"]
        );
        assert_eq!(data_labels(&layout), ["4.50", "2.50", "3.50", "4.25"]);
        assert_eq!(layout.points()[0].rgba, [10, 120, 200, 204]);
        assert_eq!(layout.points()[2].rgba, [200, 30, 30, 255]);

        // A property of another program stays when its neighbours change.
        let (path, xml) = odf_part(&bytes);
        let own = r##"draw:fill-color="#0a78c8""##;
        assert!(xml.matches(own).count() == 1);
        let marked = xml.replace(own, &format!(r#"{own} u:keep="7""#)).replace(
            "<office:document-content ",
            r#"<office:document-content xmlns:u="urn:other" "#,
        );
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in parts(&bytes) {
            let stored =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            out.start_file(&name, stored).unwrap();
            let data = if name == path {
                marked.as_bytes()
            } else {
                &data
            };
            out.write_all(data).unwrap();
        }
        let open = Open::new(&out.finish().unwrap().into_inner())?;
        let table = open.chart().series[0].values.unwrap().table;
        let change = |chart: &mut Chart| {
            chart.primary.y.look.scale.maximum = Some(Scalar::new(12.5).unwrap());
            chart.primary.y.look.minor_grid = None;
            chart.primary.x.look.major_grid = outline(12_700, [9, 9, 9]);
            chart.series[0].look.labels.text.bold = Some(false);
            chart.series[0].look.shape.line = None;
            chart.series[1].labels.value = true;
            let shape = ChartShape {
                fill: rgb([1, 1, 200]),
                line: None,
            };
            let point = PointLook {
                shape,
                ..PointLook::default()
            };
            chart.series[0].look.points.insert(0, point.clone());
            chart.series[1].look.points.insert(3, point);
            chart.look.plot.fill = rgb([240, 240, 255]);
        };
        let saved = open.save(change)?;
        let mut expected = open.chart();
        change(&mut expected);
        assert_eq!(
            on(Open::new(&saved)?.chart(), table),
            expected,
            "{version:?}"
        );
        let (_, xml) = odf_part(&saved);
        assert_eq!(
            xml.matches(r#"u:keep="7""#).count(),
            2,
            "the old style and its successor"
        );

        // A styled grid and a styled legend go with their styles.
        let removed = open.save(|chart| {
            chart.primary.y.look.major_grid = None;
            chart.legend = None;
        })?;
        let chart = Open::new(&removed)?.chart();
        assert_eq!(
            (chart.primary.y.look.major_grid, chart.legend),
            (None, None)
        );
    }
    Ok(())
}

/// The object, the series and the setting that a refusal names.
fn named(error: Option<Error>) -> (ObjectId, Option<u32>, ChartDetail) {
    match error {
        Some(Error::Model(ModelError::FormatLoss {
            loss: eoc::model::FormatLoss::Chart(detail),
            place:
                eoc::model::LossPlace {
                    object: Some(object),
                    drawing: None,
                    series,
                },
        })) => (object, series, detail),
        other => panic!("{other:?} names no setting"),
    }
}

fn error_bars(amount: ErrorAmount, capped: bool) -> Vec<ErrorBars> {
    vec![ErrorBars {
        across: false,
        sides: ErrorSides::Both,
        amount,
        capped,
        line: None,
    }]
}

#[test]
fn a_change_that_an_open_document_cannot_hold_is_refused_at_once_by_its_name() -> Result<()> {
    type Change = fn(&mut Chart);
    let changes: [(Change, Option<u32>, ChartDetail); 13] = [
        (
            |chart| {
                chart.look.rounded = true;
                chart.look.area.line = outline(9525, [0; 3]);
            },
            None,
            ChartDetail::RoundedCorners,
        ),
        (
            |chart| chart.look.legend.overlay = true,
            None,
            ChartDetail::LegendOverlay,
        ),
        (
            |chart| chart.look.legend.hidden = vec![0],
            None,
            ChartDetail::LegendEntries,
        ),
        (
            |chart| chart.look.title.overlay = true,
            None,
            ChartDetail::TitleOverlay,
        ),
        (
            |chart| chart.look.table = Some(DataTable::default()),
            None,
            ChartDetail::DataTable,
        ),
        (
            |chart| chart.primary.y.look.scale.log_base = Some(Scalar::new(2.).unwrap()),
            None,
            ChartDetail::LogBase,
        ),
        (
            |chart| chart.primary.y.look.scale.unit = Some(Scalar::new(1000.).unwrap()),
            None,
            ChartDetail::DisplayUnit,
        ),
        (
            |chart| chart.primary.y.look.scale.minor = Some(Scalar::new(0.7).unwrap()),
            None,
            ChartDetail::MinorStep,
        ),
        (
            |chart| chart.series[0].look.invert_negative = true,
            Some(0),
            ChartDetail::InvertNegative,
        ),
        (
            |chart| {
                chart.series[1].look.shape.line = Some(ChartLine {
                    dash: Some(LineDash::LongDash),
                    ..ChartLine::default()
                });
            },
            Some(1),
            ChartDetail::Dash,
        ),
        (
            |chart| {
                let two = ErrorAmount::Deviations(Scalar::new(2.).unwrap());
                chart.series[1].look.errors = error_bars(two, true);
            },
            Some(1),
            ChartDetail::ErrorBars,
        ),
        (
            |chart| chart.series[1].look.errors = error_bars(ErrorAmount::Standard, false),
            Some(1),
            ChartDetail::OpenErrorBars,
        ),
        (
            |chart| chart.series[1].values = None,
            Some(1),
            ChartDetail::LostValues,
        ),
    ];
    let (bytes, _) = odp(OdfVersion::V1_4, |_| ())?;
    for (change, series, detail) in changes {
        // A new chart, and one that the file holds already.
        let (_, place, found) = named(odp(OdfVersion::V1_4, change).err());
        assert_eq!((place, found), (series, detail));
        let open = Open::new(&bytes)?;
        assert_eq!(
            named(open.save(change).err()),
            (open.id, series, detail),
            "{detail:?}"
        );
        let now = open.document.snapshot()?;
        assert_eq!(now.version(), open.state.version(), "{detail:?}");
        // What the file holds still goes through.
        let saved = open.save(|chart| chart.title = "Other".into())?;
        assert_eq!(Open::new(&saved)?.chart().title, "Other");
    }
    // Mixed stacks are no valid chart at all.
    let mixed = odp(OdfVersion::V1_4, |chart| {
        chart.series[1].stacking = Stacking::None;
    });
    assert_eq!(mixed.err(), Some(Error::Model(ModelError::InvalidChart)));
    Ok(())
}

#[test]
fn a_second_series_of_a_pie_and_the_angles_of_a_view_are_refused_in_an_open_document() -> Result<()>
{
    let simple = |chart: &mut Chart, kind, count: usize| {
        let mut series = Series::new("A".into(), kind, chart.series[0].values);
        series.categories = chart.series[0].categories;
        *chart = Chart::new("B".into(), vec![series; count]);
    };
    let (bytes, _) = odp(OdfVersion::V1_4, |chart| simple(chart, ChartKind::Pie, 1))?;
    let open = Open::new(&bytes)?;
    let second = open.save(|chart| chart.series.push(chart.series[0].clone()));
    let pie = (open.id, Some(1), ChartDetail::HiddenSeries);
    assert_eq!(named(second.err()), pie);
    let usual = View3d {
        elevation: 15,
        rotation: 20,
        right_angled: true,
        ..View3d::default()
    };
    let (bytes, _) = odp(OdfVersion::V1_4, |chart| {
        simple(chart, ChartKind::Column, 2);
        chart.look.view = Some(usual);
        for series in &mut chart.series {
            series.look.solid = Some(BarShape::Box);
        }
    })?;
    let open = Open::new(&bytes)?;
    assert_eq!(open.chart().look.view, Some(usual));
    let turned = open.save(|chart| {
        chart.look.view = Some(View3d {
            rotation: 60,
            ..usual
        });
    });
    let view = (open.id, None, ChartDetail::View);
    assert_eq!(named(turned.err()), view);
    let highest = open.save(|chart| chart.series[1].look.solid = Some(BarShape::ConeToMax));
    let body = (open.id, Some(1), ChartDetail::BodyToMaximum);
    assert_eq!(named(highest.err()), body);
    // The oldest version knows less than the later ones.
    for version in [OdfVersion::V1_2, OdfVersion::V1_3] {
        let result = odp(version, |chart| {
            simple(chart, ChartKind::Column, 2);
            chart.series[1].labels.series = true;
        });
        if version == OdfVersion::V1_2 {
            let (_, series, detail) = named(result.err());
            assert_eq!((series, detail), (Some(1), ChartDetail::SeriesInLabels));
        } else {
            result?;
        }
    }
    Ok(())
}

#[test]
fn a_conversion_that_stops_at_a_chart_names_its_setting() -> Result<()> {
    let (package, document) = Package::create(PPTX)?;
    let start = document.snapshot()?;
    let cells = sheet()?;
    let mut id = None;
    let state = document.edit(start.version(), |tx| {
        let table = tx.insert(Object::Table(cells))?;
        let mut chart = odf_chart(table);
        chart.look.legend.overlay = true;
        let page = start.model().slides()[0];
        id = Some(tx.insert_slide_structure(page, FRAME, Object::Chart(chart))?);
        Ok(())
    })?;
    let target = FileFormat::Odp(OdfVersion::V1_4);
    let result = package
        .plan_conversion(&state, target)
        .and_then(|plan| plan.encode_confirmed().map(|_| ()));
    let wanted = (id.unwrap(), None, ChartDetail::LegendOverlay);
    assert_eq!(named(result.err()), wanted);
    Ok(())
}

/// `tests/fixtures/charts/expected.json` holds what Office should report for them.
#[test]
#[ignore = "writes decks for a check with Microsoft Office"]
fn write_the_decks() -> Result<()> {
    let folder = std::path::PathBuf::from(std::env::var_os("EOC_CHART_CASES").unwrap());
    for (name, xml) in [
        ("combo", COMBO),
        ("dates", DATES),
        ("ring", RING),
        ("scatter", SCATTER),
        ("missing", MISSING),
    ] {
        let bytes = deck(xml)?;
        std::fs::write(folder.join(format!("{name}.pptx")), &bytes).unwrap();
        if name == "combo" {
            let edited = Open::new(&bytes)?.save(|chart| {
                chart.title = "Edited in EOC".into();
                chart.primary.y.look.scale.maximum = Some(Scalar::new(12.).unwrap());
            })?;
            std::fs::write(folder.join("combo-edited.pptx"), edited).unwrap();
        }
    }
    Ok(())
}

#[test]
fn the_cases_for_office_are_the_ones_that_were_frozen() {
    use sha2::{Digest, Sha256};
    let expected = include_str!("../../../tests/fixtures/charts/expected.json");
    for xml in [COMBO, DATES, RING, SCATTER, MISSING] {
        let digest: String = Sha256::digest(xml.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(expected.contains(&digest));
    }
}

/// The data sheet that PowerPoint 16.0.20625 adds to a chart is a table whose first heading is one space.
#[test]
fn a_deck_with_the_chart_that_powerpoint_inserts_opens_and_saves() -> Result<()> {
    let bytes = include_bytes!("missing/deck.pptx");
    let (package, document) = Package::open(bytes)?;
    let start = document.snapshot()?;
    let sorted = |bytes: &[u8]| {
        let mut parts = parts(bytes);
        parts.sort();
        parts
    };
    assert!(sorted(&package.encode(&start)?) == sorted(bytes));
    let data = |snapshot: &Snapshot| {
        let model = snapshot.model();
        let chart = model.order().iter().find_map(|&id| match model.object(id) {
            Ok(Object::Chart(chart)) => Some(chart),
            _ => None,
        });
        let id = chart.unwrap().series[0].values.unwrap().table;
        let Ok(Object::Table(table)) = model.object(id) else {
            panic!("the data of a chart is a table");
        };
        (id, table.clone())
    };
    let (id, mut table) = data(&start);
    assert_eq!(table.structured_tables()[0].columns[0].name, " ");
    table.set_value(1, 1, CellValue::Number(9.0))?;
    let edited = document.edit(start.version(), |tx| tx.replace(id, Object::Table(table)))?;
    let (_, reopened) = Package::open(&package.encode(&edited)?)?;
    let (_, saved) = data(&reopened.snapshot()?);
    assert_eq!(saved.cell(1, 1).unwrap().text, "9");
    assert_eq!(saved.structured_tables()[0].columns.len(), 4);
    Ok(())
}
