use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{BorderStyle, CellBorder, EMU_PER_PT, ObjectId};

use super::{
    BodyOverflow, CellBox, Edges, Grid, Item, Measured, OverflowCause, Pager, PaginationError,
    Result, plus,
    split::{Band, Plan},
};
use crate::paginate::PrintedRect;

#[derive(Clone, Copy)]
struct Position {
    x: i64,
    y: i64,
    full: i64,
    repeated: bool,
}

fn border(
    edges: &mut Edges,
    horizontal: bool,
    x: i64,
    y: i64,
    length: i64,
    value: Option<CellBorder>,
) {
    let key = (horizontal, x, y, length);
    if let Some(winner) = CellBorder::resolve(edges.get(&key).copied(), value) {
        edges.insert(key, winner);
    }
}

impl Grid {
    fn pending_height(&self, full: i64) -> Result<i64> {
        if !self.complete() && self.capacity(self.first, full) < full {
            plus(self.remaining, self.header_height)
        } else {
            Ok(self.remaining)
        }
    }
}

impl Pager<'_> {
    fn edge(
        &mut self,
        id: ObjectId,
        line: CellBorder,
        horizontal: bool,
        x: i64,
        y: i64,
        length: i64,
    ) -> Result<()> {
        let thickness = (i64::from(line.width_eighth_pt) * EMU_PER_PT + 4) / 8;
        let (dash, gap) = match line.style {
            BorderStyle::Single | BorderStyle::Double => (length, 0),
            BorderStyle::Dashed => (thickness * 3, thickness * 2),
            BorderStyle::Dotted => (thickness, thickness),
        };
        let layers = if line.style == BorderStyle::Double {
            2
        } else {
            1
        };
        for layer in 0..layers {
            let offset = layer * 2 * thickness;
            let mut at = 0;
            while at < length {
                let n = dash.min(length - at);
                let (dx, dy, width, height) = if horizontal {
                    (at, offset, n, thickness)
                } else {
                    (offset, at, thickness, n)
                };
                if x + dx + width > self.page().width || y + dy + height > self.page().height {
                    return Err(PaginationError::Overflow(id));
                }
                self.rect(
                    self.pages.len() - 1,
                    PrintedRect {
                        x: x + dx,
                        y: y + dy,
                        width,
                        height,
                        color: line.color,
                    },
                )?;
                at += dash + gap;
            }
        }
        Ok(())
    }

    fn hidden_cell(&mut self, cell: &CellBox, cause: OverflowCause) -> Result<()> {
        for item in &cell.items {
            match item {
                Item::Line(value) => {
                    let bytes = &value.line.bytes;
                    if bytes.is_empty() {
                        continue;
                    }
                    if let Some(last) = self.page().overflow.last_mut()
                        && last.cell == Some(cell.address)
                        && last.path == cell.path
                        && last.cause == cause
                        && last.bytes.end == bytes.start
                    {
                        last.bytes.end = bytes.end;
                    } else {
                        self.charge(size_of::<BodyOverflow>() + size_of_val(cell.path.as_slice()))?;
                        self.page().overflow.push(BodyOverflow {
                            object: cell.address.table,
                            cell: Some(cell.address),
                            path: cell.path.clone(),
                            bytes: bytes.clone(),
                            cause,
                        });
                    }
                }
                Item::Nested(child) => {
                    for row in &child.rows[child.first..] {
                        for nested in &row.cells {
                            self.hidden_cell(nested, cause)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn cell_line(
        &mut self,
        cell: &CellBox,
        mut line: Measured,
        x: Range<i64>,
        pos: Position,
        clipping: Option<i64>,
    ) -> Result<()> {
        let page = self.pages.len() - 1;
        let start = self.pages[page].lines.len();
        let clipped = self.pages[page].overflow.len();
        if let Some(height) = clipping {
            line.line.thickness = height;
            line.line.ascent = line.line.ascent.min(height);
        }
        self.emit(page, &cell.content, line, x, pos.y, cell.alignment)?;
        if pos.repeated || clipping.is_some() {
            self.pages[page].overflow.truncate(clipped);
        }
        for hidden in &mut self.pages[page].overflow[clipped..] {
            hidden.cell = Some(cell.address);
            hidden.path.clone_from(&cell.path);
        }
        let added = self.pages[page].lines.len() - start;
        if !pos.repeated {
            self.charge(added * size_of_val(cell.path.as_slice()))?;
        }
        for line in &mut self.pages[page].lines[start..] {
            if pos.repeated {
                line.repeated = true;
            } else {
                line.cell = Some(cell.address);
                line.path.clone_from(&cell.path);
            }
            line.clip |= clipping.is_some();
        }
        Ok(())
    }

    fn draw_cell(
        &mut self,
        cell: &mut CellBox,
        mut pos: Position,
        right: i64,
        bottom: i64,
        closed: bool,
        cause: Option<OverflowCause>,
    ) -> Result<()> {
        let x = pos.x + cell.left..right - cell.right;
        let skip = cell.before.min(bottom - pos.y);
        cell.before -= skip;
        cell.remaining -= skip;
        pos.y += skip;
        while pos.y < bottom && !cell.items.is_empty() {
            let room = bottom - pos.y;
            let mut item = cell
                .items
                .pop_front()
                .ok_or(PaginationError::InvalidGeometry)?;
            match &mut item {
                Item::Line(value) => {
                    let height = value.line.thickness;
                    if height > room {
                        if closed
                            && !self.options.show_full_content
                            && !value.line.bytes.is_empty()
                            && cause != Some(OverflowCause::UnsplitRow)
                        {
                            self.cell_line(cell, (**value).clone(), x.clone(), pos, Some(room))?;
                            if self.ink_within(&value.line, value.line.ascent.min(room), room)? {
                                cell.remaining = (cell.remaining - height).max(0);
                                pos.y = bottom;
                                continue;
                            }
                        }
                        cell.items.push_front(item);
                        break;
                    }
                    self.cell_line(cell, (**value).clone(), x.clone(), pos, None)?;
                    pos.y += height;
                    cell.remaining -= height;
                }
                Item::Nested(child) => {
                    let before = child.pending_height(pos.full)?;
                    let Some(plan) = child.plan(room, pos.full, self.options.show_full_content)?
                    else {
                        cell.items.push_front(item);
                        break;
                    };
                    let height = plan.height;
                    self.draw_table(child, plan, x.start, pos.y, pos.full, pos.repeated)?;
                    pos.y += height;
                    cell.remaining =
                        plus(cell.remaining - before, child.pending_height(pos.full)?)?;
                    if !child.complete() {
                        cell.items.push_front(item);
                        break;
                    }
                }
            }
        }
        if cell.items.is_empty() {
            cell.remaining = (cell.remaining - (bottom - pos.y)).max(0);
        } else if closed && !pos.repeated {
            if self.options.show_full_content {
                return Err(PaginationError::Overflow(cell.address.table));
            }
            self.hidden_cell(cell, cause.unwrap_or(OverflowCause::FixedRow))?;
        }
        Ok(())
    }

    fn draw_bands(
        &mut self,
        grid: &mut Grid,
        bands: &[Band],
        pos: Position,
        edges: &mut Edges,
    ) -> Result<()> {
        let first = grid.first;
        let mut y = vec![pos.y];
        for band in bands {
            y.push(plus(y[y.len() - 1], band.height)?);
        }
        let done = first + bands.iter().take_while(|b| b.complete).count();
        let mut carry = Vec::new();
        for i in 0..bands.len() {
            let top = y[i];
            let full = grid.capacity(first + i, pos.full);
            for mut cell in std::mem::take(&mut grid.rows[first + i].cells) {
                let end = (cell.end - first).min(bands.len());
                let bottom = y[end];
                let closes = cell.end <= done;
                let left = pos.x + grid.x[cell.columns.start];
                let right = pos.x + grid.x[cell.columns.end];
                self.charge(size_of::<crate::CellFragment>() + size_of_val(cell.path.as_slice()))?;
                let fragment = crate::CellFragment {
                    address: cell.address,
                    path: cell.path.clone(),
                    section: self.owner,
                    column: self.column,
                    bounds: crate::WrapRect {
                        left,
                        top,
                        right,
                        bottom,
                    },
                    continued: cell.continued,
                    complete: closes,
                    repeated: pos.repeated,
                };
                self.page().fragments.push(fragment);
                if let Some(color) = cell.fill {
                    self.rect(
                        self.pages.len() - 1,
                        PrintedRect {
                            x: left,
                            y: top,
                            width: right - left,
                            height: bottom - top,
                            color,
                        },
                    )?;
                }
                let [above, trailing, below, leading] = cell.borders;
                if above.is_some() || below.is_some() {
                    for col in cell.columns.clone() {
                        let x = pos.x + grid.x[col];
                        let length = grid.x[col + 1] - grid.x[col];
                        if !cell.continued {
                            border(edges, true, x, top, length, above);
                        }
                        if closes {
                            border(edges, true, x, bottom, length, below);
                        }
                    }
                }
                if leading.is_some() || trailing.is_some() {
                    for r in i..end {
                        border(edges, false, left, y[r], bands[r].height, leading);
                        border(edges, false, right, y[r], bands[r].height, trailing);
                    }
                }
                self.draw_cell(
                    &mut cell,
                    Position {
                        x: left,
                        y: top,
                        full,
                        ..pos
                    },
                    right,
                    bottom,
                    closes,
                    bands[end - 1].clipped,
                )?;
                // A header copy paints only the intersection with each vertically merged cell.
                if !closes && done < grid.rows.len() {
                    cell.continued = true;
                    carry.push(cell);
                }
            }
        }
        grid.advance(bands, carry)
    }

    pub(super) fn draw_table(
        &mut self,
        grid: &mut Grid,
        plan: Plan,
        x: i64,
        y: i64,
        full: i64,
        repeated: bool,
    ) -> Result<()> {
        let mut pos = Position {
            x,
            y,
            full,
            repeated,
        };
        let mut edges = BTreeMap::new();
        let id = grid.rows[grid.first]
            .cells
            .first()
            .ok_or(PaginationError::InvalidGeometry)?
            .address
            .table;
        if plan.repeat {
            let mut header = Grid {
                x: grid.x.clone(),
                rows: grid.headers.to_vec(),
                heights: Vec::new(),
                headers: Arc::default(),
                header_height: 0,
                first: 0,
                remaining: grid.header_height,
            };
            let top: Vec<_> = header
                .rows
                .iter()
                .map(|row| Band {
                    height: row.height,
                    complete: true,
                    clipped: None,
                })
                .collect();
            self.draw_bands(
                &mut header,
                &top,
                Position {
                    repeated: true,
                    ..pos
                },
                &mut edges,
            )?;
            pos.y += grid.header_height;
        }
        self.draw_bands(grid, &plan.bands, pos, &mut edges)?;
        for ((horizontal, x, y, length), line) in edges {
            self.edge(id, line, horizontal, x, y, length)?;
        }
        Ok(())
    }
}
