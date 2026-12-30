//! Worksheet coordinates are zero-based, with half-open row and column ranges.
mod regions;
mod tracks;

use super::{CellDirection, TableError};
use regions::Regions;
use std::ops::Range;
pub use tracks::GridTracks;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum GridPanes {
    #[default]
    Normal,
    Frozen {
        rows: u32,
        columns: u32,
    },
    /// Distances from the leading and top edges, before zoom.
    Split {
        x_emu: u64,
        y_emu: u64,
    },
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WorksheetGrid {
    pub rows: GridTracks,
    pub columns: GridTracks,
    pub rtl: bool,
    panes: GridPanes,
    unlocked: Regions<()>,
    wrapped: Regions<()>,
    bold: Regions<()>,
    directions: Regions<CellDirection>,
}

impl WorksheetGrid {
    pub fn panes(&self) -> GridPanes {
        self.panes
    }

    pub fn freeze(&mut self, rows: u32, columns: u32) -> Result<(), TableError> {
        self.panes = if rows == 0 && columns == 0 {
            GridPanes::Normal
        } else {
            GridPanes::Frozen { rows, columns }
        };
        Ok(())
    }

    pub fn split(&mut self, x_emu: u64, y_emu: u64) -> Result<(), TableError> {
        if x_emu > i64::MAX as u64 || y_emu > i64::MAX as u64 {
            return Err(TableError::InvalidLayout);
        }
        self.panes = if x_emu == 0 && y_emu == 0 {
            GridPanes::Normal
        } else {
            GridPanes::Split { x_emu, y_emu }
        };
        Ok(())
    }

    pub fn is_locked(&self, row: u32, column: u32) -> bool {
        self.unlocked.get(row, column).is_none()
    }

    pub fn set_locked(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        locked: bool,
    ) -> Result<(), TableError> {
        self.unlocked.set(rows, columns, (!locked).then_some(()))
    }

    pub fn unlocked(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>)> + '_ {
        self.unlocked
            .iter()
            .map(|(rows, columns, ())| (rows, columns))
    }

    pub fn is_bold(&self, row: u32, column: u32) -> bool {
        self.bold.get(row, column).is_some()
    }

    pub fn set_bold(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        bold: bool,
    ) -> Result<(), TableError> {
        self.bold.set(rows, columns, bold.then_some(()))
    }

    pub fn bold_ranges(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>)> + '_ {
        self.bold.iter().map(|(r, c, ())| (r, c))
    }

    pub fn is_wrapped(&self, row: u32, column: u32) -> bool {
        self.wrapped.get(row, column).is_some()
    }

    pub fn set_wrap(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        wrap: bool,
    ) -> Result<(), TableError> {
        self.wrapped.set(rows, columns, wrap.then_some(()))
    }

    pub fn wrapped(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>)> + '_ {
        self.wrapped
            .iter()
            .map(|(rows, columns, ())| (rows, columns))
    }

    pub fn direction(&self, row: u32, column: u32) -> CellDirection {
        self.directions.get(row, column).unwrap_or_default()
    }

    pub fn set_direction(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        direction: CellDirection,
    ) -> Result<(), TableError> {
        self.directions.set(
            rows,
            columns,
            (direction != CellDirection::default()).then_some(direction),
        )
    }

    pub fn directions(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>, CellDirection)> + '_ {
        self.directions.iter()
    }

    pub fn validate(&self, rows: u32, columns: u32) -> Result<(), TableError> {
        if rows == 0 || columns == 0 {
            return Err(TableError::EmptyTable { rows, columns });
        }
        if let GridPanes::Frozen {
            rows: top,
            columns: left,
        } = self.panes
            && (top > rows || left > columns)
        {
            return Err(TableError::InvalidLayout);
        }
        if !self.rows.fits(rows)
            || !self.columns.fits(columns)
            || !self.unlocked.fits(rows, columns)
            || !self.wrapped.fits(rows, columns)
            || !self.bold.fits(rows, columns)
            || !self.directions.fits(rows, columns)
        {
            return Err(TableError::InvalidLayout);
        }
        Ok(())
    }

    /// The owner validates the edit against the old dimensions before projecting the metadata.
    pub fn resized(
        &self,
        rows: bool,
        at: u32,
        count: u32,
        insert: bool,
    ) -> Result<Self, TableError> {
        let (row, column) = if rows { (at, 0) } else { (0, at) };
        if count == 0 {
            return Err(TableError::EmptySpan { row, column });
        }
        at.checked_add(count)
            .ok_or(TableError::Overflow { row, column })?;
        let edit = Edit { at, count, insert };
        let mut next = Self {
            rows: if rows {
                self.rows.resized(edit)?
            } else {
                self.rows.clone()
            },
            columns: if rows {
                self.columns.clone()
            } else {
                self.columns.resized(edit)?
            },
            rtl: self.rtl,
            panes: self.panes,
            unlocked: self.unlocked.resized(rows, edit)?,
            wrapped: self.wrapped.resized(rows, edit)?,
            bold: self.bold.resized(rows, edit)?,
            directions: self.directions.resized(rows, edit)?,
        };
        if let GridPanes::Frozen {
            rows: top,
            columns: left,
        } = self.panes
        {
            if rows {
                next.freeze(edit.edge(top, false)?, left)?;
            } else {
                next.freeze(top, edit.edge(left, false)?)?;
            }
        }
        Ok(next)
    }
}

#[derive(Clone, Copy)]
struct Edit {
    at: u32,
    count: u32,
    insert: bool,
}

impl Edit {
    fn edge(self, edge: u32, start: bool) -> Result<u32, TableError> {
        if !self.insert {
            return Ok(edge - edge.saturating_sub(self.at).min(self.count));
        }
        if edge > self.at || start && edge == self.at {
            edge.checked_add(self.count)
                .ok_or(TableError::InvalidLayout)
        } else {
            Ok(edge)
        }
    }

    fn project(self, range: &Range<u32>) -> Result<Option<Range<u32>>, TableError> {
        let span = self.edge(range.start, true)?..self.edge(range.end, false)?;
        Ok((!span.is_empty()).then_some(span))
    }
}
