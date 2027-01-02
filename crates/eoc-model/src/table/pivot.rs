//! Worksheet-owned PivotTable layouts and typed source records.
mod cache;
mod form;
mod formula;
mod kept;
mod limit;
mod lost;
mod pages;
mod painted;
mod show;
mod stack;

use std::collections::HashSet;
use std::sync::Arc;

use super::{Table, TableError};
use crate::{CellAddress, CellRange, Model, ModelError, Object, ObjectId};
pub use cache::{PivotCache, PivotItem, folded};
pub use form::{PivotForm, PivotReport, PivotSort};
pub use formula::PivotFormula;
pub use kept::KeptPivot;
pub use limit::{PivotLimit, PivotRule, PivotSortKey, PivotTest, PivotTop};
pub use lost::PivotLost;
pub use painted::{PivotPaint, PivotRegion};
pub use show::{PivotBase, PivotFieldKey, PivotMeasure, PivotShow};
pub use stack::PivotStack;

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

impl PivotFunction {
    /// The order in which a report lists chosen subtotals.
    pub const SUBTOTALS: [Self; 11] = [
        Self::Sum,
        Self::Count,
        Self::Average,
        Self::Max,
        Self::Min,
        Self::Product,
        Self::CountNumbers,
        Self::StdDev,
        Self::StdDevP,
        Self::Variance,
        Self::VarianceP,
    ];
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PivotPeriod {
    Year,
    Quarter,
    Month,
    Day,
    Hour,
    Minute,
    Second,
}

/// What a file adds to a group of numbers or dates: its name, its limits and the language of its labels.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PivotTexts {
    /// The field that holds the group. None when the group takes the place of the source field itself.
    pub name: Option<String>,
    /// Limits set by hand. The others follow the values.
    pub first: Option<PivotItem>,
    pub last: Option<PivotItem>,
    /// Days in one group of days.
    pub days: u32,
    /// Labels by position, such as the names of the months.
    pub words: Vec<String>,
    /// How labels write a day, in the letters y, m and d.
    pub pattern: String,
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
    /// Functions that the subtotal uses for every value, in the order of `PivotFunction::SUBTOTALS`.
    /// Empty for those of the values themselves.
    /// Needs a layout with a `report`.
    pub totals: Vec<PivotFunction>,
    pub group: Option<PivotGroup>,
    /// With these the keys of the group are its labels as texts.
    pub texts: Option<PivotTexts>,
    /// Selected raw items, or the selected labels of a `labelled` group. None includes all current and future values.
    pub include: Option<Vec<PivotItem>>,
    /// Keys shown as one line each, without the fields inside them. Needs a layout with a `report`.
    pub closed: Vec<PivotItem>,
    pub sort: PivotSort,
    /// Sorts by totals instead of labels. Needs a layout with a `report`.
    pub by: Option<PivotSortKey>,
    /// Displayed keys in stored order. Empty when the sort alone decides.
    pub order: Vec<PivotItem>,
    /// Applies to row fields of a layout with a `report`.
    pub form: PivotForm,
    /// Labels given to items in this report alone, by the key they stand for.
    pub captions: Vec<(PivotItem, String)>,
    /// What this report calls the field instead of its own name.
    pub heading: Option<String>,
    /// The label of its subtotals, with a question mark in place of the item.
    pub subtotal_caption: Option<String>,
    /// The number format of the labels. None leaves the cells as they are. Applies with a `report`.
    pub format: Option<String>,
    /// Every line shows the labels of this field. Without effect in the compact form.
    pub repeat: bool,
    /// A heading row carries the subtotal of its item.
    pub subtotal_top: bool,
}

impl PivotField {
    pub fn new(field: u32) -> Self {
        Self {
            field,
            subtotal: false,
            totals: Vec::new(),
            group: None,
            texts: None,
            include: None,
            closed: Vec::new(),
            sort: PivotSort::default(),
            by: None,
            order: Vec::new(),
            captions: Vec::new(),
            heading: None,
            subtotal_caption: None,
            form: PivotForm::default(),
            format: None,
            repeat: false,
            subtotal_top: true,
        }
    }

    /// The name of the group, when it is a field of its own beside its source field.
    pub fn name(&self) -> Option<&str> {
        self.texts.as_ref()?.name.as_deref()
    }

    /// What headings call this field.
    pub fn title<'a>(&'a self, names: &'a [String]) -> &'a str {
        let own = self.heading.as_deref().or(self.name());
        own.unwrap_or(&names[self.field as usize])
    }

    /// The label that this report gives an item instead of its own.
    pub fn caption(&self, item: &PivotItem) -> Option<&str> {
        let mut all = self.captions.iter();
        all.find(|(own, _)| own == item)
            .map(|(_, text)| text.as_str())
    }

    fn captions_fit(&self, excel: bool) -> bool {
        let (mut items, mut texts) = (HashSet::new(), HashSet::new());
        let named = [&self.heading, &self.subtotal_caption];
        let plain = self.captions.is_empty() && named.iter().all(|text| text.is_none());
        (plain || excel)
            && named.into_iter().flatten().all(|text| valid_label(text))
            && self.captions.iter().all(|(item, text)| {
                valid_label(text) && items.insert(item) && texts.insert(text.to_lowercase())
            })
    }

    /// Whether the keys are the labels of a group of numbers or dates, in the order of their limits.
    pub fn labelled(&self) -> bool {
        self.texts.is_some() && !matches!(self.group, Some(PivotGroup::Items(_)))
    }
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
    /// The range that a refresh reads. Columns can have come or gone since the last one.
    pub source: CellRange,
    /// The fields of the records. Calculated fields follow them.
    pub width: u32,
    /// The table or defined name that a refresh takes the source from. `source` is the range it had last.
    pub source_name: Option<String>,
    /// Set when the worksheet of the source is gone. `source` then only tells the size of the
    /// range and where it was, and names the worksheet of the report instead.
    pub lost: Option<PivotLost>,
    pub anchor: CellAddress,
    pub rows: Vec<PivotField>,
    pub columns: Vec<PivotField>,
    pub pages: Vec<PivotField>,
    /// How many filters stand in a column, or in a row, before the next one begins. 0 is no limit.
    pub page_wrap: u32,
    /// Filters fill rows instead of columns. Needs a layout with a `report`.
    pub pages_across: bool,
    /// Fields on no axis. Their selection leaves records out without a cell in the report. In a file it
    /// only counts while a slicer holds the field, as in Excel.
    pub filters: Vec<PivotField>,
    /// Each field is also on an axis or in `filters`.
    pub dates: Vec<PivotDates>,
    /// Rules for fields in the rows or columns. Needs a layout with a `report`.
    pub limits: Vec<PivotLimit>,
    /// Looks given by hand, in the order of the file.
    pub painted: Vec<PivotPaint>,
    pub values: Vec<PivotMeasure>,
    /// Fields made by formulas. Needs a layout with a `report`.
    pub calculated: Vec<PivotFormula>,
    /// The place of several values on an axis. None puts them behind the column fields.
    pub stack: Option<PivotStack>,
    pub row_grand_totals: bool,
    pub column_grand_totals: bool,
    pub grand_total_caption: Option<String>,
    /// The layout of an Excel report. None repeats every label and puts the headings above the values.
    pub report: Option<PivotReport>,
    /// A layout without a `report` from an older file, whose headings lack rows or columns that Excel
    /// needs. The next change of the report gives it these cells.
    pub tight: bool,
    /// The same for the empty row below the filters. Without it Excel destroys cells at its refresh.
    pub close: bool,
}

fn valid_label(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\0') && s.encode_utf16().count() <= 32_767
}

impl PivotLayout {
    pub fn new(name: impl Into<String>, source: CellRange, anchor: CellAddress) -> Self {
        Self {
            name: name.into(),
            width: source.column_count,
            source,
            source_name: None,
            lost: None,
            anchor,
            rows: Vec::new(),
            columns: Vec::new(),
            pages: Vec::new(),
            page_wrap: 0,
            pages_across: false,
            filters: Vec::new(),
            dates: Vec::new(),
            limits: Vec::new(),
            painted: Vec::new(),
            values: Vec::new(),
            calculated: Vec::new(),
            stack: None,
            row_grand_totals: true,
            column_grand_totals: true,
            grand_total_caption: None,
            report: None,
            tight: false,
            close: false,
        }
    }

    /// What a report shows for some combinations with chosen subtotals is not measured.
    fn totals_fit(&self) -> bool {
        let chosen = |fields: &[PivotField]| fields.iter().any(|field| !field.totals.is_empty());
        let valid = self.placed().all(|field| {
            let place = |own| PivotFunction::SUBTOTALS.iter().position(|f| f == own);
            (field.totals.is_empty() || field.subtotal && self.report.is_some())
                && field.totals.is_sorted_by(|a, b| place(a) < place(b))
        });
        // The innermost field shows its subtotals once, over all items outside it.
        let inner = |fields: &[PivotField]| {
            let last = fields.last().filter(|_| fields.len() > 1);
            last.is_some_and(|field| !field.totals.is_empty())
        };
        let stacked = |axis: PivotAxis, fields: &[PivotField]| {
            self.stack()
                .is_some_and(|stack| stack.axis == axis && (stack.position as usize) < fields.len())
        };
        let shares = self.values.iter().filter_map(|value| value.show.as_ref());
        let shares: Vec<_> = shares.collect();
        let (rows, columns) = (chosen(&self.rows), chosen(&self.columns));
        valid
            && !(inner(&self.rows) && stacked(PivotAxis::Rows, &self.rows))
            && !(inner(&self.columns) && stacked(PivotAxis::Columns, &self.columns))
            && !((inner(&self.rows) || inner(&self.columns)) && !self.limits.is_empty())
            && !(columns && self.values.len() > 1)
            && !(columns && !shares.is_empty())
            && !(rows
                && shares.iter().any(|show| {
                    !matches!(show, PivotShow::PercentOfColumn | PivotShow::PercentOfTotal)
                }))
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
        if position > len || field >= self.width {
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
        // Filters and sort keys name a value by its place.
        let moved = |place: &mut u32| {
            let old = *place as usize;
            *place = if old == from {
                to
            } else {
                old - usize::from(from < old && old <= to) + usize::from(to <= old && old < from)
            } as u32;
        };
        for limit in &mut self.limits {
            match &mut limit.rule {
                PivotRule::Values { measure, .. } | PivotRule::Top { measure, .. } => {
                    moved(measure);
                }
                _ => {}
            }
        }
        let fields = self.rows.iter_mut().chain(&mut self.columns);
        for by in fields.filter_map(|field| field.by.as_mut()) {
            moved(&mut by.measure);
        }
        Ok(())
    }

    /// Whether it has the fields it cannot be without. One with a `report` needs lines and values.
    pub fn filled(&self) -> bool {
        let stacked = self.stack().is_some_and(|s| s.axis == PivotAxis::Rows);
        let lines = !self.rows.is_empty() || stacked;
        if self.report.is_some() {
            lines && !self.values.is_empty()
        } else {
            !(self.rows.is_empty() && self.columns.is_empty() && self.values.is_empty())
        }
    }

    pub fn validate(&self) -> Result<(), TableError> {
        let source = self.source;
        if !valid_label(&self.name)
            || source.row_count < 2
            || source.column_count == 0
            || self.width == 0
            || source.first_row.checked_add(source.row_count).is_none()
            || source
                .first_column
                .checked_add(source.column_count)
                .is_none()
            || self
                .grand_total_caption
                .as_deref()
                .is_some_and(|s| !valid_label(s))
            || !self.filled()
            || self.report.as_ref().is_some_and(|r| !r.valid(self))
            || !self.stack_fits()
            || !self.totals_fit()
            || self.page_size().1 > 1 && self.report.is_none()
            || (self.tight || self.close) && self.report.is_some()
        {
            return Err(TableError::InvalidLayout);
        }
        if self.placed().count() > 256 || self.values.len() > 256 {
            return Err(TableError::ResourceLimit);
        }
        let mut fields = HashSet::new();
        let mut entries = HashSet::new();
        for field in self.placed() {
            fields.insert(field.field);
            // One source field can appear once by itself and once for each named group made from it.
            let name = field.name();
            if field.field >= self.width
                || !entries.insert((field.field, name.map(str::to_lowercase)))
                || name.is_some_and(|name| !valid_label(name))
                || field.texts.is_some() && field.group.is_none()
                || !field.captions_fit(self.report.is_some())
                || self.report.is_none() && !field.closed.is_empty()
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
        let shown: Vec<_> = self
            .rows
            .iter()
            .chain(&self.columns)
            .map(|field| (field.field, field.name()))
            .collect();
        let keyed = |key: &PivotFieldKey| shown.contains(&(key.field, key.name.as_deref()));
        let sorted = self.placed().filter_map(|field| field.by.as_ref());
        for by in sorted {
            if self.report.is_none()
                || by.measure as usize >= self.values.len()
                || !by.line.iter().all(|(key, _)| keyed(key))
            {
                return Err(TableError::InvalidLayout);
            }
        }
        let mut made = HashSet::new();
        for own in &self.calculated {
            if self.report.is_none()
                || !valid_label(&own.name)
                || own.formula.trim().is_empty()
                || own.formula.len() > 32_767
                || !made.insert(own.name.to_lowercase())
            {
                return Err(TableError::InvalidLayout);
            }
        }
        for limit in &self.limits {
            if self.report.is_none() || !keyed(&limit.field) || !limit.rule.valid(self.values.len())
            {
                return Err(TableError::InvalidLayout);
            }
        }
        for value in &self.values {
            // A base field lies in the rows or in the columns.
            if let Some(key) = value.show.as_ref().and_then(PivotShow::base)
                && !shown.contains(&(key.field, key.name.as_deref()))
            {
                return Err(TableError::InvalidLayout);
            }
            if value.field as usize >= self.width as usize + self.calculated.len()
                || !valid_label(&value.caption)
                || self.report.is_none() && value.show.is_some()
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
    /// The columns of the table itself. Filters in several columns can be wider.
    pub body_columns: u32,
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
                || pivot.body_columns == 0
                || pivot.body_columns > output.column_count
                || !names.insert(layout.name.to_lowercase())
                || layout.width as usize != pivot.cache.fields().len()
                || layout.lost.is_none()
                    && (layout.source.table == output.table && !layout.source.fits(self)
                        || pivot
                            .areas()
                            .iter()
                            .any(|area| intersects(layout.source, *area)))
                || !pivot.areas().iter().all(|area| self.pivot_space(*area))
                || value[..i].iter().any(|other| {
                    let areas = other.areas();
                    other.output.table != output.table
                        || pivot
                            .areas()
                            .iter()
                            .any(|own| areas.iter().any(|area| intersects(*area, *own)))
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
            let here = pivot.layout.lost.is_some();
            let sheet = if here || Some(source.table) == owner {
                self
            } else if let Object::Table(sheet) = model.object(source.table)? {
                sheet
            } else {
                return Err(ModelError::InvalidRange(source));
            };
            if !here && !source.fits(sheet) {
                return Err(ModelError::InvalidRange(source));
            }
            if Some(pivot.output.table) != owner
                || !pivot.output.fits(self)
                || !pivot.areas().iter().all(|area| self.pivot_space(*area))
            {
                return Err(ModelError::InvalidRange(pivot.output));
            }
        }
        Ok(())
    }
}
