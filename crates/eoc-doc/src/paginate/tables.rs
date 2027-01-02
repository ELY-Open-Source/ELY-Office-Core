mod draw;
mod measure;
mod place;
mod split;
mod story;
mod turned;

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, CellAddress, CellBorder, EMU_PER_TWIP, FloatingTable, HorizontalOrigin, ObjectId,
    PreferredWidth, Table, VerticalAlign, VerticalOrigin,
};

use super::{
    BodyOverflow, OverflowCause, Pager, PaginationError, Result, Unfinished, UnfinishedCause,
    body::Body,
    columns::Resume,
    emu,
    notes::CellNote,
    runs::{Content, Measured},
    spacing::Previous,
    unread::{LINE, Room},
};
use crate::{PlacedPicture, WrapRect, text_intervals, wrap::position};

struct CellText {
    content: Content,
    align: Alignment,
    /// Display byte of everything that is not laid out as in the source application.
    unfinished: Vec<(usize, ObjectId, UnfinishedCause)>,
}

#[derive(Clone)]
struct CellLine {
    text: Arc<CellText>,
    measured: Arc<Measured>,
    /// Space above the line.
    before: i64,
    /// Left and right.
    indent: [i64; 2],
    /// Its note has no room on this page, so the cell stops above it.
    held: bool,
}

#[derive(Clone)]
enum Item {
    Line(CellLine),
    Nested {
        before: i64,
        /// Distance from the start of the text in the cell.
        start: i64,
        grid: Box<Grid>,
    },
    /// The place of content that could not be read.
    Unread(Room),
}

#[derive(Clone)]
struct CellBox {
    address: CellAddress,
    path: Vec<(usize, u32, u32)>,
    columns: Range<usize>,
    end: usize,
    borders: [Option<CellBorder>; 4],
    /// Lines above and below where a page begins or ends the table, when Word decides them.
    ends: [Option<CellBorder>; 2],
    align: VerticalAlign,
    fill: Option<[u8; 3]>,
    left: i64,
    right: i64,
    before: i64,
    remaining: i64,
    continued: bool,
    items: VecDeque<Item>,
    /// Text that runs down or up, until it is printed.
    turned: Option<Box<turned::Turned>>,
}

#[derive(Clone)]
struct Row {
    height: i64,
    keep: bool,
    exact: bool,
    /// Minimum height without lines that is not used up yet.
    least: i64,
    /// Room for the line above, which is part of the height.
    gap: i64,
    cells: Vec<CellBox>,
}

#[derive(Clone)]
struct Grid {
    x: Arc<[i64]>,
    rows: Vec<Row>,
    heights: Vec<i64>,
    headers: Arc<[Row]>,
    header_height: i64,
    first: usize,
    remaining: i64,
    /// Height of the line below the last row, which is part of that row.
    closing: i64,
    /// Whether Word's rules for lines at page breaks apply.
    word: bool,
    /// Whether the repeated header stands above the rows that are drawn.
    follows: bool,
    right_to_left: bool,
}

pub(super) struct Continuation {
    grid: Grid,
    continued: bool,
    scans: usize,
}

type Edges = BTreeMap<(bool, i64, i64, i64), CellBorder>;

fn plus(a: i64, b: i64) -> Result<i64> {
    a.checked_add(b).ok_or(PaginationError::ResourceLimit)
}

fn noted(item: &Item) -> bool {
    match item {
        Item::Line(line) => !line.text.content.note_marks.is_empty(),
        Item::Nested { grid, .. } => grid.noted(),
        Item::Unread(_) => false,
    }
}

impl Grid {
    fn width(&self) -> i64 {
        self.x[self.x.len() - 1]
    }

    /// The left and right edge of these columns in the table.
    fn span(&self, columns: Range<usize>) -> (i64, i64) {
        let (start, end) = (self.x[columns.start], self.x[columns.end]);
        if self.right_to_left {
            (self.width() - end, self.width() - start)
        } else {
            (start, end)
        }
    }

    fn complete(&self) -> bool {
        self.first == self.rows.len()
    }

    fn lines(&mut self, change: &mut impl FnMut(&mut CellLine, bool)) {
        for cell in self.rows[self.first..]
            .iter_mut()
            .flat_map(|row| &mut row.cells)
        {
            for (index, item) in cell.items.iter_mut().enumerate() {
                match item {
                    Item::Line(line) => change(line, index == 0),
                    Item::Nested { grid, .. } => grid.lines(change),
                    Item::Unread(_) => {}
                }
            }
        }
    }

    /// Stops a cell above the line with this note. Tells how high the line is when its cell begins with
    /// it, and nothing when no line has it, as in a turned cell.
    fn hold(&mut self, note: &CellNote) -> Option<Option<i64>> {
        let mut front = None;
        self.lines(&mut |line, first| {
            let content = &line.text.content;
            let shown = &line.measured.line.bytes;
            let mut marks = content.note_marks.iter();
            if content.object == note.object
                && marks.any(|m| m.index == note.index && shown.contains(&m.display.start))
            {
                line.held = true;
                front = Some(first.then(|| line.before + line.measured.line.thickness));
            }
        });
        front
    }

    fn release(&mut self) {
        self.lines(&mut |line, _| line.held = false);
    }

    fn noted(&self) -> bool {
        let mut cells = self.rows.iter().flat_map(|row| &row.cells);
        cells.any(|cell| {
            cell.items.iter().any(noted) || cell.turned.as_ref().is_some_and(|t| t.noted)
        })
    }
}

impl<'m> Pager<'m> {
    fn floating_table(
        &self,
        id: ObjectId,
        table: &Table,
        style: &FloatingTable,
        width: i64,
        height: i64,
        continued: bool,
    ) -> Result<PlacedPicture> {
        let column = self.horizontal();
        let body = self.vertical();
        let even = self.pages.len().is_multiple_of(2);
        let last = &self.pages[self.pages.len() - 1];
        let horizontal = match style.horizontal {
            HorizontalOrigin::Page => 0..last.width,
            HorizontalOrigin::Margin => emu(self.layout.body_x.start)..emu(self.layout.body_x.end),
            HorizontalOrigin::Column | HorizontalOrigin::Character => column,
        };
        let vertical = match style.vertical {
            VerticalOrigin::Page => 0..last.height,
            VerticalOrigin::Margin => body.clone(),
            VerticalOrigin::Paragraph | VerticalOrigin::Line => self.y..body.end,
        };
        // An alignment of the table wins over its offset, but not over an alignment of the frame.
        let aligned = table.document_layout().and_then(|layout| layout.alignment);
        let aligned = matches!(aligned, Some(Alignment::Center | Alignment::End));
        let x = if style.align_x.is_some() {
            position(horizontal, emu(style.x), width, style.align_x, even)
        } else if aligned {
            i128::from(self.table_left(table, width, horizontal, false)?)
        } else {
            let start = plus(horizontal.start, emu(style.x))?;
            // The offset leads to the left edge, also of a table that runs from right to left.
            let place = start..plus(start, width)?;
            i128::from(self.table_left(table, width, place, false)?)
        };
        let y = if continued {
            i128::from(body.start)
        } else {
            position(vertical, emu(style.y), height, style.align_y, even)
        };
        let left = i64::try_from(x).map_err(|_| PaginationError::Overflow(id))?;
        let top = i64::try_from(y).map_err(|_| PaginationError::Overflow(id))?;
        let bounds = WrapRect {
            left,
            top,
            right: plus(left, width)?,
            bottom: plus(top, height)?,
        };
        let mut clearances = [0; 4];
        for (value, twips) in clearances.iter_mut().zip(style.distances) {
            *value = u32::try_from(emu(twips)).map_err(|_| PaginationError::ResourceLimit)?;
        }
        let placed =
            PlacedPicture::for_table(bounds, clearances, style.allow_overlap, &self.pictures)?;
        if top < 0 {
            return Err(PaginationError::Overflow(id));
        }
        Ok(placed)
    }

    /// Lays out a table. One that cannot be drawn is named, and the document goes on below its box.
    pub(super) fn table_through(
        &mut self,
        id: ObjectId,
        table: &'m Table,
        context: &Body,
        (pending, through): (&mut Option<Continuation>, usize),
    ) -> Result<()> {
        let first = pending.as_ref().map_or(0, |table| table.grid.first);
        let mut safe = (self.save_position(), first);
        let done = self.table_pages(id, table, context, (pending, through), &mut safe);
        let Err(PaginationError::Unsupported(_) | PaginationError::Overflow(_)) = done else {
            return done;
        };
        self.restore_position(&safe.0);
        self.cell_notes.clear();
        self.undrawn_table(id, table, safe.1)
    }

    fn undrawn_table(&mut self, id: ObjectId, table: &Table, first: usize) -> Result<()> {
        self.flush_gap();
        let full = emu(self.layout.body_y.end - self.layout.body_y.start);
        let rows = table.document_layout().map(|layout| &layout.rows);
        let height = |row: u32| {
            let stated = rows.and_then(|rows| rows.get(&row)?.height).map_or(0, emu);
            stated.clamp(LINE, full.max(LINE))
        };
        let heights = (first as u32..table.rows()).map(height);
        let mut rest = heights.fold(0, i64::saturating_add).max(LINE);
        let mut named = false;
        while rest > 0 {
            let part = rest.min(self.vertical().end - self.y);
            if part <= 0 {
                self.next_column()?;
                continue;
            }
            let column = self.horizontal();
            self.charge(size_of::<BodyOverflow>() + size_of::<Unfinished>())?;
            if !std::mem::replace(&mut named, true) {
                self.page().overflow.push(BodyOverflow {
                    object: id,
                    cell: None,
                    path: Vec::new(),
                    bytes: 0..0,
                    cause: OverflowCause::UndrawnTable,
                });
            }
            let bounds = WrapRect {
                left: column.start,
                top: self.y,
                right: column.end,
                bottom: self.y + part,
            };
            self.page().unfinished.push(Unfinished {
                object: id,
                cell: None,
                cause: UnfinishedCause::Undrawn,
                bounds,
            });
            self.marked_box(column.start, self.y, (column.end - column.start, part))?;
            self.y += part;
            rest -= part;
        }
        Ok(())
    }

    fn table_pages(
        &mut self,
        id: ObjectId,
        table: &'m Table,
        context: &Body,
        (pending, through): (&mut Option<Continuation>, usize),
        safe: &mut (Resume, usize),
    ) -> Result<()> {
        let floating = table
            .document_layout()
            .and_then(|layout| layout.floating.as_ref());
        let column = self.horizontal();
        let width = (column.end - column.start) / EMU_PER_TWIP;
        let basis = self.layout.body_x.end - self.layout.body_x.start;
        let basis = self.table_basis(table, basis);
        let (mut grid, mut continued, mut scans) = if let Some(previous) = pending.take() {
            (previous.grid, previous.continued, previous.scans)
        } else {
            if let Some(previous) = self.previous {
                let after = self.space_above(table, previous)?;
                self.previous = Some(Previous { after, ..previous });
            }
            self.flush_gap();
            let input = self.measure_table(id, table, None, context)?;
            let layout = table.document_layout();
            let room = match layout.and_then(|layout| layout.preferred_width) {
                Some(PreferredWidth::Auto | PreferredWidth::Nil) => {
                    self.table_room(table, width as u32)
                }
                _ => width as u32,
            };
            (self.table_grid(input, room, basis)?, false, 0usize)
        };
        let noted = grid.noted();
        if noted && floating.is_some() {
            return Err(PaginationError::Unsupported(id));
        }
        // Less room than the page has, the end of the last line held, and whether notes may go on.
        let (mut cut, mut reach, mut forced) = (None, None, false);
        let full = emu(self.layout.body_y.end - self.layout.body_y.start);
        while !grid.complete() {
            if self.pages.len() > through {
                *pending = Some(Continuation {
                    grid,
                    continued,
                    scans,
                });
                break;
            }
            *safe = (self.save_position(), grid.first);
            let body = self.vertical();
            let column = self.horizontal();
            let mut top = self.y;
            let mut left = self.table_left(table, grid.width(), column.clone(), false)?;
            let mut placed = None;
            scans += 1 + self.pictures.len();
            if scans > 1_048_576 {
                return Err(PaginationError::ResourceLimit);
            }
            if let Some(style) = floating {
                let h = plus(
                    grid.remaining,
                    if continued { grid.header_height } else { 0 },
                )?
                .min(full);
                let anchor = self.floating_table(id, table, style, grid.width(), h, continued)?;
                top = anchor.bounds.top;
                left = anchor.bounds.left;
                placed = Some(anchor);
            }
            let fixed = !continued
                && floating.is_some_and(|style| {
                    matches!(
                        style.vertical,
                        VerticalOrigin::Page | VerticalOrigin::Margin
                    )
                });
            let end = if fixed
                && floating.is_some_and(|style| style.vertical == VerticalOrigin::Page)
                && body.end == emu(self.layout.body_y.end)
            {
                self.pages[self.pages.len() - 1]
                    .height
                    .min(plus(top, full)?)
            } else {
                body.end
            };
            let room = (end - top).min(cut.unwrap_or(i64::MAX));
            let Some(plan) = grid.plan(room, full, self.options.show_full_content)? else {
                if self.y == body.start && !forced && (reach.is_some() || cut.is_some()) {
                    grid.release();
                    (cut, forced) = (reach.take(), true);
                    continue;
                }
                grid.release();
                // A row that cannot be divided stands there whole, with what is left for its notes.
                if forced && cut.take().is_some() && self.y == body.start {
                    continue;
                }
                (cut, reach, forced) = (None, None, false);
                if room >= full
                    || placed.is_some()
                        && self.pictures.is_empty()
                        && self.y == body.start
                        && body.end - body.start == full
                {
                    return Err(PaginationError::Overflow(id));
                }
                self.next_column()?;
                continue;
            };
            let bottom = plus(top, plan.height)?;
            if let Some(mut picture) = placed {
                picture.bounds.bottom = bottom;
                self.pictures.push(picture);
            } else if !self.pictures.is_empty() {
                let needed = grid.width().min(column.end - column.start);
                if let Some(band) = text_intervals(column, top..bottom, &self.pictures)?
                    .into_iter()
                    .find(|b| b.end - b.start >= needed)
                {
                    left = self.table_left(table, grid.width(), band, false)?;
                } else {
                    self.y = self
                        .pictures
                        .iter()
                        .map(PlacedPicture::wrap_bottom)
                        .filter(|&y| y > top)
                        .min()
                        .unwrap_or(bottom)
                        .min(body.end);
                    if self.y >= body.end {
                        self.next_column()?;
                    }
                    continue;
                }
            }
            let saved = noted.then(|| (self.save_position(), grid.clone()));
            let before = grid.remaining;
            // What stands above the first line of the rows.
            let cells = grid.rows[grid.first].cells.iter();
            let margin = cells.map(|cell| cell.before).max().unwrap_or(0);
            let above = margin + if plan.repeat { grid.header_height } else { 0 };
            let start = fixed.then(|| self.fixed_start());
            let place = draw::Position {
                x: left,
                y: top,
                full,
                repeated: false,
                context,
            };
            self.draw_table(&mut grid, plan, place)?;
            if let Some(start) = start {
                self.fixed_end(start)?;
            }
            let mut waits = false;
            if let Some((position, undrawn)) = saved {
                let notes = std::mem::take(&mut self.cell_notes);
                let placed = self.notes.reserved() > 0;
                if let Some(index) = self.reserve_cell_notes(&notes, bottom, forced)? {
                    self.restore_position(&position);
                    grid = undrawn;
                    let end = notes[index].bottom - top;
                    // Word keeps the lines at the top of a page whether their notes have room or not.
                    let fresh = !placed && self.y == body.start;
                    match grid.hold(&notes[index]) {
                        Some(line) if !(fresh && line.is_some_and(|h| end - h <= above)) => {
                            reach = Some(end);
                        }
                        _ => {
                            grid.release();
                            (cut, forced) = (Some(end), true);
                        }
                    }
                    continue;
                }
                let limit = self.vertical().end;
                if bottom > limit && !forced {
                    self.restore_position(&position);
                    grid = undrawn;
                    let late = notes.iter().rfind(|note| note.bottom > limit);
                    if let Some(note) = late.filter(|note| grid.hold(note).is_some()) {
                        reach = Some(note.bottom - top);
                    } else {
                        cut = Some(limit - top);
                    }
                    continue;
                }
                grid.release();
                waits = reach.is_some();
                (cut, reach, forced) = (None, None, false);
            }
            if floating.is_none() || continued {
                self.y = bottom;
            }
            if !grid.complete() {
                // A line that waits for the next page is as high as the ones beside it may have been.
                if grid.remaining >= before && room >= full && !waits {
                    return Err(PaginationError::Overflow(id));
                }
                self.next_column()?;
                continued = true;
            }
        }
        Ok(())
    }
}
