use std::collections::BTreeSet;
use std::ops::Range;

use super::{Table, TableError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterOperator {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilterCriterion {
    pub operator: FilterOperator,
    pub value: String,
}

/// A whole year, month, day, hour, minute or second.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DateSpan {
    /// Year, month, day, hour, minute and second.
    pub fields: [u16; 6],
    /// How many of the fields count, from the year on.
    pub depth: u8,
}

impl DateSpan {
    pub fn contains(&self, moment: [u16; 6]) -> bool {
        let depth = usize::from(self.depth).min(6);
        self.fields[..depth] == moment[..depth]
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FilterCondition {
    Preserved,
    Values {
        items: Vec<String>,
        blank: bool,
    },
    /// Excel stores the chosen dates of a column as spans, and its other values as texts.
    Dates {
        spans: Vec<DateSpan>,
        items: Vec<String>,
        blank: bool,
    },
    Custom {
        first: FilterCriterion,
        second: Option<FilterCriterion>,
        and: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FilterColumn {
    /// Zero-based offset from the first column in the filtered range.
    pub column: u32,
    pub condition: FilterCondition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AutoFilter {
    pub table_id: Option<u32>,
    /// The first row is a header, never a data row.
    pub rows: Range<u32>,
    pub columns: Range<u32>,
    pub criteria: Vec<FilterColumn>,
    pub excluded: Vec<Range<u32>>,
}

impl AutoFilter {
    pub fn validate(&self, sheet: &Table) -> Result<(), TableError> {
        if self.rows.is_empty()
            || self.columns.is_empty()
            || self.rows.end > sheet.rows()
            || self.columns.end > sheet.columns()
            || self.table_id == Some(0)
        {
            return Err(TableError::InvalidLayout);
        }
        let mut seen = BTreeSet::new();
        for rule in &self.criteria {
            if rule.column >= self.columns.end - self.columns.start
                || !seen.insert(rule.column)
                || matches!(&rule.condition, FilterCondition::Values{items,blank:false} if items.is_empty())
                || matches!(&rule.condition, FilterCondition::Dates{spans,..}
                    if spans.is_empty() || spans.iter().any(|span| !(1..=6).contains(&span.depth)))
            {
                return Err(TableError::InvalidLayout);
            }
        }
        let mut next = self.rows.start + 1;
        for span in &self.excluded {
            if span.is_empty()
                || span.start < next
                || span.end > self.rows.end
                || self.criteria.is_empty()
            {
                return Err(TableError::InvalidLayout);
            }
            next = span.end;
        }
        Ok(())
    }
}

impl Table {
    pub fn filters(&self) -> &[AutoFilter] {
        self.filters.as_deref().unwrap_or_default()
    }

    pub fn is_filtered_out(&self, row: u32) -> bool {
        self.grid().is_some_and(|g| g.rows.is_filtered_out(row))
    }

    pub fn set_filters(&mut self, mut filters: Vec<AutoFilter>) -> Result<(), TableError> {
        let mut excluded = Vec::new();
        let mut owners = BTreeSet::new();
        for filter in &mut filters {
            filter.validate(self)?;
            filter.excluded.dedup_by(|next, prev| {
                if next.start != prev.end {
                    return false;
                }
                prev.end = next.end;
                true
            });
            if !owners.insert(filter.table_id) {
                return Err(TableError::InvalidLayout);
            }
            filter.criteria.sort_unstable_by_key(|r| r.column);
            excluded
                .try_reserve(filter.excluded.len())
                .map_err(|_| TableError::ResourceLimit)?;
            excluded.extend(filter.excluded.iter().cloned());
        }
        filters.sort_unstable_by_key(|f| f.table_id);
        if !excluded.is_empty()
            || self
                .grid()
                .is_some_and(|g| g.rows.filtered().next().is_some())
        {
            self.grid_mut().rows.set_filtered(excluded)?;
        }
        self.filters = (!filters.is_empty()).then(|| filters.into());
        Ok(())
    }
}
