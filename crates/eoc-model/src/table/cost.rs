use std::collections::BTreeSet;
use std::sync::Arc;

use super::{CellLayout, CellLook, SheetDrawing, SheetLink, Table, WorksheetGrid};
use crate::memory::Cost;

fn unshared<'a, T: ?Sized>(
    value: &'a Option<Arc<T>>,
    other: Option<&'a Option<Arc<T>>>,
) -> Option<&'a Arc<T>> {
    let value = value.as_ref()?;
    match other {
        Some(Some(other)) if Arc::ptr_eq(value, other) => None,
        _ => Some(value),
    }
}

fn records<T>(records: impl Iterator<Item = T>) -> usize {
    records.count() * size_of::<T>()
}

/// Every range holds a reference, and each shared record counts once.
fn looks(grid: &WorksheetGrid) -> usize {
    let mut shared = BTreeSet::new();
    let mut bytes = records(grid.looks());
    for (_, _, look) in grid.looks() {
        if shared.insert(Arc::as_ptr(look)) {
            bytes += size_of::<CellLook>();
            bytes += look.font.font_family.as_ref().map_or(0, String::len);
        }
    }
    bytes
}

fn grid(grid: &WorksheetGrid) -> usize {
    let axes: usize = [&grid.rows, &grid.columns]
        .into_iter()
        .map(|axis| {
            records(axis.sizes())
                + records(axis.fitted())
                + records(axis.hidden())
                + records(axis.filtered())
                + records(axis.groups())
        })
        .sum();
    size_of::<WorksheetGrid>()
        + axes
        + records(grid.unlocked())
        + records(grid.concealed())
        + records(grid.bold_ranges())
        + records(grid.wrapped())
        + records(grid.directions())
        + looks(grid)
        + grid
            .number_format_ranges()
            .map(|(rows, columns, code)| size_of_val(&(rows, columns)) + code.len())
            .sum::<usize>()
}

impl Table {
    /// Logical bytes of this table, or only of the parts that differ from another version of it.
    pub(crate) fn cost(&self, other: Option<&Table>, cost: &mut Cost) {
        cost.add(size_of::<Self>());
        match other {
            None => cost.add(self.cells.total_bytes()),
            Some(other) => cost.add(self.cells.changed_bytes(&other.cells)),
        }
        if let Some(value) = unshared(&self.grid, other.map(|t| &t.grid)) {
            cost.add(grid(value));
        }
        if let Some(value) = unshared(&self.formulas, other.map(|t| &t.formulas)) {
            cost.add(size_of_val(&**value));
        }
        if let Some(value) = unshared(&self.annotations, other.map(|t| &t.annotations)) {
            cost.add(size_of_val(value.rules.as_slice()));
            cost.add(size_of_val(value.sparklines.as_slice()));
        }
        if let Some(value) = unshared(&self.filters, other.map(|t| &t.filters)) {
            cost.add(size_of_val(&**value));
        }
        if let Some(value) = unshared(&self.structured, other.map(|t| &t.structured)) {
            cost.add(size_of_val(value.as_slice()));
        }
        if let Some(value) = unshared(&self.pivots, other.map(|t| &t.pivots)) {
            cost.add(size_of_val(&**value));
            for pivot in value.iter() {
                cost.block(Arc::as_ptr(&pivot.cache) as usize, pivot.cache.bytes());
            }
        }
        if let Some(value) = unshared(&self.pivot_looks, other.map(|t| &t.pivot_looks)) {
            cost.add(size_of_val(&**value));
            for look in value.iter() {
                cost.add(size_of_val(look.rows.as_slice()) + size_of_val(look.columns.as_slice()));
            }
        }
        if let Some(value) = unshared(&self.pivot_counts, other.map(|t| &t.pivot_counts)) {
            cost.add(size_of_val(&**value));
            for lines in value.iter().filter_map(|count| count.lines.as_ref()) {
                cost.add(size_of_val(lines.as_slice()));
            }
        }
        if let Some(value) = unshared(&self.print, other.map(|t| &t.print)) {
            cost.add(size_of_val(&**value));
        }
        if let Some(value) = unshared(&self.links, other.map(|t| &t.links)) {
            cost.add(value.iter().map(SheetLink::bytes).sum());
        }
        if let Some(value) = unshared(&self.drawings, other.map(|t| &t.drawings)) {
            cost.add(value.iter().map(SheetDrawing::bytes).sum());
        }
        if let Some(value) = unshared(&self.layout, other.map(|t| &t.layout)) {
            cost.add(size_of_val(&**value));
            cost.add(records(value.rows.iter()) + value.cells.len() * size_of::<CellLayout>());
            cost.add(self.stories().map(|(_, story)| size_of_val(story)).sum());
        }
    }
}
