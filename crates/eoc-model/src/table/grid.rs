//! Worksheet coordinates are zero-based, with half-open row and column ranges.
mod digits;
mod regions;
mod tracks;

use super::{BorderLine, CellDirection, CellLook, CellReading, LookPart, TableError};
pub use digits::{digits_from_width, width_from_digits};
use regions::Regions;
use std::ops::Range;
use std::sync::Arc;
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
    /// A merged range takes its outline from the anchor (ODF) instead of its outer cells.
    pub anchor_borders: bool,
    panes: GridPanes,
    unlocked: Regions<()>,
    concealed: Regions<()>,
    wrapped: Regions<()>,
    bold: Regions<()>,
    directions: Regions<CellReading>,
    numbers: Regions<Arc<str>>,
    looks: Regions<Arc<CellLook>>,
}

impl WorksheetGrid {
    /// Effective numbers may be stored on individual cells or on the grid. The same cells may be cut into other ranges.
    pub fn same_layout(&self, other: &Self) -> bool {
        self.rows == other.rows
            && self.columns == other.columns
            && self.rtl == other.rtl
            && self.panes == other.panes
            && self.unlocked.covers_same(&other.unlocked)
            && self.concealed.covers_same(&other.concealed)
            && self.wrapped.covers_same(&other.wrapped)
            && self.bold.covers_same(&other.bold)
            && self.directions.covers_same(&other.directions)
            && self.looks.covers_same(&other.looks)
    }

    /// Whether nothing differs but the attributes of these cells. With `formats` the look of every cell may differ too,
    /// but not its lock.
    pub(crate) fn same_outside(&self, other: &Self, cells: &[(u32, u32)], formats: bool) -> bool {
        let stripped = |grid: &Self| -> Result<Self, TableError> {
            let mut grid = grid.clone();
            if formats {
                grid.wrapped = Regions::default();
                grid.bold = Regions::default();
                grid.directions = Regions::default();
                grid.numbers = Regions::default();
                grid.looks = Regions::default();
            }
            for &(row, column) in cells {
                let (rows, columns) = (row..row + 1, column..column + 1);
                grid.unlocked.set(rows.clone(), columns.clone(), None)?;
                grid.concealed.set(rows.clone(), columns.clone(), None)?;
                if !formats {
                    grid.wrapped.set(rows.clone(), columns.clone(), None)?;
                    grid.bold.set(rows.clone(), columns.clone(), None)?;
                    grid.directions.set(rows.clone(), columns.clone(), None)?;
                    grid.numbers.set(rows.clone(), columns.clone(), None)?;
                    grid.looks.set(rows, columns, None)?;
                }
            }
            Ok(grid)
        };
        let (Ok(a), Ok(b)) = (stripped(self), stripped(other)) else {
            return false;
        };
        a.rows == b.rows
            && a.columns == b.columns
            && a.rtl == b.rtl
            && a.anchor_borders == b.anchor_borders
            && a.panes == b.panes
            && a.unlocked.covers_same(&b.unlocked)
            && a.concealed.covers_same(&b.concealed)
            && a.wrapped.covers_same(&b.wrapped)
            && a.bold.covers_same(&b.bold)
            && a.directions.covers_same(&b.directions)
            && a.numbers.covers_same(&b.numbers)
            && a.looks.covers_same(&b.looks)
    }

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
            .map(|(rows, columns, _)| (rows, columns))
    }

    /// Whether the formula is kept from the user while the sheet is protected.
    pub fn is_concealed(&self, row: u32, column: u32) -> bool {
        self.concealed.get(row, column).is_some()
    }

    pub fn set_concealed(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        concealed: bool,
    ) -> Result<(), TableError> {
        self.concealed.set(rows, columns, concealed.then_some(()))
    }

    pub fn concealed(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>)> + '_ {
        self.concealed
            .iter()
            .map(|(rows, columns, _)| (rows, columns))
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
        self.bold.iter().map(|(r, c, _)| (r, c))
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
            .map(|(rows, columns, _)| (rows, columns))
    }

    pub fn direction(&self, row: u32, column: u32) -> CellDirection {
        self.reading(row, column)
            .map(CellReading::direction)
            .unwrap_or_default()
    }

    /// `None` leaves the order of a text to its first letter.
    pub fn reading(&self, row: u32, column: u32) -> Option<CellReading> {
        self.directions.get(row, column).copied()
    }

    /// `None` takes the statement away.
    pub fn set_direction(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        direction: impl Into<Option<CellReading>>,
    ) -> Result<(), TableError> {
        self.directions.set(rows, columns, direction.into())
    }

    pub fn directions(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>, CellReading)> + '_ {
        self.directions
            .iter()
            .map(|(r, c, &direction)| (r, c, direction))
    }

    /// Inherited codes cover empty tracks as well as cells with values.
    pub fn number_format(&self, row: u32, column: u32) -> Option<&str> {
        self.numbers.get(row, column).map(AsRef::as_ref)
    }

    pub fn set_number_format(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        code: Option<&str>,
    ) -> Result<(), TableError> {
        if let Some(s) = code {
            super::values::validate_code(rows.start, columns.start, s)?;
        }
        self.numbers.set(rows, columns, code.map(Arc::from))
    }

    pub fn number_format_ranges(
        &self,
    ) -> impl Iterator<Item = (Range<u32>, Range<u32>, &str)> + '_ {
        self.numbers
            .iter()
            .map(|(rows, cols, code)| (rows, cols, code.as_ref()))
    }

    pub(super) fn number_formats_differ(&self, rows: &Range<u32>, columns: &Range<u32>) -> bool {
        self.numbers.differ(rows, columns)
    }

    /// Whether some row of the area is formatted unlike another one. Number codes are not compared.
    pub fn row_formats_differ(&self, rows: &Range<u32>, columns: &Range<u32>) -> bool {
        self.unlocked.differ(rows, columns)
            || self.concealed.differ(rows, columns)
            || self.wrapped.differ(rows, columns)
            || self.bold.differ(rows, columns)
            || self.directions.differ(rows, columns)
            || self.looks.differ(rows, columns)
    }

    /// Moves cell formats with their rows. Number codes travel with the cells instead.
    pub fn reorder_row_formats(
        &mut self,
        rows: &Range<u32>,
        columns: &Range<u32>,
        place: impl Fn(Range<u32>) -> Vec<Range<u32>>,
    ) -> Result<(), TableError> {
        self.unlocked.reorder(rows, columns, &place)?;
        self.concealed.reorder(rows, columns, &place)?;
        self.wrapped.reorder(rows, columns, &place)?;
        self.bold.reorder(rows, columns, &place)?;
        self.directions.reorder(rows, columns, &place)?;
        self.looks.reorder(rows, columns, &place)
    }

    pub fn look(&self, row: u32, column: u32) -> Option<&CellLook> {
        self.looks.get(row, column).map(AsRef::as_ref)
    }

    /// Cells that receive the same reference share one record.
    pub fn set_look(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        look: Option<Arc<CellLook>>,
    ) -> Result<(), TableError> {
        let look = look.filter(|look| **look != CellLook::default());
        if let Some(look) = &look {
            look.validate()?;
        }
        self.looks.set(rows, columns, look)
    }

    pub fn looks(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>, &Arc<CellLook>)> + '_ {
        self.looks.iter()
    }

    /// Disjoint parts that cover the whole range, including the cells without a record.
    pub fn looks_in(&self, rows: Range<u32>, columns: Range<u32>) -> Vec<LookPart<'_>> {
        let parts = self.looks.pieces(rows, columns);
        parts
            .into_iter()
            .map(|(r, c, look)| (r, c, look.map(AsRef::as_ref)))
            .collect()
    }

    /// Change every record in the range. Cells outside it keep the original they shared.
    pub fn update_look(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        mut change: impl FnMut(&mut CellLook),
    ) -> Result<(), TableError> {
        if rows.is_empty() || columns.is_empty() {
            return Err(TableError::EmptySpan {
                row: rows.start,
                column: columns.start,
            });
        }
        let mut patches = Vec::new();
        for (r, c, old) in self.looks_in(rows, columns) {
            let original = old.cloned().unwrap_or_default();
            let mut next = original.clone();
            change(&mut next);
            if next == original {
                continue;
            }
            next.validate()?;
            patches.push((r, c, (next != CellLook::default()).then(|| Arc::new(next))));
        }
        self.patch_looks(patches)
    }

    pub(super) fn patch_looks(
        &mut self,
        patches: Vec<super::look::Patch>,
    ) -> Result<(), TableError> {
        self.looks.patch(patches)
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
            || !self.concealed.fits(rows, columns)
            || !self.wrapped.fits(rows, columns)
            || !self.bold.fits(rows, columns)
            || !self.directions.fits(rows, columns)
            || !self.numbers.fits(rows, columns)
            || !self.looks.fits(rows, columns)
        {
            return Err(TableError::InvalidLayout);
        }
        Ok(())
    }

    /// Inserted tracks look like the one before them. A border stays only where the next track has the same one.
    fn follow(&mut self, rows: bool, edit: Edit) -> Result<(), TableError> {
        let tracks = if rows {
            &mut self.rows
        } else {
            &mut self.columns
        };
        tracks.follow(edit)?;
        self.looks.adjust(rows, edit, |look, behind| {
            let other = behind.map(|look| look.borders).unwrap_or_default();
            let borders = look.borders.shared(&other);
            if borders == look.borders {
                return Some(Arc::clone(look));
            }
            let look = CellLook {
                borders,
                ..(**look).clone()
            };
            (look != CellLook::default()).then(|| Arc::new(look))
        })
    }

    /// Gives `count` tracks that went in before all others the formats of the columns or rows that they
    /// cross, which reach the end at `length`.
    pub fn cross_first(&mut self, rows: bool, count: u32, length: u32) -> Result<(), TableError> {
        self.unlocked.cross(rows, count, length)?;
        self.concealed.cross(rows, count, length)?;
        self.wrapped.cross(rows, count, length)?;
        self.bold.cross(rows, count, length)?;
        self.directions.cross(rows, count, length)?;
        self.numbers.cross(rows, count, length)?;
        self.looks.cross(rows, count, length)
    }

    /// Rows that Excel 16.0.20625 makes a screen pixel higher for a line above them, and for one below. A
    /// line of two pixels takes room in the row above it, a wider one in both rows.
    pub fn line_sides(&self) -> [Vec<Range<u32>>; 2] {
        const PIXEL: u32 = crate::EMU_PER_LOGICAL_PX as u32;
        let width = |line: Option<BorderLine>| line.map_or(0, |line| line.width_emu / PIXEL);
        let (mut above, mut below) = (Vec::new(), Vec::new());
        for (rows, _, look) in self.looks() {
            let (top, bottom) = (width(look.borders.top), width(look.borders.bottom));
            if top > 2 {
                above.push(rows.clone());
            }
            if top > 1 && rows.end > 1 {
                below.push(rows.start.saturating_sub(1)..rows.end - 1);
            }
            if bottom > 2 {
                above.push(rows.start + 1..rows.end + 1);
            }
            if bottom > 1 {
                below.push(rows);
            }
        }
        [above, below].map(|side| {
            let side = tracks::union(side).into_iter();
            side.map(|(rows, ())| rows).collect()
        })
    }

    /// Pixels that rows get for the lines at both edges.
    pub fn line_room(&self) -> Vec<(Range<u32>, u32)> {
        let sides = self.line_sides();
        let mut edges: Vec<_> = sides
            .iter()
            .flatten()
            .flat_map(|rows| [rows.start, rows.end])
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let has = |side: &[Range<u32>], row: u32| {
            let at = side.partition_point(|rows| rows.end <= row);
            side.get(at).is_some_and(|rows| rows.contains(&row))
        };
        let spans = edges.windows(2).map(|pair| {
            let count = sides.iter().filter(|side| has(side, pair[0])).count();
            (pair[0]..pair[1], count as u32)
        });
        spans.filter(|(_, count)| *count > 0).collect()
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
            anchor_borders: self.anchor_borders,
            panes: self.panes,
            unlocked: self.unlocked.resized(rows, edit)?,
            concealed: self.concealed.resized(rows, edit)?,
            wrapped: self.wrapped.resized(rows, edit)?,
            bold: self.bold.resized(rows, edit)?,
            directions: self.directions.resized(rows, edit)?,
            numbers: self.numbers.resized(rows, edit)?,
            looks: self.looks.resized(rows, edit)?,
        };
        if insert && at > 0 {
            next.follow(rows, edit)?;
        }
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
