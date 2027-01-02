//! The look of cells formatted by hand follows their items, as Excel 16.0.20625 moves it.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CellAddress, PivotField, PivotFieldKey, PivotItem, PivotLayout, PivotPaint, PivotRegion, Table,
};

use super::{AxisItem, Frame, ItemKind, Report, Result, cancelled};
use crate::organize::copy_style;

enum Spot<'a> {
    Origin,
    TopRight,
    Button(&'a PivotField),
    Label {
        item: &'a AxisItem,
        level: usize,
        rows: bool,
    },
    Value {
        row: &'a AxisItem,
        column: &'a AxisItem,
        measure: u32,
    },
    /// Report filters, headings of values and cells without a meaning.
    Other,
}

fn named(field: &PivotField, key: &PivotFieldKey) -> bool {
    field.field == key.field && field.name() == key.name.as_deref()
}

fn spot<'a>(
    layout: &'a PivotLayout,
    frame: &Frame,
    report: &'a Report,
    (row, column): (u32, u32),
) -> Spot<'a> {
    let (top, left) = (report.first_data_row, report.first_data_column);
    if row < frame.top {
        return Spot::Other;
    }
    let level = |fields: usize, item: &AxisItem, level: usize| {
        let last = item.path.len().saturating_sub(1);
        // A total has one label across all levels.
        let level = if item.kind == ItemKind::GrandTotal {
            0
        } else {
            level
        };
        (level <= last && level < fields.max(1)).then_some(level)
    };
    if row >= top {
        let Some(item) = report.rows.get((row - top) as usize) else {
            return Spot::Other;
        };
        if column >= left {
            let measures = layout.values.len().max(1) as u32;
            let place = column - left;
            return match report.columns.get((place / measures) as usize) {
                Some(other) => Spot::Value {
                    row: item,
                    column: other,
                    measure: place % measures,
                },
                None => Spot::Other,
            };
        }
        // Fields that share a column: the last one of the line has the label.
        let fields = layout.rows.len().min(item.path.len().max(1));
        let own = (0..fields).rfind(|&level| frame.label_columns[level] == column);
        return match own.and_then(|own| level(layout.rows.len(), item, own)) {
            Some(level) => Spot::Label {
                item,
                level,
                rows: true,
            },
            None => Spot::Other,
        };
    }
    if column < left {
        let heading = row + 1 == top;
        let field = frame.label_columns.iter().position(|&own| own == column);
        return match field.filter(|_| heading) {
            Some(field) => Spot::Button(&layout.rows[field]),
            None => Spot::Origin,
        };
    }
    if layout.columns.is_empty() {
        return Spot::Other;
    }
    if row == frame.top {
        let place = (column - left) as usize;
        let compact = layout.columns[0].form == eoc_model::PivotForm::Compact;
        let buttons = if compact { 1 } else { layout.columns.len() };
        return match layout.columns.get(place).filter(|_| place < buttons) {
            Some(field) => Spot::Button(field),
            None => Spot::TopRight,
        };
    }
    let measures = layout.values.len().max(1) as u32;
    let item = report.columns.get(((column - left) / measures) as usize);
    let own = (row - frame.top - 1) as usize;
    match item.and_then(|item| Some((item, level(layout.columns.len(), item, own)?))) {
        Some((item, level)) => Spot::Label {
            item,
            level,
            rows: false,
        },
        None => Spot::Other,
    }
}

/// Whether a line belongs to the items picked on its axis. None when nothing is picked there.
fn picked(
    paint: &PivotPaint,
    fields: &[PivotField],
    item: &AxisItem,
    level: usize,
) -> Option<bool> {
    let picks: Vec<_> = paint
        .picks
        .iter()
        .filter_map(|(key, items)| Some((fields.iter().position(|f| named(f, key))?, items)))
        .collect();
    let deepest = picks.iter().map(|(place, _)| *place).max()?;
    let plain = matches!(item.kind, ItemKind::Detail | ItemKind::Heading);
    Some(
        plain
            && deepest == level
            && picks.iter().all(|(place, items)| {
                let key = item.path.get(*place);
                key.is_some_and(|key| items.is_empty() || items.contains(key))
            }),
    )
}

fn covers(paint: &PivotPaint, layout: &PivotLayout, spot: &Spot<'_>) -> bool {
    match (&paint.region, spot) {
        (PivotRegion::All, _) | (PivotRegion::Origin, Spot::Origin) => true,
        (PivotRegion::TopRight, Spot::TopRight) => true,
        (PivotRegion::Button(key), Spot::Button(field)) => named(field, key),
        (PivotRegion::Cells, Spot::Label { item, level, rows }) => {
            let (fields, grand) = if *rows {
                (&layout.rows, paint.grand_row)
            } else {
                (&layout.columns, paint.grand_column)
            };
            paint.labels
                && if item.kind == ItemKind::GrandTotal {
                    grand
                } else {
                    picked(paint, fields, item, *level) == Some(true)
                }
        }
        (
            PivotRegion::Cells,
            Spot::Value {
                row,
                column,
                measure,
            },
        ) => {
            let line = |fields: &[PivotField], item: &AxisItem, grand: bool| {
                let level = item.path.len().saturating_sub(1);
                if grand {
                    return item.kind == ItemKind::GrandTotal;
                }
                picked(paint, fields, item, level).unwrap_or(true)
            };
            paint.values
                && (paint.measures.is_empty() || paint.measures.contains(measure))
                && line(&layout.rows, row, paint.grand_row)
                && line(&layout.columns, column, paint.grand_column)
        }
        _ => false,
    }
}

type Places = HashMap<(u32, u32), Vec<usize>>;

/// Drops formats that no cell can have any more. `labels` are those that fields of groups have now.
pub(super) fn settle(layout: &mut PivotLayout, labels: &[(PivotFieldKey, HashSet<PivotItem>)]) {
    let fields = [&layout.rows, &layout.columns, &layout.pages];
    let keys: Vec<_> = fields
        .into_iter()
        .flatten()
        .map(|field| PivotFieldKey {
            field: field.field,
            name: field.name().map(str::to_owned),
        })
        .collect();
    layout.painted.retain_mut(|paint| {
        for (key, items) in &mut paint.picks {
            let Some((_, labels)) = labels.iter().find(|(own, _)| own == key) else {
                continue;
            };
            if !items.is_empty() {
                items.retain(|item| labels.contains(item));
                // Without items the format would stand for all of them.
                if items.is_empty() {
                    return false;
                }
            }
        }
        let button = match &paint.region {
            PivotRegion::Button(key) => Some(key),
            _ => None,
        };
        let mut used = paint.picks.iter().map(|(key, _)| key).chain(button);
        used.all(|key| keys.contains(key))
    });
}

/// The formats that cover each cell of a report, by worksheet cell. Uncovered cells are left out.
fn covered(layout: &PivotLayout, report: &Report, stop: &AtomicBool) -> Result<Places> {
    let mut places = HashMap::new();
    let Some(texts) = &layout.report else {
        return Ok(places);
    };
    let frame = Frame::new(layout, texts);
    let area = report.range;
    for row in frame.top..area.row_count {
        cancelled(stop)?;
        for column in 0..area.column_count {
            let spot = spot(layout, &frame, report, (row, column));
            let found: Vec<_> = (0..layout.painted.len())
                .filter(|&i| covers(&layout.painted[i], layout, &spot))
                .collect();
            if !found.is_empty() {
                places.insert((area.first_row + row, area.first_column + column), found);
            }
        }
    }
    Ok(places)
}

/// Gives the cells of a new report the looks of the old one. Returns the cells that have one.
pub(super) fn repaint(
    sheet: &Table,
    next: &mut Table,
    old: (&PivotLayout, &Report),
    new: (&PivotLayout, &Report),
    stop: &AtomicBool,
) -> Result<HashSet<(u32, u32)>> {
    let before = covered(old.0, old.1, stop)?;
    let after = covered(new.0, new.1, stop)?;
    // Cells under the same formats look the same, so any of them can lend its look.
    let mut lenders = HashMap::new();
    let mut cells: Vec<_> = before.iter().collect();
    cells.sort_unstable();
    for (at, formats) in cells {
        lenders.entry(formats.clone()).or_insert(*at);
    }
    let table = new.1.range.table;
    let address = |(row, column)| CellAddress { table, row, column };
    let plain = Table::new(1, 1)?;
    for at in before.keys().filter(|at| !after.contains_key(at)) {
        cancelled(stop)?;
        copy_style(&plain, next, address((0, 0)), address(*at), true)?;
        next.set_number_format(at.0, at.1, None)?;
    }
    for (at, formats) in &after {
        cancelled(stop)?;
        if before.get(at) == Some(formats) {
            continue;
        }
        if let Some(lender) = lenders.get(formats) {
            copy_style(sheet, next, address(*lender), address(*at), true)?;
            let code = sheet.number_format(lender.0, lender.1).map(str::to_owned);
            next.set_number_format(at.0, at.1, code)?;
        }
    }
    Ok(after.into_keys().collect())
}
