//! ODF tables have column widths, but no preferred width beside them. Word fits columns to their
//! content where no cell prefers a width.
use eoc_model::{Object, PreferredWidth, Snapshot, Table};

use super::{ConversionDifference, ConversionEffect, ConversionSubject, unlocked};
use crate::{Error, Result};

fn whole(widths: &[u32]) -> Option<u32> {
    if widths.is_empty() || widths.contains(&0) {
        return None;
    }
    widths.iter().try_fold(0u32, |sum, &n| sum.checked_add(n))
}

/// The same table with the widths its columns have now, if nothing outside the table decides them.
fn settled(table: &Table) -> Result<Option<Table>> {
    let Some(layout) = table.document_layout() else {
        return Ok(None);
    };
    let mut next = layout.clone();
    let mut changed = false;
    for cell in next.cells.values_mut() {
        for (_, child) in &mut cell.nested {
            if let Some(table) = settled(child)? {
                *child = table;
                changed = true;
            }
        }
    }
    let preferred = layout.preferred_width.is_some()
        || layout
            .cells
            .values()
            .any(|cell| cell.preferred_width.is_some());
    if preferred
        && matches!(
            layout.preferred_width,
            None | Some(PreferredWidth::Auto | PreferredWidth::Twips(_))
        )
        && let Some(width) = whole(&layout.widths)
        && table
            .column_widths(width, &Default::default())
            .map_err(|_| Error::Unrepresentable)?
            == layout.widths
    {
        next.preferred_width = None;
        for cell in next.cells.values_mut() {
            cell.preferred_width = None;
        }
        next.fixed = true;
        changed = true;
    }
    if !changed {
        return Ok(None);
    }
    let mut table = table.clone();
    table
        .set_document_layout(next)
        .map_err(|_| Error::Unrepresentable)?;
    Ok(Some(table))
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut tables = Vec::new();
    for id in model.walk() {
        if let Object::Table(table) = model.object(id)?
            && let Some(table) = settled(table)?
        {
            tables.push((id, table));
        }
    }
    if tables.is_empty() {
        return Ok(materialized);
    }
    differences.extend(tables.iter().map(|&(id, _)| ConversionDifference {
        subject: ConversionSubject::PreferredWidths(id),
        effect: ConversionEffect::Flatten,
    }));
    let output = base.preview_edit(|tx| {
        for (id, table) in tables {
            tx.replace(id, Object::Table(table))?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}

/// The same table with the widths of its columns as the preferred ones of its cells.
fn stated(table: &Table) -> Result<Option<Table>> {
    let Some(layout) = table.document_layout() else {
        return Ok(None);
    };
    let mut next = layout.clone();
    for cell in next.cells.values_mut() {
        for (_, child) in &mut cell.nested {
            if let Some(table) = stated(child)? {
                *child = table;
            }
        }
    }
    if let Some(whole) = whole(&layout.widths) {
        next.preferred_width = next.preferred_width.or(Some(PreferredWidth::Twips(whole)));
        for row in 0..table.rows() {
            for column in 0..table.columns() {
                if !table.is_anchor(row, column) {
                    continue;
                }
                let span = table.cell(row, column).map_or(1, |cell| cell.column_span);
                let (from, count) = (column as usize, span as usize);
                let width = layout.widths[from..].iter().take(count).sum();
                let own = &mut next.cells.entry((row, column)).or_default().preferred_width;
                *own = own.or(Some(PreferredWidth::Twips(width)));
            }
        }
    }
    if next == *layout {
        return Ok(None);
    }
    let mut table = table.clone();
    table
        .set_document_layout(next)
        .map_err(|_| Error::Unrepresentable)?;
    Ok(Some(table))
}

/// Gives the tables of an ODT the widths that keep their columns in Word.
pub(super) fn prefer(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut tables = Vec::new();
    for id in model.walk() {
        if let Object::Table(table) = model.object(id)?
            && let Some(table) = stated(table)?
        {
            if unlocked(model, id)? {
                tables.push((id, table));
            } else {
                differences.push(ConversionDifference {
                    subject: ConversionSubject::PreferredWidths(id),
                    effect: ConversionEffect::Discard,
                });
            }
        }
    }
    if tables.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, table) in tables {
            tx.replace(id, Object::Table(table))?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
