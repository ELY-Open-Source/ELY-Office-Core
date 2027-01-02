//! What a fill takes along besides the contents: looks, merged cells and hyperlinks. The rules are Excel's answers in
//! tests/functions/excel-filled.tsv.
use std::ops::Range;

use eoc_model::{CellAddress, CellRange, ModelError, SheetLink, Table, WorksheetGrid};

use super::error;
use crate::organize::copy_look;
use crate::remap::{intersection, phase, tiles};

type Result<T> = std::result::Result<T, ModelError>;

/// A fill, which repeats the source over the destination. A source inside it stays where it is.
#[derive(Clone, Copy)]
pub(super) struct Spread {
    pub source: CellRange,
    pub destination: CellRange,
}

/// The copies of a part of a line that reach the destination, and whether each of them is complete. With `joined`, copies
/// that cover every line are one.
fn copies(
    (size, whole, phase): (u32, u32, u32),
    part: Range<u32>,
    joined: bool,
) -> impl Iterator<Item = (Range<u32>, bool)> {
    let single = (joined && part == (0..size)).then_some((0..whole, true));
    let several = single.is_none().then(|| {
        tiles(size, whole, phase, part.clone()).map(move |(from, at, count)| {
            let reached = part.start.max(from)..part.end.min(from + count);
            let complete = reached == part;
            let start = at + (reached.start - from);
            (start..start + (reached.end - reached.start), complete)
        })
    });
    single.into_iter().chain(several.into_iter().flatten())
}

fn same_look(grid: &WorksheetGrid, column: u32, a: u32, b: u32) -> bool {
    grid.is_locked(a, column) == grid.is_locked(b, column)
        && grid.is_concealed(a, column) == grid.is_concealed(b, column)
        && grid.stated_direction(a, column) == grid.stated_direction(b, column)
        && grid.is_bold(a, column) == grid.is_bold(b, column)
        && grid.is_wrapped(a, column) == grid.is_wrapped(b, column)
        && grid.look(a, column) == grid.look(b, column)
}

impl Spread {
    fn rows(self) -> (u32, u32, u32) {
        let down = phase(self.source, self.destination).0;
        (self.source.row_count, self.destination.row_count, down)
    }

    fn columns(self) -> (u32, u32, u32) {
        let right = phase(self.source, self.destination).1;
        (
            self.source.column_count,
            self.destination.column_count,
            right,
        )
    }

    /// The cells of the destination that take a part of the source, and whether each place has room for all of it.
    fn places(self, part: CellRange, joined: bool) -> Vec<(CellRange, bool)> {
        let (row, column) = (
            part.first_row - self.source.first_row,
            part.first_column - self.source.first_column,
        );
        let mut found = Vec::new();
        for (rows, high) in copies(self.rows(), row..row + part.row_count, joined) {
            for (columns, wide) in
                copies(self.columns(), column..column + part.column_count, joined)
            {
                let area = CellRange {
                    table: self.destination.table,
                    first_row: self.destination.first_row + rows.start,
                    first_column: self.destination.first_column + columns.start,
                    row_count: rows.end - rows.start,
                    column_count: columns.end - columns.start,
                };
                found.push((area, high && wide));
            }
        }
        found
    }

    pub fn looks(self, from: &Table, next: &mut Table, takes_lock: bool) -> Result<()> {
        if from.grid().is_none() && next.grid().is_none() {
            return Ok(());
        }
        let plain = WorksheetGrid::default();
        let grid = from.grid().unwrap_or(&plain);
        let CellRange {
            first_row,
            row_count,
            ..
        } = self.source;
        for column in self.source.first_column..self.source.first_column + self.source.column_count
        {
            let mut row = first_row;
            while row < first_row + row_count {
                let end = (row + 1..first_row + row_count)
                    .find(|&other| !same_look(grid, column, row, other))
                    .unwrap_or(first_row + row_count);
                let run = CellRange {
                    table: self.source.table,
                    first_row: row,
                    first_column: column,
                    row_count: end - row,
                    column_count: 1,
                };
                let input = CellAddress {
                    table: run.table,
                    row,
                    column,
                };
                for (area, _) in self.places(run, true) {
                    let rows = area.first_row..area.first_row + area.row_count;
                    let columns = area.first_column..area.first_column + area.column_count;
                    copy_look(from, next, input, (rows, columns), takes_lock)?;
                }
                row = end;
            }
        }
        Ok(())
    }

    /// Where merged cells of the source come to lie. Excel refuses a fill that would cut one.
    pub fn merges(self, from: &Table) -> Result<Vec<CellRange>> {
        let mut found = Vec::new();
        for ((row, column), cell) in from.merged_cells() {
            let merged = CellRange {
                table: self.source.table,
                first_row: row,
                first_column: column,
                row_count: cell.row_span,
                column_count: cell.column_span,
            };
            let Some(part) = intersection(merged, self.source) else {
                continue;
            };
            if part != merged {
                return Err(ModelError::InvalidRange(merged));
            }
            for (area, complete) in self.places(merged, false) {
                if !complete {
                    return Err(ModelError::InvalidRange(self.destination));
                }
                found.push(area);
            }
        }
        Ok(found)
    }

    /// The links of the filled cells go, and with `carried` those of the source arrive. A link that reaches beyond the
    /// filled cells stays.
    pub fn links(self, from: &Table, next: &mut Table, carried: bool) -> Result<()> {
        let area = |table, link: &SheetLink| CellRange {
            table,
            first_row: link.rows.start,
            first_column: link.columns.start,
            row_count: link.rows.end - link.rows.start,
            column_count: link.columns.end - link.columns.start,
        };
        let mut links = next.links().to_vec();
        links.retain(|link| {
            let covered = area(self.destination.table, link);
            intersection(covered, self.destination) != Some(covered)
        });
        if carried {
            for link in from.links() {
                let Some(part) = intersection(area(self.source.table, link), self.source) else {
                    continue;
                };
                links.extend(
                    self.places(part, true)
                        .into_iter()
                        .map(|(area, _)| SheetLink {
                            rows: area.first_row..area.first_row + area.row_count,
                            columns: area.first_column..area.first_column + area.column_count,
                            ..link.clone()
                        }),
                );
            }
        }
        if links != next.links() {
            next.set_links(links).map_err(error)?;
        }
        Ok(())
    }
}
