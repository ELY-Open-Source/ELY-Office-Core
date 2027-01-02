use super::*;

impl Sheet {
    pub(super) fn look(&mut self, name: &str, key: &str, like: &Value) -> Step<Option<Value>> {
        self.settle()?;
        let snapshot = self.snapshot()?;
        let model = snapshot.model();
        let sheet = table(model, self.active)?;
        let title = |id: ObjectId| model.sheet(id).map(|s| s.name.clone());
        let hidden = |id: ObjectId| {
            model
                .sheet(id)
                .is_some_and(|s| s.visibility != SheetVisibility::Visible)
        };
        let filter = sheet.filters().first();
        Ok(Some(match key {
            "sheets" => json!(
                model
                    .order()
                    .iter()
                    .filter_map(|id| title(*id))
                    .collect::<Vec<_>>()
            ),
            "hidden" => json!(
                model
                    .order()
                    .iter()
                    .filter(|id| hidden(**id))
                    .filter_map(|id| title(*id))
                    .collect::<Vec<_>>()
            ),
            "active" | "sheet" => json!(title(self.active)),
            "empty" => {
                let id = model
                    .sheet_by_name(text(like)?)
                    .ok_or_else(|| missing("sheet"))?;
                let used = table(model, id)?.cells().next().is_some();
                if used { Value::Null } else { like.clone() }
            }
            "cell" if like.is_string() => {
                let at = self.cell(text(like)?)?;
                let used = table(model, at.table)?.value(at.row, at.column) != CellValue::Blank;
                if used { like.clone() } else { Value::Null }
            }
            "cell" | "cells" | "anchor" | "source" if like.is_object() => {
                let mut like = like.clone();
                let bold = like.as_object_mut().and_then(|map| map.remove("bold"));
                let mut seen = self.map(&like, |at, want| self.content(at, want))?;
                if bold.is_some() {
                    seen["bold"] = json!(sheet.grid().is_some_and(|g| g.is_bold(0, 0)));
                }
                seen
            }
            "destination" => {
                let map = like.as_object().ok_or_else(|| broken(key))?;
                let at = self.first()?;
                let mut seen = Map::new();
                for (part, want) in map {
                    let value = match part.as_str() {
                        "formula" => json!(sheet.formula(at.row, at.column)),
                        "result" => self.result(at)?,
                        "bold" => {
                            json!(sheet.grid().is_some_and(|g| g.is_bold(at.row, at.column)))
                        }
                        address => self.content(self.cell(address)?, want)?,
                    };
                    seen.insert(part.clone(), value);
                }
                Value::Object(seen)
            }
            "reference" => self.map(like, |at, _| {
                let sheet = table(model, at.table)?;
                let source = sheet
                    .formula(at.row, at.column)
                    .and_then(|source| source.strip_prefix('='))
                    .ok_or_else(|| missing("formula"))?;
                let (rows, columns) = spans(locate(model, at.table, source)?);
                let parsed = formula::parse(&format!("={source}"))?;
                let name = parsed.references()[0].sheet.clone().unwrap_or_default();
                Ok(json!(format!("{name}!{}", range_name(rows, columns))))
            })?,
            "formulas" => self.map(like, |at, _| {
                Ok(json!(table(model, at.table)?.formula(at.row, at.column)))
            })?,
            "dirty_formulas" => self.map(like, |at, _| {
                let waiting = snapshot.pending_formulas().any(|p| p == at);
                let source = table(model, at.table)?.formula(at.row, at.column);
                Ok(json!(source.filter(|_| waiting)))
            })?,
            "formula" if name == "op.table.rename" => json!(sheet.formula(0, 3)),
            "formula" if like.is_object() => self.map(like, |at, want| self.content(at, want))?,
            "formula" => {
                let at = self.cell("T!B2")?;
                json!(table(model, at.table)?.formula(at.row, at.column))
            }
            "result" => self.result(self.cell("T!B2")?)?,
            "values" if name == "op.fill.auto" => {
                let (rows, columns) = spans(self.selected()?);
                let at = |row| CellAddress {
                    table: self.active,
                    row,
                    column: columns.start,
                };
                json!(
                    rows.map(|row| self.result(at(row)))
                        .collect::<Step<Vec<_>>>()?
                )
            }
            "values" if name == "op.sparkline" => {
                let (rows, columns) = spans(self.region()?);
                let at = |row| CellAddress {
                    table: self.active,
                    row,
                    column: columns.start,
                };
                json!(
                    rows.map(|row| self.result(at(row)))
                        .collect::<Step<Vec<_>>>()?
                )
            }
            "values" if like.is_array() => {
                let mut seen = Vec::new();
                for row in 1..=list(like)?.len() as u32 {
                    seen.push(self.result(CellAddress {
                        table: self.active,
                        row,
                        column: 1,
                    })?);
                }
                Value::Array(seen)
            }
            "values" | "results" => self.map(like, |at, _| self.result(at))?,
            "after_write" => {
                // The host types the first value. The others only change if a calculation ran.
                let map = like.as_object().ok_or_else(|| broken(key))?;
                let (address, value) = map.iter().next().ok_or_else(|| broken(key))?;
                let (at, value) = (self.cell(address)?, content(value)?);
                self.change(snapshot.version(), |tx, _| {
                    Ok(edit::set_value(tx, at, value)?)
                })?;
                self.settle()?;
                self.map(like, |at, _| self.result(at))?
            }
            "after_B2_20" => {
                let at = self.cell("B2")?;
                self.change(snapshot.version(), |tx, _| {
                    Ok(edit::set_value(tx, at, CellValue::Number(20.))?)
                })?;
                self.settle()?;
                self.result(self.cell("D1")?)?
            }
            "automatic" => {
                json!(model.calculation_settings().mode == CalculationMode::Automatic)
            }
            "selection" => {
                let (rows, columns) = spans(self.selected()?);
                json!(range_name(rows, columns))
            }
            "cursor" => {
                let selection = self.selection.as_ref().ok_or_else(|| missing(key))?;
                json!(cell_name(selection.anchor.0, selection.anchor.1))
            }
            "merged" => json!(
                sheet
                    .merged_cells()
                    .map(|((row, column), cell)| range_name(
                        row..row + cell.row_span,
                        column..column + cell.column_span
                    ))
                    .collect::<Vec<_>>()
            ),
            "frozen_rows_cols" => match sheet.grid().map(|grid| grid.panes()) {
                Some(GridPanes::Frozen { rows, columns }) => json!([rows, columns]),
                Some(GridPanes::Normal) | None => json!([0, 0]),
                Some(GridPanes::Split { .. }) => return Err(broken("split")),
            },
            "hidden_rows" => json!(self.hidden(true)?.iter().map(|n| n + 1).collect::<Vec<_>>()),
            "visible_rows" => {
                let hidden = self.hidden(true)?;
                let rows = 0..self.region()?.row_count;
                json!(
                    rows.filter(|n| !hidden.contains(n))
                        .map(|n| n + 1)
                        .collect::<Vec<_>>()
                )
            }
            "hidden_columns" => json!(
                self.hidden(false)?
                    .into_iter()
                    .map(letters)
                    .collect::<Vec<_>>()
            ),
            "height_mm100" => self.sizes(true, MM100, like)?,
            "height_twips" => self.sizes(true, 635, like)?,
            "width_twips" => self.sizes(false, 635, like)?,
            "width_mm100" if name == "op.cells.wrap" => {
                let size = sheet.grid().and_then(|grid| grid.columns.size(1));
                json!(size.map(|emu| emu / MM100 as u64))
            }
            "width_mm100" => self.sizes(false, MM100, like)?,
            "rows" | "columns" if like.get(0).is_some_and(Value::is_number) => {
                json!([self.tracks.start + 1])
            }
            "rows" | "source_rows" => self.grid((0, 0), like)?,
            "A5" | "E1" => self.result(self.cell(key)?)?,
            "note" | "visible" => {
                let note = model.cell_comment(self.first()?);
                match (key, note) {
                    ("note", Some(id)) => json!(model.comment(id)?.text),
                    ("visible", Some(id)) => json!(model.cell_note_visible(id)?),
                    _ => Value::Null,
                }
            }
            "snapshot" => {
                let mut view = GridView::new(800, 600, 1., 1.)?;
                view.selection = self.selection.clone();
                let seen = script::capture(&snapshot, self.active, &view).map_err(script_stop)?;
                self.captured(&seen)?
            }
            "bold" => json!(sheet.grid().is_some_and(|grid| grid.is_bold(0, 0))),
            "type_A1" => match sheet.value(0, 0) {
                CellValue::Text(_) => json!("text"),
                other => return Err(broken(other)),
            },
            "autofit" => {
                // Both columns left their old width of 8 mm.
                let grid = sheet.grid().ok_or_else(|| missing("grid"))?;
                let fitted: Vec<_> = (0..64)
                    .filter(|n| {
                        grid.columns
                            .size(*n)
                            .is_some_and(|w| w != 800 * MM100 as u64)
                    })
                    .map(letters)
                    .collect();
                json!(fitted.join(":"))
            }
            "names" => {
                let mut seen = Map::new();
                for name in model.defined_names() {
                    let scope = name.sheet.and_then(title);
                    let label = scope.map_or(name.name.clone(), |s| format!("{s}:{}", name.name));
                    seen.insert(label, json!(name.formula.strip_prefix('=')));
                }
                Value::Object(seen)
            }
            "workbook_names" => {
                let mut seen = Map::new();
                for name in model.defined_names().filter(|n| n.sheet.is_none()) {
                    let area = locate(model, self.active, &name.formula[1..])?;
                    let (rows, columns) = spans(area);
                    let sheet = title(area.table).ok_or_else(|| missing("sheet"))?;
                    let cell = format!("${}${}", letters(columns.start), rows.start + 1);
                    seen.insert(name.name.clone(), json!(format!("{sheet}!{cell}")));
                }
                Value::Object(seen)
            }
            "value" if name == "op.names.define" => {
                let Some(name) = model.defined_name(None, "Rate") else {
                    return Ok(Some(Value::Null));
                };
                self.result(self.cell(&name.formula[1..])?)?
            }
            "value" => self.result(self.first()?)?,
            "number_format" => {
                let at = self.first()?;
                let code = sheet.number_format(at.row, at.column).unwrap_or("General");
                json!(FORMATS.iter().find(|f| f.1 == code).map(|f| f.0))
            }
            "format_code" => {
                let at = self.first()?;
                json!(sheet.number_format(at.row, at.column))
            }
            "url" => self.address()?,
            "display" if name == "op.link.remove" => self.result(self.first()?)?,
            "E2" if name == "op.sparkline" => self.sparkline(self.cell(key)?)?,
            "range" if name == "op.sparkline" => {
                let (rows, columns) = spans(self.region()?);
                json!(range_name(rows, columns))
            }
            "display" => {
                let at = self.first()?;
                let code = sheet.number_format(at.row, at.column).unwrap_or("General");
                let CellValue::Number(n) = sheet.value(at.row, at.column) else {
                    return Ok(None);
                };
                let parsed = format::NumberFormat::parse(code).map_err(broken)?;
                let shown = parsed
                    .render(
                        &CalculatedValue::Number(n),
                        format::Locale::EnUs,
                        format::DateSystem::Excel1900,
                    )
                    .map_err(broken)?;
                json!(shown.text)
            }
            "wrap" => {
                let at = self.first()?;
                json!(
                    sheet
                        .grid()
                        .is_some_and(|grid| grid.is_wrapped(at.row, at.column))
                )
            }
            "locked" => {
                let at = self.first()?;
                json!(
                    sheet
                        .grid()
                        .is_none_or(|grid| grid.is_locked(at.row, at.column))
                )
            }
            "tables" => {
                let mut seen = Map::new();
                for item in sheet.structured_tables() {
                    let (rows, columns) = spans(item.range(self.active));
                    seen.insert(item.name.clone(), json!(range_name(rows, columns)));
                }
                Value::Object(seen)
            }
            "headers" => json!(
                sheet.structured_tables().first().map(|t| t
                    .columns
                    .iter()
                    .map(|c| c.name.clone())
                    .collect::<Vec<_>>())
            ),
            "autofilter" => json!(filter.map(|f| range_name(f.rows.clone(), f.columns.clone()))),
            "buttons" => json!(
                filter
                    .into_iter()
                    .flat_map(|f| f
                        .columns
                        .clone()
                        .map(|column| cell_name(f.rows.start, column)))
                    .collect::<Vec<_>>()
            ),
            "conditions" | "query" => {
                let mut seen = Vec::new();
                for item in filter.into_iter().flat_map(|f| &f.criteria) {
                    let FilterCondition::Custom { first, .. } = &item.condition else {
                        return Err(broken("condition"));
                    };
                    let op = match first.operator {
                        FilterOperator::Equal => "equals",
                        _ => return Err(broken("operator")),
                    };
                    seen.push(json!({"field": item.column, "op": op, "value": first.value}));
                }
                if key == "query" {
                    json!({ "conditions": seen })
                } else {
                    json!(seen)
                }
            }
            "cleared" => {
                let (rows, columns) = spans(locate(model, self.active, text(like)?)?);
                if sheet.occupied(rows, columns).next().is_none() {
                    like.clone()
                } else {
                    Value::Null
                }
            }
            "validation" | "dropdown" | "accepted" | "refused" | "error_style" => {
                self.validation(&snapshot, key, like)?
            }
            "row_groups" => json!(
                sheet
                    .grid()
                    .into_iter()
                    .flat_map(|grid| grid.rows.groups())
                    .map(|(range, _)| format!("{}:{}", range.start + 1, range.end))
                    .collect::<Vec<_>>()
            ),
            "pivots" => json!(vec![Value::Null; sheet.pivots().len()]),
            "anchor" => {
                let anchor = pivot::get(&snapshot, self.first()?)?.layout.anchor;
                json!(cell_name(anchor.row, anchor.column))
            }
            "group_sums" => Value::Object(self.pivot_sums()?.0),
            "total" => self.pivot_sums()?.1,
            "pivot" => {
                let made = pivot_layout(model, self.active, like)?;
                let kept = &pivot::get(&snapshot, self.first()?)?.layout;
                if (&made.source, made.anchor, &made.rows, &made.values)
                    == (&kept.source, kept.anchor, &kept.rows, &kept.values)
                {
                    like.clone()
                } else {
                    Value::Null
                }
            }
            "charts" => json!(vec![
                Value::Null;
                model
                    .order()
                    .iter()
                    .filter(|id| matches!(model.object(**id), Ok(Object::Chart(_))))
                    .count()
            ]),
            "selected" | "selected_chart" => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                let hit = self.chart.is_some() && view.selection() == self.chart;
                if hit { like.clone() } else { Value::Null }
            }
            "horizontal" | "vertical" | "borders" | "outer_edges" | "inner_horizontal"
            | "inner_vertical" => self.painted(key)?,
            "decimals" => {
                let at = self.first()?;
                let code = sheet.number_format(at.row, at.column).unwrap_or("");
                json!(code.split_once('.').map_or(0, |(_, places)| places.len()))
            }
            "range" if name.starts_with("op.align.") || name == "op.fill.auto" => {
                let (rows, columns) = spans(self.selected()?);
                json!(range_name(rows, columns))
            }
            "chart" | "chart_range" | "range" if self.chart.is_some() => {
                self.chart_field(&snapshot, key)?
            }
            "areas" => {
                let settings = sheet.print_settings();
                let absolute = |row: u32, column: u32| format!("${}${}", letters(column), row + 1);
                json!(
                    settings
                        .areas
                        .iter()
                        .map(|a| format!(
                            "{}:{}",
                            absolute(a.rows.start, a.columns.start),
                            absolute(a.rows.end - 1, a.columns.end - 1)
                        ))
                        .collect::<Vec<_>>()
                )
            }
            "repeat_rows" | "repeat_cols" => {
                let settings = sheet.print_settings();
                let range = if key == "repeat_rows" {
                    &settings.repeat_rows
                } else {
                    &settings.repeat_columns
                };
                range
                    .as_ref()
                    .map_or(json!([]), |r| json!([r.start + 1, r.end]))
            }
            "row_breaks" | "column_breaks" => {
                let settings = sheet.print_settings();
                let breaks = if key == "row_breaks" {
                    &settings.row_breaks
                } else {
                    &settings.column_breaks
                };
                json!(breaks.iter().map(|n| n + 1).collect::<Vec<_>>())
            }
            "landscape" => json!(sheet.print_settings().orientation == Orientation::Landscape),
            "scale" => match sheet.print_settings().scale {
                PrintScale::Percent(n) => json!(n),
                _ => Value::Null,
            },
            "fit" => match sheet.print_settings().scale {
                PrintScale::Fit { width, height } => json!([width, height]),
                _ => Value::Null,
            },
            _ => return Ok(None),
        }))
    }
}

impl Sheet {
    fn validation(&self, snapshot: &Snapshot, key: &str, like: &Value) -> Step<Value> {
        let at = self.first()?;
        let rules = &table(snapshot.model(), at.table)?.annotations().rules;
        let rule = rules.iter().find(|r| r.kind == RuleKind::Validation);
        let test = |value: &Value| {
            rules::validate(snapshot, at, &content(value)?, &CONTEXT)
                .map_err(crate::commands::Stop::from)
        };
        Ok(match key {
            "validation" => json!(rule.map(|_| "rule")),
            "dropdown" => {
                let seen: rules::ValidationResult = test(&json!("A"))?;
                let items: Vec<_> = seen.items.iter().map(shown).collect();
                json!(
                    items
                        .into_iter()
                        .take_while(|_| seen.show_dropdown)
                        .collect::<Vec<_>>()
                )
            }
            "accepted" | "refused" => {
                let seen: rules::ValidationResult = test(like)?;
                let typed = rules::enter(&self.doc, snapshot, at, content(like)?, &CONTEXT, false);
                // A refused entry changes nothing. An accepted one is taken back for the next key.
                match typed {
                    Ok(next) => {
                        self.doc.undo(next.version())?;
                        if seen.valid && key == "accepted" {
                            like.clone()
                        } else {
                            Value::Null
                        }
                    }
                    Err(rules::RuleError::InvalidInput(_)) if !seen.valid && key == "refused" => {
                        like.clone()
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            _ => match rule.map(|r| &r.settings) {
                Some(RuleSettings::Validation(v)) if v.severity == ValidationSeverity::Stop => {
                    json!("stop")
                }
                other => return Err(broken(other)),
            },
        })
    }

    /// The cells that a script gets, in the words of the host.
    pub(super) fn captured(&self, seen: &script::Capture) -> Step<Value> {
        let snapshot = self.snapshot()?;
        let sheet = snapshot
            .model()
            .sheet(self.active)
            .ok_or_else(|| missing("sheet"))?;
        let (rows, columns) = spans(seen.range());
        let mut cells = Vec::new();
        for cell in seen.cells() {
            let mut out = Map::new();
            let (kind, value) = match &cell.value {
                CalculatedValue::Text(value) => ("text", value.clone()),
                CalculatedValue::Number(value) => ("number", value.to_string()),
                other => return Err(broken(other)),
            };
            out.insert("kind".into(), json!(kind));
            if let Some(source) = &cell.formula {
                out.insert("formula".into(), json!(source));
            }
            out.insert("value".into(), json!(value));
            cells.push(Value::Object(out));
        }
        let corner = |row: u32, column: u32| format!("${}${}", letters(column), row + 1);
        Ok(json!({
            "range": format!(
                "${}.{}:{}",
                sheet.name,
                corner(rows.start, columns.start),
                corner(rows.end - 1, columns.end - 1)
            ),
            "rows": rows.len(),
            "columns": columns.len(),
            "cells": cells,
        }))
    }

    pub(super) fn pick_chart(&mut self) -> Step {
        let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
        Ok(self.session.select(view, self.chart)?)
    }

    fn chart_field(&self, snapshot: &Snapshot, key: &str) -> Step<Value> {
        let id = self.chart.ok_or_else(|| missing("chart"))?;
        let Object::Chart(chart) = snapshot.model().object(id)? else {
            return Err(broken("chart"));
        };
        let [series] = chart.series.as_slice() else {
            return Err(broken("series"));
        };
        if key == "chart" {
            let kind = match series.kind {
                ChartKind::Column => "column",
                ChartKind::Pie => "pie",
                _ => return Err(broken("kind")),
            };
            return Ok(json!({
                "type": kind,
                "title": chart.title,
                "legend": chart.legend.is_some(),
                "xtitle": chart.primary.x.title,
                "ytitle": chart.primary.y.title,
            }));
        }
        let categories = series.categories.ok_or_else(|| missing("categories"))?;
        let values = series.values.ok_or_else(|| missing("values"))?;
        let data = snapshot.chart_data(id)?;
        if data.series[0].values.len() != categories.row_count as usize {
            return Err(broken("chart data"));
        }
        let sheet = snapshot
            .model()
            .sheet(values.table)
            .ok_or_else(|| missing("sheet"))?;
        Ok(json!(format!(
            "${}.${}${}:${}${}",
            sheet.name,
            letters(categories.first_column),
            categories.first_row,
            letters(values.first_column),
            values.first_row + values.row_count
        )))
    }
}
