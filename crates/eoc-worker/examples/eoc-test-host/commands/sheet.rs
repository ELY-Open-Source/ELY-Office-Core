mod cells;
mod read;

use std::ops::Range;
use std::sync::Arc;

use eoc::model::{
    CalculatedValue, CalculationMode, CellAddress, CellRange, CellValue, Chart, ChartKind, Comment,
    CommentTarget, Document, FilterColumn, FilterCondition, FilterCriterion, FilterOperator,
    GridPanes, LegendPosition, Model, Object, ObjectId, Orientation, PivotField, PivotFunction,
    PivotLayout, PivotMeasure, PrintArea, PrintScale, RuleKind, RuleSettings, Series,
    SheetPrintSettings, SheetProtection, SheetRule, SheetVisibility, Snapshot, Table, Transaction,
    ValidationKind, ValidationRule, ValidationSeverity, Version, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
    Worksheet,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::{self, Axis, Resize};
use eoc::table::eval::Context;
use eoc::table::format;
use eoc::table::formula;
use eoc::table::grid::{GridView, Selection};
use eoc::table::organize::{self, Paste, PasteOptions, SplitOptions};
use eoc::table::remap::{self, SortKey};
use eoc::table::rules;
use eoc::table::script;
use eoc::table::structured;
use eoc::table::workbook::{self, table};
use eoc::table::{pivot, print};
use eoc::text::{Fonts, TextStyle};
use eoc::{Layout, Session, View};
use serde_json::{Map, Value, json};

use super::{MM100, Stage, Step, broken, int, list, missing, text};

const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 1,
    cell_limit: 65_536,
};
const LIMIT: usize = 65_536;
const LATN: &[u8] = include_bytes!("../../../../../tests/fixtures/fonts/Latn/font.ttf");

/// Host names of number formats with the code that the host sends for them.
const FORMATS: [(&str, &str); 6] = [
    ("general", "General"),
    ("number", "0.00"),
    ("currency", "\"¥\"#,##0.00"),
    ("percent", "0.00%"),
    ("date", "yyyy-mm-dd"),
    ("text", "@"),
];

pub struct Sheet {
    session: Session<'static>,
    doc: Arc<Document>,
    view: Option<View>,
    calc: Calculator,
    active: ObjectId,
    selection: Option<Selection>,
    /// Rows or columns that the command measures.
    tracks: Range<u32>,
    chart: Option<ObjectId>,
}

fn letters(column: u32) -> String {
    let mut rest = column + 1;
    let mut out = Vec::new();
    while rest > 0 {
        rest -= 1;
        out.push(b'A' + (rest % 26) as u8);
        rest /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn cell_name(row: u32, column: u32) -> String {
    format!("{}{}", letters(column), row + 1)
}

fn range_name(rows: Range<u32>, columns: Range<u32>) -> String {
    let first = cell_name(rows.start, columns.start);
    if rows.len() == 1 && columns.len() == 1 {
        return first;
    }
    format!("{first}:{}", cell_name(rows.end - 1, columns.end - 1))
}

fn spans(range: CellRange) -> (Range<u32>, Range<u32>) {
    (
        range.first_row..range.first_row + range.row_count,
        range.first_column..range.first_column + range.column_count,
    )
}

/// Resolves an address with the kernel's own reference parser. The host writes sheets with a dot.
fn locate(model: &Model, home: ObjectId, address: &str) -> Step<CellRange> {
    let source = match address.strip_prefix('$') {
        Some(rest) if rest.contains('.') => rest.replacen('.', "!", 1),
        _ => address.to_owned(),
    };
    let parsed = formula::parse(&format!("={source}"))?;
    let [reference] = parsed.references() else {
        return Err(missing(address));
    };
    let sheet = match &reference.sheet {
        Some(name) => model.sheet_by_name(name).ok_or_else(|| missing(name))?,
        None => home,
    };
    let range = reference.range(sheet).ok_or_else(|| missing(address))?;
    if !range.fits(table(model, sheet)?) {
        return Err(missing(address));
    }
    Ok(range)
}

fn content(value: &Value) -> Step<CellValue> {
    Ok(match value {
        Value::Null => CellValue::Blank,
        Value::Bool(value) => CellValue::Boolean(*value),
        Value::Number(n) => CellValue::Number(n.as_f64().ok_or_else(|| broken(n))?),
        Value::String(source) if source.starts_with('=') => CellValue::Formula(source.clone()),
        Value::String(source) => CellValue::Text(source.clone()),
        _ => return Err(broken(("cell", value))),
    })
}

fn shown(value: &CalculatedValue) -> Value {
    match value {
        CalculatedValue::Blank => Value::Null,
        CalculatedValue::Number(n) if n.fract() == 0. => json!(*n as i64),
        CalculatedValue::Number(n) => json!(n),
        CalculatedValue::Boolean(b) => json!(b),
        CalculatedValue::Text(s) | CalculatedValue::Error(s) => json!(s),
    }
}

fn condition(value: &Value) -> Step<FilterColumn> {
    let operator = match text(&value["op"])? {
        "equals" => FilterOperator::Equal,
        other => return Err(broken(other)),
    };
    Ok(FilterColumn {
        // The host counts worksheet fields from zero, the kernel columns of the filter range.
        column: int(&value["field"])?,
        condition: FilterCondition::Custom {
            first: FilterCriterion {
                operator,
                value: text(&value["value"])?.into(),
            },
            second: None,
            and: true,
        },
    })
}

fn script_stop(error: script::Error) -> super::Stop {
    super::Stop::Refused(format!("{error:?}"))
}

fn object(source: &Value) -> Step<Value> {
    serde_json::from_str(text(source)?).map_err(|_| broken("json"))
}

fn pivot_layout(model: &Model, home: ObjectId, spec: &Value) -> Step<PivotLayout> {
    let source = locate(model, home, text(&spec["source"])?)?;
    let to = locate(model, home, text(&spec["dest"])?)?;
    let sheet = table(model, source.table)?;
    let names: Vec<_> = (source.first_column..source.first_column + source.column_count)
        .map(|column| sheet.value(source.first_row, column))
        .collect();
    let field = |name: &Value| -> Step<u32> {
        let name = text(name)?;
        names
            .iter()
            .position(|n| *n == CellValue::Text(name.into()))
            .map(|n| n as u32)
            .ok_or_else(|| missing(name))
    };
    if !list(&spec["columns"])?.is_empty() || !list(&spec["pages"])?.is_empty() {
        return Err(broken("pivot axis"));
    }
    let anchor = CellAddress {
        table: to.table,
        row: to.first_row,
        column: to.first_column,
    };
    let mut layout = PivotLayout::new("P", source, anchor);
    for name in list(&spec["rows"])? {
        layout.rows.push(PivotField::new(field(name)?));
    }
    for item in list(&spec["data"])? {
        if item["function"] != "sum" {
            return Err(broken(("pivot function", item)));
        }
        layout.values.push(PivotMeasure::new(
            field(&item["field"])?,
            PivotFunction::Sum,
            "Total",
        ));
    }
    Ok(layout)
}

fn chart(model: &Model, home: ObjectId, area: &Value, spec: &Value) -> Step<Chart> {
    let area = locate(model, home, text(area)?)?;
    let kind = match text(&spec["type"])? {
        "column" => ChartKind::Column,
        "pie" => ChartKind::Pie,
        other => return Err(broken(other)),
    };
    let sheet = table(model, area.table)?;
    // The first row holds names and the first column holds categories.
    let part = |column| CellRange {
        first_row: area.first_row + 1,
        first_column: column,
        row_count: area.row_count - 1,
        column_count: 1,
        ..area
    };
    let mut series = Vec::new();
    for column in area.first_column + 1..area.first_column + area.column_count {
        let CellValue::Text(name) = sheet.value(area.first_row, column) else {
            return Err(broken("series name"));
        };
        let mut item = Series::new(name, kind, part(column));
        item.categories = Some(part(area.first_column));
        series.push(item);
    }
    let mut chart = Chart::new(text(&spec["title"])?.into(), series);
    chart.legend = (spec["legend"] == true).then_some(LegendPosition::Right);
    chart.primary.x.title = text(&spec["xtitle"])?.into();
    chart.primary.y.title = text(&spec["ytitle"])?.into();
    Ok(chart)
}

impl Sheet {
    fn snapshot(&self) -> Step<Snapshot> {
        Ok(self.doc.snapshot()?)
    }

    /// The host recalculates after every change unless the workbook says otherwise.
    fn settle(&mut self) -> Step {
        if self.doc.is_read_only() {
            return Ok(());
        }
        let version = self.snapshot()?.version();
        self.calc
            .calculate(&self.doc, version, Command::Edit, CONTEXT)?;
        Ok(())
    }

    fn selected(&self) -> Step<CellRange> {
        self.selection
            .as_ref()
            .map(|selection| selection.range(self.active))
            .ok_or_else(|| missing("selection"))
    }

    fn select(&mut self, address: &str) -> Step {
        let snapshot = self.snapshot()?;
        let range = locate(snapshot.model(), self.active, address)?;
        let (rows, columns) = spans(range);
        self.active = range.table;
        self.selection = Some(Selection::new(
            table(snapshot.model(), range.table)?,
            (rows.start, columns.start),
            (rows.end - 1, columns.end - 1),
        )?);
        Ok(())
    }

    fn cell(&self, address: &str) -> Step<CellAddress> {
        let range = locate(self.snapshot()?.model(), self.active, address)?;
        if range.row_count != 1 || range.column_count != 1 {
            return Err(broken(("single cell", address)));
        }
        Ok(CellAddress {
            table: range.table,
            row: range.first_row,
            column: range.first_column,
        })
    }

    fn result(&self, at: CellAddress) -> Step<Value> {
        let snapshot = self.snapshot()?;
        let sheet = table(snapshot.model(), at.table)?;
        Ok(match sheet.value(at.row, at.column) {
            CellValue::Formula(_) => {
                let manual =
                    snapshot.model().calculation_settings().mode == CalculationMode::Manual;
                let value = snapshot
                    .confirmed_result(at)
                    .or_else(|| snapshot.result(at).filter(|_| manual));
                value.map_or(Value::Null, shown)
            }
            CellValue::Blank => Value::Null,
            CellValue::Number(n) => shown(&CalculatedValue::Number(n)),
            CellValue::Boolean(b) => json!(b),
            CellValue::Text(s) | CellValue::Error(s) => json!(s),
        })
    }

    /// A formula is given back as text only where the case asks for one.
    fn content(&self, at: CellAddress, like: &Value) -> Step<Value> {
        let snapshot = self.snapshot()?;
        let formula = table(snapshot.model(), at.table)?.formula(at.row, at.column);
        match (like, formula) {
            (Value::String(want), Some(source)) if want.starts_with('=') => Ok(json!(source)),
            _ => self.result(at),
        }
    }

    fn map(&self, like: &Value, read: impl Fn(CellAddress, &Value) -> Step<Value>) -> Step<Value> {
        let mut out = Map::new();
        for (address, want) in like.as_object().ok_or_else(|| broken("map"))? {
            out.insert(address.clone(), read(self.cell(address)?, want)?);
        }
        Ok(Value::Object(out))
    }

    fn grid(&self, first: (u32, u32), like: &Value) -> Step<Value> {
        let mut rows = Vec::new();
        for (r, row) in list(like)?.iter().enumerate() {
            let mut cells = Vec::new();
            for (c, want) in list(row)?.iter().enumerate() {
                let at = CellAddress {
                    table: self.active,
                    row: first.0 + r as u32,
                    column: first.1 + c as u32,
                };
                cells.push(self.content(at, want)?);
            }
            rows.push(Value::Array(cells));
        }
        Ok(Value::Array(rows))
    }

    /// Changes the active sheet as one step.
    fn change(
        &self,
        expected: Version,
        apply: impl FnOnce(&mut Transaction<'_>, ObjectId) -> Step,
    ) -> Step {
        let mut stopped = None;
        let result = self.doc.edit(expected, |tx| {
            apply(tx, self.active).map_err(|stop| {
                stopped = Some(stop);
                eoc::model::ModelError::Cancelled
            })
        });
        match stopped {
            Some(stop) => Err(stop),
            None => Ok(result.map(drop)?),
        }
    }

    fn configure(
        &self,
        expected: Version,
        apply: impl FnOnce(&mut eoc::model::WorksheetGrid) -> Result<(), eoc::model::TableError>,
    ) -> Step {
        self.change(expected, |tx, id| Ok(edit::configure(tx, id, apply)?))
    }

    fn print(
        &self,
        expected: Version,
        apply: impl FnOnce(&mut SheetPrintSettings) -> Step,
    ) -> Step {
        self.change(expected, |tx, id| {
            let mut settings = table(tx.model(), id)?.print_settings().clone();
            apply(&mut settings)?;
            Ok(print::set_settings(tx, id, settings)?)
        })
    }

    fn paste(&self, expected: Version, from: CellRange, options: PasteOptions) -> Step {
        let to = self.selected()?;
        let source = self.doc.checked_snapshot(expected)?;
        let target = CellAddress {
            table: to.table,
            row: to.first_row,
            column: to.first_column,
        };
        organize::paste_special(&self.doc, &source, from, target, options, LIMIT)?;
        Ok(())
    }

    fn first(&self) -> Step<CellAddress> {
        let range = self.selected()?;
        Ok(CellAddress {
            table: range.table,
            row: range.first_row,
            column: range.first_column,
        })
    }

    /// The block of filled cells from A1, as far as the first empty row and column.
    fn region(&self) -> Step<CellRange> {
        let snapshot = self.snapshot()?;
        let sheet = table(snapshot.model(), self.active)?;
        let filled = |row, column| sheet.value(row, column) != CellValue::Blank;
        Ok(CellRange {
            table: self.active,
            first_row: 0,
            first_column: 0,
            row_count: (0..).take_while(|&row| filled(row, 0)).count() as u32,
            column_count: (0..).take_while(|&column| filled(0, column)).count() as u32,
        })
    }

    fn hidden(&self, rows: bool) -> Step<Vec<u32>> {
        let snapshot = self.snapshot()?;
        let sheet = table(snapshot.model(), self.active)?;
        let Some(grid) = sheet.grid() else {
            return Ok(Vec::new());
        };
        let tracks = if rows { &grid.rows } else { &grid.columns };
        Ok((0..64)
            .filter(|&n| tracks.is_hidden(n) || rows && sheet.is_filtered_out(n))
            .collect())
    }

    fn sizes(&self, rows: bool, unit: i64, like: &Value) -> Step<Value> {
        let snapshot = self.snapshot()?;
        let grid = table(snapshot.model(), self.active)?.grid();
        let size = |n| {
            let grid = grid?;
            if rows { &grid.rows } else { &grid.columns }.size(n)
        };
        let mut all = self
            .tracks
            .clone()
            .map(|n| size(n).map(|emu| (emu as f64 / unit as f64).round() as i64));
        if like.is_array() {
            return Ok(json!(all.collect::<Vec<_>>()));
        }
        Ok(json!(all.next().flatten()))
    }

    fn pivot_sums(&self) -> Step<(Map<String, Value>, Value)> {
        let snapshot = self.snapshot()?;
        let report = pivot::get(&snapshot, self.first()?)?.output;
        let sheet = table(snapshot.model(), report.table)?;
        let mut sums = Map::new();
        let last = report.first_row + report.row_count - 1;
        for row in report.first_row + 1..last {
            if let CellValue::Text(name) = sheet.value(row, report.first_column) {
                let at = CellAddress {
                    table: report.table,
                    row,
                    column: report.first_column + 1,
                };
                sums.insert(name, self.result(at)?);
            }
        }
        let total = CellAddress {
            table: report.table,
            row: last,
            column: report.first_column + 1,
        };
        Ok((sums, self.result(total)?))
    }

    fn arrange(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let base = self.snapshot()?;
        let model = base.model();
        let sheet_at = |index: &Value, first: usize| -> Step<ObjectId> {
            let index: usize = int(index)?;
            let at = index.checked_sub(first).ok_or_else(|| broken("index"))?;
            model
                .order()
                .get(at)
                .copied()
                .ok_or_else(|| missing("sheet"))
        };
        match name {
            "op.sheet.insert" => {
                let index: usize = int(&args[1])?;
                self.change(expected, |tx, _| {
                    let id = workbook::add_sheet(tx, text(&args[0])?)?;
                    Ok(workbook::move_sheet(tx, id, index - 1)?)
                })
            }
            "op.sheet.rename" => {
                let id = sheet_at(&args[1], 1)?;
                self.change(expected, |tx, _| {
                    Ok(workbook::rename_sheet(tx, id, text(&args[0])?)?)
                })
            }
            "op.sheet.hide" | "op.sheet.show" => {
                let (id, to) = if name.ends_with("hide") {
                    (sheet_at(&args[0], 0)?, SheetVisibility::Hidden)
                } else {
                    let title = text(&args[0])?;
                    let id = model.sheet_by_name(title).ok_or_else(|| missing(title))?;
                    (id, SheetVisibility::Visible)
                };
                self.change(expected, |tx, _| Ok(workbook::set_visibility(tx, id, to)?))
            }
            "op.note.delete" | "op.note.show" | "op.note.hide" => {
                let id = model
                    .cell_comment(self.first()?)
                    .ok_or_else(|| missing("note"))?;
                self.change(expected, |tx, _| match name {
                    "op.note.delete" => Ok(tx.remove_comment(id).map(drop)?),
                    _ => Ok(tx.set_note_visible(id, name.ends_with("show"))?),
                })
            }
            "op.names.define" => {
                let source = format!("={}", text(&args[1])?);
                self.change(expected, |tx, _| {
                    Ok(workbook::define_name(tx, None, text(&args[0])?, &source)?)
                })
            }
            "op.names.remove" => {
                let title = text(&args[1])?;
                let scope = model.sheet_by_name(title).ok_or_else(|| missing(title))?;
                self.change(expected, |tx, _| {
                    tx.remove_defined_name(Some(scope), text(&args[0])?)?;
                    Ok(())
                })
            }
            "op.calc.auto" => {
                let mut settings = model.calculation_settings();
                settings.mode = if args[0] == true {
                    CalculationMode::Automatic
                } else {
                    CalculationMode::Manual
                };
                self.change(expected, |tx, _| Ok(tx.set_calculation_settings(settings)?))
            }
            "op.calc.now" | "op.calc.all" => {
                let command = if name.ends_with("now") {
                    Command::Recalculate
                } else {
                    Command::Full
                };
                let report = self.calc.calculate(&self.doc, expected, command, CONTEXT)?;
                if report.failures.is_empty() {
                    Ok(())
                } else {
                    Err(broken(report.failures))
                }
            }
            "op.chart.insert" => {
                let made = chart(model, self.active, &args[0], &object(&args[2])?)?;
                let mut id = None;
                self.change(expected, |tx, _| {
                    id = Some(tx.insert(Object::Chart(made))?);
                    Ok(())
                })?;
                self.chart = id;
                self.pick_chart()
            }
            "op.chart.change" => {
                let id = self.chart.ok_or_else(|| missing("chart"))?;
                let made = chart(model, self.active, &args[1], &object(&args[4])?)?;
                self.change(expected, |tx, _| Ok(tx.replace(id, Object::Chart(made))?))
            }
            "op.macro.apply" => {
                let spec = object(&args[0])?;
                let mut view = GridView::new(800, 600, 1., 1.)?;
                view.selection = self.selection.clone();
                let seen = script::capture(&base, self.active, &view).map_err(script_stop)?;
                if self.captured(&seen)? != spec["snapshot"] {
                    return Err(broken("the script saw other cells"));
                }
                let mut writes = Vec::new();
                for write in list(&spec["writes"])? {
                    let value = text(&write["value"])?;
                    let value = match text(&write["kind"])? {
                        "text" => CalculatedValue::Text(value.into()),
                        "number" => CalculatedValue::Number(value.parse().map_err(broken)?),
                        other => return Err(broken(other)),
                    };
                    writes.push((int(&write["index"])?, value));
                }
                let batch = script::Batch {
                    writes,
                    header_bold: spec["bold"].as_bool(),
                    autofit: spec["autofit"] == true,
                };
                let mut fonts = Fonts::default();
                fonts.add_embedded(LATN.into()).map_err(broken)?;
                let style = TextStyle {
                    families: vec!["EOC-Latn".into()],
                    ..TextStyle::default()
                };
                seen.apply(&self.doc, self.active, &view, &batch, &mut fonts, &style)
                    .map_err(script_stop)?;
                Ok(())
            }
            "op.pivot.make" => {
                let layout = pivot_layout(model, self.active, &object(&args[0])?)?;
                pivot::create(&self.doc, &base, layout)?;
                Ok(())
            }
            "op.pivot.refresh" | "op.pivot.delete" => {
                let anchor = self.first()?;
                // An outdated host still holds the snapshot it last saw.
                let seen = if expected == base.version() {
                    base.clone()
                } else {
                    self.doc.checked_snapshot(expected)?
                };
                if name.ends_with("refresh") {
                    pivot::refresh(&self.doc, &seen, anchor)?;
                } else {
                    pivot::delete(&self.doc, &seen, anchor)?;
                }
                Ok(())
            }
            _ => self.edit(name, args, expected),
        }
    }

    fn edit(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let (rows, columns) = match &self.selection {
            Some(_) => spans(self.selected()?),
            None => (0..1, 0..1),
        };
        let tracks = self.tracks.clone();
        let resize = |axis, at, op| {
            self.change(expected, |tx, id| {
                Ok(edit::resize(tx, id, axis, at, 1, op)?)
            })
        };
        let emu = |value: &Value| -> Step<u64> { Ok(int::<u64>(value)? * MM100 as u64) };
        match name {
            "op.cell.enter" | "op.cell.set" => {
                let (at, value) = if name.ends_with("enter") {
                    (self.first()?, &args[0])
                } else {
                    (self.cell(text(&args[0])?)?, &args[1])
                };
                let value = content(value)?;
                self.change(expected, |tx, _| Ok(edit::set_value(tx, at, value)?))
            }
            "op.structure" => {
                if args[0] != "rows.insert" {
                    return Err(broken(&args[0]));
                }
                let range = locate(self.snapshot()?.model(), self.active, text(&args[1])?)?;
                self.change(expected, |tx, _| {
                    Ok(edit::resize(
                        tx,
                        range.table,
                        Axis::Rows,
                        range.first_row,
                        range.row_count,
                        Resize::Insert,
                    )?)
                })
            }
            "op.rows.insert_above" => resize(Axis::Rows, rows.start, Resize::Insert),
            "op.rows.insert_below" => resize(Axis::Rows, rows.end, Resize::Insert),
            "op.columns.insert_before" => resize(Axis::Columns, columns.start, Resize::Insert),
            "op.columns.insert_after" => resize(Axis::Columns, columns.end, Resize::Insert),
            "op.rows.delete" => resize(Axis::Rows, rows.start, Resize::Delete),
            "op.columns.delete" => resize(Axis::Columns, columns.start, Resize::Delete),
            "op.cells.insert" | "op.cells.delete" => {
                let at = self.first()?;
                let insert = name.ends_with("insert");
                if args[0] != if insert { "V" } else { "L" } {
                    return Err(broken(&args[0]));
                }
                // Everything below or to the right of the cell moves by one.
                self.change(expected, |tx, id| {
                    let sheet = table(tx.model(), id)?;
                    let cells = sheet.occupied(0..sheet.rows(), 0..sheet.columns());
                    let (mut from, mut to) = (at, at);
                    let mut source = CellRange {
                        table: id,
                        first_row: at.row,
                        first_column: at.column,
                        row_count: 1,
                        column_count: 1,
                    };
                    if insert {
                        let last = cells.filter(|c| c.1 == at.column).map(|c| c.0).max();
                        source.row_count = last.unwrap_or(at.row) - at.row + 1;
                        to.row += 1;
                    } else {
                        let last = cells.filter(|c| c.0 == at.row).map(|c| c.1).max();
                        from.column += 1;
                        source.first_column = from.column;
                        source.column_count = last.unwrap_or(from.column) - at.column;
                    }
                    Ok(remap::move_range(tx, source, to)?)
                })
            }
            "op.cells.merge" => {
                let range = self.selected()?;
                self.change(expected, |tx, _| Ok(edit::merge(tx, range)?))
            }
            "op.cells.split" => {
                let at = self.first()?;
                self.change(expected, |tx, _| Ok(edit::split(tx, at)?))
            }
            "op.cells.clear" => self.change(expected, |tx, id| {
                for row in rows.clone() {
                    for column in columns.clone() {
                        let at = CellAddress {
                            table: id,
                            row,
                            column,
                        };
                        edit::set_value(tx, at, CellValue::Blank)?;
                    }
                }
                Ok(())
            }),
            "op.view.freeze" => {
                self.configure(expected, |grid| grid.freeze(rows.start, columns.start))
            }
            "op.view.freeze_row" => self.configure(expected, |grid| grid.freeze(1, 0)),
            "op.view.freeze_col" => self.configure(expected, |grid| grid.freeze(0, 1)),
            "op.rows.hide" => self.configure(expected, |grid| grid.rows.set_hidden(rows, true)),
            "op.rows.show" => self.configure(expected, |grid| grid.rows.set_hidden(rows, false)),
            "op.columns.hide" => {
                self.configure(expected, |grid| grid.columns.set_hidden(columns, true))
            }
            "op.columns.show" => {
                self.configure(expected, |grid| grid.columns.set_hidden(columns, false))
            }
            "op.rows.height" => {
                let size = emu(&args[0])?;
                self.configure(expected, |grid| grid.rows.set_size(tracks, Some(size)))
            }
            "op.columns.width" => {
                let size = emu(&args[0])?;
                self.configure(expected, |grid| grid.columns.set_size(tracks, Some(size)))
            }
            "op.align.left"
            | "op.align.center"
            | "op.align.right"
            | "op.align.justify"
            | "op.align.top"
            | "op.align.middle"
            | "op.align.bottom"
            | "op.cells.borders_all"
            | "op.cells.borders_outer"
            | "op.cells.borders_none" => self.paint(name, expected),
            "op.link.remove" => self.unlink(expected),
            "op.sparkline" => self.spark(args, expected),
            "op.number.inc_decimals" | "op.number.dec_decimals" => {
                let source = self.doc.checked_snapshot(expected)?;
                let more = name.contains("inc");
                let (range, at) = (self.selected()?, self.first()?);
                edit::change_decimals(&self.doc, &source, range, at, more, None)?;
                Ok(())
            }
            "op.fill.auto" => {
                let (source, last) = (self.selected()?, self.cell(text(&args[0])?)?);
                let whole = CellRange {
                    row_count: last.row + 1 - source.first_row,
                    column_count: last.column + 1 - source.first_column,
                    ..source
                };
                self.change(expected, |tx, _| {
                    Ok(organize::extend(tx, source, whole, LIMIT)?)
                })?;
                self.select(&range_name(spans(whole).0, spans(whole).1))
            }
            "op.cells.wrap" => self.configure(expected, |grid| grid.set_wrap(rows, columns, true)),
            "op.cells.lock" => {
                let locked = args[0].as_bool().ok_or_else(|| broken("lock"))?;
                self.configure(expected, |grid| grid.set_locked(rows, columns, locked))
            }
            "op.outline.group" => {
                self.configure(expected, |grid| grid.rows.set_group(rows, Some(false)))
            }
            "op.outline.ungroup" => {
                self.configure(expected, |grid| grid.rows.set_group(rows, None))
            }
            "op.outline.hide" => {
                self.configure(expected, |grid| grid.rows.set_group(rows, Some(true)))
            }
            "op.outline.show" => {
                self.configure(expected, |grid| grid.rows.set_group(rows, Some(false)))
            }
            "op.outline.clear" => self.configure(expected, |grid| {
                let all: Vec<_> = grid.rows.groups().map(|(range, _)| range).collect();
                all.into_iter()
                    .try_for_each(|range| grid.rows.set_group(range, None))
            }),
            "op.number.general" | "op.number.decimal" | "op.number.currency"
            | "op.number.percent" | "op.number.date" | "op.number.code" => {
                let at = self.first()?;
                let code = match name.rsplit('.').next() {
                    Some("code") => text(&args[0])?,
                    Some(kind) => {
                        let kind = if kind == "decimal" { "number" } else { kind };
                        FORMATS
                            .iter()
                            .find(|f| f.0 == kind)
                            .ok_or_else(|| broken(kind))?
                            .1
                    }
                    None => return Err(broken(name)),
                };
                self.change(expected, |tx, _| {
                    Ok(edit::set_number_format(tx, at, Some(code.into()))?)
                })
            }
            _ => self.organize(name, args, expected),
        }
    }

    fn organize(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let paste = |paste, transpose| PasteOptions {
            paste,
            transpose,
            skip_blanks: false,
        };
        let one = |row, column| CellRange {
            table: self.active,
            first_row: row,
            first_column: column,
            row_count: 1,
            column_count: 1,
        };
        match name {
            "op.data.sort" => {
                let mut range = self.selected()?;
                if args[0] == true {
                    range.first_row += 1;
                    range.row_count -= 1;
                }
                let mut keys = Vec::new();
                for pair in args[1..].chunks(2) {
                    let column: u32 = int(&pair[0])?;
                    if column != 0 {
                        keys.push(SortKey {
                            column: column - 1,
                            descending: pair[1] != true,
                        });
                    }
                }
                self.change(expected, |tx, _| Ok(remap::sort_rows(tx, range, &keys)?))
            }
            "op.table.rename" => {
                let old = text(&args[0])?;
                self.change(expected, |tx, _| {
                    let (sheet, id) = tx
                        .model()
                        .structured_table(old)
                        .map(|(sheet, item)| (sheet, item.id))
                        .ok_or_else(|| missing(old))?;
                    Ok(structured::rename(tx, sheet, id, text(&args[1])?)?)
                })
            }
            "op.data.autofilter" | "op.data.filter" => {
                let base = self.doc.checked_snapshot(expected)?;
                let mut criteria = Vec::new();
                if name.ends_with(".filter") {
                    for item in list(&object(&args[0])?["conditions"])? {
                        criteria.push(condition(item)?);
                    }
                }
                // A selection of one cell stands for the list around it.
                let picked = self.selected()?;
                let range = if picked.row_count > 1 {
                    picked
                } else {
                    self.region()?
                };
                organize::apply_filter(&self.doc, &base, range, criteria)?;
                Ok(())
            }
            "op.data.unfilter" => {
                let base = self.doc.checked_snapshot(expected)?;
                let sheet = table(base.model(), self.active)?;
                let [filter] = sheet.filters() else {
                    return Err(missing("filter"));
                };
                let range = CellRange {
                    table: self.active,
                    first_row: filter.rows.start,
                    first_column: filter.columns.start,
                    row_count: filter.rows.len() as u32,
                    column_count: filter.columns.len() as u32,
                };
                organize::apply_filter(&self.doc, &base, range, Vec::new())?;
                Ok(())
            }
            "op.data.dedupe" => {
                let base = self.doc.checked_snapshot(expected)?;
                let [first_column, first_row, last_column, last_row]: [u32; 4] =
                    serde_json::from_value(json!(args[3..7])).map_err(|_| broken("area"))?;
                let range = CellRange {
                    table: self.active,
                    first_row,
                    first_column,
                    row_count: last_row - first_row + 1,
                    column_count: last_column - first_column + 1,
                };
                let columns: Vec<u32> = (0..range.column_count).collect();
                let header = args[1] == true;
                organize::remove_duplicates(&self.doc, &base, range, &columns, header, LIMIT)?;
                Ok(())
            }
            "op.data.columns" => {
                let base = self.doc.checked_snapshot(expected)?;
                let mut codes = text(&args[0])?.split(',').map(str::parse::<u8>);
                let (Some(Ok(delimiter)), Some(Ok(quote))) = (codes.next(), codes.next()) else {
                    return Err(broken("separator"));
                };
                let options = SplitOptions {
                    delimiter: delimiter.into(),
                    quote: Some(quote.into()),
                    overwrite: false,
                };
                let (range, to) = (self.selected()?, self.first()?);
                organize::split_columns(&self.doc, &base, range, to, options, LIMIT)?;
                Ok(())
            }
            "op.paste.values" => self.paste(expected, one(1, 4), paste(Paste::Values, false)),
            "op.paste.formulas" => self.paste(expected, one(1, 4), paste(Paste::Formulas, false)),
            "op.paste.formats" => self.paste(expected, one(0, 0), paste(Paste::Formats, false)),
            "op.paste.transpose" => {
                let from = CellRange {
                    column_count: 2,
                    ..one(0, 0)
                };
                self.paste(expected, from, paste(Paste::Formulas, true))
            }
            "op.rules.validation" => {
                let spec = object(&args[0])?;
                if spec["type"] != "list" || spec["errorStyle"] != "stop" {
                    return Err(broken(&spec["type"]));
                }
                let flag = |key: &str| spec[key].as_bool().ok_or_else(|| broken(key));
                let mut items = Vec::new();
                for item in list(&spec["list"])? {
                    items.push(text(item)?);
                }
                let rule = ValidationRule {
                    kind: ValidationKind::List,
                    allow_blank: flag("ignoreBlank")?,
                    show_dropdown: flag("dropdown")?,
                    show_input: flag("showInput")?,
                    show_error: flag("showError")?,
                    severity: ValidationSeverity::Stop,
                    ..ValidationRule::default()
                };
                let source = format!("=\"{}\"", items.join(","));
                let rule = SheetRule::validation(self.selected()?, rule, vec![source]);
                self.change(expected, |tx, _| {
                    rules::insert(tx, rule)?;
                    Ok(())
                })
            }
            "op.print.area" => {
                let base = self.snapshot()?;
                let place = |source: &Value| locate(base.model(), self.active, text(source)?);
                let [area, rows, columns] = [place(&args[0])?, place(&args[1])?, place(&args[2])?];
                self.print(expected, |settings| {
                    let (r, c) = spans(area);
                    settings.areas = vec![PrintArea {
                        rows: r,
                        columns: c,
                    }];
                    settings.repeat_rows = Some(spans(rows).0);
                    settings.repeat_columns = Some(spans(columns).1);
                    Ok(())
                })
            }
            "op.page.setup" => {
                let spec = object(&args[0])?;
                self.print(expected, |settings| {
                    settings.orientation = if spec["landscape"] == true {
                        Orientation::Landscape
                    } else {
                        Orientation::Portrait
                    };
                    settings.scale = if spec["scale"].is_null() {
                        PrintScale::Fit {
                            width: int(&spec["fit"][0])?,
                            height: int(&spec["fit"][1])?,
                        }
                    } else {
                        PrintScale::Percent(int(&spec["scale"])?)
                    };
                    Ok(())
                })
            }
            "op.break.row"
            | "op.break.row_remove"
            | "op.break.column"
            | "op.break.column_remove" => {
                let at = self.first()?;
                self.print(expected, |settings| {
                    let (breaks, at) = if name.contains("row") {
                        (&mut settings.row_breaks, at.row)
                    } else {
                        (&mut settings.column_breaks, at.column)
                    };
                    match (breaks.binary_search(&at), name.ends_with("remove")) {
                        (Ok(index), true) => {
                            breaks.remove(index);
                        }
                        (Err(index), false) => breaks.insert(index, at),
                        _ => return Err(missing("break")),
                    }
                    Ok(())
                })
            }
            _ => Err(broken(("command", name))),
        }
    }
}

/// Everything that `before` says about the sheets, set on a model that has no history.
fn build(before: &Value) -> Step<(Model, ObjectId)> {
    let mut names: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    };
    let field = |key: &str| before.get(key).and_then(Value::as_object);
    if let Some(sheets) = before["sheets"].as_array() {
        for name in sheets {
            add(text(name)?);
        }
    } else {
        add(before["sheet"].as_str().unwrap_or("S"));
        for key in ["cells", "values", "results", "frozen"] {
            for address in field(key).into_iter().flatten().map(|(k, _)| k) {
                if let Some((sheet, _)) = address.split_once('!') {
                    add(sheet);
                } else if key == "frozen" {
                    add(address);
                }
            }
        }
        for name in field("names").into_iter().flatten().map(|(k, _)| k) {
            add(name.split(':').next().unwrap_or(name));
        }
    }
    let mut model = Model::default();
    for name in &names {
        let id = model.insert(Object::Table(Table::new(
            WORKSHEET_ROWS,
            WORKSHEET_COLUMNS,
        )?))?;
        let hidden = before["hidden"]
            .as_array()
            .is_some_and(|list| list.iter().any(|n| n == name));
        model.set_sheet(
            id,
            Worksheet {
                name: name.clone(),
                visibility: if hidden {
                    SheetVisibility::Hidden
                } else {
                    SheetVisibility::Visible
                },
                protection: SheetProtection::None,
            },
        )?;
    }
    let active = before["active"]
        .as_str()
        .or(before["sheet"].as_str())
        .unwrap_or(&names[0]);
    let active = model.sheet_by_name(active).ok_or_else(|| missing(active))?;
    Ok((model, active))
}

fn edit_table(model: &mut Model, id: ObjectId, apply: impl FnOnce(&mut Table) -> Step) -> Step {
    let mut sheet = table(model, id)?.clone();
    apply(&mut sheet)?;
    Ok(model.replace(id, Object::Table(sheet))?)
}

fn put(model: &mut Model, home: ObjectId, address: &str, value: &Value) -> Step {
    let at = locate(model, home, address)?;
    let value = content(value)?;
    edit_table(model, at.table, |sheet| {
        Ok(sheet.set_value(at.first_row, at.first_column, value)?)
    })
}

fn fill(model: &mut Model, id: ObjectId, first: (u32, u32), rows: &Value) -> Step {
    let mut values = Vec::new();
    for (r, row) in list(rows)?.iter().enumerate() {
        for (c, value) in list(row)?.iter().enumerate() {
            values.push((first.0 + r as u32, first.1 + c as u32, content(value)?));
        }
    }
    edit_table(model, id, |sheet| {
        for (row, column, value) in values {
            sheet.set_value(row, column, value)?;
        }
        Ok(())
    })
}

/// Settings of the active sheet that the grid, the print layout and the outline keep.
fn furnish(model: &mut Model, id: ObjectId, before: &Value, selection: Option<CellRange>) -> Step {
    let code = match (
        before["number_format"].as_str(),
        before["format_code"].as_str(),
    ) {
        (Some(kind), _) => Some(
            FORMATS
                .iter()
                .find(|f| f.0 == kind)
                .ok_or_else(|| broken(kind))?
                .1,
        ),
        (None, code) => code,
    };
    let places = before["decimals"].as_u64();
    let places = places.map(|places| format!("0.{}", "0".repeat(places as usize)));
    let code = code.or(places.as_deref());
    let numbers = |key: &str| -> Step<Vec<u32>> {
        match before[key].as_array() {
            Some(list) => list.iter().map(|n| Ok(int::<u32>(n)? - 1)).collect(),
            None => Ok(Vec::new()),
        }
    };
    let merged = match before["merged"].as_array() {
        Some(items) => items
            .iter()
            .map(|item| locate(model, id, text(item)?))
            .collect::<Step<Vec<_>>>()?,
        None => Vec::new(),
    };
    let mut groups = Vec::new();
    for item in before["row_groups"].as_array().into_iter().flatten() {
        groups.push(spans(locate(model, id, text(item)?)?).0);
    }
    let collapsed = !groups.is_empty()
        && before["hidden_rows"]
            .as_array()
            .is_some_and(|h| !h.is_empty());
    let query = &before["query"];
    let hidden_rows = if groups.is_empty() && query.is_null() {
        numbers("hidden_rows")?
    } else {
        Vec::new()
    };
    let mut hidden_columns = Vec::new();
    for name in before["hidden_columns"].as_array().into_iter().flatten() {
        let name = text(name)?;
        hidden_columns.push(spans(locate(model, id, &format!("{name}:{name}"))?).1);
    }
    let sizes = [("height_mm100", true), ("width_mm100", false)];
    let tracks = |rows: bool| -> Step<Range<u32>> {
        if let Some(index) = before[if rows { "rows" } else { "columns" }].get(0)
            && index.is_number()
        {
            let index: u32 = int(index)?;
            return Ok(index - 1..index);
        }
        let area = selection.ok_or_else(|| broken("tracks"))?;
        let (r, c) = spans(area);
        Ok(if rows { r } else { c })
    };
    let (row_breaks, column_breaks) = (numbers("row_breaks")?, numbers("column_breaks")?);
    edit_table(model, id, |sheet| {
        for area in &merged {
            sheet.merge(
                area.first_row,
                area.first_column,
                area.row_count,
                area.column_count,
            )?;
        }
        if let (Some(code), Some(area)) = (code, selection) {
            sheet.set_number_format(area.first_row, area.first_column, Some(code.into()))?;
        }
        let mut settings = sheet.print_settings().clone();
        settings.row_breaks = row_breaks;
        settings.column_breaks = column_breaks;
        if let Some(percent) = before["scale"].as_i64() {
            settings.scale = PrintScale::Percent(percent as u16);
        }
        sheet.set_print_settings(settings)?;
        let grid = sheet.grid_mut();
        for row in hidden_rows {
            grid.rows.set_hidden(row..row + 1, true)?;
        }
        for columns in hidden_columns {
            grid.columns.set_hidden(columns, true)?;
        }
        for range in groups {
            grid.rows.set_group(range, Some(collapsed))?;
        }
        for (key, rows) in sizes {
            let size = match &before[key] {
                Value::Array(all) => all.first().and_then(Value::as_u64),
                value => value.as_u64(),
            };
            if let Some(size) = size {
                let range = if key == "width_mm100" && before["wrap"].is_boolean() {
                    1..2
                } else {
                    tracks(rows)?
                };
                let axis = if rows {
                    &mut grid.rows
                } else {
                    &mut grid.columns
                };
                axis.set_size(range, Some(size * MM100 as u64))?;
            }
        }
        Ok(())
    })
}

/// A read-only document cannot be edited, so the report is made elsewhere and moved over.
fn install_report(model: &mut Model, id: ObjectId, before: &Value) -> Step {
    let scratch = workbook::new_workbook()?;
    let base = scratch.snapshot()?;
    let own = base.model().order()[0];
    let source = table(model, id)?.clone();
    let name = model
        .sheet(id)
        .ok_or_else(|| missing("sheet"))?
        .name
        .clone();
    // The report was made while B2 still had its old value.
    let (now, old) = (source.value(1, 1), content(&before["B2_before"])?);
    let filled = scratch.edit(base.version(), |tx| {
        let mut source = source;
        source
            .set_value(1, 1, old)
            .map_err(|_| eoc::model::ModelError::InvalidLocation)?;
        workbook::rename_sheet(tx, own, &name)?;
        tx.replace(own, Object::Table(source))
    })?;
    let layout = pivot_layout(filled.model(), own, &before["pivot"])?;
    let made = pivot::create(&scratch, &filled, layout)?;
    let mut sheet = table(made.model(), own)?.clone();
    sheet.set_value(1, 1, now)?;
    let mut reports = sheet.pivots().to_vec();
    for report in &mut reports {
        report.layout.source.table = id;
        report.layout.anchor.table = id;
        report.output.table = id;
    }
    sheet.set_pivots(reports)?;
    Ok(model.replace(id, Object::Table(sheet))?)
}

impl Stage for Sheet {
    fn given(_: &str, key: &str) -> bool {
        matches!(
            key,
            "app"
                | "revision"
                | "protection"
                | "protected_range"
                | "copy"
                | "page_style"
                | "B2_before"
                | "undo_depth"
                | "sheet_index"
                | "authorized"
        )
    }

    fn open(before: &Value, read_only: bool) -> Step<Self> {
        let (mut model, active) = build(before)?;
        for key in [
            "cell",
            "cells",
            "values",
            "formula",
            "anchor",
            "source",
            "destination",
        ] {
            for (address, value) in before[key].as_object().into_iter().flatten() {
                if !matches!(address.as_str(), "bold" | "formula") {
                    put(&mut model, active, address, value)?;
                }
            }
        }
        for key in ["A5", "E1"] {
            if !before[key].is_null() {
                put(&mut model, active, key, &before[key])?;
            }
        }
        for key in ["rows", "source_rows"] {
            if before[key].get(0).is_some_and(Value::is_array) {
                fill(&mut model, active, (0, 0), &before[key])?;
            }
        }
        for (key, value) in before["dirty_formulas"].as_object().into_iter().flatten() {
            put(&mut model, active, key, value)?;
        }
        let selection = match before["selection"]
            .as_str()
            .or(before["cursor"].as_str())
            .or(before["cell"].as_str())
        {
            Some(address) => Some(locate(&model, active, address)?),
            None => None,
        };
        let selection = match before["snapshot"]["range"].as_str() {
            Some(area) => {
                for (n, cell) in list(&before["snapshot"]["cells"])?.iter().enumerate() {
                    let value = match cell["formula"].as_str() {
                        Some(source) => json!(source),
                        None => cell["value"].clone(),
                    };
                    put(&mut model, active, &cell_name(0, n as u32), &value)?;
                }
                Some(locate(&model, active, area)?)
            }
            None => selection,
        };
        if let Some(area) = selection {
            let at = cell_name(area.first_row, area.first_column);
            if !before["value"].is_null() {
                put(&mut model, active, &at, &before["value"])?;
            }
        }
        if let (Some(note), Some(area)) = (before["note"].as_str(), selection) {
            model.record_cell_note(
                Comment {
                    target: CommentTarget::Cell(CellAddress {
                        table: active,
                        row: area.first_row,
                        column: area.first_column,
                    }),
                    author: "A".into(),
                    created_unix_ms: 0,
                    text: note.into(),
                },
                before["visible"] == true,
            )?;
        }
        furnish(&mut model, active, before, selection)?;
        cells::extras(&mut model, active, before, selection)?;
        for (key, value) in before["names"].as_object().into_iter().flatten() {
            let (sheet, name) = key.split_once(':').ok_or_else(|| broken(key))?;
            let sheet = model.sheet_by_name(sheet).ok_or_else(|| missing(key))?;
            model.set_defined_name(eoc::model::DefinedName {
                sheet: Some(sheet),
                name: name.into(),
                formula: format!("={}", text(value)?),
            })?;
        }
        if before["automatic"] == false {
            let mut settings = model.calculation_settings();
            settings.mode = CalculationMode::Manual;
            model.set_calculation_settings(settings)?;
        }
        if let Some((_, to)) = before["source"]
            .as_object()
            .zip(before["destination"].as_object())
            && to.contains_key("bold")
        {
            edit_table(&mut model, active, |sheet| {
                Ok(sheet.grid_mut().set_bold(0..1, 0..1, true)?)
            })?;
        }
        if before["locked"].is_array() {
            return Err(broken("sheet password"));
        }
        let mut session = Session::default();
        let (doc, view) = if read_only {
            if before["pivot"].is_object() {
                install_report(&mut model, active, before)?;
            }
            (Arc::new(Document::new_read_only(model)?), None)
        } else {
            let id = session.add_document(model, None)?;
            let size = std::num::NonZeroU64::MIN.saturating_add(9_143_999);
            let layout = Layout {
                content_width_emu: size,
                content_height_emu: size,
            };
            let view = session.attach_view(id, layout)?;
            (session.shared_document(id)?, Some(view))
        };
        let mut stage = Self {
            session,
            doc,
            view,
            calc: Calculator::default(),
            active,
            selection: None,
            tracks: 0..0,
            chart: None,
        };
        if !read_only {
            stage.prepare(before)?;
        }
        stage.dress(before, selection)?;
        // Protection comes last, because it would refuse the setup.
        let area = before["protected_range"].as_str();
        if before["protection"]["enabled"] == true || area.is_some() {
            let base = stage.snapshot()?;
            let area = match area {
                Some(area) => Some(spans(locate(base.model(), active, area)?)),
                None => None,
            };
            stage.change(base.version(), |tx, id| {
                if let Some((rows, columns)) = area {
                    edit::configure(tx, id, |grid| {
                        grid.set_locked(0..WORKSHEET_ROWS, 0..WORKSHEET_COLUMNS, false)?;
                        grid.set_locked(rows, columns, true)
                    })?;
                }
                Ok(workbook::protect_sheet(tx, id, true)?)
            })?;
        }
        if let Some(area) = selection {
            let (rows, columns) = spans(area);
            stage.select(&range_name(rows.clone(), columns.clone()))?;
            stage.tracks = if before["width_mm100"].is_null() {
                rows
            } else {
                columns
            };
        }
        for key in ["rows", "columns"] {
            if let Some(index) = before[key].get(0).filter(|n| n.is_number()) {
                let index: u32 = int(index)?;
                stage.tracks = index - 1..index;
            }
        }
        stage.settle()?;
        Ok(stage)
    }

    fn document(&self) -> &Document {
        &self.doc
    }

    fn act(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        match name {
            "op.cell.goto" => return self.select(text(&args[0])?),
            "op.select.column" | "op.select.row" => {
                let at: u32 = int(&args[0])?;
                let base = self.snapshot()?;
                let sheet = table(base.model(), self.active)?;
                let (from, to) = if name.ends_with("column") {
                    ((0, at), (sheet.rows() - 1, at))
                } else {
                    ((at, 0), (at, sheet.columns() - 1))
                };
                self.selection = Some(Selection::new(sheet, from, to)?);
                return Ok(());
            }
            _ => {}
        }
        self.arrange(name, args, expected)?;
        self.settle()
    }

    fn read(&mut self, name: &str, key: &str, like: &Value) -> Step<Option<Value>> {
        self.look(name, key, like)
    }
}

impl Sheet {
    /// State that only commands can create: tables, filters, pivot reports, charts and old results.
    fn prepare(&mut self, before: &Value) -> Step {
        let base = self.snapshot()?;
        let mut version = base.version();
        if let Some(tables) = before["tables"].as_object() {
            let headers = before["headers"].clone();
            let values = before["values"].clone();
            let formula = before["formula"].clone();
            self.change(version, |tx, id| {
                for (name, area) in tables {
                    let area = locate(tx.model(), id, text(area)?)?;
                    for (n, header) in list(&headers)?.iter().enumerate() {
                        let at = CellAddress {
                            table: id,
                            row: area.first_row,
                            column: area.first_column + n as u32,
                        };
                        edit::set_value(tx, at, content(header)?)?;
                    }
                    structured::create(tx, area, name)?;
                }
                for (n, value) in list(&values)?.iter().enumerate() {
                    let at = CellAddress {
                        table: id,
                        row: 1 + n as u32,
                        column: 1,
                    };
                    edit::set_value(tx, at, content(value)?)?;
                }
                let at = CellAddress {
                    table: id,
                    row: 0,
                    column: 3,
                };
                Ok(edit::set_value(tx, at, content(&formula)?)?)
            })?;
            version = self.snapshot()?.version();
        }
        let filtered = before["autofilter"].is_string() || before["query"].is_object();
        if filtered {
            let mut criteria = Vec::new();
            for item in before["query"]["conditions"]
                .as_array()
                .into_iter()
                .flatten()
            {
                criteria.push(condition(item)?);
            }
            let base = self.doc.checked_snapshot(version)?;
            organize::apply_filter(&self.doc, &base, self.region()?, criteria)?;
        }
        if before["pivot"].is_object() {
            let base = self.snapshot()?;
            let layout = pivot_layout(base.model(), self.active, &before["pivot"])?;
            // The report was made while B2 still had its old value.
            let at = self.cell("B2")?;
            let current = table(base.model(), at.table)?.value(at.row, at.column);
            let old = content(&before["B2_before"])?;
            self.change(base.version(), |tx, _| Ok(edit::set_value(tx, at, old)?))?;
            pivot::create(&self.doc, &self.snapshot()?, layout)?;
            self.change(self.snapshot()?.version(), |tx, _| {
                Ok(edit::set_value(tx, at, current)?)
            })?;
        }
        if before["chart"].is_object() {
            let base = self.snapshot()?;
            let made = chart(
                base.model(),
                self.active,
                &before["range"],
                &before["chart"],
            )?;
            let mut id = None;
            self.change(base.version(), |tx, _| {
                id = Some(tx.insert(Object::Chart(made))?);
                Ok(())
            })?;
            self.chart = id;
            self.pick_chart()?;
        }
        // Results of an earlier input stay visible while calculation is manual.
        let earlier = if before["dirty_formulas"].is_object() {
            Some("A1")
        } else if before["results"].is_object() {
            Some("S!A1")
        } else {
            None
        };
        if let Some(address) = earlier {
            let at = self.cell(address)?;
            let base = self.snapshot()?;
            let now = table(base.model(), at.table)?.value(at.row, at.column);
            self.change(base.version(), |tx, _| {
                Ok(edit::set_value(tx, at, CellValue::Number(2.))?)
            })?;
            let version = self.snapshot()?.version();
            self.calc
                .calculate(&self.doc, version, Command::Full, CONTEXT)?;
            self.change(self.snapshot()?.version(), |tx, _| {
                Ok(edit::set_value(tx, at, now)?)
            })?;
        }
        Ok(())
    }
}
