//! The lines of bench/office/excel_inventory.ps1 and excel_detail.ps1, from EOC's own model.
use std::ops::Range;

use eoc::model::{
    CellAddress, CellRange, ChartKind, CheckState, CommentTarget, Condition, ControlKind,
    FilterCondition, FilterOperator, Format, GridPanes, LOST_REFERENCE, Model, ObjectId, RuleKind,
    RuleOperator, RuleSettings, ScaleValue, SheetGraphic, SheetProtection, SheetVisibility,
    SlicerSource, Snapshot, Stacking, Table, TableTotal, TotalFunction, ValidationKind,
    ValidationSeverity,
};
use eoc::model::{FormulaKind, GridTracks};
use eoc::render::EMU_PER_LOGICAL_PX;
use eoc::table::grid::GridView;
use eoc::table::{controls, slicers, timelines};

use super::{debug, escape};

/// Rows whose height, state and outline are compared. The Excel script stops there as well.
const ROWS: u32 = 200;

fn letters(mut column: u32) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'A' + (column % 26) as u8);
        if column < 26 {
            break;
        }
        column = column / 26 - 1;
    }
    name.iter().rev().map(|&b| char::from(b)).collect()
}

fn cell(row: u32, column: u32) -> String {
    format!("{}{}", letters(column), row + 1)
}

fn place(rows: &Range<u32>, columns: &Range<u32>) -> String {
    let (first, last) = (
        cell(rows.start, columns.start),
        cell(rows.end.saturating_sub(1), columns.end.saturating_sub(1)),
    );
    if first == last {
        first
    } else {
        format!("{first}:{last}")
    }
}

fn area(range: CellRange) -> String {
    place(
        &(range.first_row..range.first_row + range.row_count),
        &(range.first_column..range.first_column + range.column_count),
    )
}

fn flag(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn rgb(color: Option<[u8; 3]>) -> String {
    color.map_or_else(String::new, |[r, g, b]| format!("{r:02X}{g:02X}{b:02X}"))
}

fn operator(value: RuleOperator) -> u8 {
    match value {
        RuleOperator::Between => 1,
        RuleOperator::NotBetween => 2,
        RuleOperator::Equal => 3,
        RuleOperator::NotEqual => 4,
        RuleOperator::GreaterThan => 5,
        RuleOperator::LessThan => 6,
        RuleOperator::GreaterThanOrEqual => 7,
        RuleOperator::LessThanOrEqual => 8,
    }
}

struct Lines(Vec<String>);

impl Lines {
    fn add(&mut self, fields: &[&str]) {
        let fields: Vec<_> = fields
            .iter()
            .map(|f| {
                f.replace('\r', "")
                    .replace('\n', "\\n")
                    .replace('\t', "\\t")
            })
            .collect();
        self.0.push(fields.join("\t"));
    }
}

fn runs(lines: &mut Lines, kind: &str, sheet: &str, hit: impl Fn(u32) -> bool) {
    let mut from = None;
    for row in 0..=ROWS {
        match (row < ROWS && hit(row), from) {
            (true, None) => from = Some(row),
            (false, Some(start)) => {
                lines.add(&[kind, sheet, &format!("{}:{row}", start + 1)]);
                from = None;
            }
            _ => {}
        }
    }
}

fn cells(lines: &mut Lines, sheet: &str, table: &Table) {
    for ((row, column), merged) in table.merged_cells() {
        let range = (
            row..row + merged.row_span,
            column..column + merged.column_span,
        );
        lines.add(&["merge", sheet, &place(&range.0, &range.1)]);
    }
    for region in table.formula_regions() {
        let at = place(&region.rows, &region.columns);
        let anchor = cell(region.rows.start, region.columns.start);
        match region.kind {
            FormulaKind::Dynamic => lines.add(&["spill", sheet, &anchor, &at]),
            FormulaKind::Array | FormulaKind::DataTable => {
                let (row, column) = region.anchor();
                let text = table.formula(row, column).unwrap_or_default();
                lines.add(&["array", sheet, &at, text]);
            }
            _ => {}
        }
    }
    let Some(grid) = table.grid() else { return };
    if let GridPanes::Frozen { rows, columns, .. } = grid.panes() {
        lines.add(&["freeze", sheet, &rows.to_string(), &columns.to_string()]);
    }
    let rows: &GridTracks = &grid.rows;
    runs(lines, "hidden", sheet, |row| {
        rows.is_hidden(row) || table.is_filtered_out(row)
    });
    let grouped: Vec<_> = rows.groups().map(|(range, _)| range).collect();
    runs(lines, "outline", sheet, |row| {
        grouped.iter().any(|range| range.contains(&row))
    });
}

fn rules(lines: &mut Lines, model: &Model, sheet: &str, table: &Table) {
    for rule in &table.annotations().rules {
        let at = area(rule.range);
        let formula = |i: usize| rule.formulas.get(i).map_or("", String::as_str);
        match &rule.settings {
            RuleSettings::Preserved { .. } | RuleSettings::Drawn(_) => {
                let kind = match rule.kind {
                    RuleKind::Validation => "validation",
                    RuleKind::ConditionalFormat => "condition",
                };
                lines.add(&[kind, sheet, &at, "preserved"]);
            }
            RuleSettings::Validation(v) => {
                let kind = match v.kind {
                    ValidationKind::Any => 0,
                    ValidationKind::Whole => 1,
                    ValidationKind::Decimal => 2,
                    ValidationKind::List => 3,
                    ValidationKind::Date => 4,
                    ValidationKind::Time => 5,
                    ValidationKind::TextLength => 6,
                    ValidationKind::Custom => 7,
                };
                let alert = match v.severity {
                    ValidationSeverity::Stop => 1,
                    ValidationSeverity::Warning => 2,
                    ValidationSeverity::Information => 3,
                };
                lines.add(&[
                    "validation",
                    sheet,
                    &at,
                    &format!("type={kind}"),
                    &format!("operator={}", operator(v.operator)),
                    &format!("alert={alert}"),
                    &format!("blank={}", flag(v.allow_blank)),
                    &format!("list={}", flag(v.show_dropdown)),
                    formula(0),
                    formula(1),
                    &v.input.title,
                    &v.input.text,
                    &v.error.title,
                    &v.error.text,
                ]);
            }
            RuleSettings::Conditional(c) => {
                let priority = format!("priority={}", c.priority);
                let (kind, compare) = match &c.condition {
                    // The numbers of XlFormatConditionType.
                    Condition::Expression => (2, String::new()),
                    Condition::Top { .. } => (5, String::new()),
                    Condition::Duplicates { .. } => (8, String::new()),
                    Condition::Text(..) => (9, String::new()),
                    Condition::Blanks(blank) => (if *blank { 10 } else { 13 }, String::new()),
                    Condition::TimePeriod(_) => (11, String::new()),
                    Condition::Average { .. } => (12, String::new()),
                    Condition::Errors(error) => (if *error { 16 } else { 17 }, String::new()),
                    Condition::CellIs(o) => (1, operator(*o).to_string()),
                    Condition::ColorScale(stops) => {
                        let stops: Vec<_> = stops
                            .iter()
                            .map(|stop| {
                                let value = match &stop.value {
                                    ScaleValue::Minimum => "1".to_owned(),
                                    ScaleValue::Maximum => "2".to_owned(),
                                    ScaleValue::Number(n) => format!("0:{n}"),
                                    ScaleValue::Percent(n) => format!("3:{n}"),
                                    ScaleValue::Percentile(n) => format!("5:{n}"),
                                    ScaleValue::Formula => "4:".to_owned(),
                                    ScaleValue::Automatic => String::new(),
                                };
                                format!("{value}:{}", rgb(Some(stop.color.rgb(model))))
                            })
                            .collect();
                        lines.add(&["scale", sheet, &at, &priority, &stops.join("|")]);
                        continue;
                    }
                };
                let Format {
                    bold, color_rgb, ..
                } = &c.style.font;
                lines.add(&[
                    "condition",
                    sheet,
                    &at,
                    &priority,
                    &format!("type={kind}"),
                    &format!("operator={compare}"),
                    &format!("stop={}", flag(c.stop_if_true)),
                    formula(0),
                    formula(1),
                    &format!("fill={}", rgb(c.style.shown(model).fill_rgb())),
                    &format!("font={}", rgb(*color_rgb)),
                    &format!("bold={}", bold.map_or("", flag)),
                ]);
            }
        }
    }
}

fn total(function: TotalFunction) -> u8 {
    match function {
        TotalFunction::Sum => 1,
        TotalFunction::Average => 2,
        TotalFunction::Count => 3,
        TotalFunction::CountNums => 4,
        TotalFunction::Min => 5,
        TotalFunction::Max => 6,
        TotalFunction::StdDev => 7,
        TotalFunction::Var => 8,
    }
}

fn tables(lines: &mut Lines, sheet: &str, id: ObjectId, table: &Table) {
    for item in table.structured_tables() {
        let names: Vec<_> = item.columns.iter().map(|c| c.name.as_str()).collect();
        lines.add(&[
            "table",
            sheet,
            &item.name,
            &area(item.range(id)),
            &format!("totals={}", flag(item.totals)),
            &format!("filter={}", flag(item.filter)),
            &names.join("|"),
        ]);
        for column in &item.columns {
            let function = match &column.total {
                TableTotal::None => continue,
                TableTotal::Label(_) => 0,
                TableTotal::Function(f) => total(*f),
                TableTotal::Formula(_) => 9,
            };
            lines.add(&["total", &item.name, &column.name, &function.to_string()]);
        }
    }
    for filter in table.filters().iter().filter(|f| f.table_id.is_none()) {
        for column in &filter.criteria {
            let sign = |operator| match operator {
                FilterOperator::Equal => "=",
                FilterOperator::NotEqual => "<>",
                FilterOperator::Less => "<",
                FilterOperator::LessOrEqual => "<=",
                FilterOperator::Greater => ">",
                FilterOperator::GreaterOrEqual => ">=",
            };
            let (kind, first, second) = match &column.condition {
                FilterCondition::Preserved => ("preserved", String::new(), String::new()),
                FilterCondition::Values { items, blank } => {
                    let mut all: Vec<_> = items.iter().map(|item| format!("={item}")).collect();
                    all.extend(blank.then(|| "=".to_owned()));
                    let kind = if all.len() > 2 { "7" } else { "values" };
                    (kind, all.join("|"), String::new())
                }
                FilterCondition::Custom { first, second, and } => {
                    let text = |c: &eoc::model::FilterCriterion| {
                        format!("{}{}", sign(c.operator), c.value)
                    };
                    let kind = match (second, and) {
                        (None, _) => "0",
                        (Some(_), true) => "1",
                        (Some(_), false) => "2",
                    };
                    (
                        kind,
                        text(first),
                        second.as_ref().map_or_else(String::new, text),
                    )
                }
                FilterCondition::Dates { .. } => ("7", String::new(), String::new()),
            };
            let number = (column.column + 1).to_string();
            let at = place(&filter.rows, &filter.columns);
            lines.add(&["filter", sheet, &at, &number, kind, &first, &second]);
        }
    }
    for pivot in table.pivots() {
        // Excel names the place of the table without its page fields and the empty row below them.
        let at = pivot.layout.anchor;
        let place = cell(at.row + pivot.layout.filter_rows(), at.column);
        lines.add(&["pivot", sheet, &pivot.layout.name, &place]);
    }
    for spark in &table.annotations().sparklines {
        let at = cell(spark.anchor.row, spark.anchor.column);
        lines.add(&["sparkline", sheet, &at]);
    }
}

fn drawings(lines: &mut Lines, model: &Model, sheet: &str, table: &Table) {
    let reference = |range: CellRange| {
        let name = model.sheet(range.table).map_or("", |s| s.name.as_str());
        format!("{name}!{}", area(range))
    };
    for drawing in table.drawings() {
        let kind = match &drawing.graphic {
            SheetGraphic::Shapes { items, .. } => {
                let more = if drawing.partial { " partly" } else { "" };
                format!("shapes={}{more}", items.len())
            }
            SheetGraphic::Chart(_) | SheetGraphic::Extended(_) => "chart".to_owned(),
            SheetGraphic::Control(_) => "control".to_owned(),
            SheetGraphic::Slicer(_) => "slicer".to_owned(),
            // Excel has no kind of its own for them.
            SheetGraphic::Timeline(_) => "shape".to_owned(),
            SheetGraphic::Unsupported => "unsupported".to_owned(),
        };
        lines.add(&["drawing", sheet, &drawing.name, &kind]);
        let SheetGraphic::Chart(chart) = &drawing.graphic else {
            continue;
        };
        for (index, series) in chart.series.iter().enumerate() {
            use Stacking::{None, Percent, Stacked};
            let kind = match (series.kind, series.stacking) {
                (ChartKind::Column, None) => 51,
                (ChartKind::Column, Stacked) => 52,
                (ChartKind::Column, Percent) => 53,
                (ChartKind::Bar, None) => 57,
                (ChartKind::Bar, Stacked) => 58,
                (ChartKind::Bar, Percent) => 59,
                (ChartKind::Line, None) => 4,
                (ChartKind::Line, Stacked) => 63,
                (ChartKind::Line, Percent) => 64,
                (ChartKind::Area, None) => 1,
                (ChartKind::Area, Stacked) => 76,
                (ChartKind::Area, Percent) => 77,
                (ChartKind::Scatter, _) => -4169,
                (ChartKind::Pie, _) => 5,
                (ChartKind::Doughnut, _) => -4120,
                (ChartKind::Radar, _) => 81,
                (ChartKind::FilledRadar, _) => 82,
            };
            lines.add(&[
                "series",
                sheet,
                &drawing.name,
                &(index + 1).to_string(),
                &format!("type={kind}"),
                &format!("axes={}", if series.secondary { 2 } else { 1 }),
                &format!(
                    "values={}",
                    series
                        .values
                        .map_or_else(|| LOST_REFERENCE.into(), reference)
                ),
                &format!(
                    "categories={}",
                    series.categories.map_or_else(String::new, reference)
                ),
                &series.name,
            ]);
        }
        // The file holds no text for an automatic title. The drawing chooses it.
        let automatic = chart.title.is_empty() && chart.look.title.automatic;
        let title = if automatic { "automatic" } else { &chart.title };
        lines.add(&["title", sheet, &drawing.name, title]);
    }
}

/// Controls, slicers and timelines with their state, and the cells with a check box.
fn objects(
    lines: &mut Lines,
    snapshot: &Snapshot,
    (id, sheet): (ObjectId, &str),
    table: &Table,
) -> Result<(), String> {
    let model = snapshot.model();
    let reference = |range: CellRange| match model.sheet(range.table) {
        Some(other) if range.table != id => format!("{}!{}", other.name, area(range)),
        _ => area(range),
    };
    let text = |range: Option<CellRange>| range.map_or_else(String::new, reference);
    for (index, drawing) in table.drawings().iter().enumerate() {
        match &drawing.graphic {
            SheetGraphic::Control(control) => {
                let shown = controls::shown(snapshot, id, index).map_err(debug)?;
                let (value, limits) = match &shown {
                    ControlKind::CheckBox(CheckState::Mixed) => ("2".to_owned(), None),
                    ControlKind::CheckBox(CheckState::On)
                    | ControlKind::OptionButton { on: true, .. } => ("1".to_owned(), None),
                    ControlKind::CheckBox(CheckState::Off)
                    | ControlKind::OptionButton { on: false, .. } => ("-4146".to_owned(), None),
                    ControlKind::List { chosen, .. } => {
                        (chosen.first().copied().unwrap_or(0).to_string(), None)
                    }
                    ControlKind::Bar {
                        value,
                        min,
                        max,
                        step,
                        ..
                    } => (value.to_string(), Some((min, max, step))),
                    _ => (String::new(), None),
                };
                let link = control.link.map(|at| CellRange {
                    table: at.table,
                    first_row: at.row,
                    first_column: at.column,
                    row_count: 1,
                    column_count: 1,
                });
                let limits = limits.map_or_else(
                    || "..:".to_owned(),
                    |(min, max, step)| format!("{min}..{max}:{step}"),
                );
                lines.add(&[
                    "control",
                    sheet,
                    &drawing.name,
                    &format!("value={value}"),
                    &format!("link={}", text(link)),
                    &format!("list={}", text(control.items())),
                    &format!("range={limits}"),
                ]);
            }
            SheetGraphic::Slicer(slicer) => {
                let source = match &slicer.source {
                    SlicerSource::Pivots(source) => source.field.clone(),
                    SlicerSource::Table { table, column } => model
                        .order()
                        .iter()
                        .filter_map(|id| eoc::table::workbook::table(model, *id).ok())
                        .flat_map(Table::structured_tables)
                        .filter(|found| found.id == *table)
                        .flat_map(|found| &found.columns)
                        .find(|found| found.id == *column)
                        .map_or_else(String::new, |found| found.name.clone()),
                };
                let items = slicers::items(snapshot, slicer).map_err(debug)?;
                let items = items
                    .iter()
                    .map(|item| format!("{}={}", item.text, flag(item.chosen)));
                lines.add(&[
                    "slicer",
                    sheet,
                    &slicer.name,
                    &source,
                    &slicer.caption,
                    &format!("columns={}", slicer.columns),
                    &format!("style={}", slicer.style),
                    &items.collect::<Vec<_>>().join("|"),
                ]);
            }
            SheetGraphic::Timeline(timeline) => {
                let days = timelines::chosen(model, timeline).map_err(debug)?;
                lines.add(&[
                    "timeline",
                    sheet,
                    &timeline.name,
                    &timeline.source.field,
                    &timeline.caption,
                    "columns=",
                    &format!("style={}", timeline.style),
                    &days.map_or_else(String::new, |[first, last]| format!("{first}..{last}")),
                ]);
            }
            _ => {}
        }
    }
    for ((row, column), _) in table.cells() {
        let at = CellAddress {
            table: id,
            row,
            column,
        };
        if controls::check_box(snapshot, at).map_err(debug)?.is_some() {
            lines.add(&["checkbox", sheet, &cell(row, column)]);
        }
    }
    Ok(())
}

/// Displayed text of every filled cell in the first 200 rows and 40 columns, without regard to column widths.
pub fn displayed(snapshot: &Snapshot, id: ObjectId) -> Result<String, String> {
    let Some(sheet) = snapshot.model().sheet(id) else {
        return Ok(String::new());
    };
    let sheet = sheet.name.as_str();
    let mut found = std::collections::BTreeMap::new();
    let mut top = 0.;
    // The layout is limited by its cells, so the sheet is read in windows one below the other.
    loop {
        let mut view = GridView::new(4_000, 2_000, 1., 1.).map_err(debug)?;
        view.scroll.y = top;
        let layout = view.layout(snapshot, id).map_err(debug)?;
        let mut last = 0;
        for (index, shown) in layout.visible().iter().enumerate() {
            let CellAddress { row, column, .. } = shown.address;
            last = last.max(row);
            let text = layout.formatted(index).map_err(debug)?.text;
            if !text.is_empty() {
                found.insert((row, column), text);
            }
        }
        if last >= ROWS {
            break;
        }
        top += 1_500. * EMU_PER_LOGICAL_PX as f64;
    }
    let lines = found.iter().map(|((row, column), text)| {
        let (row, column) = (row + 1, column + 1);
        format!("{sheet}\t{row}\t{column}\tt:{}\n", escape(text))
    });
    Ok(lines.collect())
}

pub fn read(snapshot: &Snapshot) -> Result<Vec<String>, String> {
    let model = snapshot.model();
    let mut lines = Lines(Vec::new());
    for &id in model.order() {
        let Some(sheet) = model.sheet(id) else {
            continue;
        };
        let name = sheet.name.as_str();
        let table = eoc::table::workbook::table(model, id).map_err(debug)?;
        let visible = match sheet.visibility {
            SheetVisibility::Visible => -1,
            SheetVisibility::Hidden => 0,
            SheetVisibility::VeryHidden => 2,
        };
        lines.add(&[
            "sheet",
            name,
            &format!("visible={visible}"),
            &format!("locked={}", flag(sheet.protection != SheetProtection::None)),
        ]);
        cells(&mut lines, name, table);
        rules(&mut lines, model, name, table);
        tables(&mut lines, name, id, table);
        drawings(&mut lines, model, name, table);
        objects(&mut lines, snapshot, (id, name), table)?;
    }
    for (id, comment) in model.comments() {
        let CommentTarget::Cell(at) = comment.target else {
            continue;
        };
        let sheet = model
            .sheet(at.table)
            .map_or("", |sheet| sheet.name.as_str());
        let visible = model.cell_note_visible(id).map_err(debug)?;
        let state = visible.map_or("thread", flag);
        let at = cell(at.row, at.column);
        lines.add(&[
            "note",
            sheet,
            &at,
            &format!("visible={state}"),
            &comment.text,
        ]);
    }
    for name in model.defined_names() {
        let scope = name.sheet.and_then(|id| model.sheet(id));
        let text = scope.map_or_else(
            || name.name.clone(),
            |sheet| format!("{}!{}", sheet.name, name.name),
        );
        let hidden = model.defined_name_hidden(name.sheet, &name.name);
        let visible = format!("visible={}", flag(!hidden));
        lines.add(&["name", &text, &name.formula, &visible]);
    }
    for (_, target) in model.workbook_links() {
        lines.add(&["link", target]);
    }
    for issue in model.diagnostics() {
        let location = debug(&issue.location);
        lines.add(&[
            "diagnostic",
            &debug(issue.kind),
            &debug(issue.level),
            &location,
        ]);
    }
    Ok(lines.0)
}
