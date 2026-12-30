mod document;
mod structure;
mod widths;

use std::sync::Arc;

use perennial::{OrdMap, OrdSet};

use crate::StyleId;
pub use document::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    pub text: String,
    pub row_span: u32,
    pub column_span: u32,
    pub style: Option<StyleId>,
}

impl Cell {
    fn is_merged(&self) -> bool {
        self.row_span > 1 || self.column_span > 1
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            text: String::new(),
            row_span: 1,
            column_span: 1,
            style: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableError {
    InvalidLayout,
    NestingLimit,
    ResourceLimit,
    InvalidCell {
        row: u32,
        column: u32,
    },
    ContentLoss {
        row: u32,
        column: u32,
    },
    EmptyTable {
        rows: u32,
        columns: u32,
    },
    EmptySpan {
        row: u32,
        column: u32,
    },
    Overflow {
        row: u32,
        column: u32,
    },
    OutOfBounds {
        row: u32,
        column: u32,
    },
    Overlap {
        row: u32,
        column: u32,
        other_row: u32,
        other_column: u32,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Table {
    rows: u32,
    columns: u32,
    pub(crate) cells: OrdMap<(u32, u32), Cell>,
    pub(crate) merged: OrdSet<(u32, u32)>,
    layout: Option<Arc<TableLayout>>,
}

impl Table {
    pub fn new(rows: u32, columns: u32) -> Result<Self, TableError> {
        if rows == 0 || columns == 0 {
            return Err(TableError::EmptyTable { rows, columns });
        }
        Ok(Self {
            rows,
            columns,
            cells: OrdMap::new(),
            merged: OrdSet::new(),
            layout: None,
        })
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn columns(&self) -> u32 {
        self.columns
    }

    pub fn cell(&self, row: u32, column: u32) -> Option<&Cell> {
        self.cells.get(&(row, column))
    }

    pub fn is_anchor(&self, row: u32, column: u32) -> bool {
        if row >= self.rows || column >= self.columns {
            return false;
        }
        self.cells.contains_key(&(row, column))
            || !self.merged.range(..(row, column)).any(|&(r, c)| {
                let cell = &self.cells[&(r, c)];
                r + cell.row_span > row && c <= column && c + cell.column_span > column
            })
    }

    pub fn cells(&self) -> impl Iterator<Item = ((u32, u32), &Cell)> {
        self.cells.iter().map(|(&anchor, cell)| (anchor, cell))
    }

    pub fn remove(&mut self, row: u32, column: u32) -> Option<Cell> {
        let removed = self.cells.remove(&(row, column))?;
        if removed.is_merged() {
            self.merged.remove(&(row, column));
        }
        if let Some(layout) = &mut self.layout
            && layout.cells.contains_key(&(row, column))
        {
            Arc::make_mut(layout).cells.remove(&(row, column));
            if layout.as_ref() == &TableLayout::default() {
                self.layout = None;
            }
        }
        Some(removed)
    }

    fn bounds(
        &self,
        row: u32,
        column: u32,
        row_span: u32,
        column_span: u32,
    ) -> Result<(u32, u32), TableError> {
        if row_span == 0 || column_span == 0 {
            return Err(TableError::EmptySpan { row, column });
        }
        let (Some(bottom), Some(right)) =
            (row.checked_add(row_span), column.checked_add(column_span))
        else {
            return Err(TableError::Overflow { row, column });
        };
        if bottom > self.rows || right > self.columns {
            return Err(TableError::OutOfBounds { row, column });
        }
        Ok((bottom, right))
    }

    pub fn set(&mut self, row: u32, column: u32, cell: Cell) -> Result<(), TableError> {
        let (bottom, right) = self.bounds(row, column, cell.row_span, cell.column_span)?;
        let anchor = (row, column);
        if let Some(layout) = &self.layout
            && let Some(properties) = layout.cells.get(&anchor)
        {
            properties.check_positions(row, column, &cell.text)?;
        }
        let previous = self.cells.get(&anchor);
        if let Some(old) = previous
            && old.row_span == cell.row_span
            && old.column_span == cell.column_span
        {
            if old != &cell {
                self.cells.insert(anchor, cell);
            }
            return Ok(());
        }
        let last = (bottom - 1, right - 1);
        // Only merged cells can reach the new rectangle from an earlier anchor.
        let earlier = self.merged.range(..anchor);
        let nearby = self.cells.range(anchor..=last).map(|(key, _)| key);
        for &(r, c) in earlier.chain(nearby) {
            if (r, c) == anchor || c >= right {
                continue;
            }
            let other = &self.cells[&(r, c)];
            if r + other.row_span > row && c + other.column_span > column {
                return Err(TableError::Overlap {
                    row,
                    column,
                    other_row: r,
                    other_column: c,
                });
            }
        }
        if cell.is_merged()
            && let Some(layout) = &self.layout
            && let Some((&(r, c), _)) = layout
                .cells
                .range(anchor..=last)
                .find(|&(&(r, c), _)| (r, c) != anchor && column <= c && c < right)
        {
            return Err(TableError::Overlap {
                row,
                column,
                other_row: r,
                other_column: c,
            });
        }
        if previous.is_some_and(Cell::is_merged) != cell.is_merged() {
            if cell.is_merged() {
                self.merged.insert(anchor);
            } else {
                self.merged.remove(&anchor);
            }
        }
        self.cells.insert(anchor, cell);
        Ok(())
    }
}
