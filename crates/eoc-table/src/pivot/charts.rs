//! Charts of a pivot table after its report changed, as Excel 16.0.20625 updates them.
use eoc_model::{
    CalculatedValue, CategorySpan, CellRange, Chart, ModelError, Object, PivotField, PivotItem,
    PivotLayout, PivotSeries, Scalar, Series, SheetGraphic, Transaction,
};

use super::{AxisItem, Frame, ItemKind, Report, label_text, unstacked};
use crate::workbook::table;

/// A report that stands where `old` was. `report.range` is the new output.
pub(super) struct Change {
    pub old: CellRange,
    pub report: Report,
}

/// Whether all series of a chart lie in a report.
pub(super) fn shows(chart: &Chart, old: CellRange) -> bool {
    let inside = |range: CellRange| {
        range.table == old.table
            && range.first_row.wrapping_sub(old.first_row) < old.row_count
            && range.first_column.wrapping_sub(old.first_column) < old.column_count
    };
    !chart.series.is_empty()
        && chart
            .series
            .iter()
            .all(|series| series.pivot.is_some() && inside(series.values))
}

// Headings and totals are no points, whether they stand above or below their group.
fn details(items: &[AxisItem]) -> Vec<(usize, &AxisItem)> {
    let items = items.iter().enumerate();
    items
        .filter(|(_, item)| item.kind == ItemKind::Detail)
        .collect()
}

fn series(chart: &Chart, report: &Report, layout: &PivotLayout) -> Result<Vec<Series>, ModelError> {
    let opened = unstacked(layout);
    let layout = opened.as_ref().unwrap_or(layout);
    let texts = layout.report.clone().unwrap_or_default();
    let top = match &layout.report {
        Some(report) => Frame::new(layout, report).top,
        None => layout.pages.len() as u32,
    };
    let (rows, columns) = (details(&report.rows), details(&report.columns));
    let area = CellRange {
        first_row: report.range.first_row + report.first_data_row,
        row_count: (report.range.row_count - report.first_data_row).max(1),
        ..report.range
    };
    let labels = CellRange {
        column_count: report.first_data_column,
        ..area
    };
    let named = !layout.rows.is_empty();
    let label = |item: &PivotItem, field: &PivotField| label_text(item, field, &texts);
    // A closed item has a shorter path and no label on the levels below. Excel drops a level
    // without any label.
    let depth = rows.iter().map(|(_, row)| row.path.len()).max();
    let depth = depth.unwrap_or(0);
    let at = |index: usize, level: usize| {
        let item = rows[index].1.path.get(level)?;
        Some(label(item, &layout.rows[level]))
    };
    let inner = (0..rows.len()).map(|index| {
        let text = at(index, depth.checked_sub(1)?)?;
        (!text.is_empty()).then_some(text)
    });
    let categories = named.then(|| inner.collect::<Vec<_>>());
    let level = |level: usize| {
        let prefix = |index: usize| rows[index].1.path.get(..=level);
        let starts = (0..rows.len()).filter(|&i| i == 0 || prefix(i) != prefix(i - 1));
        let span = |first| {
            Some(CategorySpan {
                first,
                label: at(first, level)?,
            })
        };
        starts.filter_map(span).collect::<Vec<_>>()
    };
    let outer: Vec<_> = (0..depth.saturating_sub(1)).rev().map(level).collect();
    let several = layout.values.len() > 1;
    // Excel has a word of its own language for the only series, which the stored chart holds.
    let word = match &chart.series[..] {
        [only] => only.pivot.as_ref().filter(|pivot| {
            let headings = pivot.name_cells;
            headings.is_none_or(|range| range.row_count == 1)
        }),
        _ => None,
    }
    .map(|_| chart.series[0].name.clone());
    let mut result = Vec::new();
    for (column, item) in columns {
        for (measure, value) in layout.values.iter().enumerate() {
            let keys = item.path.iter().zip(&layout.columns);
            let mut names: Vec<_> = keys.map(|(key, field)| label(key, field)).collect();
            if several || (names.is_empty() && word.is_none()) {
                names.push(value.caption.clone());
            }
            let name = match &word {
                Some(word) if names.is_empty() => word.clone(),
                _ => names.join(" - "),
            };
            let known = chart.series.iter().find(|series| series.name == name);
            let mut next = known.cloned().unwrap_or_else(|| {
                let first = &chart.series[0];
                Series {
                    secondary: first.secondary,
                    stacking: first.stacking,
                    pivot: first.pivot.clone(),
                    ..Series::new(String::new(), first.kind, first.values)
                }
            });
            let first_column = report.range.first_column
                + report.first_data_column
                + (column * layout.values.len() + measure) as u32;
            let numbers = rows.iter().map(|&(row, _)| {
                let value = report.value(row, column, measure);
                match value {
                    Some(CalculatedValue::Number(number)) => Scalar::new(*number).map(Some),
                    _ => Ok(None),
                }
            });
            let values = numbers.collect::<Result<Vec<_>, _>>()?;
            next.name = name;
            next.values = CellRange {
                first_column,
                column_count: 1,
                ..area
            };
            next.categories = named.then_some(labels);
            next.look
                .points
                .retain(|&index, _| (index as usize) < values.len());
            let old = next.pivot.take();
            next.pivot = Some(Box::new(PivotSeries {
                name_cells: Some(CellRange {
                    first_row: report.range.first_row + top,
                    row_count: report.first_data_row - top,
                    ..next.values
                }),
                values,
                value_format: old.and_then(|pivot| pivot.value_format),
                categories: categories.clone(),
                outer: outer.clone(),
            }));
            result.push(next);
        }
    }
    Ok(result)
}

/// Gives the charts of the replaced reports their new ranges, points, labels and series.
pub(super) fn follow(tx: &mut Transaction<'_>, changes: &[Change]) -> Result<(), ModelError> {
    for id in tx.model().order().to_vec() {
        let Object::Table(sheet) = tx.model().object(id)? else {
            continue;
        };
        if sheet.drawings().is_empty() {
            continue;
        }
        let mut drawings = sheet.drawings().to_vec();
        let mut changed = false;
        for drawing in &mut drawings {
            let SheetGraphic::Chart(chart) = &mut drawing.graphic else {
                continue;
            };
            let Some(change) = changes.iter().find(|change| shows(chart, change.old)) else {
                continue;
            };
            let output = change.report.range;
            let pivots = table(tx.model(), output.table)?.pivots();
            let Some(pivot) = pivots.iter().find(|pivot| pivot.output == output) else {
                return Err(ModelError::InternalError);
            };
            let mut next = series(chart, &change.report, &pivot.layout)?;
            if next.is_empty() {
                // A chart keeps one series, here without points.
                let mut first = chart.series[0].clone();
                first.look.points.clear();
                if let Some(pivot) = &mut first.pivot {
                    pivot.values.clear();
                    pivot.outer.clear();
                    pivot.categories = pivot.categories.take().map(|_| Vec::new());
                }
                next.push(first);
            }
            if next != chart.series {
                chart.series = next;
                chart.validate()?;
                changed = true;
            }
        }
        if changed {
            let mut sheet = sheet.clone();
            sheet.set_drawings(drawings)?;
            tx.replace(id, Object::Table(sheet))?;
        }
    }
    Ok(())
}
