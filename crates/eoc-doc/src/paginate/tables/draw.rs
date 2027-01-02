use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    BorderStyle, CellBorder, HorizontalOrigin, Object, ObjectId, PictureLayout, VerticalAlign,
};

use super::{
    BodyOverflow, CellBox, CellLine, Edges, Grid, Item, Measured, OverflowCause, Pager,
    PaginationError, Result, Unfinished, UnfinishedCause,
    place::pen,
    plus,
    split::{Band, Plan},
};
use crate::paginate::{PrintedImage, PrintedRect, body::Body, notes::CellNote, output::extent};

#[derive(Clone, Copy)]
pub(super) struct Position<'c> {
    pub x: i64,
    pub y: i64,
    pub full: i64,
    pub repeated: bool,
    pub context: &'c Body,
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

impl CellLine {
    /// The stored text and pictures behind this line.
    fn sources(&self) -> Vec<(ObjectId, Range<usize>)> {
        let content = &self.text.content;
        let shown = &self.measured.line.bytes;
        if shown.is_empty() {
            return Vec::new();
        }
        if content.pieces.is_empty() {
            return vec![(content.object, shown.clone())];
        }
        let text = content.pieces.iter().filter_map(|piece| {
            let start = piece.display.start.max(shown.start);
            let end = piece.display.end.min(shown.end);
            let source = piece.source.filter(|_| start < end)?;
            let first = source + start - piece.display.start;
            Some((content.object, first..first + end - start))
        });
        let pictures = content.inline.iter();
        let pictures = pictures.filter(|(_, item)| shown.contains(&item.byte));
        let mut shown: Vec<_> = text.chain(pictures.map(|&(id, _)| (id, 0..0))).collect();
        // An equation may have several boxes.
        shown.dedup_by(|a, b| a == b && a.1.is_empty());
        shown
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
        let thickness = pen(line);
        // Word centres a line between two columns and puts one between two rows below their edge.
        let x = if horizontal || !self.words() {
            x
        } else {
            x - super::place::thickness(line) / 2
        };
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
                if y + dy + height > self.page().height {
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
                Item::Line(line) => {
                    for (object, bytes) in line.sources() {
                        if let Some(last) = self.page().overflow.last_mut()
                            && last.object == object
                            && last.cell == Some(cell.address)
                            && last.path == cell.path
                            && last.cause == cause
                            && last.bytes.end == bytes.start
                        {
                            last.bytes.end = bytes.end;
                            continue;
                        }
                        self.charge(size_of::<BodyOverflow>() + size_of_val(cell.path.as_slice()))?;
                        self.page().overflow.push(BodyOverflow {
                            object,
                            cell: Some(cell.address),
                            path: cell.path.clone(),
                            bytes,
                            cause,
                        });
                    }
                }
                // It stays listed for the whole document, because no page shows its place.
                Item::Unread(_) => {}
                Item::Nested { grid: child, .. } => {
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
        source: &CellLine,
        x: &Range<i64>,
        pos: Position<'_>,
        clipping: Option<i64>,
    ) -> Result<()> {
        let page = self.pages.len() - 1;
        let start = self.pages[page].lines.len();
        let clipped = self.pages[page].overflow.len();
        let images = self.pages[page].images.len();
        let equations = self.pages[page].equations.len();
        let mut line = Measured::clone(&source.measured);
        let mut band = x.start + source.indent[0]..x.end - source.indent[1];
        // A character that is wider than its cell runs over the edge.
        let widest = extent(&source.text.content.text, &line.line);
        band.end = band.end.max(band.start + widest.end - widest.start);
        let shown = &source.measured.line.bytes;
        let marks = &source.text.content.note_marks;
        for mark in marks.iter().filter(|m| shown.contains(&m.display.start)) {
            if !pos.repeated {
                self.cell_notes.push(CellNote {
                    object: source.text.content.object,
                    index: mark.index,
                    label: source.text.content.text[mark.display.clone()].into(),
                    bottom: pos.y + source.measured.line.thickness,
                });
            }
        }
        if let Some(height) = clipping {
            line.line.thickness = height;
            line.line.ascent = line.line.ascent.min(height);
        }
        self.emit(
            page,
            &source.text.content,
            line,
            band,
            pos.y,
            source.text.align,
        )?;
        if pos.repeated || clipping.is_some() {
            self.pages[page].overflow.truncate(clipped);
        }
        for hidden in &mut self.pages[page].overflow[clipped..] {
            hidden.cell = Some(cell.address);
            hidden.path.clone_from(&cell.path);
        }
        for image in &mut self.pages[page].images[images..] {
            image.repeated = pos.repeated;
        }
        for equation in &mut self.pages[page].equations[equations..] {
            equation.repeated = pos.repeated;
        }
        self.unfinished(cell, source, x, pos)?;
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

    fn unfinished(
        &mut self,
        cell: &CellBox,
        source: &CellLine,
        x: &Range<i64>,
        pos: Position<'_>,
    ) -> Result<()> {
        let line = &source.measured.line;
        let end = source.text.content.text.len();
        for &(byte, object, cause) in &source.text.unfinished {
            let last = byte == end && line.bytes.end == end;
            if !last && !line.bytes.contains(&byte) {
                continue;
            }
            if cause == UnfinishedCause::NoWrapInCell {
                self.cell_float(object, x, pos.y..pos.y + line.thickness, pos)?;
            }
            if pos.repeated {
                continue;
            }
            self.charge(size_of::<Unfinished>())?;
            self.page().unfinished.push(Unfinished {
                object,
                cell: Some(cell.address),
                cause,
                bounds: crate::WrapRect {
                    left: x.start,
                    top: pos.y,
                    right: x.end,
                    bottom: pos.y + line.thickness,
                },
            });
        }
        Ok(())
    }

    /// Places a floating picture from its anchor line. A cell takes the part of a text column.
    fn cell_float(
        &mut self,
        id: ObjectId,
        x: &Range<i64>,
        line: Range<i64>,
        pos: Position<'_>,
    ) -> Result<()> {
        let Object::Drawing(drawing) = self.model.object(id)? else {
            return Err(PaginationError::InvalidGeometry);
        };
        let default = PictureLayout::for_drawing(drawing);
        let mut layout = self.model.picture_layout(id)?.unwrap_or(&default).clone();
        let character = if layout.horizontal == HorizontalOrigin::Column {
            layout.horizontal = HorizontalOrigin::Character;
            x.clone()
        } else {
            x.start..x.start
        };
        let placed = crate::place_picture(
            drawing,
            &layout,
            &crate::WrapContext {
                section: &self.section,
                style: self.model.drawing_style(id)?,
                physical: self.pages.len() as u32,
                column: self.column,
                paragraph: line.clone(),
                baseline: line.end,
                line,
                character,
                cell: None,
            },
            &[],
        );
        // A place outside the page leaves the picture to its entry in the list of unfinished objects.
        let (Ok(placed), Ok(width), Ok(height)) = (
            placed,
            i64::try_from(drawing.width_emu),
            i64::try_from(drawing.height_emu),
        ) else {
            return Ok(());
        };
        let bounds = placed.bounds;
        let page = self.page();
        if bounds.left < 0
            || bounds.top < 0
            || bounds.right > page.width
            || bounds.bottom > page.height
        {
            return Ok(());
        }
        self.charge(size_of::<PrintedImage>())?;
        self.page().images.push(PrintedImage {
            object: id,
            x: placed.origin.0,
            y: placed.origin.1,
            width,
            height,
            behind: placed.behind,
            repeated: pos.repeated,
            bounds,
        });
        Ok(())
    }

    pub(super) fn draw_cell(
        &mut self,
        cell: &mut CellBox,
        mut pos: Position<'_>,
        right: i64,
        bottom: i64,
        closed: bool,
        cause: Option<OverflowCause>,
    ) -> Result<()> {
        let x = pos.x + cell.left..right - cell.right;
        if let Some(turned) = cell.turned.take() {
            self.draw_turned(cell, &turned, pos, (right, bottom), closed)?;
        } else {
            // Word aligns the text in the part of the cell that stands on this page.
            let space = (bottom - pos.y - cell.remaining).max(0);
            let space = match std::mem::take(&mut cell.align) {
                VerticalAlign::Top => 0,
                VerticalAlign::Center => space / 2,
                VerticalAlign::Bottom => space,
            };
            cell.before = plus(cell.before, space)?;
            cell.remaining = plus(cell.remaining, space)?;
        }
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
                Item::Line(value) if value.held => {
                    cell.items.push_front(item);
                    break;
                }
                Item::Line(value) => {
                    let line = &value.measured.line;
                    let height = value.before + line.thickness;
                    let at = Position {
                        y: pos.y + value.before,
                        ..pos
                    };
                    if height > room {
                        let space = room - value.before;
                        if closed
                            && space > 0
                            && !self.options.show_full_content
                            && !line.bytes.is_empty()
                            && cause != Some(OverflowCause::UnsplitRow)
                        {
                            self.cell_line(cell, value, &x, at, Some(space))?;
                            if self.ink_within(line, line.ascent.min(space), space)? {
                                cell.remaining = (cell.remaining - height).max(0);
                                pos.y = bottom;
                                continue;
                            }
                        }
                        cell.items.push_front(item);
                        break;
                    }
                    self.cell_line(cell, value, &x, at, None)?;
                    pos.y += height;
                    cell.remaining -= height;
                }
                Item::Unread(place) => {
                    if place.height > room {
                        cell.items.push_front(item);
                        break;
                    }
                    if !pos.repeated {
                        let bounds = place.bounds(&x, pos.y);
                        self.mark_unread(self.pages.len() - 1, place.index, bounds)?;
                    }
                    pos.y += place.height;
                    cell.remaining -= place.height;
                }
                Item::Nested {
                    before: gap,
                    start,
                    grid: child,
                } => {
                    let pending = child.pending_height(pos.full)?;
                    let expand = self.options.show_full_content;
                    let Some(plan) = child.plan(room - *gap, pos.full, expand)? else {
                        cell.items.push_front(item);
                        break;
                    };
                    pos.y += *gap;
                    cell.remaining -= std::mem::take(gap);
                    let height = plan.height;
                    let at = Position {
                        x: x.start + *start,
                        ..pos
                    };
                    self.draw_table(child, plan, at)?;
                    pos.y += height;
                    cell.remaining =
                        plus(cell.remaining - pending, child.pending_height(pos.full)?)?;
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
        pos: Position<'_>,
        edges: &mut Edges,
    ) -> Result<()> {
        let first = grid.first;
        let mut y = vec![pos.y];
        for band in bands {
            y.push(plus(y[y.len() - 1], band.height)?);
        }
        let done = first + bands.iter().take_while(|b| b.complete).count();
        // Rows of a header are followed by others on the same page.
        let breaks = grid.word && !pos.repeated && done < grid.rows.len();
        let extra = if breaks {
            grid.closing_line(first + bands.len() - 1)
        } else {
            0
        };
        let mut carry = Vec::new();
        for i in 0..bands.len() {
            let top = y[i];
            let full = grid.capacity(first + i, pos.full);
            for mut cell in std::mem::take(&mut grid.rows[first + i].cells) {
                let end = (cell.end - first).min(bands.len());
                let bottom = y[end];
                let closes = cell.end <= done;
                let (left, right) = grid.span(cell.columns.clone());
                let (left, right) = (pos.x + left, pos.x + right);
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
                let [mut above, mut trailing, mut below, mut leading] = cell.borders;
                if grid.right_to_left {
                    std::mem::swap(&mut leading, &mut trailing);
                }
                let (mut opens, mut ends) = (!cell.continued, closes);
                let starts = i == 0 && !pos.repeated && first > 0;
                if grid.word && (starts || cell.continued) {
                    opens = true;
                    if !grid.follows {
                        above = cell.ends[0];
                    }
                }
                if breaks && end == bands.len() {
                    ends = true;
                    below = cell.ends[1];
                }
                if above.is_some() || below.is_some() {
                    for col in cell.columns.clone() {
                        let (start, end) = grid.span(col..col + 1);
                        let (x, length) = (pos.x + start, end - start);
                        if opens {
                            border(edges, true, x, top, length, above);
                        }
                        if ends {
                            let last = closes && cell.end == grid.rows.len();
                            let bottom = bottom - if last { grid.closing } else { 0 };
                            border(edges, true, x, bottom, length, below);
                        }
                    }
                }
                if leading.is_some() || trailing.is_some() {
                    for r in i..end {
                        let more = if r + 1 == bands.len() { extra } else { 0 };
                        let length = bands[r].height + more;
                        border(edges, false, left, y[r], length, leading);
                        border(edges, false, right, y[r], length, trailing);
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
        mut pos: Position<'_>,
    ) -> Result<()> {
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
                closing: 0,
                word: grid.word,
                follows: false,
                right_to_left: grid.right_to_left,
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
        grid.follows = plan.repeat;
        self.draw_bands(grid, &plan.bands, pos, &mut edges)?;
        for ((horizontal, x, y, length), line) in edges {
            self.edge(id, line, horizontal, x, y, length)?;
        }
        Ok(())
    }
}
