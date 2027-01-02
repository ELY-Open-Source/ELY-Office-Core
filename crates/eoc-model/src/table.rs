mod annotations;
mod banner;
mod blocks;
mod controls;
mod cost;
mod document;
mod drawings;
mod filters;
mod formulas;
mod grid;
mod links;
mod look;
mod name;
mod pivot;
mod pivoted;
mod print;
mod slicers;
mod structure;
mod structured;
mod styled;
mod values;
mod widths;

use std::ops::Range;
use std::sync::Arc;

use perennial::OrdSet;
use values::{Cells, Data};

use crate::StyleId;
pub use annotations::*;
pub use banner::*;
pub use controls::*;
pub use document::*;
pub use drawings::*;
pub use filters::*;
pub use formulas::*;
pub use grid::*;
pub use links::*;
pub use look::*;
pub use name::valid_sheet_name;
pub use pivot::*;
pub use pivoted::{PivotCount, PivotLabels, PivotLine, PivotLineKind, PivotLook, is_pivot_style};
pub use print::*;
pub use slicers::*;
pub use structured::*;
pub use styled::{
    SheetPalette, StyleColor, StyleLine, StylePart, TableLooks, TableStyle, TableStyles, sheet_tint,
};
pub use values::{CellKind, CellValue, MovedFormula, PlacedFormula, logical_text};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Cell {
    pub text: String,
    pub row_span: u32,
    pub column_span: u32,
    pub style: Option<StyleId>,
}

impl Cell {
    pub fn is_merged(&self) -> bool {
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
    pub(crate) cells: Cells,
    grid: Option<Arc<WorksheetGrid>>,
    formulas: Option<Arc<[FormulaRegion]>>,
    annotations: Option<Arc<SheetAnnotations>>,
    filters: Option<Arc<[AutoFilter]>>,
    structured: Option<Arc<Vec<StructuredTable>>>,
    pivots: Option<Arc<[PivotTable]>>,
    pivot_looks: Option<Arc<[PivotLook]>>,
    pivot_counts: Option<Arc<[PivotCount]>>,
    print: Option<Arc<SheetPrintSettings>>,
    drawings: Option<Arc<[SheetDrawing]>>,
    links: Option<Arc<[SheetLink]>>,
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
            cells: Cells::default(),
            grid: None,
            formulas: None,
            annotations: None,
            filters: None,
            structured: None,
            pivots: None,
            pivot_looks: None,
            pivot_counts: None,
            print: None,
            drawings: None,
            links: None,
            merged: OrdSet::new(),
            layout: None,
        })
    }

    /// Whether only wrapping differs, in cells of this list whose text has a line break.
    /// Excel switches it on with such an entry, also where formats are locked.
    pub(crate) fn same_but_line_breaks(
        &self,
        other: &Table,
        cells: impl Iterator<Item = (u32, u32)>,
    ) -> bool {
        let mut next = self.clone();
        for (row, column) in cells {
            if other.has_line_break(row, column)
                && other.grid().is_some_and(|g| g.is_wrapped(row, column))
                && !next.grid().is_some_and(|g| g.is_wrapped(row, column))
                && next
                    .grid_mut()
                    .set_wrap(row..row + 1, column..column + 1, true)
                    .is_err()
            {
                return false;
            }
        }
        next.same_sheet_settings(other)
    }

    pub(crate) fn same_sheet_settings(&self, other: &Table) -> bool {
        self.same_cell_settings(other) && self.drawings == other.drawings
    }

    /// Whether nothing but the criteria of existing filters differs, apart from cells and drawings.
    pub(crate) fn differs_only_in_criteria(&self, other: &Table) -> bool {
        // The grid repeats which rows the filters hide.
        let unfiltered = |table: &Table| {
            let mut plain = table.clone();
            plain.filters = None;
            let none = plain.grid_mut().rows.set_filtered(Vec::new());
            none.is_ok().then_some(plain)
        };
        let (Some(before), Some(after)) = (unfiltered(self), unfiltered(other)) else {
            return false;
        };
        let place = |filter: &AutoFilter| {
            let (rows, columns) = (filter.rows.clone(), filter.columns.clone());
            (filter.table_id, rows, columns)
        };
        let places = self.filters().iter().map(place);
        places.eq(other.filters().iter().map(place)) && before.same_cell_settings(&after)
    }

    /// Whether nothing but pivot tables with the looks and widths of their cells differs, apart from
    /// cells and drawings. No report is added or removed.
    pub(crate) fn differs_only_in_reports(&self, other: &Table) -> bool {
        let mut next = other.clone();
        next.pivots = self.pivots.clone();
        // The style of a report covers the cells that it has now.
        next.pivot_looks = self.pivot_looks.clone();
        next.grid = self.grid.clone();
        let same = |(a, b): (&PivotTable, &PivotTable)| {
            (&a.layout.name, a.layout.source, a.layout.anchor)
                == (&b.layout.name, b.layout.source, b.layout.anchor)
        };
        self.pivots != other.pivots
            && self.pivots().len() == other.pivots().len()
            && self.pivots().iter().zip(other.pivots()).all(same)
            && self.same_cell_settings(&next)
    }

    /// Whether nothing differs but contents and formats of cells, what came with them (merges, rules and links), and the
    /// formulas of these columns.
    pub(crate) fn same_but_cells(&self, other: &Table, columns: &[(Range<u32>, u32)]) -> bool {
        let mut next = other.clone();
        next.grid = self.grid.clone();
        if !columns.is_empty() {
            let elsewhere = |region: &&FormulaRegion| {
                !columns.iter().any(|(rows, column)| {
                    rows.contains(&region.rows.start) && region.columns.contains(column)
                })
            };
            let (old, new) = (self.formula_regions(), other.formula_regions());
            if !(old.iter().filter(elsewhere)).eq(new.iter().filter(elsewhere)) {
                return false;
            }
            next.structured = self.structured.clone();
            next.formulas = self.formulas.clone();
        }
        next.annotations = self.annotations.clone();
        next.links = self.links.clone();
        self.rows == other.rows
            && self.columns == other.columns
            && self.document_layout() == other.document_layout()
            && self.same_sheet_settings(&next)
    }

    pub(crate) fn same_cell_settings(&self, other: &Table) -> bool {
        self.grid == other.grid
            && self.annotations == other.annotations
            && self.filters == other.filters
            && self.pivots == other.pivots
            && self.pivot_looks == other.pivot_looks
            && self.pivot_counts == other.pivot_counts
            && self.print == other.print
            && self.links == other.links
            && self.structured == other.structured
            && self.formulas == other.formulas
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
        if row >= self.rows || !self.cell_columns(row).contains(&column) {
            return false;
        }
        self.covering_anchor(row, column) == (row, column)
    }

    pub(crate) fn covering_anchor(&self, row: u32, column: u32) -> (u32, u32) {
        if self.cell(row, column).is_some() {
            return (row, column);
        }
        self.merged
            .range(..(row, column))
            .copied()
            .find(|&(r, c)| {
                let cell = &self.cells[&(r, c)];
                r + cell.row_span > row && c <= column && c + cell.column_span > column
            })
            .unwrap_or((row, column))
    }

    pub fn grid(&self) -> Option<&WorksheetGrid> {
        self.grid.as_deref()
    }

    pub fn grid_mut(&mut self) -> &mut WorksheetGrid {
        Arc::make_mut(self.grid.get_or_insert_with(Arc::default))
    }

    pub fn merged_cells(&self) -> impl Iterator<Item = ((u32, u32), &Cell)> {
        self.merged.iter().map(|key| (*key, &self.cells[key]))
    }

    pub fn cells(&self) -> impl Iterator<Item = ((u32, u32), &Cell)> {
        self.cells.iter().map(|(&anchor, cell)| (anchor, cell))
    }

    pub fn remove(&mut self, row: u32, column: u32) -> Option<Cell> {
        let removed = self.cells.remove(&(row, column))?;
        self.discard_group(row, column);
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
        let uneven = self.document_layout().into_iter();
        let mut uneven = uneven.flat_map(|layout| layout.rows.range(row..bottom));
        if uneven.any(|(_, row)| column < row.before || right > self.columns - row.after) {
            return Err(TableError::InvalidCell { row, column });
        }
        Ok((bottom, right))
    }

    pub fn set(&mut self, row: u32, column: u32, mut cell: Cell) -> Result<(), TableError> {
        let data = if self
            .cell(row, column)
            .is_some_and(|old| old.text == cell.text)
        {
            self.cells
                .data(&(row, column))
                .cloned()
                .ok_or(TableError::InvalidCell { row, column })?
        } else {
            match self.cells.data(&(row, column)) {
                None if cell.text.is_empty() => Data::Blank,
                Some(Data::Number(_)) => cell
                    .text
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .map_or(Data::Text, |n| Data::Number(n.to_bits())),
                Some(Data::Boolean(_))
                    if matches!(cell.text.as_str(), "0" | "1" | "FALSE" | "TRUE") =>
                {
                    let value = matches!(cell.text.as_str(), "1" | "TRUE");
                    cell.text = logical_text(value).into();
                    Data::Boolean(value)
                }
                _ => Data::Text,
            }
        };
        self.set_data(row, column, cell, data)
    }

    fn set_data(
        &mut self,
        row: u32,
        column: u32,
        cell: Cell,
        data: Data,
    ) -> Result<(), TableError> {
        let (bottom, right) = self.bounds(row, column, cell.row_span, cell.column_span)?;
        let anchor = (row, column);
        if let Some(layout) = &self.layout
            && let Some(properties) = layout.cells.get(&anchor)
        {
            properties.check_positions(row, column, Some(&cell))?;
        }
        let changed =
            self.formulas.is_some() && self.cells.data(&anchor).unwrap_or(&Data::Blank) != &data;
        let previous = self.cells.get(&anchor);
        if let Some(old) = previous
            && old.row_span == cell.row_span
            && old.column_span == cell.column_span
        {
            if changed {
                self.discard_group(row, column);
            }
            self.cells.insert(anchor, cell, data);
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
        if changed {
            self.discard_group(row, column);
        }
        self.cells.insert(anchor, cell, data);
        Ok(())
    }
}
