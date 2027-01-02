use super::{
    CellBox, Grid, Item, OverflowCause, PaginationError, Result, Row, place::thickness, plus,
};

pub(super) struct Band {
    pub height: i64,
    pub complete: bool,
    pub clipped: Option<OverflowCause>,
}

pub(super) struct Plan {
    pub repeat: bool,
    pub bands: Vec<Band>,
    pub height: i64,
}

impl Row {
    fn first_step(&self) -> i64 {
        self.cells
            .iter()
            .filter_map(|cell| {
                let first = match cell.items.front()? {
                    Item::Line(line) => line.before + line.measured.line.thickness,
                    Item::Nested { before, grid, .. } => {
                        before + grid.rows[grid.first].first_step()
                    }
                    Item::Unread(room) => room.height,
                };
                Some(cell.before.saturating_add(first))
            })
            .min()
            .unwrap_or(1)
            .min(self.height)
    }

    /// Whether a line in it has to wait for the next page.
    fn held(&self) -> bool {
        let mut items = self.cells.iter().flat_map(|cell| &cell.items);
        items.any(|item| match item {
            Item::Line(line) => line.held,
            Item::Nested { grid, .. } => grid.rows[grid.first..].iter().any(Row::held),
            Item::Unread(_) => false,
        })
    }
}

impl CellBox {
    /// Height of the part of this cell that fits into the room, and whether that is all of it.
    fn fitted(&self, room: i64, closing: i64, (full, expand): (i64, bool)) -> Result<(i64, bool)> {
        let needed = self.remaining - closing;
        if self.turned.is_some() {
            return Ok((needed.min(room), true));
        }
        let mut height = self.before;
        for item in &self.items {
            let next = match item {
                Item::Line(line) if line.held => return Ok((height, false)),
                Item::Line(line) => line.before + line.measured.line.thickness,
                Item::Unread(place) => place.height,
                Item::Nested { before, grid, .. } => {
                    let Some(plan) = grid.plan(room - height - before, full, expand)? else {
                        return Ok((height, false));
                    };
                    let whole = plan.bands.len() == grid.rows.len() - grid.first
                        && plan.bands.iter().all(|band| band.complete);
                    if !whole {
                        return Ok((plus(height, before + plan.height)?, false));
                    }
                    before + plan.height
                }
            };
            if plus(height, next)? > room {
                return Ok((height, false));
            }
            height += next;
        }
        Ok((height.max(needed).min(room), needed <= room))
    }
}

impl Grid {
    /// Room for the line that closes the table below this row where a page ends.
    pub(super) fn closing_line(&self, row: usize) -> i64 {
        if !self.word {
            return 0;
        }
        let cells = self.rows[self.first..=row]
            .iter()
            .flat_map(|row| &row.cells);
        let cells = cells.filter(|cell| cell.end > row);
        cells
            .filter_map(|cell| cell.ends[1])
            .map(thickness)
            .max()
            .unwrap_or(0)
    }

    /// Where a row breaks in Word, and whether nothing of it is left for the next page.
    fn break_row(&self, index: usize, room: i64, full: i64, expand: bool) -> Result<(i64, bool)> {
        let row = &self.rows[index];
        let (mut height, mut whole) = (row.least.saturating_add(row.gap).min(room), true);
        let last = index + 1 == self.rows.len();
        let closing = if last { self.closing } else { 0 };
        for cell in &row.cells {
            let (part, all) = cell.fitted(room, closing, (full, expand))?;
            height = height.max(part);
            whole &= all && cell.end == index + 1;
        }
        Ok((height.max(1) + if whole { closing } else { 0 }, whole))
    }

    /// The height of a row above its held lines, beside which the other cells go on. Nothing when no
    /// cell shows a line there, since a margin alone is no reason to begin a row.
    fn held_row(&self, index: usize, room: i64, full: i64, expand: bool) -> Result<Option<i64>> {
        let row = &self.rows[index];
        if room <= 0 || row.keep || row.exact {
            return Ok(None);
        }
        let mut shown = false;
        for cell in &row.cells {
            shown |= cell.fitted(room, 0, (full, expand))?.0 > cell.before;
        }
        let height = self.break_row(index, room, full, expand)?.0;
        Ok(shown.then_some(height))
    }

    pub(super) fn capacity(&self, row: usize, full: i64) -> i64 {
        let available = full - self.header_height;
        if self.header_height > 0
            && row >= self.headers.len()
            && self.rows[row].first_step() <= available
        {
            available
        } else {
            full
        }
    }

    fn joined_rows(&self, start: usize, capacity: i64) -> Result<(usize, i64)> {
        let mut end = start + 1;
        let mut i = start;
        let mut height = 0;
        while i < end {
            height = plus(height, self.rows[i].height)?;
            if height > capacity {
                break;
            }
            for cell in &self.rows[i].cells {
                end = end.max(cell.end);
            }
            i += 1;
        }
        Ok((end, height))
    }

    fn height_before(&self, mut row: usize) -> Result<i64> {
        let mut height = 0;
        while row > 0 {
            height = plus(height, self.heights[row])?;
            row &= row - 1;
        }
        Ok(height)
    }

    pub(super) fn plan(&self, room: i64, full: i64, expand: bool) -> Result<Option<Plan>> {
        if room <= 0 || self.complete() {
            return Ok(None);
        }
        let header = self.headers.len();
        let mut limit = full;
        let mut height = 0;
        let mut repeat = false;
        if self.capacity(self.first, full) < full {
            if room <= self.header_height {
                return Ok(None);
            }
            repeat = true;
            height = self.header_height;
            limit = full - height;
        } else if header > 0 && self.first == 0 {
            let needed = plus(self.header_height, self.rows[header].first_step())?;
            if needed <= full && needed > room {
                return Ok(None);
            }
        }
        let mut bands = Vec::new();
        let mut joined = self.first;
        for (index, row) in self.rows.iter().enumerate().skip(self.first) {
            // The last row already has the line below it.
            let below = |row: usize| {
                if row + 1 == self.rows.len() {
                    0
                } else {
                    self.closing_line(row)
                }
            };
            let space = room - height - below(index);
            if space <= 0 {
                break;
            }
            if row.held() {
                let space = room - height - self.closing_line(index);
                let full = self.capacity(index, full);
                if let Some(part) = self.held_row(index, space, full, expand)? {
                    bands.push(Band {
                        height: part,
                        complete: false,
                        clipped: None,
                    });
                    height += part;
                }
                break;
            }
            if index >= joined {
                let capacity = if index >= header && self.header_height < full {
                    full - self.header_height
                } else {
                    limit
                };
                let (end, group) = self.joined_rows(index, capacity)?;
                joined = end;
                let capacity = capacity - below(end - 1);
                let space = room - height - below(end - 1);
                if joined > index + 1 && group <= capacity && group > space {
                    break;
                }
            }
            if row.height <= space {
                height += row.height;
                bands.push(Band {
                    height: row.height,
                    complete: true,
                    clipped: None,
                });
                continue;
            }
            let capacity = self.capacity(index, full).min(limit) - below(index);
            if (row.keep || row.exact) && (row.height <= capacity || space < capacity) {
                break;
            }
            // MS-OI29500 §2.1.120 clips an oversized unsplittable row on a fresh page.
            let clipped = if row.exact {
                Some(OverflowCause::FixedRow)
            } else if row.keep && !expand {
                Some(OverflowCause::UnsplitRow)
            } else {
                None
            };
            let closing = self.closing_line(index);
            let split = clipped.is_none() && self.word;
            let space = if split {
                room - height - closing
            } else {
                space
            };
            if clipped.is_none() && row.first_step() > space && space + closing < full {
                break;
            }
            let (part, whole) = if split {
                self.break_row(index, space.max(1), self.capacity(index, full), expand)?
            } else {
                (space, false)
            };
            bands.push(Band {
                height: part,
                complete: clipped.is_some() || whole,
                clipped,
            });
            height += part;
            break;
        }
        if bands.is_empty() || self.first == 0 && bands.len() <= header && room < full {
            return Ok(None);
        }
        let last = self.first + bands.len() - 1;
        if last + 1 < self.rows.len() || bands.last().is_some_and(|band| !band.complete) {
            height += self.closing_line(last);
        }
        Ok(Some(Plan {
            repeat,
            bands,
            height,
        }))
    }

    pub(super) fn advance(&mut self, bands: &[Band], mut carry: Vec<CellBox>) -> Result<()> {
        for band in bands {
            let row = &mut self.rows[self.first];
            if band.complete {
                self.remaining -= row.height;
                row.height = 0;
                self.first += 1;
            } else {
                self.remaining -= band.height;
                row.height -= band.height;
                row.least = (row.least - (band.height - row.gap)).max(0);
                row.gap = 0;
                row.keep = false;
            }
        }
        // Partial lines consume no text. Restore the space needed by each continuing merged cell.
        for cell in &carry {
            if cell.remaining == 0 {
                continue;
            }
            let below = self.height_before(self.rows.len())? - self.height_before(cell.end)?;
            let present = self.remaining - below;
            if cell.remaining > present
                && let Some(i) = (self.first..cell.end).rev().find(|&i| !self.rows[i].exact)
            {
                let more = cell.remaining - present;
                self.rows[i].height = plus(self.rows[i].height, more)?;
                self.remaining = plus(self.remaining, more)?;
                let mut index = i + 1;
                while index < self.heights.len() {
                    self.heights[index] = plus(self.heights[index], more)?;
                    index += index.isolate_lowest_one();
                }
            }
        }
        if !carry.is_empty() {
            let row = self
                .rows
                .get_mut(self.first)
                .ok_or(PaginationError::InvalidGeometry)?;
            row.cells.append(&mut carry);
            row.cells.sort_unstable_by_key(|cell| cell.columns.start);
        }
        self.open_page()
    }

    /// Gives the first row of the next page the room that the line above it needs there.
    fn open_page(&mut self) -> Result<()> {
        let header = self.headers.len();
        if !self.word || self.complete() || self.first < header {
            return Ok(());
        }
        let first = self.first;
        let row = &mut self.rows[first];
        let split = row.cells.iter().any(|cell| cell.continued);
        if header > 0 && !split {
            return Ok(());
        }
        let lines = row.cells.iter().filter_map(|cell| cell.ends[0]);
        let gap = lines.map(thickness).max().unwrap_or(0);
        let more = gap - std::mem::replace(&mut row.gap, gap);
        for cell in &mut row.cells {
            // A cell that goes on has used up the line above it.
            let more = if cell.continued { gap } else { more };
            cell.before = (cell.before + more).max(0);
            cell.remaining = (cell.remaining + more).max(0);
        }
        if row.exact {
            return Ok(());
        }
        row.height = plus(row.height, more)?;
        self.remaining = plus(self.remaining, more)?;
        let mut index = first + 1;
        while index < self.heights.len() {
            self.heights[index] = plus(self.heights[index], more)?;
            index += index.isolate_lowest_one();
        }
        Ok(())
    }
}
