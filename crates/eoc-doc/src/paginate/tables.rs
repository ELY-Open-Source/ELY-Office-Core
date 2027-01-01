mod draw;
mod measure;
mod split;
mod story;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, CellAddress, CellBorder, EMU_PER_TWIP, FloatingTable, HorizontalOrigin, ObjectId,
    Table, VerticalOrigin,
};

use super::{
    BodyOverflow, OverflowCause, Pager, PaginationError, Result, Unfinished, UnfinishedCause,
    body::Body,
    emu,
    runs::{Content, Measured},
    unread::Room,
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
}

#[derive(Clone)]
enum Item {
    Line(CellLine),
    Nested {
        before: i64,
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
    fill: Option<[u8; 3]>,
    left: i64,
    right: i64,
    before: i64,
    remaining: i64,
    continued: bool,
    items: VecDeque<Item>,
}

#[derive(Clone)]
struct Row {
    height: i64,
    keep: bool,
    exact: bool,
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

impl Grid {
    fn width(&self) -> i64 {
        self.x[self.x.len() - 1]
    }

    fn complete(&self) -> bool {
        self.first == self.rows.len()
    }

    fn noted(&self) -> bool {
        let mut cells = self.rows.iter().flat_map(|row| &row.cells);
        cells.any(|cell| {
            cell.items.iter().any(|item| match item {
                Item::Line(line) => !line.text.content.note_marks.is_empty(),
                Item::Nested { grid, .. } => grid.noted(),
                Item::Unread(_) => false,
            })
        })
    }
}

impl<'m> Pager<'m> {
    fn floating_table(
        &self,
        id: ObjectId,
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
        let x = position(horizontal, emu(style.x), width, style.align_x, even);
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
        if left < 0 || top < 0 || placed.bounds.right > last.width {
            return Err(PaginationError::Overflow(id));
        }
        Ok(placed)
    }

    pub(super) fn table_through(
        &mut self,
        id: ObjectId,
        table: &'m Table,
        context: &Body,
        (pending, through): (&mut Option<Continuation>, usize),
    ) -> Result<()> {
        let floating = table
            .document_layout()
            .and_then(|layout| layout.floating.as_ref());
        let column = self.horizontal();
        let width = (column.end - column.start) / EMU_PER_TWIP;
        let basis = self.layout.body_x.end - self.layout.body_x.start;
        let (mut grid, mut continued, mut scans) = if let Some(previous) = pending.take() {
            (previous.grid, previous.continued, previous.scans)
        } else {
            self.flush_gap();
            let input = self.measure_table(id, table, None, context)?;
            (self.table_grid(input, width as u32, basis)?, false, 0usize)
        };
        let noted = grid.noted();
        if noted && floating.is_some() {
            return Err(PaginationError::Unsupported(id));
        }
        // Less room than the page has, the room before that, and whether notes may be carried over.
        let (mut cut, mut wider, mut forced) = (None, None, false);
        let full = emu(self.layout.body_y.end - self.layout.body_y.start);
        let widest = self
            .layout
            .columns
            .iter()
            .map(|c| emu(c.end - c.start))
            .max()
            .ok_or(PaginationError::InvalidGeometry)?;
        if floating.is_none() && grid.width() > widest {
            return Err(PaginationError::Overflow(id));
        }
        while !grid.complete() {
            if self.pages.len() > through {
                *pending = Some(Continuation {
                    grid,
                    continued,
                    scans,
                });
                break;
            }
            let body = self.vertical();
            let column = self.horizontal();
            let mut top = self.y;
            let mut left = column.start;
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
                let anchor = self.floating_table(id, style, grid.width(), h, continued)?;
                top = anchor.bounds.top;
                left = anchor.bounds.left;
                placed = Some(anchor);
            } else if grid.width() > column.end - column.start {
                self.next_column()?;
                continue;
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
                if cut.take().is_some() && self.y == body.start && !forced {
                    (cut, forced) = (wider, true);
                    continue;
                }
                forced = false;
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
                if let Some(band) = text_intervals(column, top..bottom, &self.pictures)?
                    .into_iter()
                    .find(|b| b.end - b.start >= grid.width())
                {
                    left = band.start;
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
            let drawn = self.page().lines.len();
            let saved = noted.then(|| (self.save_position(), grid.clone()));
            let before = grid.remaining;
            let start = fixed.then(|| self.fixed_start());
            self.draw_table(&mut grid, plan, left, top, full, false)?;
            if let Some(start) = start {
                self.fixed_end(start)?;
            }
            if let Some((position, undrawn)) = saved {
                let notes = std::mem::take(&mut self.cell_notes);
                if !self.reserve_cell_notes(&notes, bottom, forced)? {
                    // Give up the lowest lines, so that the text ends where the ones above end.
                    let lines = self.page().lines[drawn..].iter();
                    let ends: BTreeSet<_> = lines
                        .map(|line| line.baseline - line.line.ascent + line.line.thickness)
                        .collect();
                    let mut ends = ends.into_iter().rev();
                    let lowest = ends.next().ok_or(PaginationError::InvalidGeometry)?;
                    self.restore_position(&position);
                    grid = undrawn;
                    wider = Some(room);
                    cut = Some(ends.next().unwrap_or(lowest - 1) - top);
                    continue;
                }
                (cut, forced) = (None, false);
            }
            if floating.is_none() || continued {
                self.y = bottom;
            }
            if !grid.complete() {
                if grid.remaining >= before && room >= full {
                    return Err(PaginationError::Overflow(id));
                }
                self.next_column()?;
                continued = true;
            }
        }
        Ok(())
    }
}
