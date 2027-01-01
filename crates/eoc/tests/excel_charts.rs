//! Charts that Excel wrote, compared with what Excel says about them.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::PathBuf;

use eoc::Session;
use eoc::model::{
    CellRange, Chart, ChartKind, LegendPosition, Object, SheetGraphic, Snapshot, Stacking,
};
use eoc::render::chart::{self, ChartLayout, LabelKind};
use eoc::table::workbook;
use eoc::text::{Fonts, TextStyle};

/// The file, the fact and the two answers.
type Facts = BTreeMap<String, String>;

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/charts/excel")
}

/// Excel's numbers for the kinds that have a form here.
fn kind(number: &str) -> Option<(ChartKind, Stacking)> {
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
    let bars = rows.iter().any(|row| {
        row[0] == "series"
            && matches!(
                setting(row, "type"),
                "51" | "52" | "53" | "57" | "58" | "59"
            )
    });
    let bar = |number: &str| matches!(number, "51" | "52" | "53" | "57" | "58" | "59");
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
        let kind = format!("{:?}", (series.kind, series.stacking));
        facts.insert(format!("series {at} kind"), kind);
        let axes = if series.secondary { "2" } else { "1" };
        facts.insert(format!("series {at} axes"), axes.into());
        facts.insert(format!("series {at} values"), place(state, series.values));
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
    fonts.set_chart_title("Chart Title");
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
    let mut id = None;
    let drawn = state
        .preview_edit(|tx| {
            id = Some(tx.insert(Object::Chart(source.clone()))?);
            if let Some(theme) = &drawing.theme {
                tx.set_theme(theme.as_ref().clone())?;
            }
            Ok(())
        })
        .unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
        ..TextStyle::default()
    };
    let layout = chart::layout(&drawn, id.unwrap(), &mut fonts(), &style, width, height)
        .map_err(|error| format!("no layout: {error:?}"))?;
    Ok((own(&state, source, &layout), drawing.partial))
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
