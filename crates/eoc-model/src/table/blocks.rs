//! Edits of tables whose cells hold blocks. They follow Word, which treats each row on its own.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use super::{Cell, CellLayout, PreferredWidth, RowLayout, Table, TableError, TableLayout};

/// A cell on a scale of twips, or of grid columns in a table without grid widths.
#[derive(Clone)]
struct Piece {
    rows: Range<u32>,
    left: u64,
    right: u64,
    layout: CellLayout,
}

/// Every cell of a table, apart from the grid that its rows happen to share.
struct Pieces<'t> {
    table: &'t Table,
    edges: Vec<u64>,
    /// Whether the scale is twips.
    sized: bool,
    cells: Vec<Piece>,
}

impl<'t> Pieces<'t> {
    fn new(table: &'t Table) -> Result<Self, TableError> {
        let widths = table.document_layout().map_or(&[][..], |l| &l.widths);
        let sized = !widths.is_empty() && !widths.contains(&0);
        let mut edges = vec![0];
        for column in 0..table.columns as usize {
            let width = if sized { u64::from(widths[column]) } else { 1 };
            edges.push(edges[column] + width);
        }
        let mut cells = Vec::new();
        for (row, column) in table.anchors()? {
            let (rows, columns) = table
                .cell(row, column)
                .map_or((1, 1), |cell| (cell.row_span, cell.column_span));
            let layout = table.document_layout();
            let layout = layout.and_then(|layout| layout.cells.get(&(row, column)));
            cells.push(Piece {
                rows: row..row + rows,
                left: edges[column as usize],
                right: edges[(column + columns) as usize],
                layout: layout.cloned().unwrap_or_default(),
            });
        }
        Ok(Self {
            table,
            edges,
            sized,
            cells,
        })
    }

    /// Moves cells sideways. A cell over several rows must move by the same distance in each.
    fn shift(&mut self, by: impl Fn(u32, &Piece) -> i64) -> Result<(), TableError> {
        for cell in &mut self.cells {
            let distance = by(cell.rows.start, cell);
            if cell.rows.clone().any(|row| by(row, cell) != distance) {
                return Err(TableError::InvalidLayout);
            }
            let moved = |edge: u64| {
                edge.checked_add_signed(distance)
                    .ok_or(TableError::InvalidLayout)
            };
            (cell.left, cell.right) = (moved(cell.left)?, moved(cell.right)?);
        }
        Ok(())
    }

    /// Builds the grid that fits all cells. Rows without any cell disappear.
    fn build(self) -> Result<Table, TableError> {
        let mut spans = BTreeMap::<u32, Vec<(u64, u64)>>::new();
        for cell in &self.cells {
            for row in cell.rows.clone() {
                spans.entry(row).or_default().push((cell.left, cell.right));
            }
        }
        for spans in spans.values_mut() {
            spans.sort_unstable();
            if spans.windows(2).any(|pair| pair[0].1 != pair[1].0) {
                return Err(TableError::InvalidLayout);
            }
        }
        let edges: BTreeSet<u64> = spans
            .values()
            .flatten()
            .flat_map(|&(left, right)| [left, right])
            .collect();
        let edges: Vec<u64> = edges.into_iter().collect();
        let column = |edge: u64| edges.partition_point(|&other| other < edge) as u32;
        let row = |old: u32| spans.range(..old).count() as u32;
        let columns = (edges.len().max(1) - 1) as u32;
        if columns == 0 {
            return Err(TableError::InvalidLayout);
        }
        let width = |left: u64, right: u64| u32::try_from(right - left).ok();
        let old = self.table.document_layout().cloned().unwrap_or_default();
        let mut next = TableLayout {
            header_rows: row(old.header_rows),
            widths: Vec::new(),
            rows: BTreeMap::new(),
            cells: BTreeMap::new(),
            ..old.clone()
        };
        if self.sized {
            let widths = edges.windows(2).map(|pair| width(pair[0], pair[1]));
            let widths: Option<Vec<_>> = widths.collect();
            next.widths = widths.ok_or(TableError::ResourceLimit)?;
        }
        for (&index, cells) in &spans {
            let (start, end) = (cells[0].0, cells[cells.len() - 1].1);
            let gap = |left: u64, right: u64| {
                let width = width(left, right).filter(|&width| self.sized && width > 0);
                width.map(PreferredWidth::Twips)
            };
            let layout = RowLayout {
                before: column(start),
                after: columns - column(end),
                gaps: [gap(edges[0], start), gap(end, edges[edges.len() - 1])],
                ..old.rows.get(&index).copied().unwrap_or_default()
            };
            next.rows.insert(row(index), layout);
        }
        let mut table = Table::new(spans.len() as u32, columns)?;
        for cell in self.cells {
            let at = (row(cell.rows.start), column(cell.left));
            let merged = Cell {
                row_span: row(cell.rows.end) - at.0,
                column_span: column(cell.right) - at.1,
                ..Cell::default()
            };
            if merged != Cell::default() {
                table.set(at.0, at.1, merged)?;
            }
            next.cells.insert(at, cell.layout);
        }
        table.set_document_layout(next)?;
        Ok(table)
    }
}

/// The sum of widths of the same kind. Otherwise the first one stays.
fn joined(widths: impl Iterator<Item = Option<PreferredWidth>>) -> Option<PreferredWidth> {
    use PreferredWidth::{Percent, Twips};
    let mut widths = widths;
    let first = widths.next()?;
    widths
        .try_fold(first?, |sum, next| match (sum, next?) {
            (Twips(a), Twips(b)) => a.checked_add(b).map(Twips),
            (Percent(a), Percent(b)) => a.checked_add(b).map(Percent),
            _ => None,
        })
        .or(first)
}

impl Table {
    /// The cells that stand in this row from left to right, also those that start above it.
    pub fn row_cells(&self, row: u32) -> Vec<(u32, u32)> {
        let columns = self.cell_columns(row);
        let mut cells = Vec::new();
        let mut column = columns.start;
        while column < columns.end {
            let at = self.covering_anchor(row, column);
            column = at.1 + self.cell(at.0, at.1).map_or(1, |cell| cell.column_span);
            cells.push(at);
        }
        cells
    }

    /// The look of a merged cell: the first one, closed on the right and below by those at its ends.
    pub(super) fn joined_look(&self, rows: Range<u32>, columns: Range<u32>) -> CellLayout {
        let layout = self.document_layout();
        let cells = layout.map(|layout| &layout.cells);
        let look = |at: (u32, u32)| cells.and_then(|cells| cells.get(&at));
        let anchor = (rows.start, columns.start);
        let mut result = look(anchor).map(CellLayout::appearance).unwrap_or_default();
        let span = |at: (u32, u32)| {
            let cell = self.cell(at.0, at.1);
            cell.map_or((1, 1), |cell| (cell.row_span, cell.column_span))
        };
        let mut widths = Vec::new();
        let mut at = anchor;
        while at.1 < columns.end {
            let cell = look(at);
            widths.push(cell.and_then(|cell| cell.preferred_width));
            result.borders[1] = cell.and_then(|cell| cell.borders[1]);
            at.1 += span(at).1;
        }
        result.preferred_width = joined(widths.into_iter());
        let mut at = anchor;
        while at.0 < rows.end {
            result.borders[2] = look(at).and_then(|cell| cell.borders[2]);
            at.0 += span(at).0;
        }
        result
    }

    /// Separates a merged cell into equal columns. All its blocks stay in the first cell.
    pub(super) fn split_blocks(&mut self, row: u32, column: u32) -> Result<(), TableError> {
        let cell = self.cell(row, column).cloned().unwrap_or_default();
        let mut pieces = Pieces::new(self)?;
        let index = pieces
            .cells
            .iter()
            .position(|piece| {
                piece.rows.start == row && piece.left == pieces.edges[column as usize]
            })
            .ok_or(TableError::InvalidCell { row, column })?;
        let whole = pieces.cells.remove(index);
        let count = u64::from(cell.column_span);
        for part in whole.rows.clone() {
            for index in 0..count {
                let edge = |index| whole.left + (whole.right - whole.left) * index / count;
                let (left, right) = (edge(index), edge(index + 1));
                let first = part == whole.rows.start && index == 0;
                let mut layout = if first {
                    whole.layout.clone()
                } else {
                    whole.layout.appearance()
                };
                if index > 0 {
                    layout.margins = [None; 4];
                }
                if part > whole.rows.start {
                    layout.borders[0] = None;
                }
                if part + 1 < whole.rows.end {
                    layout.borders[2] = None;
                }
                if count > 1 {
                    let width = u32::try_from(right - left).ok();
                    layout.preferred_width =
                        width.filter(|_| pieces.sized).map(PreferredWidth::Twips);
                }
                pieces.cells.push(Piece {
                    rows: part..part + 1,
                    left,
                    right,
                    layout,
                });
            }
        }
        *self = pieces.build()?;
        Ok(())
    }

    /// Word deletes every cell that a deleted column touches, and the rest of its row moves up.
    pub(super) fn delete_block_columns(&mut self, columns: Range<u32>) -> Result<(), TableError> {
        let mut pieces = Pieces::new(self)?;
        let range = pieces.edges[columns.start as usize]..pieces.edges[columns.end as usize];
        // Widths that leave each row, with the place where they ended.
        let mut gone = BTreeMap::<u32, Vec<(u64, u64)>>::new();
        for (row, before) in (0..self.rows).map(|row| (row, self.cell_columns(row).start)) {
            let gap = pieces.edges[before as usize].min(range.end);
            if gap > range.start {
                gone.entry(row).or_default().push((gap, gap - range.start));
            }
        }
        pieces.cells.retain(|cell| {
            let hit = cell.left < range.end && range.start < cell.right;
            for row in cell.rows.clone().filter(|_| hit) {
                let width = cell.right - cell.left;
                gone.entry(row).or_default().push((cell.right, width));
            }
            !hit
        });
        pieces.shift(|row, cell| {
            let gone = gone.get(&row).into_iter().flatten();
            let before = gone.filter(|(end, _)| *end <= cell.left);
            -(before.map(|(_, width)| *width).sum::<u64>() as i64)
        })?;
        *self = pieces.build()?;
        Ok(())
    }

    pub(crate) fn can_delete_cell(&self, row: u32, column: u32) -> bool {
        self.clone().delete_block_cell(row, column).is_ok()
    }

    /// Deletes one cell, and the rest of its row moves up.
    pub(crate) fn delete_block_cell(&mut self, row: u32, column: u32) -> Result<(), TableError> {
        let mut pieces = Pieces::new(self)?;
        let left = pieces.edges[column as usize];
        let found = |cell: &Piece| cell.rows == (row..row + 1) && cell.left == left;
        let gone = pieces.cells.iter().position(found);
        let gone = pieces
            .cells
            .remove(gone.ok_or(TableError::InvalidCell { row, column })?);
        let width = (gone.right - gone.left) as i64;
        pieces.shift(|at, cell| {
            if at == row && cell.left >= gone.right {
                -width
            } else {
                0
            }
        })?;
        *self = pieces.build()?;
        Ok(())
    }

    /// Gives new rows the cells of an old row.
    pub(super) fn fill_rows(
        &mut self,
        old: &Table,
        at: u32,
        count: u32,
        model: u32,
    ) -> Result<(), TableError> {
        let columns = old.cell_columns(model);
        let mut column = columns.start;
        while column < columns.end {
            let anchor = old.covering_anchor(model, column);
            let (rows, span) = old
                .cell(anchor.0, anchor.1)
                .map_or((1, 1), |cell| (cell.row_span, cell.column_span));
            let layout = old.document_layout();
            let layout = layout.and_then(|layout| layout.cells.get(&anchor));
            let look = layout.map(CellLayout::appearance).unwrap_or_default();
            // A cell that starts above the new rows and goes on below them covers them.
            let covered = anchor.0 < at && anchor.0 + rows > at;
            for row in (at..at + count).filter(|_| !covered) {
                if span > 1 {
                    let cell = Cell {
                        column_span: span,
                        ..Cell::default()
                    };
                    self.set(row, column, cell)?;
                }
                if look != CellLayout::default() {
                    let layout = Arc::make_mut(self.layout.get_or_insert_with(Arc::default));
                    layout.cells.insert((row, column), look.clone());
                }
            }
            column = anchor.1 + span;
        }
        Ok(())
    }

    /// New cells stand before the first cell of each row that starts at this column or later, or
    /// after the last one, and take their width, fill and borders from it.
    pub(super) fn insert_block_columns(&mut self, at: u32, count: u32) -> Result<(), TableError> {
        if u64::from(self.rows) * u64::from(count) > 1 << 20 {
            return Err(TableError::ResourceLimit);
        }
        let mut pieces = Pieces::new(self)?;
        let at = pieces.edges[at as usize];
        let mut places = BTreeMap::new();
        let mut new = Vec::new();
        for row in 0..self.rows {
            let cells = pieces.cells.iter().filter(|cell| cell.rows.contains(&row));
            let next = cells.clone().filter(|cell| cell.left >= at);
            let next = next.min_by_key(|cell| cell.left);
            let last = cells.max_by_key(|cell| cell.left);
            let model = next.or(last).ok_or(TableError::InvalidLayout)?;
            let place = next.map_or(model.right, |cell| cell.left);
            let width = model.right - model.left;
            places.insert(row, (place, width * u64::from(count)));
            for index in 0..u64::from(count) {
                let left = place + width * index;
                new.push(Piece {
                    rows: row..row + 1,
                    left,
                    right: left + width,
                    layout: CellLayout {
                        preferred_width: model.layout.preferred_width,
                        fill: model.layout.fill,
                        borders: model.layout.borders,
                        ..CellLayout::default()
                    },
                });
            }
        }
        pieces.shift(|row, cell| {
            let (place, width) = places[&row];
            if cell.left >= place { width as i64 } else { 0 }
        })?;
        pieces.cells.append(&mut new);
        *self = pieces.build()?;
        Ok(())
    }
}
