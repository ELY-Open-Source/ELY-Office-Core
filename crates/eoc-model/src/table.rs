use std::collections::{BTreeMap, BTreeSet};

use crate::StyleId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    pub text: String,
    pub row_span: u32,
    pub column_span: u32,
    pub style: Option<StyleId>,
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
    cells: BTreeMap<(u32, u32), Cell>,
    merged: BTreeSet<(u32, u32)>,
}

impl Table {
    pub fn new(rows: u32, columns: u32) -> Result<Self, TableError> {
        if rows == 0 || columns == 0 {
            return Err(TableError::EmptyTable { rows, columns });
        }
        Ok(Self {
            rows,
            columns,
            cells: BTreeMap::new(),
            merged: BTreeSet::new(),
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

    pub fn cells(&self) -> impl Iterator<Item = ((u32, u32), &Cell)> {
        self.cells.iter().map(|(&anchor, cell)| (anchor, cell))
    }

    pub fn remove(&mut self, row: u32, column: u32) -> Option<Cell> {
        self.merged.remove(&(row, column));
        self.cells.remove(&(row, column))
    }

    pub fn set(&mut self, row: u32, column: u32, cell: Cell) -> Result<(), TableError> {
        if cell.row_span == 0 || cell.column_span == 0 {
            return Err(TableError::EmptySpan { row, column });
        }
        let (Some(bottom), Some(right)) = (
            row.checked_add(cell.row_span),
            column.checked_add(cell.column_span),
        ) else {
            return Err(TableError::Overflow { row, column });
        };
        if bottom > self.rows || right > self.columns {
            return Err(TableError::OutOfBounds { row, column });
        }

        let anchor = (row, column);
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
        if cell.row_span > 1 || cell.column_span > 1 {
            self.merged.insert(anchor);
        } else {
            self.merged.remove(&anchor);
        }
        self.cells.insert(anchor, cell);
        Ok(())
    }
}
