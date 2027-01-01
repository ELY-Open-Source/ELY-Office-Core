use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use super::{
    Cell, CellLayout, Data, FormulaKind, FormulaRegion, Table, TableError, TableLayout,
    widths::reserve_widths,
};

#[derive(Clone, Copy)]
enum Axis {
    Row,
    Column,
}

#[derive(Clone, Copy)]
struct Resize {
    axis: Axis,
    at: u32,
    count: u32,
    insert: bool,
}

impl Resize {
    fn dimensions(self, table: &Table) -> Result<(u32, u32), TableError> {
        let (row, column, size) = match self.axis {
            Axis::Row => (self.at, 0, table.rows),
            Axis::Column => (0, self.at, table.columns),
        };
        if self.count == 0 {
            return Err(TableError::EmptySpan { row, column });
        }
        if self.at > size || (!self.insert && self.count > size - self.at) {
            return Err(TableError::OutOfBounds { row, column });
        }
        let size = if self.insert {
            size.checked_add(self.count)
                .ok_or(TableError::Overflow { row, column })?
        } else {
            size - self.count
        };
        Ok(match self.axis {
            Axis::Row => (size, table.columns),
            Axis::Column => (table.rows, size),
        })
    }

    fn cut(self, edge: u32) -> u32 {
        edge - edge.saturating_sub(self.at).min(self.count)
    }

    // Project both ends of a half-open interval so a surviving merge keeps its content.
    fn interval(self, start: u32, span: u32) -> Option<(u32, u32)> {
        let end = start + span;
        if self.insert {
            if start >= self.at {
                Some((start + self.count, span))
            } else if end > self.at {
                Some((start, span + self.count))
            } else {
                Some((start, span))
            }
        } else {
            let start = self.cut(start);
            let end = self.cut(end);
            (start < end).then_some((start, end - start))
        }
    }

    fn project(self, (row, column): (u32, u32), cell: Option<&Cell>) -> Option<((u32, u32), u32)> {
        match self.axis {
            Axis::Row => {
                let (r, span) = self.interval(row, cell.map_or(1, |c| c.row_span))?;
                Some(((r, column), span))
            }
            Axis::Column => {
                let (c, span) = self.interval(column, cell.map_or(1, |c| c.column_span))?;
                Some(((row, c), span))
            }
        }
    }

    fn formulas(self, table: &Table, next: &mut Table) -> Result<(), TableError> {
        if table.formula_regions().is_empty() {
            return Ok(());
        }
        let mut regions = Vec::new();
        regions
            .try_reserve_exact(table.formula_regions().len())
            .map_err(|_| TableError::ResourceLimit)?;
        for old in table.formula_regions() {
            let span = match self.axis {
                Axis::Row => &old.rows,
                Axis::Column => &old.columns,
            };
            let old_len = span.end - span.start;
            let Some((start, len)) = self.interval(span.start, old_len) else {
                continue;
            };
            if old.fixed() && len != old_len {
                return Err(TableError::InvalidLayout);
            }
            // A data table reads the adjacent row and column, including the upper-left template.
            if old.kind == FormulaKind::DataTable
                && self.interval(span.start - 1, 1) != Some((start.saturating_sub(1), 1))
            {
                return Err(TableError::InvalidLayout);
            }
            if len != old_len {
                if old.kind == FormulaKind::Dynamic
                    && let Some(((r, c), _)) = self.project(old.anchor(), None)
                {
                    regions.push(FormulaRegion {
                        rows: r..r + 1,
                        columns: c..c + 1,
                        kind: FormulaKind::Dynamic,
                    });
                }
                // Shared members already store their expanded formulas.
                continue;
            }
            let mut region = old.clone();
            match self.axis {
                Axis::Row => region.rows = start..start + len,
                Axis::Column => region.columns = start..start + len,
            }
            if start != span.start
                && let FormulaKind::Shared {
                    master, members, ..
                } = &mut region.kind
            {
                let map = |cell| {
                    self.project(cell, None)
                        .map(|(at, _)| at)
                        .ok_or(TableError::InvalidLayout)
                };
                *master = map(*master)?;
                *members = members.iter().copied().map(map).collect::<Result<_, _>>()?;
            }
            regions.push(region);
        }
        next.set_formula_regions(regions)
    }

    fn print(self, table: &Table, next: &mut Table) -> Result<(), TableError> {
        let Some(old) = table.print.as_deref() else {
            return Ok(());
        };
        let mut settings = old.clone();
        let (length, new_length, repeat, breaks) = match self.axis {
            Axis::Row => (
                table.rows,
                next.rows,
                &mut settings.repeat_rows,
                &mut settings.row_breaks,
            ),
            Axis::Column => (
                table.columns,
                next.columns,
                &mut settings.repeat_columns,
                &mut settings.column_breaks,
            ),
        };
        let project = |range: &Range<u32>| {
            self.interval(range.start, range.end - range.start)
                .map(|(start, count)| start..start + count)
        };
        settings.areas.retain_mut(|area| {
            let range = match self.axis {
                Axis::Row => &mut area.rows,
                Axis::Column => &mut area.columns,
            };
            if range.start == 0 && range.end == length {
                range.end = new_length;
            } else if let Some(span) = project(range) {
                *range = span;
            } else {
                return false;
            }
            true
        });
        // Losing the final selected area must never expand output to the whole sheet.
        if !old.areas.is_empty() && settings.areas.is_empty() {
            settings.print = false;
        }
        *repeat = repeat.as_ref().and_then(project);
        breaks.retain_mut(|position| {
            let Some((first, _)) = self.interval(*position, 1) else {
                return false;
            };
            *position = first;
            first > 0
        });
        next.set_print_settings(settings)
    }

    fn layout(
        self,
        table: &Table,
        old: &TableLayout,
        columns: u32,
    ) -> Result<TableLayout, TableError> {
        let mut next = TableLayout {
            fixed: old.fixed,
            preferred_width: old.preferred_width,
            margins: old.margins,
            floating: old.floating,
            header_rows: old.header_rows,
            ..TableLayout::default()
        };
        match self.axis {
            Axis::Row => {
                next.widths.clone_from(&old.widths);
                if self.at < old.header_rows {
                    next.header_rows = if self.insert {
                        old.header_rows + self.count
                    } else {
                        self.cut(old.header_rows)
                    };
                }
                for (&row, &properties) in &old.rows {
                    if let Some((target, _)) = self.interval(row, 1) {
                        next.rows.insert(target, properties);
                    }
                }
            }
            Axis::Column => {
                next.rows.clone_from(&old.rows);
                if !old.widths.is_empty() {
                    let at = self.at as usize;
                    let count = self.count as usize;
                    next.widths = reserve_widths(columns as usize)?;
                    next.widths.extend_from_slice(&old.widths[..at]);
                    if self.insert {
                        let width = old.widths[at.saturating_sub(1)];
                        next.widths.extend(std::iter::repeat_n(width, count));
                        next.widths.extend_from_slice(&old.widths[at..]);
                    } else {
                        next.widths.extend_from_slice(&old.widths[at + count..]);
                    }
                }
            }
        }
        for (&key, properties) in &old.cells {
            if let Some((target, _)) = self.project(key, table.cells.get(&key)) {
                next.cells.insert(target, properties.clone());
            }
        }
        if next.widths.iter().all(|&width| width == 0) {
            next.widths.clear();
        }
        Ok(next)
    }
}

impl Table {
    fn resize(&mut self, edit: Resize) -> Result<(), TableError> {
        if !self.annotations().is_empty()
            || !self.pivots().is_empty()
            || !self.structured_tables().is_empty()
            || !self.filters().is_empty()
            || !self.drawings().is_empty()
        {
            return Err(TableError::InvalidLayout);
        }
        let (rows, columns) = edit.dimensions(self)?;
        let mut next = Self::new(rows, columns)?;
        edit.print(self, &mut next)?;
        if let Some(layout) = self.document_layout() {
            let projected = edit.layout(self, layout, columns)?;
            if projected != TableLayout::default() {
                next.layout = Some(Arc::new(projected));
            }
        }
        if let Some(grid) = self.grid() {
            let grid = grid.resized(
                matches!(edit.axis, Axis::Row),
                edit.at,
                edit.count,
                edit.insert,
            )?;
            grid.validate(rows, columns)?;
            next.grid = Some(Arc::new(grid));
        }
        for (key, cell) in self.cells() {
            let Some((target, span)) = edit.project(key, Some(cell)) else {
                continue;
            };
            if cell.is_merged()
                && edit.project(key, None).is_none()
                && let Some(grid) = self.grid()
            {
                let rows = target.0..target.0 + 1;
                let columns = target.1..target.1 + 1;
                let next_grid = next.grid_mut();
                next_grid.set_locked(
                    rows.clone(),
                    columns.clone(),
                    grid.is_locked(key.0, key.1),
                )?;
                next_grid.set_concealed(
                    rows.clone(),
                    columns.clone(),
                    grid.is_concealed(key.0, key.1),
                )?;
                next_grid.set_bold(rows.clone(), columns.clone(), grid.is_bold(key.0, key.1))?;
                next_grid.set_wrap(rows.clone(), columns.clone(), grid.is_wrapped(key.0, key.1))?;
                let original = grid.number_format(key.0, key.1);
                if next_grid.number_format(target.0, target.1) != original {
                    next_grid.set_number_format(rows.clone(), columns.clone(), original)?;
                }
                if next_grid.look(target.0, target.1) != grid.look(key.0, key.1) {
                    let look = grid.look(key.0, key.1).cloned().map(Arc::new);
                    next_grid.set_look(rows.clone(), columns.clone(), look)?;
                }
                next_grid.set_direction(rows, columns, grid.direction(key.0, key.1))?;
            }
            let mut cell = cell.clone();
            match edit.axis {
                Axis::Row => cell.row_span = span,
                Axis::Column => cell.column_span = span,
            }
            if cell.is_merged() {
                next.merged.insert(target);
            }
            self.cells.project(key, target, cell, &mut next.cells)?;
        }
        edit.formulas(self, &mut next)?;
        *self = next;
        Ok(())
    }

    /// Rows inserted before an existing header row join the repeating header.
    pub fn insert_rows(&mut self, at: u32, count: u32) -> Result<(), TableError> {
        self.resize(Resize {
            axis: Axis::Row,
            at,
            count,
            insert: true,
        })
    }

    pub fn delete_rows(&mut self, at: u32, count: u32) -> Result<(), TableError> {
        self.resize(Resize {
            axis: Axis::Row,
            at,
            count,
            insert: false,
        })
    }

    /// Explicit grid widths follow the column to the left, or the first column at the start.
    pub fn insert_columns(&mut self, at: u32, count: u32) -> Result<(), TableError> {
        self.resize(Resize {
            axis: Axis::Column,
            at,
            count,
            insert: true,
        })
    }

    pub fn delete_columns(&mut self, at: u32, count: u32) -> Result<(), TableError> {
        self.resize(Resize {
            axis: Axis::Column,
            at,
            count,
            insert: false,
        })
    }
}

impl CellLayout {
    fn appearance(&self) -> Self {
        Self {
            preferred_width: self.preferred_width,
            margins: self.margins,
            format: self.format.clone(),
            horizontal: self.horizontal,
            line: self.line,
            vertical: self.vertical,
            direction: self.direction,
            fill: self.fill,
            borders: self.borders,
            nested: Vec::new(),
            story: Vec::new(),
        }
    }
}

impl Table {
    fn merge_formulas(&mut self, rows: Range<u32>, columns: Range<u32>) -> Result<(), TableError> {
        let intersects = |region: &FormulaRegion| {
            region.rows.start < rows.end
                && rows.start < region.rows.end
                && region.columns.start < columns.end
                && columns.start < region.columns.end
        };
        if !self.formula_regions().iter().any(intersects) {
            return Ok(());
        }
        let mut groups = Vec::new();
        for group in self.formula_regions() {
            if !intersects(group) {
                groups.push(group.clone());
                continue;
            }
            if matches!(group.kind, FormulaKind::Shared { .. }) {
                continue;
            }
            let (r, c) = group.anchor();
            if group.fixed() || rows.contains(&r) && columns.contains(&c) {
                return Err(TableError::InvalidLayout);
            }
            groups.push(FormulaRegion {
                rows: r..r + 1,
                columns: c..c + 1,
                kind: FormulaKind::Dynamic,
            });
        }
        self.set_formula_regions(groups)
    }

    /// Retain nonempty content in row-major order. Distinct cell formatting cannot share an anchor.
    pub fn merge(
        &mut self,
        row: u32,
        column: u32,
        row_span: u32,
        column_span: u32,
    ) -> Result<(), TableError> {
        let (bottom, right) = self.bounds(row, column, row_span, column_span)?;
        let anchor = (row, column);
        let last = (bottom - 1, right - 1);
        for &(r, c) in self.merged.range(..=last) {
            let old = &self.cells[&(r, c)];
            let end_row = r + old.row_span;
            let end_column = c + old.column_span;
            if c < right
                && end_row > row
                && end_column > column
                && (r < row || c < column || end_row > bottom || end_column > right)
            {
                return Err(TableError::Overlap {
                    row,
                    column,
                    other_row: r,
                    other_column: c,
                });
            }
        }
        if anchor == last
            || self
                .cell(row, column)
                .is_some_and(|old| old.row_span == row_span && old.column_span == column_span)
        {
            return Ok(());
        }

        let mut keys = BTreeSet::new();
        for (&key, _) in self.cells.range(anchor..=last) {
            if (column..right).contains(&key.1) {
                keys.insert(key);
            }
        }
        if let Some(layout) = self.document_layout() {
            for (&key, _) in layout.cells.range(anchor..=last) {
                if (column..right).contains(&key.1) {
                    keys.insert(key);
                }
            }
        }
        let mut merged = Cell {
            row_span,
            column_span,
            ..Cell::default()
        };
        let mut appearance = None;
        let mut nested = Vec::new();
        let mut story = Vec::new();
        let mut paragraphs = 0u32;
        for &(r, c) in &keys {
            if (r, c) != anchor && self.number_format(r, c).is_some() {
                return Err(TableError::ContentLoss { row: r, column: c });
            }
            let cell = self.cell(r, c);
            let properties = self
                .document_layout()
                .and_then(|layout| layout.cells.get(&(r, c)));
            let text = cell.map_or("", |cell| cell.text.as_str());
            let style = cell.and_then(|cell| cell.style);
            if text.is_empty() && properties.is_none() && style.is_none() {
                continue;
            }
            let format = properties.map(CellLayout::appearance).unwrap_or_default();
            if let Some(previous) = &appearance {
                if previous != &format || merged.style != style {
                    return Err(TableError::ContentLoss { row: r, column: c });
                }
            } else {
                appearance = Some(format);
                merged.style = style;
            }
            story.extend(properties.iter().flat_map(|layout| &layout.story));
            let tables = properties.map_or(&[][..], |layout| layout.nested.as_slice());
            if text.is_empty() && tables.is_empty() {
                continue;
            }
            let overflow = TableError::Overflow { row: r, column: c };
            nested
                .try_reserve(tables.len())
                .map_err(|_| TableError::ResourceLimit)?;
            for (at, table) in tables {
                nested.push((paragraphs.checked_add(*at).ok_or(overflow)?, table.clone()));
            }
            merged
                .text
                .try_reserve(text.len() + 1)
                .map_err(|_| TableError::ResourceLimit)?;
            if paragraphs > 0 {
                merged.text.push('\n');
            }
            merged.text.push_str(text);
            let count = u32::try_from(text.split('\n').count()).map_err(|_| overflow)?;
            paragraphs = paragraphs.checked_add(count).ok_or(overflow)?;
        }
        let data = if self
            .cell(row, column)
            .is_some_and(|c| c.text == merged.text)
        {
            self.cells
                .data(&anchor)
                .cloned()
                .ok_or(TableError::InvalidCell { row, column })?
        } else if merged.text.is_empty() {
            Data::Blank
        } else {
            Data::Text
        };
        self.merge_formulas(row..bottom, column..right)?;
        for key in &keys {
            if *key != anchor {
                self.cells.remove(key);
            }
            self.merged.remove(key);
        }
        self.cells.insert(anchor, merged, data);
        self.merged.insert(anchor);
        if let Some(layout) = &mut self.layout
            && keys.iter().any(|key| layout.cells.contains_key(key))
        {
            let layout = Arc::make_mut(layout);
            for key in keys {
                layout.cells.remove(&key);
            }
            let mut format = appearance.unwrap_or_default();
            format.nested = nested;
            format.story = story;
            layout.cells.insert(anchor, format);
        }
        Ok(())
    }

    /// Release the covered coordinates and retain the merged contents and formatting at the anchor.
    pub fn split(&mut self, row: u32, column: u32) -> Result<(), TableError> {
        self.check_anchor(row, column)?;
        let Some(cell) = self.cell(row, column).filter(|cell| cell.is_merged()) else {
            return Err(TableError::InvalidCell { row, column });
        };
        self.set(
            row,
            column,
            Cell {
                row_span: 1,
                column_span: 1,
                ..cell.clone()
            },
        )
    }
}
