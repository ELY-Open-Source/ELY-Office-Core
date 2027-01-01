//! Worksheet-owned PivotTable layouts and typed source records.
mod cache;
mod form;

use std::collections::HashSet;
use std::sync::Arc;

use super::{Table, TableError};
use crate::{CellAddress, CellRange, Model, ModelError, Object, ObjectId};
pub use cache::{PivotCache, PivotItem};
pub use form::{PivotForm, PivotReport, PivotSort};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PivotFunction {
    Sum,
    Count,
    CountNumbers,
    Average,
    Min,
    Max,
    Product,
    StdDev,
    StdDevP,
    Variance,
    VarianceP,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PivotPeriod {
    Year,
    Quarter,
    Month,
    Day,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PivotGroup {
    Numbers {
        start: PivotItem,
        end: PivotItem,
        step: PivotItem,
    },
    Date {
        period: PivotPeriod,
        excel1904: bool,
    },
    Items(Vec<(String, Vec<PivotItem>)>),
}

impl PivotGroup {
    pub fn numbers(start: f64, end: f64, step: f64) -> Result<Self, TableError> {
        let group = Self::Numbers {
            start: PivotItem::number(start)?,
            end: PivotItem::number(end)?,
            step: PivotItem::number(step)?,
        };
        group.validate()?;
        Ok(group)
    }

    fn validate(&self) -> Result<(), TableError> {
        match self {
            Self::Numbers { start, end, step } => {
                let first = start.as_number().ok_or(TableError::InvalidLayout)?;
                let last = end.as_number().ok_or(TableError::InvalidLayout)?;
                let step = step.as_number().ok_or(TableError::InvalidLayout)?;
                if first >= last
                    || step <= 0.
                    || !(1.0..=9_007_199_254_740_991.).contains(&((last - first) / step).ceil())
                {
                    return Err(TableError::InvalidLayout);
                }
            }
            Self::Items(groups) => {
                let mut names = HashSet::new();
                let mut seen = HashSet::new();
                if groups.is_empty()
                    || groups.iter().any(|(name, items)| {
                        !valid_label(name)
                            || !names.insert(name.to_lowercase())
                            || items.is_empty()
                            || items.iter().any(|item| !seen.insert(item))
                    })
                {
                    return Err(TableError::InvalidLayout);
                }
            }
            Self::Date { .. } => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotField {
    /// Zero-based index in the source, independent of the worksheet column.
    pub field: u32,
    pub subtotal: bool,
    pub group: Option<PivotGroup>,
    /// Selected raw items. None includes all current and future values.
    pub include: Option<Vec<PivotItem>>,
    pub sort: PivotSort,
    /// Displayed keys in stored order. Empty when the sort alone decides.
    pub order: Vec<PivotItem>,
    /// Applies to row fields of a layout with a `report`.
    pub form: PivotForm,
    /// A heading row carries the subtotal of its item.
    pub subtotal_top: bool,
}

impl PivotField {
    pub fn new(field: u32) -> Self {
        Self {
            field,
            subtotal: false,
            group: None,
            include: None,
            sort: PivotSort::default(),
            order: Vec::new(),
            form: PivotForm::default(),
            subtotal_top: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotMeasure {
    pub field: u32,
    pub function: PivotFunction,
    pub caption: String,
}

/// Keeps the records whose date lies on one of these whole days, both ends included.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PivotDates {
    pub field: u32,
    /// Day serials in the date system of the workbook.
    pub first: i32,
    pub last: i32,
}

impl PivotDates {
    pub fn contains(&self, item: &PivotItem) -> bool {
        item.as_number()
            .is_some_and(|n| (f64::from(self.first)..=f64::from(self.last)).contains(&n.floor()))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PivotAxis {
    Rows,
    Columns,
    Pages,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotLayout {
    pub name: String,
    pub source: CellRange,
    pub anchor: CellAddress,
    pub rows: Vec<PivotField>,
    pub columns: Vec<PivotField>,
    pub pages: Vec<PivotField>,
    /// Fields on no axis. Their selection leaves records out without a cell in the report.
    pub filters: Vec<PivotField>,
    /// Each field is also on an axis or in `filters`.
    pub dates: Vec<PivotDates>,
    pub values: Vec<PivotMeasure>,
    pub row_grand_totals: bool,
    pub column_grand_totals: bool,
    pub grand_total_caption: Option<String>,
    /// The layout of an Excel report. None repeats every label and puts the headings above the values.
    pub report: Option<PivotReport>,
}

fn valid_label(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\0') && s.encode_utf16().count() <= 32_767
}

impl PivotLayout {
    pub fn new(name: impl Into<String>, source: CellRange, anchor: CellAddress) -> Self {
        Self {
            name: name.into(),
            source,
            anchor,
            rows: Vec::new(),
            columns: Vec::new(),
            pages: Vec::new(),
            filters: Vec::new(),
            dates: Vec::new(),
            values: Vec::new(),
            row_grand_totals: true,
            column_grand_totals: true,
            grand_total_caption: None,
            report: None,
        }
    }

    /// Every field that is on an axis or filters without one.
    pub fn placed(&self) -> impl Iterator<Item = &PivotField> {
        self.rows
            .iter()
            .chain(&self.columns)
            .chain(&self.pages)
            .chain(&self.filters)
    }

    fn axis(&mut self, axis: PivotAxis) -> &mut Vec<PivotField> {
        match axis {
            PivotAxis::Rows => &mut self.rows,
            PivotAxis::Columns => &mut self.columns,
            PivotAxis::Pages => &mut self.pages,
        }
    }

    /// Position refers to the destination after removing the previous occurrence.
    pub fn place(
        &mut self,
        field: u32,
        axis: PivotAxis,
        position: usize,
    ) -> Result<(), TableError> {
        let fields = self.axis(axis);
        let len = fields.len() - usize::from(fields.iter().any(|f| f.field == field));
        if position > len || field >= self.source.column_count {
            return Err(TableError::InvalidLayout);
        }
        let item = self.remove(field).unwrap_or_else(|| PivotField::new(field));
        self.axis(axis).insert(position, item);
        Ok(())
    }

    pub fn remove(&mut self, field: u32) -> Option<PivotField> {
        for fields in [
            &mut self.rows,
            &mut self.columns,
            &mut self.pages,
            &mut self.filters,
        ] {
            if let Some(index) = fields.iter().position(|f| f.field == field) {
                return Some(fields.remove(index));
            }
        }
        None
    }

    pub fn move_value(&mut self, from: usize, to: usize) -> Result<(), TableError> {
        if from >= self.values.len() || to >= self.values.len() {
            return Err(TableError::InvalidLayout);
        }
        let value = self.values.remove(from);
        self.values.insert(to, value);
        Ok(())
    }

    pub fn validate(&self) -> Result<(), TableError> {
        let source = self.source;
        if !valid_label(&self.name)
            || source.row_count < 2
            || source.column_count == 0
            || source.first_row.checked_add(source.row_count).is_none()
            || source
                .first_column
                .checked_add(source.column_count)
                .is_none()
            || self
                .grand_total_caption
                .as_deref()
                .is_some_and(|s| !valid_label(s))
            || (self.rows.is_empty() && self.columns.is_empty() && self.values.is_empty())
            || self.report.as_ref().is_some_and(|r| !r.valid(self))
        {
            return Err(TableError::InvalidLayout);
        }
        if self.placed().count() > 256 || self.values.len() > 256 {
            return Err(TableError::ResourceLimit);
        }
        let mut fields = HashSet::new();
        for field in self.placed() {
            if field.field >= source.column_count
                || !fields.insert(field.field)
                || field.include.as_ref().is_some_and(|values| {
                    let mut unique = HashSet::new();
                    values.iter().any(|value| !unique.insert(value))
                })
            {
                return Err(TableError::InvalidLayout);
            }
            if let Some(group) = &field.group {
                group.validate()?;
            }
        }
        let mut dated = HashSet::new();
        for dates in &self.dates {
            if dates.first > dates.last
                || !fields.contains(&dates.field)
                || !dated.insert(dates.field)
            {
                return Err(TableError::InvalidLayout);
            }
        }
        let mut names = HashSet::new();
        for value in &self.values {
            if value.field >= source.column_count
                || !valid_label(&value.caption)
                || !names.insert(value.caption.to_lowercase())
            {
                return Err(TableError::InvalidLayout);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PivotTable {
    pub layout: PivotLayout,
    /// Complete materialized rectangle, including any report filters.
    pub output: CellRange,
    pub cache: Arc<PivotCache>,
}

fn intersects(a: CellRange, b: CellRange) -> bool {
    a.table == b.table
        && a.first_row < b.first_row.saturating_add(b.row_count)
        && b.first_row < a.first_row.saturating_add(a.row_count)
        && a.first_column < b.first_column.saturating_add(b.column_count)
        && b.first_column < a.first_column.saturating_add(a.column_count)
}

impl Table {
    pub fn pivots(&self) -> &[PivotTable] {
        self.pivots.as_deref().unwrap_or_default()
    }

    fn pivot_space(&self, output: CellRange) -> bool {
        !self
            .structured_tables()
            .iter()
            .any(|t| intersects(output, t.range(output.table)))
            && !self.filters().iter().any(|f| {
                intersects(
                    output,
                    CellRange {
                        table: output.table,
                        first_row: f.rows.start,
                        row_count: f.rows.end - f.rows.start,
                        first_column: f.columns.start,
                        column_count: f.columns.end - f.columns.start,
                    },
                )
            })
            && !self.merged_cells().any(|((row, column), cell)| {
                intersects(
                    output,
                    CellRange {
                        table: output.table,
                        first_row: row,
                        row_count: cell.row_span,
                        first_column: column,
                        column_count: cell.column_span,
                    },
                )
            })
    }

    pub fn set_pivots(&mut self, value: Vec<PivotTable>) -> Result<(), TableError> {
        let mut names = HashSet::new();
        for (i, pivot) in value.iter().enumerate() {
            let layout = &pivot.layout;
            layout.validate()?;
            let output = pivot.output;
            if !output.fits(self)
                || output.table != layout.anchor.table
                || output.first_row != layout.anchor.row
                || output.first_column != layout.anchor.column
                || !names.insert(layout.name.to_lowercase())
                || layout.source.column_count as usize != pivot.cache.fields().len()
                || (layout.source.table == output.table && !layout.source.fits(self))
                || intersects(layout.source, output)
                || !self.pivot_space(output)
                || value[..i].iter().any(|other| {
                    other.output.table != output.table || intersects(other.output, output)
                })
            {
                return Err(TableError::InvalidLayout);
            }
        }
        self.pivots = (!value.is_empty()).then(|| Arc::from(value));
        Ok(())
    }

    pub(crate) fn check_pivots(
        &self,
        model: &Model,
        owner: Option<ObjectId>,
    ) -> Result<(), ModelError> {
        for pivot in self.pivots() {
            let source = pivot.layout.source;
            let sheet = if Some(source.table) == owner {
                self
            } else if let Object::Table(sheet) = model.object(source.table)? {
                sheet
            } else {
                return Err(ModelError::InvalidRange(source));
            };
            if !source.fits(sheet) {
                return Err(ModelError::InvalidRange(source));
            }
            if Some(pivot.output.table) != owner
                || !pivot.output.fits(self)
                || !self.pivot_space(pivot.output)
            {
                return Err(ModelError::InvalidRange(pivot.output));
            }
        }
        Ok(())
    }
}
