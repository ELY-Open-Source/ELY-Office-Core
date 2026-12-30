use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use super::{CellKind, Table, TableError};
use crate::{CellRange, ObjectId};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FormulaKind {
    Ordinary,
    Shared {
        index: u32,
        master: (u32, u32),
        members: BTreeSet<(u32, u32)>,
    },
    Array,
    Dynamic,
    CalculatedColumn,
    DataTable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormulaRegion {
    pub rows: Range<u32>,
    pub columns: Range<u32>,
    pub kind: FormulaKind,
}

impl FormulaRegion {
    pub fn anchor(&self) -> (u32, u32) {
        match self.kind {
            FormulaKind::Shared { master, .. } => master,
            _ => (self.rows.start, self.columns.start),
        }
    }

    pub fn range(&self, table: ObjectId) -> CellRange {
        CellRange {
            table,
            first_row: self.rows.start,
            first_column: self.columns.start,
            row_count: self.rows.end - self.rows.start,
            column_count: self.columns.end - self.columns.start,
        }
    }

    pub fn contains(&self, row: u32, column: u32) -> bool {
        self.rows.contains(&row)
            && self.columns.contains(&column)
            && !matches!(&self.kind,FormulaKind::Shared{members,..} if !members.contains(&(row,column)))
    }

    pub fn fixed(&self) -> bool {
        matches!(self.kind, FormulaKind::Array | FormulaKind::DataTable)
    }

    fn check(&self, sheet: &Table) -> Result<(), TableError> {
        if self.rows.is_empty()
            || self.columns.is_empty()
            || self.rows.end > sheet.rows()
            || self.columns.end > sheet.columns()
        {
            return Err(TableError::InvalidLayout);
        }
        let at = self.anchor();
        if !self.contains(at.0, at.1) || sheet.formula(at.0, at.1).is_none() {
            return Err(TableError::InvalidCell {
                row: at.0,
                column: at.1,
            });
        }
        match &self.kind {
            FormulaKind::Shared { members, .. } => {
                for &(row, column) in members {
                    if !self.rows.contains(&row)
                        || !self.columns.contains(&column)
                        || sheet.formula(row, column).is_none()
                    {
                        return Err(TableError::InvalidCell { row, column });
                    }
                }
            }
            FormulaKind::Array | FormulaKind::DataTable | FormulaKind::Dynamic => {
                if self.kind == FormulaKind::DataTable && (at.0 == 0 || at.1 == 0) {
                    return Err(TableError::InvalidLayout);
                }
                for ((row, column), _) in sheet.cells_in(self.rows.clone(), self.columns.clone()) {
                    if (row, column) != at && sheet.cell_kind(row, column) != CellKind::Blank {
                        return Err(TableError::ContentLoss { row, column });
                    }
                }
            }
            FormulaKind::Ordinary | FormulaKind::CalculatedColumn => {
                return Err(TableError::InvalidLayout);
            }
        }
        Ok(())
    }
}

impl Table {
    pub fn formula_regions(&self) -> &[FormulaRegion] {
        self.formulas.as_deref().unwrap_or_default()
    }

    pub fn formula_region(&self, row: u32, column: u32) -> Option<&FormulaRegion> {
        let regions = self.formula_regions();
        let past = regions.partition_point(|r| r.rows.start <= row);
        regions[..past]
            .iter()
            .rev()
            .find(|r| r.contains(row, column))
    }

    pub fn formula_kind(&self, row: u32, column: u32) -> Option<&FormulaKind> {
        if let Some(area) = self.formula_region(row, column) {
            return Some(&area.kind);
        }
        self.formula(row, column)?;
        if let Some(table) = self.structured_at(row, column)
            && table.data_rows().contains(&row)
            && table.columns[(column - table.first_column) as usize]
                .calculated
                .is_some()
        {
            return Some(&FormulaKind::CalculatedColumn);
        }
        Some(&FormulaKind::Ordinary)
    }

    pub fn set_formula_regions(
        &mut self,
        mut regions: Vec<FormulaRegion>,
    ) -> Result<(), TableError> {
        regions.sort_unstable_by_key(|region| (region.rows.start, region.columns.start));
        let mut used = BTreeSet::new();
        for region in &regions {
            if let FormulaKind::Shared { index, .. } = region.kind
                && !used.insert(index)
            {
                return Err(TableError::InvalidLayout);
            }
            region.check(self)?;
        }
        self.check_tables(self.structured_tables(), &regions)?;
        self.formulas = (!regions.is_empty()).then(|| Arc::from(regions));
        Ok(())
    }

    pub(super) fn discard_group(&mut self, row: u32, column: u32) {
        let Some(group) = self.formula_region(row, column) else {
            return;
        };
        if group.fixed() {
            return;
        }
        let key = (group.rows.start, group.columns.start);
        let mut regions = self.formula_regions().to_vec();
        let index = regions.partition_point(|g| (g.rows.start, g.columns.start) < key);
        if group.kind == FormulaKind::Dynamic && group.anchor() != (row, column) {
            regions[index].rows.end = key.0 + 1;
            regions[index].columns.end = key.1 + 1;
        } else {
            regions.remove(index);
        }
        self.formulas = (!regions.is_empty()).then(|| Arc::from(regions));
    }

    pub(super) fn check_formula_cells(&self) -> Result<(), TableError> {
        for region in self.formula_regions() {
            region.check(self)?;
        }
        Ok(())
    }
}
