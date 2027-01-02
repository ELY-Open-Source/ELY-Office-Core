//! ISO/IEC 29500-1 §18.5.1. Table and column IDs belong to the file, independently of position.
use super::{FormulaKind, FormulaRegion, Table, TableError};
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
    /// Each cell of the calculated column is an array formula of its own.
    pub array: bool,
    pub total: TableTotal,
    /// A `TableTotal::Formula` is an array formula.
    pub total_array: bool,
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
                || column.name.is_empty()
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

    /// The data cells of the columns whose formula differs, unless the tables differ in something else.
    pub(crate) fn changed_columns(&self, other: &Table) -> Option<Vec<(Range<u32>, u32)>> {
        let (old, new) = (self.structured_tables(), other.structured_tables());
        let mut changed = Vec::new();
        for (a, b) in old.iter().zip(new) {
            let mut same = b.clone();
            for (own, (column, before)) in
                (a.column_range()).zip(same.columns.iter_mut().zip(&a.columns))
            {
                if column.calculated != before.calculated || column.array != before.array {
                    changed.push((a.data_rows(), own));
                    column.calculated.clone_from(&before.calculated);
                    column.array = before.array;
                }
            }
            if same != *a {
                return None;
            }
        }
        (old.len() == new.len()).then_some(changed)
    }

    pub fn set_structured_tables(
        &mut self,
        tables: Vec<StructuredTable>,
    ) -> Result<(), TableError> {
        let blocked = self.table_overlaps(&tables, self.formula_regions(), true)?;
        if !blocked.is_empty() {
            let mut formulas = self.formula_regions().to_vec();
            for index in blocked {
                let group = &mut formulas[index];
                let (row, column) = group.anchor();
                // A table may displace cached results. The anchor itself must remain outside the table.
                if tables
                    .iter()
                    .any(|t| t.rows.contains(&row) && t.column_range().contains(&column))
                {
                    return Err(TableError::InvalidLayout);
                }
                group.rows.end = group.rows.start + 1;
                group.columns.end = group.columns.start + 1;
            }
            self.check_tables(&tables, &formulas)?;
            self.formulas = Some(Arc::from(formulas));
        }
        self.structured = (!tables.is_empty()).then(|| Arc::new(tables));
        Ok(())
    }

    pub(super) fn check_tables(
        &self,
        tables: &[StructuredTable],
        formulas: &[FormulaRegion],
    ) -> Result<(), TableError> {
        self.table_overlaps(tables, formulas, false).map(|_| ())
    }

    fn table_overlaps(
        &self,
        tables: &[StructuredTable],
        formulas: &[FormulaRegion],
        allow_shrink: bool,
    ) -> Result<Vec<usize>, TableError> {
        if tables.is_empty() && formulas.is_empty() {
            return Ok(Vec::new());
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for t in tables {
            t.check(self)?;
            if !ids.insert(t.id) || !names.insert(t.name.to_uppercase()) {
                return Err(TableError::InvalidLayout);
            }
        }
        let merged = || {
            self.merged_cells()
                .map(|((r, c), cell)| (r..r + cell.row_span, c..c + cell.column_span, None))
        };
        let shared = |region: &FormulaRegion| matches!(region.kind, FormulaKind::Shared { .. });
        // Excel stores a formula in a merged cell as an array of its first cell.
        let owns_merge = |region: &FormulaRegion| {
            region.kind == FormulaKind::Dynamic
                && region.rows.len() == 1
                && region.columns.len() == 1
                && self.merged.contains(&region.anchor())
        };
        if !tables.is_empty() && formulas.iter().any(shared) {
            Self::check_overlap(
                merged().chain(
                    formulas
                        .iter()
                        .filter(|r| !owns_merge(r))
                        .map(|r| (r.rows.clone(), r.columns.clone(), None)),
                ),
            )?;
        }
        // An array of one cell may stand in a table. Only merged cells and other arrays bound it.
        let inside = |r: &FormulaRegion| {
            r.rows.len() == 1
                && r.columns.len() == 1
                && tables.iter().any(|t| {
                    t.rows.contains(&r.rows.start) && t.column_range().contains(&r.columns.start)
                })
        };
        if !tables.is_empty() && formulas.iter().any(inside) {
            let arrays = formulas.iter().filter(|r| !shared(r) && !owns_merge(r));
            Self::check_overlap(
                merged().chain(arrays.map(|r| (r.rows.clone(), r.columns.clone(), None))),
            )?;
        }
        let data = tables
            .iter()
            .map(|t| (t.rows.clone(), t.column_range(), None));
        let groups = formulas
            .iter()
            .enumerate()
            .filter(|(_, r)| !owns_merge(r))
            .filter(|(_, r)| tables.is_empty() || !shared(r) && !inside(r))
            .map(|(i, r)| {
                let spill = (allow_shrink && r.kind == FormulaKind::Dynamic).then_some(i);
                (r.rows.clone(), r.columns.clone(), spill)
            });
        Self::check_overlap(merged().chain(data).chain(groups))
    }

    // Only cached dynamic results can leave the sweep early when the table grows into them.
    fn check_overlap(
        ranges: impl Iterator<Item = (Range<u32>, Range<u32>, Option<usize>)>,
    ) -> Result<Vec<usize>, TableError> {
        let mut events = Vec::new();
        events
            .try_reserve_exact(ranges.size_hint().0.saturating_mul(2))
            .map_err(|_| TableError::ResourceLimit)?;
        for (rows, cols, spill) in ranges {
            events.push((rows.start, true, cols.start, cols.end, spill));
            events.push((rows.end, false, cols.start, cols.end, spill));
        }
        events.sort_unstable();
        let mut active = BTreeMap::new();
        let mut blocked = Vec::new();
        'event: for (_, open, start, end, spill) in events {
            if !open {
                if active.get(&start).is_some_and(|&(_, owner)| owner == spill) {
                    active.remove(&start);
                }
                continue;
            }
            while let Some((&left, &(right, owner))) = active.range(..end).next_back() {
                if right <= start {
                    break;
                }
                match (spill, owner) {
                    (Some(i), None) => {
                        blocked.push(i);
                        continue 'event;
                    }
                    (None, Some(i)) => {
                        blocked.push(i);
                        active.remove(&left);
                    }
                    _ => return Err(TableError::InvalidLayout),
                }
            }
            active.insert(start, (end, spill));
        }
        Ok(blocked)
    }

    pub(crate) fn check_structured(
        &self,
        model: &Model,
        owner: Option<ObjectId>,
    ) -> Result<(), ModelError> {
        let tables = self.structured_tables();
        self.check_formula_cells()
            .and_then(|()| self.check_tables(tables, self.formula_regions()))
            .map_err(|_| ModelError::InvalidLocation)?;
        if tables.is_empty() {
            return Ok(());
        }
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
