//! Categories with several levels, and the points that a chart of a pivot table shows.
use std::ops::Range;

use super::{ChartKind, ErrorBars, Scalar, Series, SeriesData, count};
use crate::{CellRange, ObjectId};

/// A label above the innermost level. It stands for the points up to the next one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategorySpan {
    pub first: usize,
    pub label: String,
}

/// The stored points of a chart of a pivot table, which leaves totals out and names its own series.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PivotSeries {
    pub name_cells: Option<CellRange>,
    pub values: Vec<Option<Scalar>>,
    pub value_format: Option<String>,
    /// The innermost level.
    pub categories: Option<Vec<Option<String>>>,
    /// The levels above it, the nearest first.
    pub outer: Vec<Vec<CategorySpan>>,
}

impl PivotSeries {
    pub(super) fn valid(&self, series: &Series) -> bool {
        let points = self.values.len();
        let line = |range: CellRange| range.row_count == 1 || range.column_count == 1;
        series
            .values
            .is_some_and(|values| points as u64 <= count(values))
            && series.kind != ChartKind::Scatter
            && series.name_cell.is_none()
            && self.name_cells.is_none_or(line)
            && self.categories.is_some() == series.categories.is_some()
            && self.categories.as_ref().is_none_or(|v| v.len() == points)
            && (self.outer.is_empty() || self.categories.is_some())
            && self.outer.iter().all(|level| {
                level.windows(2).all(|pair| pair[0].first < pair[1].first)
                    && level.last().is_none_or(|span| span.first < points)
            })
    }

    pub(crate) fn bytes(&self) -> usize {
        let names = self.categories.iter().flatten();
        let names = names.map(|name| size_of_val(name) + name.as_ref().map_or(0, String::len));
        let spans = self.outer.iter().flatten();
        size_of::<Self>()
            + size_of_val(self.values.as_slice())
            + names.sum::<usize>()
            + spans
                .map(|span| size_of_val(span) + span.label.len())
                .sum::<usize>()
    }
}

/// The single rows or columns of a block of names, the innermost first.
pub(super) fn lines(all: CellRange, rows: bool) -> Vec<CellRange> {
    let count = if rows {
        all.row_count
    } else {
        all.column_count
    };
    let line = |index| {
        if rows {
            CellRange {
                first_row: all.first_row + index,
                row_count: 1,
                ..all
            }
        } else {
            CellRange {
                first_column: all.first_column + index,
                column_count: 1,
                ..all
            }
        }
    };
    (0..count).rev().map(line).collect()
}

impl Series {
    /// All points, also those in hidden rows.
    pub fn point_count(&self) -> u64 {
        match &self.pivot {
            Some(pivot) => pivot.values.len() as u64,
            None => self.values.map_or(1, count),
        }
    }

    pub fn name_range(&self) -> Option<CellRange> {
        let single = self.name_cell.map(|cell| CellRange {
            table: cell.table,
            first_row: cell.row,
            first_column: cell.column,
            row_count: 1,
            column_count: 1,
        });
        single.or_else(|| self.pivot.as_ref()?.name_cells)
    }

    /// The category cells of every level, the innermost first. Empty when they do not fit the values.
    pub fn category_levels(&self) -> Vec<CellRange> {
        let Some(all) = self.categories else {
            return Vec::new();
        };
        let line = all.row_count == 1 || all.column_count == 1;
        let Some(values) = self.values else {
            return if line { vec![all] } else { Vec::new() };
        };
        // Names beside a single point are levels only in its own row or column.
        let beside = values.table == all.table
            && if all.row_count == 1 {
                all.first_row == values.first_row
            } else {
                all.first_column == values.first_column
            };
        let single = count(values) == 1 && !beside;
        if self.pivot.is_some() || count(all) == count(values) || line && single {
            vec![all]
        } else if values.column_count == 1 && all.row_count == values.row_count {
            lines(all, false)
        } else if values.row_count == 1 && all.column_count == values.column_count {
            lines(all, true)
        } else if line {
            // Cells that went to another place leave the names and the values with different counts.
            vec![all]
        } else {
            Vec::new()
        }
    }

    pub fn level_count(&self) -> usize {
        match &self.pivot {
            Some(pivot) => usize::from(pivot.categories.is_some()) + pivot.outer.len(),
            None => self.category_levels().len(),
        }
    }

    /// The table of every range, to follow copies of tables.
    pub fn tables_mut(&mut self) -> impl Iterator<Item = &mut ObjectId> {
        let pivot = self.pivot.as_mut().and_then(|p| p.name_cells.as_mut());
        let amounts = self.look.errors.iter_mut().flat_map(ErrorBars::ranges_mut);
        [
            self.values.as_mut().map(|range| &mut range.table),
            self.categories.as_mut().map(|range| &mut range.table),
            self.name_cell.as_mut().map(|cell| &mut cell.table),
            pivot.map(|range| &mut range.table),
        ]
        .into_iter()
        .flatten()
        .chain(amounts.map(|range| &mut range.table))
    }

    /// The cells with the amounts of error bars.
    pub fn error_ranges(&self) -> impl Iterator<Item = CellRange> + '_ {
        self.look.errors.iter().flat_map(ErrorBars::ranges)
    }
}

impl SeriesData {
    /// The labels of an outer level with their places among the points that are not hidden.
    pub fn shown_spans<'a>(&self, level: &'a [CategorySpan]) -> Vec<(Range<usize>, &'a str)> {
        let (mut point, mut shown) = (0, 0);
        let mut pass = |until: usize| {
            while point < until {
                shown += usize::from(!self.is_hidden(point));
                point += 1;
            }
            shown
        };
        let ends = level.iter().skip(1).map(|span| span.first);
        level
            .iter()
            .zip(ends.chain([self.values.len()]))
            .map(|(span, end)| (pass(span.first)..pass(end), span.label.as_str()))
            .filter(|(places, _)| !places.is_empty())
            .collect()
    }

    /// The labels above the innermost one at a point, the outermost first.
    pub fn outer_labels(&self, point: usize) -> impl Iterator<Item = &str> {
        self.outer.iter().rev().filter_map(move |level| {
            let after = level.partition_point(|span| span.first <= point);
            Some(level.get(after.checked_sub(1)?)?.label.as_str())
        })
    }
}
