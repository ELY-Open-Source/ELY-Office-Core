//! Cells that were cut and inserted beside their old place: two neighbouring blocks trade places.
use std::ops::Range;

use eoc_model::{
    AutoFilter, CellAddress, CellPoint, CellRange, CellValue, DrawingAnchor, DrawingFollow,
    GridTracks, KeptPivot, Model, ModelError, Object, StructuredTable, Table, Transaction,
};

use super::{
    Axis, Change, Resize, Result, Tables, error, intersection, move_range, pending, table,
};

#[derive(Clone, Copy)]
pub(super) struct Swap {
    pub range: CellRange,
    pub axis: Axis,
    /// Lines of the first block.
    pub split: u32,
    /// Whether the first block was cut, or the second.
    pub first: bool,
    /// Lines of the whole sheet.
    pub length: u32,
}

pub(super) fn lines(area: CellRange, axis: Axis) -> Range<u32> {
    match axis {
        Axis::Rows => area.first_row..area.first_row + area.row_count,
        Axis::Columns => area.first_column..area.first_column + area.column_count,
    }
}

pub(super) fn with_lines(mut area: CellRange, axis: Axis, lines: Range<u32>) -> CellRange {
    let (start, count) = match axis {
        Axis::Rows => (&mut area.first_row, &mut area.row_count),
        Axis::Columns => (&mut area.first_column, &mut area.column_count),
    };
    (*start, *count) = (lines.start, lines.end - lines.start);
    area
}

pub(super) fn across(axis: Axis) -> Axis {
    match axis {
        Axis::Rows => Axis::Columns,
        Axis::Columns => Axis::Rows,
    }
}

impl Swap {
    fn blocks(&self) -> [Range<u32>; 2] {
        let all = lines(self.range, self.axis);
        let middle = all.start + self.split;
        [all.start..middle, middle..all.end]
    }

    /// The cells that were cut.
    pub fn cut(&self) -> CellRange {
        let [first, second] = self.blocks();
        with_lines(
            self.range,
            self.axis,
            if self.first { first } else { second },
        )
    }

    fn place(&self, line: u32) -> u32 {
        let [first, second] = self.blocks();
        if first.contains(&line) {
            line + (second.end - second.start)
        } else if second.contains(&line) {
            line - (first.end - first.start)
        } else {
            line
        }
    }

    pub fn cell(&self, at: CellAddress) -> CellAddress {
        let area = super::single(at);
        self.portions(area)
            .next()
            .map_or(at, |(_, new)| super::first(new))
    }

    /// The parts of an area in each block, with their new places.
    pub fn portions(&self, area: CellRange) -> impl Iterator<Item = (CellRange, CellRange)> {
        let blocks = self
            .blocks()
            .map(|block| with_lines(self.range, self.axis, block));
        let parts = blocks.map(|block| intersection(area, block));
        parts
            .into_iter()
            .flatten()
            .map(|part| (part, self.moved(part)))
    }

    fn moved(&self, part: CellRange) -> CellRange {
        let old = lines(part, self.axis);
        let start = self.place(old.start);
        with_lines(part, self.axis, start..start + (old.end - old.start))
    }

    /// The new place of an area that lies in one block.
    pub fn whole(&self, area: CellRange) -> Option<CellRange> {
        let mut portions = self.portions(area);
        portions
            .next()
            .filter(|(old, _)| *old == area)
            .map(|(_, new)| new)
    }

    /// A range that is read elsewhere. Its ends follow their cells, unless it reaches over both
    /// blocks past the side the cells were cut to. An end that would pass the other one is dropped.
    pub fn reference(&self, area: CellRange) -> CellRange {
        let cross = across(self.axis);
        let (inner, outer) = (lines(area, cross), lines(self.range, cross));
        let old = lines(area, self.axis);
        if area.table != self.range.table || old == (0..self.length) {
            return area;
        }
        if inner.start < outer.start || inner.end > outer.end {
            return self.parted(area);
        }
        let all = lines(self.range, self.axis);
        let stays = if self.first {
            old.start <= all.start && old.end > all.end
        } else {
            old.start < all.start && old.end >= all.end
        };
        if stays {
            return area;
        }
        let (mut start, mut last) = (self.place(old.start), self.place(old.end - 1));
        if start > last {
            let cut = lines(self.cut(), self.axis);
            let from = if cut.contains(&old.start) {
                cut.end
            } else {
                old.start
            };
            let to = if cut.contains(&(old.end - 1)) {
                cut.start
            } else {
                old.end
            };
            (start, last) = (self.place(from), self.place(to - 1));
        }
        with_lines(area, self.axis, start..last + 1)
    }

    /// A range that reaches past the side of the blocks. Excel makes room first, moves the cells and then
    /// closes the gap, and each step can take an edge off. Measured with 1,330 ranges.
    fn parted(&self, area: CellRange) -> CellRange {
        let cross = across(self.axis);
        let (own, block) = (lines(area, cross), lines(self.range, cross));
        let (all, cut) = (lines(self.range, self.axis), lines(self.cut(), self.axis));
        let count = cut.end - cut.start;
        let (room, gap) = if self.first {
            (all.end..all.end + count, cut)
        } else {
            (
                all.start..all.start + count,
                cut.start + count..cut.end + count,
            )
        };
        if block.end <= own.start || own.end <= block.start {
            return area;
        }
        let old = lines(area, self.axis);
        for (place, closes) in [(gap, true), (room, false)] {
            if old.start < place.start || place.end < old.end {
                continue;
            }
            // Cells that arrive only take an edge off that they reach beyond.
            if block.start < own.start || closes && block.start == own.start {
                return with_lines(area, cross, block.end..own.end);
            }
            if block.end > own.end || closes && block.end == own.end {
                return with_lines(area, cross, own.start..block.start);
            }
        }
        area
    }

    fn whole_lines(&self, sheet: &Table) -> bool {
        let across = match self.axis {
            Axis::Rows => sheet.columns(),
            Axis::Columns => sheet.rows(),
        };
        lines(self.range, self::across(self.axis)) == (0..across)
    }

    /// Formulas of cells that leave their table name it from then on.
    fn leave(&self, source: &Table, next: &mut Table, whole_lines: bool) -> Result<()> {
        let cut = self.cut();
        for list in source.structured_tables() {
            let columns = list.column_range();
            let area = CellRange {
                table: cut.table,
                first_row: list.rows.start,
                first_column: columns.start,
                row_count: list.rows.end - list.rows.start,
                column_count: columns.end - columns.start,
            };
            let body = list.rows.clone();
            let all = lines(self.range, self.axis);
            let Some(part) = intersection(area, cut) else {
                continue;
            };
            if whole_lines || part == area || body.start <= all.start && all.end <= body.end {
                continue;
            }
            for row in part.first_row..part.first_row + part.row_count {
                for column in part.first_column..part.first_column + part.column_count {
                    let at = self.cell(CellAddress {
                        table: cut.table,
                        row,
                        column,
                    });
                    let Some(text) = next.formula(at.row, at.column) else {
                        continue;
                    };
                    let named = crate::structured::named(text, &list.name)?;
                    next.set_value(at.row, at.column, CellValue::Formula(named))
                        .map_err(error)?;
                }
            }
        }
        Ok(())
    }

    /// Sizes and hidden lines go with their cells.
    fn tracks(&self, tracks: &mut GridTracks) -> Result<()> {
        let old = tracks.clone();
        let all = lines(self.range, self.axis);
        let parts = |span: Range<u32>| {
            self.blocks().into_iter().filter_map(move |block| {
                let part = span.start.max(block.start)..span.end.min(block.end);
                let start = (!part.is_empty()).then(|| self.place(part.start))?;
                Some(start..start + (part.end - part.start))
            })
        };
        tracks.set_size(all.clone(), None).map_err(error)?;
        tracks.set_hidden(all, false).map_err(error)?;
        for (span, size) in old.sizes() {
            for part in parts(span) {
                tracks.set_size(part, Some(size)).map_err(error)?;
            }
        }
        for span in old.hidden() {
            for part in parts(span) {
                tracks.set_hidden(part, true).map_err(error)?;
            }
        }
        Ok(())
    }

    /// The rows of a table or a filter. Lines that come into it make it longer, as in Excel, and a
    /// block over all its columns may leave it. A whole row may not.
    fn held(&self, area: CellRange, body: Range<u32>, whole_lines: bool) -> Result<CellRange> {
        if intersection(area, self.range).is_none() {
            return Ok(area);
        }
        if let Some(new) = self.whole(area) {
            return Ok(new);
        }
        let refused = Err(ModelError::InvalidRange(area));
        let wide = lines(self.range, Axis::Columns);
        let own = lines(area, Axis::Columns);
        if self.axis != Axis::Rows || own.start < wide.start || wide.end < own.end {
            return refused;
        }
        let (all, cut) = (lines(self.range, self.axis), lines(self.cut(), self.axis));
        if body.start <= all.start && all.end <= body.end {
            return Ok(area);
        }
        if intersection(area, self.cut()).is_some() {
            let leaves = body.start <= cut.start && cut.end <= body.end;
            if whole_lines || !leaves || cut == body {
                return refused;
            }
        }
        Ok(self.reference(area))
    }

    /// What belongs to the sheet itself: sizes, drawings, tables and filters.
    pub fn sheet(&self, model: &Model, plans: &mut Tables) -> Result<Option<Vec<KeptPivot>>> {
        let kept = crate::pivot::projected(model, |area, source| {
            if source {
                return Ok(self.reference(area));
            }
            let apart = intersection(area, self.range).is_none();
            apart.then_some(area).ok_or(ModelError::InvalidRange(area))
        })?;
        let id = self.range.table;
        let source = table(model, id)?;
        let whole_lines = self.whole_lines(source);
        let mut tables = source.structured_tables().to_vec();
        for (table, old) in tables.iter_mut().zip(source.structured_tables()) {
            let body = old.rows.start + u32::from(old.header)..old.rows.end - u32::from(old.totals);
            let columns = old.column_range();
            let area = CellRange {
                table: id,
                first_row: old.rows.start,
                first_column: columns.start,
                row_count: old.rows.end - old.rows.start,
                column_count: columns.end - columns.start,
            };
            let new = self.held(area, body, whole_lines)?;
            table.rows = lines(new, Axis::Rows);
            table.first_column = new.first_column;
        }
        let mut filters = source.filters().to_vec();
        for filter in &mut filters {
            let area = CellRange {
                table: id,
                first_row: filter.rows.start,
                first_column: filter.columns.start,
                row_count: filter.rows.end - filter.rows.start,
                column_count: filter.columns.end - filter.columns.start,
            };
            let touched = intersection(area, self.range).is_some();
            if touched && !whole_lines && !filter.excluded.is_empty() {
                return Err(ModelError::InvalidRange(area));
            }
            let new = self.held(area, filter.rows.start + 1..filter.rows.end, whole_lines)?;
            if touched && self.axis == Axis::Rows {
                // A hidden row stays hidden where it goes.
                let rows = filter.excluded.iter().flat_map(Clone::clone);
                let mut rows: Vec<_> = rows.map(|row| self.place(row)).collect();
                rows.sort_unstable();
                filter.excluded = rows
                    .chunk_by(|a, b| a + 1 == *b)
                    .map(|run| run[0]..run[run.len() - 1] + 1)
                    .collect();
            }
            filter.rows = lines(new, Axis::Rows);
            filter.columns = lines(new, Axis::Columns);
        }
        for &owner in model.order() {
            if model.sheet(owner).is_none() {
                continue;
            }
            let mut pivots = table(model, owner)?.pivots().to_vec();
            for pivot in &mut pivots {
                if pivot.layout.lost.is_none() {
                    pivot.layout.source = self.reference(pivot.layout.source);
                }
                if intersection(pivot.output, self.range).is_some() {
                    let moved = self.whole(pivot.output);
                    pivot.output = moved.ok_or(ModelError::InvalidRange(pivot.output))?;
                    pivot.layout.anchor = self.cell(pivot.layout.anchor);
                }
            }
            if pivots != table(model, owner)?.pivots() {
                pending(model, plans, owner)?
                    .set_pivots(pivots)
                    .map_err(error)?;
            }
        }
        self.leave(source, pending(model, plans, id)?, whole_lines)?;
        let next = pending(model, plans, id)?;
        if tables != source.structured_tables() {
            next.set_structured_tables(tables).map_err(error)?;
        }
        if filters != source.filters() {
            next.set_filters(filters).map_err(error)?;
        }
        if !whole_lines {
            return Ok(kept);
        }
        if source.grid().is_some() {
            let grid = next.grid_mut();
            self.tracks(match self.axis {
                Axis::Rows => &mut grid.rows,
                Axis::Columns => &mut grid.columns,
            })?;
        }
        let mut drawings = next.drawings().to_vec();
        for drawing in &mut drawings {
            if drawing.follow == DrawingFollow::Fixed {
                continue;
            }
            let points = match &mut drawing.anchor {
                DrawingAnchor::Cells(points) => &mut points[..],
                DrawingAnchor::Cell { from, .. } => std::slice::from_mut(from),
                DrawingAnchor::Sheet { .. } => continue,
            };
            let line = |point: &CellPoint| match self.axis {
                Axis::Rows => point.row,
                Axis::Columns => point.column,
            };
            // A drawing over both blocks has no place in either.
            let one = |block: &Range<u32>| points.iter().all(|point| block.contains(&line(point)));
            if !self.blocks().iter().any(one) {
                continue;
            }
            for point in points {
                let new = self.place(line(point));
                match self.axis {
                    Axis::Rows => point.row = new,
                    Axis::Columns => point.column = new,
                }
            }
        }
        if drawings != next.drawings() {
            next.set_drawings(drawings).map_err(error)?;
        }
        Ok(kept)
    }
}

/// Inserts cells that were cut before other ones, which move down or to the right. Beside their old
/// place on the same sheet the cells between close up; elsewhere the old place stays empty.
pub fn insert_cut(
    tx: &mut Transaction<'_>,
    source: CellRange,
    at: CellAddress,
    axis: Axis,
) -> Result<()> {
    let from = table(tx.model(), source.table)?;
    let target = table(tx.model(), at.table)?;
    let size = |sheet: &Table, axis| match axis {
        Axis::Rows => sheet.rows(),
        Axis::Columns => sheet.columns(),
    };
    let cross = across(axis);
    let whole = lines(source, cross) == (0..size(from, cross));
    let place = CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        ..source
    };
    let place = if whole {
        with_lines(place, cross, 0..size(target, cross))
    } else {
        place
    };
    for area in [source, place] {
        if !area.fits(table(tx.model(), area.table)?) {
            return Err(ModelError::InvalidRange(area));
        }
    }
    let (old, new) = (lines(source, axis), lines(place, axis));
    let count = old.end - old.start;
    let length = size(target, axis);
    if source.table == at.table && lines(source, cross) == lines(place, cross) {
        // Even cells that stay where they are leave the ranges that reach past them.
        if whole && new.start == old.end {
            return Ok(());
        }
        if old.contains(&new.start) {
            return Err(ModelError::InvalidRange(place));
        }
        let first = new.start > old.start;
        let (all, split) = if first {
            (old.start..new.start, count)
        } else {
            (new.start..old.end, old.start - new.start)
        };
        let swap = Swap {
            range: with_lines(source, axis, all),
            axis,
            split,
            first,
            length,
        };
        return Change::Swap(swap).apply(tx, Tables::new());
    }
    if whole {
        crate::edit::resize(tx, at.table, axis, new.start, count, Resize::Insert)?;
        return move_range(tx, source, super::first(place));
    }
    let source = shift(tx, place, axis, source)?;
    move_range(tx, source, super::first(place))
}

/// Makes room for a range by moving everything from it on to the end of the sheet. Returns the place of
/// the cut cells then. Excel takes it from their first cell, also where only a part of them moved on.
fn shift(
    tx: &mut Transaction<'_>,
    room: CellRange,
    axis: Axis,
    source: CellRange,
) -> Result<CellRange> {
    let sheet = table(tx.model(), room.table)?;
    let length = match axis {
        Axis::Rows => sheet.rows(),
        Axis::Columns => sheet.columns(),
    };
    let taken = lines(room, axis);
    let count = taken.end - taken.start;
    let tail = with_lines(room, axis, taken.start..length);
    let pushed = with_lines(room, axis, length - count..length);
    let mut moved = source;
    if intersection(tail, source).is_some() {
        let (own, first) = (lines(source, axis), super::first(source));
        let begins = lines(room, across(axis)).contains(&match axis {
            Axis::Rows => first.column,
            Axis::Columns => first.row,
        });
        if !begins || own.start != taken.start || own.end + count > length {
            return Err(ModelError::InvalidRange(source));
        }
        moved = with_lines(source, axis, own.start + count..own.end + count);
    }
    let mut apart = Vec::new();
    for (at, cell) in sheet.cells() {
        let area = super::transfer::spanned(room.table, at, cell);
        if intersection(area, pushed).is_some() {
            return Err(ModelError::InvalidRange(pushed));
        }
        if cell.is_merged() && intersection(area, tail).is_some_and(|part| part != area) {
            apart.push(at);
        }
    }
    if taken.end >= length {
        return Ok(moved);
    }
    for (row, column) in apart {
        let at = CellAddress {
            table: room.table,
            row,
            column,
        };
        crate::edit::split(tx, at)?;
    }
    let block = with_lines(room, axis, taken.start..length - count);
    let next = with_lines(room, axis, taken.end..length);
    let sheet = table(tx.model(), room.table)?;
    let (tables, filters) = pushed_lists(sheet, room, axis)?;
    let changed = tables != sheet.structured_tables() || filters != sheet.filters();
    if sheet
        .pivots()
        .iter()
        .any(|pivot| intersection(pivot.output, tail).is_some())
    {
        return Err(ModelError::InvalidRange(tail));
    }
    if changed {
        let mut bare = sheet.clone();
        bare.set_filters(Vec::new()).map_err(error)?;
        bare.set_structured_tables(Vec::new()).map_err(error)?;
        tx.replace(room.table, Object::Table(bare))?;
    }
    move_range(tx, block, super::first(next))?;
    if changed {
        let mut full = table(tx.model(), room.table)?.clone();
        full.set_structured_tables(tables).map_err(error)?;
        full.set_filters(filters).map_err(error)?;
        tx.replace(room.table, Object::Table(full))?;
    }
    Ok(moved)
}

/// The tables and filters of a sheet after room was made. One that begins behind it moves on, and
/// one around it becomes longer. Excel also takes rows that are inserted directly below a table.
fn pushed_lists(
    sheet: &Table,
    room: CellRange,
    axis: Axis,
) -> Result<(Vec<StructuredTable>, Vec<AutoFilter>)> {
    let taken = lines(room, axis);
    let count = taken.end - taken.start;
    let place = |area: CellRange, below: u32| -> Result<CellRange> {
        let (own, across) = (lines(area, axis), lines(area, across(axis)));
        let wide = lines(room, self::across(axis));
        let end = own.end + below;
        if end <= taken.start || across.end <= wide.start || wide.end <= across.start {
            return Ok(area);
        }
        if across.start < wide.start || wide.end < across.end {
            return Err(ModelError::InvalidRange(area));
        }
        let new = if taken.start <= own.start {
            own.start + count..own.end + count
        } else if axis == Axis::Rows {
            own.start..own.end + count
        } else {
            return Err(ModelError::InvalidRange(area));
        };
        Ok(with_lines(area, axis, new))
    };
    let area = |rows: Range<u32>, columns: Range<u32>| CellRange {
        table: room.table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    };
    let mut tables = sheet.structured_tables().to_vec();
    for table in &mut tables {
        let new = place(area(table.rows.clone(), table.column_range()), 1)?;
        (table.rows, table.first_column) = (lines(new, Axis::Rows), new.first_column);
    }
    let mut filters = sheet.filters().to_vec();
    for filter in &mut filters {
        let old = area(filter.rows.clone(), filter.columns.clone());
        let new = place(old, u32::from(filter.table_id.is_some()))?;
        if new != old && !filter.excluded.is_empty() {
            return Err(ModelError::InvalidRange(old));
        }
        (filter.rows, filter.columns) = (lines(new, Axis::Rows), lines(new, Axis::Columns));
    }
    Ok((tables, filters))
}
