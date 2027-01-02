use std::mem::size_of_val;

use eoc_model::{
    CalculatedValue, CellAddress, CellKind, FormulaKind, Model, Object, WorksheetGrid,
};

use super::{BLOCK, StreamPhase, report};
use crate::{Error, Result};

pub(super) fn publish(bytes: usize) -> Result<()> {
    report(StreamPhase::Model, |s| {
        s.progress.peaks.model_bytes = s.progress.peaks.model_bytes.max(bytes);
    })
}

struct Count {
    bytes: usize,
    last: usize,
}

impl Count {
    fn add(&mut self, n: usize) -> Result<()> {
        self.bytes = self.bytes.checked_add(n).ok_or(Error::Limit)?;
        if self.bytes - self.last >= BLOCK {
            publish(self.bytes)?;
            self.last = self.bytes;
        }
        Ok(())
    }

    fn records<T>(&mut self, records: impl Iterator<Item = T>) -> Result<()> {
        for _ in records {
            self.add(size_of::<T>())?;
        }
        Ok(())
    }

    fn grid(&mut self, grid: &WorksheetGrid) -> Result<()> {
        self.add(size_of_val(grid))?;
        for axis in [&grid.rows, &grid.columns] {
            self.records(axis.sizes())?;
            self.records(axis.fitted())?;
            self.records(axis.hidden())?;
            self.records(axis.filtered())?;
            self.records(axis.groups())?;
        }
        self.records(grid.unlocked())?;
        self.records(grid.concealed())?;
        self.records(grid.bold_ranges())?;
        self.records(grid.wrapped())?;
        self.records(grid.directions())?;
        self.records(grid.looks())?;
        for (rows, cols, code) in grid.number_format_ranges() {
            self.add(size_of_val(&(rows, cols)) + code.len())?;
        }
        Ok(())
    }
}

// Count each exposed sparse record once. Shared strings count by logical use, never by grid area.
pub(super) fn measure(model: &Model, previous: usize) -> Result<usize> {
    let mut total = Count {
        bytes: previous,
        last: previous,
    };
    for &id in model.order() {
        let Object::Table(table) = model.object(id)? else {
            continue;
        };
        total.add(size_of_val(&id) + size_of_val(table))?;
        if let Some(sheet) = model.sheet(id) {
            total.add(size_of_val(sheet) + sheet.name.len())?;
        }
        for (key, cell) in table.cells() {
            total.add(size_of_val(&key) + size_of_val(cell) + cell.text.len())?;
        }
        for (row, column) in table.indexed_cells(CellKind::Formula) {
            let source = table.formula(row, column).ok_or(Error::InvalidPackage)?;
            total.add(source.len())?;
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            if let Some(cache) = model.formula_cache(at) {
                total.add(size_of_val(&at) + size_of_val(cache))?;
                if let CalculatedValue::Text(text) | CalculatedValue::Error(text) = cache {
                    total.add(text.len())?;
                }
            }
        }
        for (_, format) in table.number_formats() {
            total.add(format.len())?;
        }
        for region in table.formula_regions() {
            total.add(size_of_val(region))?;
            if let FormulaKind::Shared { members, .. } = &region.kind {
                total.records(members.iter().copied())?;
            }
        }
        if let Some(grid) = table.grid() {
            total.grid(grid)?;
        }
    }
    for name in model.defined_names() {
        total.add(size_of_val(name) + name.name.len() + name.formula.len())?;
    }
    total.add(size_of_val(model.calculation_chain()))?;
    publish(total.bytes)?;
    Ok(total.bytes)
}
