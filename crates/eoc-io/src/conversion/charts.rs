//! Charts on slides in the terms of ODF, where a chart holds a plain table with a cell for every name.
use std::collections::BTreeMap;

use eoc_model::{
    Cell, CellAddress, CellRange, CellValue, Chart, ChartDetail, ChartKind, Object, ObjectId,
    Series, SeriesData, SlideLossKind, Snapshot, Table, TableError,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::chart::{plain, reduce};
use crate::sheet::{COLUMNS, ROWS};
use crate::slides::structured::sources;
use crate::{Error, OdfVersion, Result};

#[derive(Default)]
struct Plan {
    charts: Vec<(ObjectId, Chart)>,
    tables: BTreeMap<ObjectId, Table>,
    losses: Vec<ConversionSubject>,
}

/// The cells without formats, sizes and settings of their worksheet.
fn bare(table: &Table) -> Result<Table> {
    let mut plain = Table::new(table.rows(), table.columns())?;
    for ((row, column), cell) in table.cells() {
        match table.value(row, column) {
            CellValue::Blank => {}
            value @ (CellValue::Number(_) | CellValue::Text(_)) => {
                plain.set_value(row, column, value)?;
            }
            value => {
                let cell = Cell {
                    text: cell.text.clone(),
                    ..Cell::default()
                };
                plain.set_typed(row, column, cell, value)?;
            }
        }
    }
    Ok(plain)
}

/// Writes a name below all other cells. None when the table is full.
fn label(table: &mut Table, name: &str) -> std::result::Result<Option<u32>, TableError> {
    let rows = table.rows();
    let row = if rows < ROWS {
        table.insert_rows(rows, 1)?;
        rows
    } else {
        table
            .cells()
            .map(|((row, _), _)| row + 1)
            .max()
            .unwrap_or(0)
    };
    if row >= ROWS {
        return Ok(None);
    }
    table.set_value(row, 0, CellValue::Text(name.to_owned()))?;
    Ok(Some(row))
}

/// Writes the places that Excel counts for points without any, beside all other cells. ODF has to
/// name them. None when the table is full.
fn count_points(
    table: &mut Table,
    series: &Series,
    data: &SeriesData,
) -> Result<Option<CellRange>> {
    let Some(values) = series.values else {
        return Ok(None);
    };
    let upright = values.row_count >= values.column_count;
    let used = table
        .cells()
        .map(|((row, column), _)| if upright { column } else { row });
    let line = used.max().map_or(0, |last| last + 1);
    let range = if upright {
        if line >= COLUMNS {
            return Ok(None);
        }
        if line >= table.columns() {
            table.insert_columns(table.columns(), line + 1 - table.columns())?;
        }
        CellRange {
            first_column: line,
            ..values
        }
    } else {
        if line >= ROWS {
            return Ok(None);
        }
        if line >= table.rows() {
            table.insert_rows(table.rows(), line + 1 - table.rows())?;
        }
        CellRange {
            first_row: line,
            ..values
        }
    };
    let shown = (0..data.values.len()).filter(|&point| !data.is_hidden(point));
    for (place, point) in shown.enumerate() {
        let (row, column) = if upright {
            (range.first_row + point as u32, line)
        } else {
            (line, range.first_column + point as u32)
        };
        table.set_value(row, column, CellValue::Number(place as f64 + 1.))?;
    }
    Ok(Some(range))
}

fn plan(state: &Snapshot) -> Result<Plan> {
    let model = state.model();
    let mut plan = Plan::default();
    for &id in model.order() {
        let Object::Chart(source) = model.object(id)? else {
            continue;
        };
        let owners: Vec<_> = sources(source).into_iter().collect();
        // The writer refuses a chart without confirmed values or with several tables, and says so.
        let (Ok(data), &[owner]) = (state.chart_data(id), &owners[..]) else {
            continue;
        };
        let mut chart = source.clone();
        if chart.series.len() > 1 && chart.series.iter().all(|s| s.kind == ChartKind::Pie) {
            chart.series.truncate(1);
            plan.losses.push(ConversionSubject::HiddenSeries(id));
        }
        let Object::Table(stored) = model.object(owner)? else {
            return Err(Error::Unrepresentable);
        };
        let mut table = match plan.tables.get(&owner) {
            Some(table) => table.clone(),
            None => {
                let cells = bare(stored)?;
                if cells != *stored {
                    plan.losses.push(ConversionSubject::ChartWorkbook(id));
                }
                cells
            }
        };
        let mut unnamed = false;
        for (series, row) in chart.series.iter_mut().zip(data.series) {
            if series.kind == ChartKind::Scatter && series.categories.is_none() {
                series.categories = count_points(&mut table, series, &row)?;
            }
            if series.name_cell.is_some() {
                series.name = row.name;
            } else if !series.name.is_empty() {
                match label(&mut table, &series.name)? {
                    Some(row) => {
                        series.name_cell = Some(CellAddress {
                            table: owner,
                            row,
                            column: 0,
                        });
                    }
                    None => {
                        series.name.clear();
                        unnamed = true;
                    }
                }
            }
        }
        if unnamed {
            plan.losses.push(ConversionSubject::SeriesNames(id));
        }
        // The written deck has no theme, so the colors that it gives the chart are settled here.
        chart = plain(&chart, model.chart_theme(id)?.as_ref());
        if table != *stored {
            plan.tables.insert(owner, table);
        }
        if chart != *source {
            plan.charts.push((id, chart));
        }
    }
    Ok(plan)
}

fn replace(
    source: &Snapshot,
    charts: Vec<(ObjectId, Chart)>,
    tables: BTreeMap<ObjectId, Table>,
) -> Result<Snapshot> {
    Ok(source.project(|tx| {
        for (id, table) in tables {
            tx.replace(id, Object::Table(table))?;
        }
        for (id, chart) in charts {
            tx.replace(id, Object::Chart(chart))?;
        }
        Ok(())
    })?)
}

/// Slides with other charts, and what each chart has lost.
pub(crate) type Held = (Snapshot, Vec<(ObjectId, SlideLossKind)>);

/// Slides whose charts an ODP of this version holds, and what each chart loses. `None` when they
/// stay as they are. A chart without such a form stays and is refused by the writer.
pub(crate) fn hold(source: &Snapshot, version: OdfVersion) -> Result<Option<Held>> {
    let model = source.model();
    let mut lost = Vec::new();
    let mut charts = Vec::new();
    for &id in model.order() {
        let Object::Chart(chart) = model.object(id)? else {
            continue;
        };
        let theme = model.chart_theme(id)?;
        let Some((held, details)) = reduce(chart, theme.as_ref(), version) else {
            continue;
        };
        lost.extend(details.into_iter().map(|l| (id, SlideLossKind::Chart(l))));
        if held != *chart {
            charts.push((id, held));
        }
    }
    let reduced = if charts.is_empty() {
        None
    } else {
        Some(replace(source, charts, BTreeMap::new())?)
    };
    let base = reduced.as_ref().unwrap_or(source);
    let Plan {
        charts,
        tables,
        losses,
    } = plan(base)?;
    for subject in losses {
        let named = |detail: ChartDetail| SlideLossKind::Chart(detail.into());
        lost.push(match subject {
            ConversionSubject::ChartWorkbook(id) => (id, SlideLossKind::ChartWorkbook),
            ConversionSubject::SeriesNames(id) => (id, named(ChartDetail::SeriesName)),
            ConversionSubject::HiddenSeries(id) => (id, named(ChartDetail::HiddenSeries)),
            _ => return Err(Error::InvalidPackage),
        });
    }
    let held = if charts.is_empty() && tables.is_empty() {
        reduced
    } else {
        Some(replace(base, charts, tables)?)
    };
    Ok(held.map(|held| (held, lost)))
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let listed = plan(source)?;
    differences.extend(
        listed
            .losses
            .into_iter()
            .map(|subject| ConversionDifference {
                subject,
                effect: ConversionEffect::Discard,
            }),
    );
    let base = materialized.as_ref().unwrap_or(source);
    let Plan { charts, tables, .. } = plan(base)?;
    if charts.is_empty() && tables.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, table) in tables {
            tx.replace(id, Object::Table(table))?;
        }
        for (id, chart) in charts {
            tx.replace(id, Object::Chart(chart))?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
