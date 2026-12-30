//! ISO/IEC 29500-1 §18.5.1. Table and column IDs belong to the file, independently of position.
use super::{Table, TableError};
use crate::{CellRange, Model, ModelError, Object, ObjectId};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StructuredTable {
    pub id: u32,
    pub name: String,
    pub rows: Range<u32>,
    pub first_column: u32,
    pub columns: Vec<StructuredColumn>,
    pub header: bool,
    pub totals: bool,
    pub filter: bool,
    pub appearance: Option<TableAppearance>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StructuredColumn {
    pub id: u32,
    pub name: String,
    /// Formula at the first data row, including the leading '='.
    pub calculated: Option<String>,
    pub total: TableTotal,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum TableTotal {
    #[default]
    None,
    Label(String),
    Function(TotalFunction),
    Formula(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TotalFunction {
    Average,
    Count,
    CountNums,
    Max,
    Min,
    StdDev,
    Sum,
    Var,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TableAppearance {
    pub name: Option<String>,
    pub show_first_column: bool,
    pub show_last_column: bool,
    pub show_row_stripes: bool,
    pub show_column_stripes: bool,
}

impl StructuredTable {
    pub fn column_range(&self) -> Range<u32> {
        self.first_column..self.first_column.saturating_add(self.columns.len() as u32)
    }

    pub fn data_rows(&self) -> Range<u32> {
        self.rows.start.saturating_add(u32::from(self.header))
            ..self.rows.end.saturating_sub(u32::from(self.totals))
    }

    pub fn range(&self, sheet: ObjectId) -> CellRange {
        CellRange {
            table: sheet,
            first_row: self.rows.start,
            first_column: self.first_column,
            row_count: self.rows.len() as u32,
            column_count: self.columns.len() as u32,
        }
    }

    pub fn data_range(&self, sheet: ObjectId) -> CellRange {
        let data = self.data_rows();
        CellRange {
            first_row: data.start,
            row_count: data.len() as u32,
            ..self.range(sheet)
        }
    }

    pub fn filter_range(&self, sheet: ObjectId) -> CellRange {
        CellRange {
            row_count: self.data_rows().end.saturating_sub(self.rows.start),
            ..self.range(sheet)
        }
    }

    pub fn contains(&self, row: u32, column: u32) -> bool {
        self.rows.contains(&row) && self.column_range().contains(&column)
    }

    pub fn column(&self, name: &str) -> Option<u32> {
        let key = name.to_uppercase();
        let index = self
            .columns
            .iter()
            .position(|c| c.name.to_uppercase() == key)?;
        self.first_column.checked_add(index as u32)
    }

    fn check(&self, sheet: &Table) -> Result<(), TableError> {
        let name = &self.name;
        if self.id == 0
            || name.is_empty()
            || name.encode_utf16().take(256).count() > 255
            || name.chars().any(|c| c.is_whitespace() || c.is_control())
            || self.rows.is_empty()
            || self.rows.end > sheet.rows
            || self.rows.len() < usize::from(self.header) + usize::from(self.totals)
            || self.columns.is_empty()
            || self.first_column >= sheet.columns
            || self.columns.len() > (sheet.columns - self.first_column) as usize
            || self.filter && !self.header
        {
            return Err(TableError::InvalidLayout);
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let invalid_formula = |s: &str| s.strip_prefix('=').is_none_or(|s| s.trim().is_empty());
        for (i, column) in self.columns.iter().enumerate() {
            let index = self.first_column + i as u32;
            if column.id == 0
                || !ids.insert(column.id)
                || !names.insert(column.name.to_uppercase())
                || column.name.trim().is_empty()
                || column.name.contains('\0')
                || column.name.encode_utf16().take(256).count() > 255
                || column.calculated.as_deref().is_some_and(invalid_formula)
                || matches!(&column.total, TableTotal::Formula(s) if invalid_formula(s))
                || matches!(&column.total, TableTotal::Label(s) if s.contains('\0'))
            {
                return Err(TableError::InvalidLayout);
            }
            if self.header
                && sheet
                    .cell(self.rows.start, index)
                    .is_none_or(|c| c.text != column.name)
            {
                return Err(TableError::InvalidCell {
                    row: self.rows.start,
                    column: index,
                });
            }
        }
        Ok(())
    }
}

impl Table {
    pub fn structured_tables(&self) -> &[StructuredTable] {
        self.structured.as_deref().map_or(&[], Vec::as_slice)
    }

    pub fn structured_at(&self, row: u32, column: u32) -> Option<&StructuredTable> {
        self.structured_tables()
            .iter()
            .find(|t| t.contains(row, column))
    }

    pub fn set_structured_tables(
        &mut self,
        tables: Vec<StructuredTable>,
    ) -> Result<(), TableError> {
        self.check_tables(&tables)?;
        self.structured = (!tables.is_empty()).then(|| Arc::new(tables));
        Ok(())
    }

    // Sweep the occupied rectangles by row without enumerating any interior cells.
    fn check_tables(&self, tables: &[StructuredTable]) -> Result<(), TableError> {
        if tables.is_empty() {
            return Ok(());
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut events = Vec::new();
        let count = self
            .merged
            .len()
            .saturating_add(tables.len())
            .saturating_mul(2);
        events
            .try_reserve_exact(count)
            .map_err(|_| TableError::ResourceLimit)?;
        let mut record = |rows: Range<u32>, cols: Range<u32>| {
            events.push((rows.start, true, cols.start, cols.end));
            events.push((rows.end, false, cols.start, cols.end));
        };
        for t in tables {
            t.check(self)?;
            if !ids.insert(t.id) || !names.insert(t.name.to_uppercase()) {
                return Err(TableError::InvalidLayout);
            }
            record(t.rows.clone(), t.column_range());
        }
        for ((row, col), cell) in self.merged_cells() {
            record(row..row + cell.row_span, col..col + cell.column_span);
        }
        events.sort_unstable();
        let mut active = BTreeMap::new();
        for (_, open, start, end) in events {
            if !open {
                active.remove(&start);
            } else if active
                .range(..end)
                .next_back()
                .is_some_and(|(_, &right)| right > start)
            {
                return Err(TableError::InvalidLayout);
            } else {
                active.insert(start, end);
            }
        }
        Ok(())
    }

    pub(crate) fn check_structured(
        &self,
        model: &Model,
        owner: Option<ObjectId>,
    ) -> Result<(), ModelError> {
        let tables = self.structured_tables();
        if tables.is_empty() {
            return Ok(());
        }
        self.check_tables(tables)
            .map_err(|_| ModelError::InvalidLocation)?;
        let names: BTreeSet<_> = tables.iter().map(|t| t.name.to_uppercase()).collect();
        let ids: BTreeSet<_> = tables.iter().map(|t| t.id).collect();
        if model
            .defined_names()
            .any(|entry| names.contains(&entry.name.to_uppercase()))
        {
            return Err(ModelError::NameConflict);
        }
        for &id in model.order() {
            if Some(id) != owner
                && let Object::Table(other) = model.object(id)?
                && other
                    .structured_tables()
                    .iter()
                    .any(|t| ids.contains(&t.id) || names.contains(&t.name.to_uppercase()))
            {
                return Err(ModelError::NameConflict);
            }
        }
        Ok(())
    }
}

impl Model {
    pub fn structured_table(&self, name: &str) -> Option<(ObjectId, &StructuredTable)> {
        let key = name.to_uppercase();
        self.order().iter().find_map(|&id| {
            let Object::Table(table) = self.object(id).ok()? else {
                return None;
            };
            table
                .structured_tables()
                .iter()
                .find(|t| t.name.to_uppercase() == key)
                .map(|t| (id, t))
        })
    }

    pub(crate) fn check_table_name(&self, name: &str) -> Result<(), ModelError> {
        if self.structured_table(name).is_some() {
            return Err(ModelError::NameConflict);
        }
        Ok(())
    }
}
