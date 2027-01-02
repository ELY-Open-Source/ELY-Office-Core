//! Charts that Excel wrote, compared with what Excel says about them.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::io::{Cursor, Read};
use std::path::PathBuf;

use eoc::model::{
    BarShape, CalculatedValue, CellAddress, CellRange, CellValue, Chart, ChartKind, DocumentId,
    DrawingAnchor, LegendPosition, Object, PivotAxis, PivotSeries, SheetGraphic, Snapshot,
    Stacking,
};
use eoc::render::chart::{self, ChartButton, ChartForm, ChartLayout, LabelKind};
use eoc::table::{edit, pivot, workbook};
use eoc::text::{ChartWord, Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use zip::ZipArchive;

/// The file, the fact and the two answers.
type Facts = BTreeMap<String, String>;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/charts/excel")
}

/// The kind, its stacking, its body and whether its series stand behind each other.
type Kind = (ChartKind, Stacking, Option<BarShape>, bool);

/// Excel's numbers for the kinds that have a form here.
fn kind(number: &str) -> Option<Kind> {
    solid(number).or_else(|| {
        let (kind, stacking) = flat(number)?;
        Some((kind, stacking, None, false))
    })
}

/// XlChartType lists the forms of each body in the same order.
fn solid(number: &str) -> Option<Kind> {
    const FORMS: [(ChartKind, Stacking, bool); 7] = [
        (ChartKind::Column, Stacking::None, false),
        (ChartKind::Column, Stacking::Stacked, false),
        (ChartKind::Column, Stacking::Percent, false),
        (ChartKind::Bar, Stacking::None, false),
        (ChartKind::Bar, Stacking::Stacked, false),
        (ChartKind::Bar, Stacking::Percent, false),
        (ChartKind::Column, Stacking::None, true),
    ];
    let number: i32 = number.parse().ok()?;
    let (shape, form) = match number {
        54..=56 => (BarShape::Box, number - 54),
        60..=62 => (BarShape::Box, number - 57),
        -4100 => (BarShape::Box, 6),
        92..=98 => (BarShape::Cylinder, number - 92),
        99..=105 => (BarShape::Cone, number - 99),
        106..=112 => (BarShape::Pyramid, number - 106),
        _ => return None,
    };
    let (kind, stacking, rows) = FORMS[form as usize];
    Some((kind, stacking, Some(shape), rows))
}

fn flat(number: &str) -> Option<(ChartKind, Stacking)> {
    Some(match number {
        "51" => (ChartKind::Column, Stacking::None),
        "52" => (ChartKind::Column, Stacking::Stacked),
        "53" => (ChartKind::Column, Stacking::Percent),
        "57" => (ChartKind::Bar, Stacking::None),
        "58" => (ChartKind::Bar, Stacking::Stacked),
        "59" => (ChartKind::Bar, Stacking::Percent),
        "4" | "65" => (ChartKind::Line, Stacking::None),
        "63" | "66" => (ChartKind::Line, Stacking::Stacked),
        "64" | "67" => (ChartKind::Line, Stacking::Percent),
        "1" => (ChartKind::Area, Stacking::None),
        "76" => (ChartKind::Area, Stacking::Stacked),
        "77" => (ChartKind::Area, Stacking::Percent),
        "-4169" | "72" | "73" | "74" | "75" => (ChartKind::Scatter, Stacking::None),
        "5" | "69" => (ChartKind::Pie, Stacking::None),
        "-4120" | "80" => (ChartKind::Doughnut, Stacking::None),
        _ => return None,
    })
}

fn number(text: &str) -> String {
    text.parse::<f64>()
        .map_or_else(|_| text.to_owned(), |v| format!("{v:.9e}"))
}

fn setting<'a>(fields: &[&'a str], name: &str) -> &'a str {
    fields
        .iter()
        .find_map(|field| field.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_default()
}

fn excel(rows: &[Vec<&str>]) -> Facts {
    let mut facts = Facts::new();
    facts.insert("title".into(), String::new());
    let bar = |number: &str| {
        kind(number).is_some_and(|(kind, ..)| matches!(kind, ChartKind::Column | ChartKind::Bar))
    };
    let bars = rows
        .iter()
        .any(|row| row[0] == "series" && bar(setting(row, "type")));
    let typed = |test: &dyn Fn(&str) -> bool| -> BTreeSet<&str> {
        let series = rows.iter().filter(|row| row[0] == "series");
        series
            .filter(|row| test(setting(row, "type")))
            .map(|row| row[3])
            .collect()
    };
    let bar_series = typed(&bar);
    // Excel lists the group of the areas before that of the bars.
    let areas = typed(&|number| matches!(number, "1" | "76" | "77"));
    let bar_group = if areas.is_empty() { "1" } else { "2" };
    let mut count = 0;
    for row in rows {
        let at = row.get(3).copied().unwrap_or_default();
        match row[0] {
            "title" => {
                facts.insert("title".into(), at.to_owned());
            }
            "series" => {
                count += 1;
                let number = setting(row, "type");
                let kind = kind(number).map_or(format!("type {number}"), |k| format!("{k:?}"));
                facts.insert(format!("series {at} kind"), kind);
                facts.insert(format!("series {at} axes"), setting(row, "axes").into());
                facts.insert(format!("series {at} values"), setting(row, "values").into());
                let categories = setting(row, "categories").into();
                facts.insert(format!("series {at} categories"), categories);
                let name = row.last().copied().unwrap_or_default();
                facts.insert(format!("series {at} name"), name.into());
            }
            "seriesmore" => {
                let points: Vec<_> = setting(row, "values").split(',').map(number).collect();
                facts.insert(format!("series {at} numbers"), points.join(","));
                let labels = setting(row, "labels").to_owned();
                facts.insert(format!("series {at} labels"), labels);
                if bar_series.contains(at)
                    && let Ok(bgr) = setting(row, "fill").parse::<u32>()
                {
                    let [red, green, blue, _] = bgr.to_le_bytes();
                    let color = format!("{red:02X}{green:02X}{blue:02X}");
                    facts.insert(format!("series {at} color"), color);
                }
            }
            "chartmore" => {
                facts.insert("legend".into(), setting(row, "legend").into());
            }
            "chartgroup" if bars && at == bar_group => {
                facts.insert("gap".into(), setting(row, "gap").into());
                facts.insert("overlap".into(), setting(row, "overlap").into());
            }
            "axis" => {
                facts.insert(format!("axis {at} grid"), setting(row, "grid").into());
                facts.insert(format!("axis {at} format"), setting(row, "format").into());
                let reversed = setting(row, "reversed").into();
                facts.insert(format!("axis {at} reversed"), reversed);
                let scale = setting(row, "scale");
                if let Some((range, major)) = scale.split_once(':')
                    && let Some((low, high)) = range.split_once("..")
                    && !low.is_empty()
                {
                    let ends = format!("{}..{}", number(low), number(high));
                    facts.insert(format!("axis {at} range"), ends);
                    let [low, high, major] =
                        [low, high, major].map(|v| v.parse::<f64>().unwrap_or(f64::NAN));
                    // The number of labels shows the step that was drawn.
                    let steps = if setting(row, "log") == "-4133" {
                        (high / low).log(major)
                    } else {
                        (high - low) / major
                    };
                    let steps = (steps + 1e-9).floor() + 1.;
                    facts.insert(format!("axis {at} ticks"), steps.to_string());
                }
            }
            _ => {}
        }
    }
    facts.insert("series".into(), count.to_string());
    facts
}

fn flag(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn place(state: &Snapshot, range: CellRange) -> String {
    let column = |mut index: u32| {
        let mut name = Vec::new();
        loop {
            name.insert(0, char::from(b'A' + (index % 26) as u8));
            if index < 26 {
                return String::from_iter(name);
            }
            index = index / 26 - 1;
        }
    };
    let sheet = state.model().sheet(range.table).map(|s| s.name.as_str());
    let first = format!("{}{}", column(range.first_column), range.first_row + 1);
    let last = format!(
        "{}{}",
        column(range.first_column + range.column_count - 1),
        range.first_row + range.row_count
    );
    let sheet = sheet.unwrap_or("?");
    if first == last {
        format!("{sheet}!{first}")
    } else {
        format!("{sheet}!{first}:{last}")
    }
}

fn own(state: &Snapshot, source: &Chart, layout: &ChartLayout) -> Facts {
    let mut facts = Facts::new();
    let title = layout.labels().iter().find(|l| l.kind == LabelKind::Title);
    facts.insert("title".into(), title.map_or("", |l| &l.text).to_owned());
    facts.insert("series".into(), source.series.len().to_string());
    let legend = match source.legend {
        None => "",
        Some(LegendPosition::Bottom) => "-4107",
        Some(LegendPosition::Top) => "-4160",
        Some(LegendPosition::Left) => "-4131",
        Some(LegendPosition::Right) => "-4152",
        Some(LegendPosition::TopRight) => "2",
    };
    facts.insert("legend".into(), legend.into());
    let bar = |kind| matches!(kind, ChartKind::Column | ChartKind::Bar);
    if let Some(first) = source.series.iter().find(|s| bar(s.kind)) {
        let slot = usize::from(first.secondary);
        // ECMA-376 Part 1, 21.2.2.75 and 21.2.2.131 give the values of absent settings.
        let gap = source.look.gap_width[slot].unwrap_or(150);
        let usual = if first.stacking == Stacking::None {
            0
        } else {
            100
        };
        let overlap = source.look.overlap[slot].unwrap_or(usual);
        facts.insert("gap".into(), gap.to_string());
        facts.insert("overlap".into(), overlap.to_string());
    }
    for (index, (series, data)) in source.series.iter().zip(&layout.data().series).enumerate() {
        let at = index + 1;
        let rows = source.look.view.is_some_and(|view| view.rows);
        let kind = (series.kind, series.stacking, series.look.solid, rows);
        let kind = format!("{kind:?}");
        facts.insert(format!("series {at} kind"), kind);
        let axes = if series.secondary { "2" } else { "1" };
        facts.insert(format!("series {at} axes"), axes.into());
        facts.insert(
            format!("series {at} values"),
            place(state, series.values.unwrap()),
        );
        let categories = series.categories.map(|range| place(state, range));
        let categories = categories.unwrap_or_default();
        facts.insert(format!("series {at} categories"), categories);
        facts.insert(format!("series {at} name"), data.name.clone());
        let points: Vec<_> = data
            .values
            .iter()
            .map(|v| v.map_or_else(String::new, |v| number(&v.to_string())))
            .collect();
        facts.insert(format!("series {at} numbers"), points.join(","));
        let shown = series.labels;
        let any = shown.value || shown.category || shown.series || shown.percent;
        facts.insert(format!("series {at} labels"), flag(any).into());
        if let Some(point) = layout.points().iter().find(|p| p.series == index) {
            let [r, g, b, _] = point.rgba;
            facts.insert(
                format!("series {at} color"),
                format!("{r:02X}{g:02X}{b:02X}"),
            );
        }
    }
    for (secondary, pair) in [(false, &source.primary), (true, &source.secondary)] {
        let Some(axes) = layout.axes(secondary) else {
            continue;
        };
        let group = if secondary { 2 } else { 1 };
        for (axis, x) in [(&pair.x, true), (&pair.y, false)] {
            // Excel counts the category axis first. Ours is the vertical one below lying bars.
            let first = x != axes.horizontal;
            let at = format!("axis {},{group}", if first { 1 } else { 2 });
            let look = &axis.look;
            let grid = [&look.major_grid, &look.minor_grid].map(|g| flag(g.is_some()));
            facts.insert(format!("{at} grid"), grid.join(","));
            facts.insert(format!("{at} reversed"), flag(axis.reversed).into());
            let format = look.number_format.as_ref();
            let format = format.map_or("General", |f| f.code.as_str());
            facts.insert(format!("{at} format"), format.into());
            let (low, high) = if x {
                (axes.x_min, axes.x_max)
            } else {
                (axes.y_min, axes.y_max)
            };
            let ends = [low, high].map(|v| number(&v.to_string()));
            facts.insert(format!("{at} range"), ends.join(".."));
            let tick = LabelKind::Tick { secondary, x };
            let ticks = layout.labels().iter().filter(|l| l.kind == tick).count();
            facts.insert(format!("{at} ticks"), ticks.to_string());
        }
    }
    facts
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    fonts.set_chart_word(ChartWord::Title, "Chart Title");
    fonts
}

/// The size that Excel gives for the chart, in pixels.
fn frame(rows: &[Vec<&str>]) -> [u32; 2] {
    let row = rows.iter().find(|row| row[0] == "frame").unwrap();
    let points: Vec<f64> = row[3].split(',').map(|v| v.parse().unwrap()).collect();
    [points[2], points[3]].map(|v| (v * 96. / 72.).round() as u32)
}

/// What this engine says, or why it says nothing.
fn read(bytes: &[u8], [width, height]: [u32; 2]) -> Result<(Facts, bool), String> {
    let mut session = Session::default();
    let file = session
        .open_bytes(bytes)
        .map_err(|error| format!("does not open: {error:?}"))?;
    let document = session.document(file).unwrap();
    let state = document.snapshot().unwrap();
    let sheets = state.model().order().iter();
    let drawings: Vec<_> = sheets
        .flat_map(|&id| workbook::table(state.model(), id).unwrap().drawings())
        .collect();
    let [drawing] = drawings[..] else {
        return Err(format!("{} drawings", drawings.len()));
    };
    let SheetGraphic::Chart(source) = &drawing.graphic else {
        return Err("not drawn".into());
    };
    let style = TextStyle {
        families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
        ..TextStyle::default()
    };
    let shown = (source, drawing.theme.as_deref());
    let form = ChartForm::Print;
    let layout = chart::layout_drawing(form, &state, shown, &mut fonts(), &style, [width, height])
        .map_err(|error| format!("no layout: {error:?}"))?;
    Ok((own(&state, source, &layout), drawing.partial))
}

/// The chart of a file with one drawing on a worksheet, its data and its labels.
fn plotted(state: &Snapshot) -> (Chart, ChartLayout) {
    plotted_as(ChartForm::Print, state)
}

fn plotted_as(form: ChartForm, state: &Snapshot) -> (Chart, ChartLayout) {
    let tables = state.model().order().iter();
    let mut charts = tables
        .flat_map(|&id| workbook::table(state.model(), id).unwrap().drawings())
        .filter_map(|drawing| match &drawing.graphic {
            SheetGraphic::Chart(chart) => Some(chart),
            _ => None,
        });
    let chart = charts.next().expect("the chart is drawn").clone();
    assert!(charts.next().is_none());
    let style = TextStyle {
        families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
        ..TextStyle::default()
    };
    let size = [533, 333];
    let layout =
        chart::layout_drawing(form, state, (&chart, None), &mut fonts(), &style, size).unwrap();
    (chart, layout)
}

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    archive
        .by_name(path)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

const PIVOTS: [(&str, ChartKind); 4] = [
    ("pivotchart-column.xlsx", ChartKind::Column),
    ("pivotchart-bar-stacked.xlsx", ChartKind::Bar),
    ("pivotchart-line.xlsx", ChartKind::Line),
    ("pivotchart-pie.xlsx", ChartKind::Pie),
];

#[test]
fn pivot_charts_show_the_points_of_excel_without_totals() {
    for (file, kind) in PIVOTS {
        let bytes = std::fs::read(folder().join(file)).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let (chart, layout) = plotted(&state);
        assert_eq!(chart.series[0].kind, kind);
        let [row] = &layout.data().series[..] else {
            panic!("{file}");
        };
        // Excel 16.0.20625 names these in answers.tsv. The range has 16 rows.
        let values: Vec<_> = row.values.iter().map(|v| v.unwrap()).collect();
        assert_eq!(
            values,
            [
                310., 91., 240., 15.25, 66., 325.5, 80., 37.25, 9.75, 54.5, 128.
            ]
        );
        assert_eq!(
            (chart.series[0].values.unwrap().row_count, row.name.as_str()),
            (16, "Total")
        );
        let texts = |wanted: &dyn Fn(LabelKind) -> bool| -> Vec<&str> {
            let labels = layout.labels().iter().filter(|l| wanted(l.kind));
            labels.map(|l| l.text.as_str()).collect()
        };
        assert_eq!(texts(&|kind| kind == LabelKind::Title), ["Total"]);
        assert_eq!(
            texts(&|kind| kind == LabelKind::Field),
            ["Sum 金额", "Region", "产品"]
        );
        assert!(layout.complete());
        let fields = layout.labels().iter();
        for field in fields.filter(|label| label.kind == LabelKind::Field) {
            let (plot, own) = (layout.plot(), field.bounds);
            let beside = own.right <= plot.left || own.bottom <= plot.top || own.top >= plot.bottom;
            assert!(
                beside && own.left > 0. && own.bottom < 333.,
                "{file} {}",
                field.text
            );
        }
        if kind == ChartKind::Pie {
            let legend = texts(&|kind| matches!(kind, LabelKind::Legend(_)));
            assert_eq!(
                (legend.len(), legend[2], legend[10]),
                (11, "East 钢笔", "West 钢笔")
            );
            continue;
        }
        let ticks = texts(&|kind| matches!(kind, LabelKind::Tick { .. }));
        for region in ["East", "North", "South", "West"] {
            assert_eq!(
                ticks.iter().filter(|text| **text == region).count(),
                1,
                "{file}"
            );
        }
        assert_eq!(ticks.iter().filter(|text| **text == "钢笔").count(), 4);
        assert!(!ticks.contains(&"Grand Total"));
    }
}

#[test]
fn the_screen_adds_signs_to_the_buttons_of_the_print_at_the_same_places() {
    for (file, kind) in PIVOTS {
        let bytes = std::fs::read(folder().join(file)).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let (_, print) = plotted_as(ChartForm::Print, &state);
        let (_, screen) = plotted_as(ChartForm::Screen, &state);
        let texts = |layout: &ChartLayout| -> Vec<_> {
            let labels = layout.labels().iter();
            labels.map(|l| (l.text.clone(), l.bounds)).collect()
        };
        assert_eq!(texts(&print), texts(&screen), "{file}");
        assert_eq!(print.plot(), screen.plot());
        for label in screen.labels() {
            let b = label.bounds;
            let (x, y) = (b.left.midpoint(b.right), b.top.midpoint(b.bottom));
            let found = screen.button_at(x, y);
            let field = |button| matches!(button, Some(ChartButton::Field { .. }));
            let names = ["Region", "产品"];
            let position = names.iter().position(|name| *name == label.text);
            if let Some(position) = position.filter(|_| label.kind == LabelKind::Field) {
                let axis = PivotAxis::Rows;
                assert_eq!(found, Some(ChartButton::Field { axis, position }));
            } else {
                assert!(!field(found), "{}", label.text);
            }
        }
        // 6 pt from the bottom and 9 pt from the right edge, or 6 pt from the left one, at 96 dpi.
        let y = 333. - (6. + 6.9) * 96. / 72.;
        let at = |points: f64| match kind {
            ChartKind::Bar => (38.5 - points) * 96. / 72.,
            _ => 533. - points * 96. / 72.,
        };
        assert_eq!(screen.button_at(at(27.), y), Some(ChartButton::Open));
        assert_eq!(screen.button_at(at(15.), y), Some(ChartButton::Close));
        assert_eq!(screen.button_at(at(36.), y), None);
        assert_eq!(print.button_at(at(15.), y), None);
    }
}

#[test]
fn a_pivot_chart_names_its_series_from_two_heading_cells() {
    let bytes = std::fs::read(folder().join("../pivot-columns.xlsx")).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let (chart, layout) = plotted(&state);
    let rows: Vec<_> = layout.data().series.iter().collect();
    let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["墨水", "纸张", "钢笔"]);
    assert_eq!(rows[0].values, [Some(310.), Some(15.25), Some(80.), None]);
    let headings = chart.series[0].name_range().unwrap();
    assert_eq!((headings.first_row, headings.row_count), (3, 2));
}

#[test]
fn an_unchanged_or_moved_pivot_chart_stays_in_its_own_part() {
    for (file, _) in PIVOTS {
        let bytes = std::fs::read(folder().join(file)).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let state = document.snapshot().unwrap();
        let sheets = state.model().order().iter().copied();
        let drawn = |id: &_| {
            !workbook::table(state.model(), *id)
                .unwrap()
                .drawings()
                .is_empty()
        };
        let sheet = sheets.clone().find(drawn).unwrap();
        let other = sheets.clone().find(|id| !drawn(id)).unwrap();
        let at = CellAddress {
            table: other,
            row: 40,
            column: 9,
        };
        // A change elsewhere, and a chart that moves down by two rows.
        let typed = document
            .edit(state.version(), |tx| {
                edit::set_value(tx, at, CellValue::Number(1.))
            })
            .unwrap();
        let mut table = workbook::table(typed.model(), sheet).unwrap().clone();
        let mut drawings = table.drawings().to_vec();
        let DrawingAnchor::Cells(ends) = &mut drawings[0].anchor else {
            panic!("{file}");
        };
        ends.iter_mut().for_each(|end| end.row += 2);
        let anchor = drawings[0].anchor;
        table.set_drawings(drawings).unwrap();
        let moved = document
            .edit(typed.version(), |tx| {
                tx.replace(sheet, Object::Table(table))
            })
            .unwrap();
        for state in [&typed, &moved] {
            let saved = session.encode(state, SaveTarget::NewFile).unwrap();
            let path = "xl/charts/chart1.xml";
            assert_eq!(part(&saved, path), part(&bytes, path), "{file}");
        }
        let saved = session.encode(&moved, SaveTarget::NewFile).unwrap();
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let again = other.document(id).unwrap().snapshot().unwrap();
        let read = again.model().order().iter();
        let mut read = read.flat_map(|&id| workbook::table(again.model(), id).unwrap().drawings());
        assert_eq!(read.next().unwrap().anchor, anchor);
    }
}

#[test]
fn an_edited_pivot_chart_keeps_its_link_and_its_points() {
    let path = "xl/charts/chart1.xml";
    for (file, _) in PIVOTS {
        let bytes = std::fs::read(folder().join(file)).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let state = document.snapshot().unwrap();
        let sheets = state.model().order().iter().copied();
        let drawn = |id: &_| {
            !workbook::table(state.model(), *id)
                .unwrap()
                .drawings()
                .is_empty()
        };
        let sheet = sheets.clone().find(drawn).unwrap();
        let mut table = workbook::table(state.model(), sheet).unwrap().clone();
        let mut drawings = table.drawings().to_vec();
        let SheetGraphic::Chart(chart) = &mut drawings[0].graphic else {
            panic!("{file}");
        };
        chart.legend = Some(LegendPosition::Top);
        let wanted = chart.clone();
        table.set_drawings(drawings).unwrap();
        let edited = document
            .edit(state.version(), |tx| {
                tx.replace(sheet, Object::Table(table))
            })
            .unwrap();
        let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
        let (old, new) = (part(&bytes, path), part(&saved, path));
        let inside = |xml: &str, tag: &str| {
            let first = xml.find(&format!("<c:{tag}>")).unwrap();
            let end = format!("</c:{tag}>");
            xml[first..xml.find(&end).unwrap() + end.len()].to_owned()
        };
        for tag in ["pivotSource", "cat", "val", "pivotFmts"] {
            assert_eq!(inside(&old, tag), inside(&new, tag), "{file} {tag}");
        }
        assert!(new.contains("pivotOptions") && new.contains(r#"<c:legendPos val="t"/>"#));
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let again = other.document(id).unwrap().snapshot().unwrap();
        let (read, _) = plotted(&again);
        assert_eq!(read.legend, wanted.legend);
        // The other document numbers its sheets anew.
        let points = |chart: &Chart| {
            let pivot = chart.series[0].pivot.as_deref().unwrap().clone();
            (pivot.values, pivot.categories, pivot.outer)
        };
        assert_eq!(points(&read), points(&wanted));
    }
}

type Cells = Option<[u32; 4]>;

/// What a pivot chart shows, with the place of its cells.
#[derive(Debug, PartialEq)]
struct Shown {
    name: String,
    cells: [Cells; 3],
    points: PivotSeries,
}

fn pivot_charts(state: &Snapshot) -> BTreeMap<String, Vec<Shown>> {
    let area = |range: CellRange| {
        [
            range.first_row,
            range.first_column,
            range.row_count,
            range.column_count,
        ]
    };
    let mut found = BTreeMap::new();
    for &id in state.model().order() {
        for drawing in workbook::table(state.model(), id).unwrap().drawings() {
            let SheetGraphic::Chart(chart) = &drawing.graphic else {
                continue;
            };
            let shown = chart.series.iter().map(|series| {
                let pivot = series.pivot.as_deref().unwrap();
                Shown {
                    name: series.name.clone(),
                    cells: [series.values, series.categories, pivot.name_cells]
                        .map(|range| range.map(area)),
                    points: PivotSeries {
                        name_cells: None,
                        ..pivot.clone()
                    },
                }
            });
            let sheet = state.model().sheet(id).unwrap().name.clone();
            found.insert(sheet, shown.collect());
        }
    }
    found
}

fn open(session: &mut Session, name: &str) -> DocumentId {
    let bytes = std::fs::read(folder().join("..").join(name)).unwrap();
    session.open_bytes(&bytes).unwrap()
}

#[test]
fn a_chart_is_drawn_from_its_stored_points_when_its_pivot_is_not_understood() {
    let mut session = Session::default();
    let file = open(&mut session, "pivot-before.xlsx");
    let state = session.document(file).unwrap().snapshot().unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let mut drawn = 0;
    for &id in state.model().order() {
        let table = workbook::table(state.model(), id).unwrap();
        for drawing in table.drawings() {
            let SheetGraphic::Chart(source) = &drawing.graphic else {
                panic!();
            };
            let shown = (source, None);
            let form = ChartForm::Screen;
            let size = [640, 384];
            let layout =
                chart::layout_drawing(form, &state, shown, &mut fonts(), &style, size).unwrap();
            let points = layout.data().series[0].values.iter().flatten().count();
            assert!(points > 0 && !layout.points().is_empty());
            // Buttons need the names of the fields, so their absence is reported.
            assert_eq!(layout.complete(), !table.pivots().is_empty());
            drawn += 1;
        }
    }
    assert_eq!(drawn, 15);
}

fn stale(state: &Snapshot) -> Vec<pivot::Outdated> {
    let found = pivot::outdated(state).unwrap();
    let changed = |pivot: &pivot::Outdated| {
        matches!(pivot.status, Ok(pivot::Status::SourceChanged(_))) && pivot.charts.len() == 1
    };
    assert!(found.iter().all(changed), "{found:?}");
    found
}

#[test]
fn refreshed_pivots_change_their_charts_as_excel_does() {
    let mut session = Session::default();
    let before = open(&mut session, "pivot-before.xlsx");
    let after = open(&mut session, "pivot-after.xlsx");
    let expected = pivot_charts(&session.document(after).unwrap().snapshot().unwrap());
    assert_eq!(expected.len(), 15);
    let document = session.document(before).unwrap();
    let state = document.snapshot().unwrap();
    assert!(stale(&state).is_empty());
    let first = pivot_charts(&state);
    let data = state.model().order()[0];
    let at = |row, column| CellAddress {
        table: data,
        row,
        column,
    };
    let mut state = document
        .edit(state.version(), |tx| {
            edit::set_value(tx, at(3, 1), CellValue::Text("Chalk".into()))?;
            edit::set_value(tx, at(1, 3), CellValue::Number(100.))?;
            edit::set_value(tx, at(5, 0), CellValue::Text("West".into()))
        })
        .unwrap();
    let mut refreshed = BTreeSet::new();
    for id in state.model().order().to_vec() {
        let anchors = workbook::table(state.model(), id).unwrap().pivots();
        let anchors: Vec<_> = anchors.iter().map(|pivot| pivot.layout.anchor).collect();
        for anchor in anchors {
            state = pivot::refresh(document, &state, anchor).unwrap();
            refreshed.insert(state.model().sheet(id).unwrap().name.clone());
        }
    }
    let shown = pivot_charts(&state);
    for (sheet, expected) in &expected {
        // A pivot with a layout that is not supported keeps the points that Excel stored.
        let wanted = if refreshed.contains(sheet) {
            expected
        } else {
            &first[sheet]
        };
        assert_eq!(&shown[sheet], wanted, "{sheet}");
    }
    let kept: Vec<_> = expected
        .keys()
        .filter(|sheet| !refreshed.contains(*sheet))
        .collect();
    assert_eq!(kept, ["no-rows"]);
    // Their charts show old points, and EOC says so.
    let named: Vec<_> = stale(&state)
        .iter()
        .flat_map(|pivot| &pivot.charts)
        .map(|(id, _)| state.model().sheet(*id).unwrap().name.clone())
        .collect();
    assert_eq!(named, ["no-rows"]);
    let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let again = other.open_bytes(&saved).unwrap();
    let again = other.document(again).unwrap().snapshot().unwrap();
    assert_eq!(pivot_charts(&again), pivot_charts(&state));
}

/// The same change of the source, one refresh for each cache, and one item closed, in Excel and in EOC.
#[test]
fn charts_follow_groups_closed_items_and_reports_on_one_cache() {
    let mut session = Session::default();
    let before = open(&mut session, "pivot-kinds-before.xlsx");
    let after = open(&mut session, "pivot-kinds-after.xlsx");
    let expected = pivot_charts(&session.document(after).unwrap().snapshot().unwrap());
    assert_eq!(expected.len(), 9);
    let document = session.document(before).unwrap();
    let start = document.snapshot().unwrap();
    let data = start.model().order()[0];
    let at = |row, column| CellAddress {
        table: data,
        row,
        column,
    };
    let mut state = document
        .edit(start.version(), |tx| {
            edit::set_value(tx, at(1, 0), CellValue::Text("Centre".into()))?;
            edit::set_value(tx, at(2, 3), CellValue::Number(40.))?;
            edit::set_value(tx, at(3, 2), CellValue::Number(46_400.))
        })
        .unwrap();
    let layout = |state: &Snapshot, name: &str| {
        let id = state.model().sheet_by_name(name).unwrap();
        let pivots = workbook::table(state.model(), id).unwrap().pivots();
        assert_eq!(pivots.len(), 1, "{name}");
        pivots[0].layout.clone()
    };
    // The second report on the shared cache is not refreshed by itself.
    for name in expected.keys().filter(|name| *name != "shared-second") {
        let anchor = layout(&state, name).anchor;
        state = pivot::refresh(document, &state, anchor).unwrap();
    }
    let mut closing = layout(&state, "to-close");
    let east = CalculatedValue::Text("East".into());
    closing.rows[0].closed = vec![east.try_into().unwrap()];
    let open = state.version();
    state = pivot::update(document, &state, closing).unwrap();
    let shown = pivot_charts(&state);
    for (sheet, expected) in &expected {
        assert_eq!(&shown[sheet], expected, "{sheet}");
    }
    let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let again = other.open_bytes(&saved).unwrap();
    let again = other.document(again).unwrap().snapshot().unwrap();
    assert_eq!(pivot_charts(&again), shown);
    // The report and its chart are one step.
    let document = session.document(before).unwrap();
    let undone = document.undo(state.version()).unwrap();
    assert_ne!(pivot_charts(&undone)["to-close"], shown["to-close"]);
    assert_ne!(open, state.version());
}

/// Items without records and values without columns take their series out of the charts. The others keep
/// their color and their labels.
#[test]
fn a_pivot_chart_that_loses_several_series_keeps_the_look_of_the_others() {
    let mut session = Session::default();
    let before = open(&mut session, "pivot-series-before.xlsx");
    let after = open(&mut session, "pivot-series-after.xlsx");
    let looks = |state: &Snapshot| {
        let mut found = BTreeMap::new();
        for &id in state.model().order() {
            for drawing in workbook::table(state.model(), id).unwrap().drawings() {
                let SheetGraphic::Chart(chart) = &drawing.graphic else {
                    panic!("a chart")
                };
                let all = chart.series.iter();
                let all =
                    all.map(|one| (one.look.shape.clone(), one.look.marker.clone(), one.labels));
                let name = state.model().sheet(id).unwrap().name.clone();
                found.insert(name, all.collect::<Vec<_>>());
            }
        }
        found
    };
    let wanted = session.document(after).unwrap().snapshot().unwrap();
    let mut expected = pivot_charts(&wanted);
    assert_eq!(expected.len(), 6);
    // Excel calls an only series "Total" in its own language. The stored chart had several and does not
    // tell that word, so the name of the value stays.
    for (sheet, series) in &mut expected {
        if sheet.starts_with("Values") {
            assert_eq!(series[0].name, "Total");
            series[0].name = "Sum Cost".into();
        }
    }
    let document = session.document(before).unwrap();
    let start = document.snapshot().unwrap();
    let [items, values] =
        ["Items", "Values"].map(|name| start.model().sheet_by_name(name).unwrap());
    let mut state = document
        .edit(start.version(), |tx| {
            for row in [2, 3, 6] {
                let at = CellAddress {
                    table: items,
                    row,
                    column: 1,
                };
                edit::set_value(tx, at, CellValue::Text("Pen".into()))?;
            }
            edit::resize(tx, values, edit::Axis::Columns, 2, 2, edit::Resize::Delete)
        })
        .unwrap();
    for name in expected.keys() {
        let id = state.model().sheet_by_name(name).unwrap();
        let anchor = workbook::table(state.model(), id).unwrap().pivots()[0]
            .layout
            .anchor;
        state = pivot::refresh(document, &state, anchor).unwrap();
    }
    let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let again = other.open_bytes(&saved).unwrap();
    let again = other.document(again).unwrap().snapshot().unwrap();
    for state in [&state, &again] {
        let (shown, drawn) = (pivot_charts(state), looks(state));
        for (sheet, expected) in &expected {
            assert_eq!(&shown[sheet], expected, "{sheet}");
            assert_eq!(drawn[sheet], looks(&wanted)[sheet], "{sheet}");
        }
    }
}

#[test]
#[ignore = "prints the differences from Excel"]
fn print_the_differences() {
    let text = std::fs::read_to_string(folder().join("answers.tsv")).unwrap();
    let mut files = BTreeMap::<&str, Vec<Vec<&str>>>::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (file, row) = line.split_once('\t').unwrap();
        files
            .entry(file)
            .or_default()
            .push(row.split('\t').collect());
    }
    let mut out = String::new();
    let (mut agreed, mut partly) = (0, 0);
    let mut kinds = BTreeMap::<String, [u32; 2]>::new();
    for (file, rows) in &files {
        let wanted = excel(rows);
        let bytes = std::fs::read(folder().join(file)).unwrap();
        let (found, partial) = match read(&bytes, frame(rows)) {
            Ok(found) => found,
            Err(reason) => {
                writeln!(out, "{file}\t-\t{reason}").unwrap();
                continue;
            }
        };
        partly += u32::from(partial);
        let mut differs = BTreeSet::new();
        for (fact, expected) in &wanted {
            let actual = found.get(fact).map_or("(none)", String::as_str);
            let words: Vec<_> = fact
                .split(' ')
                .filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()))
                .collect();
            let count = kinds.entry(words.join(" ")).or_default();
            count[0] += 1;
            if actual != expected {
                count[1] += 1;
                differs.insert(fact);
                writeln!(out, "{file}\t{fact}\tExcel {expected}\tEOC {actual}").unwrap();
            }
        }
        agreed += u32::from(differs.is_empty());
    }
    println!("{out}");
    for (kind, [compared, different]) in &kinds {
        println!("{kind}: {compared} compared, {different} differ");
    }
    println!(
        "{} files, {agreed} agree in every compared fact, {partly} report a missing part",
        files.len()
    );
}
