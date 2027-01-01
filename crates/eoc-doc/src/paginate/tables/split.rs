use super::{CellBox, Grid, Item, OverflowCause, PaginationError, Result, Row, plus};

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
                    Item::Nested { before, grid } => before + grid.rows[grid.first].first_step(),
                    Item::Unread(room) => room.height,
                };
                Some(cell.before.saturating_add(first))
            })
            .min()
            .unwrap_or(1)
            .min(self.height)
    }
}

impl Grid {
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
            let space = room - height;
            if space <= 0 {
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
            let capacity = self.capacity(index, full).min(limit);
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
            if clipped.is_none() && row.first_step() > space && space < full {
                break;
            }
            bands.push(Band {
                height: space,
                complete: clipped.is_some(),
                clipped,
            });
            height += space;
            break;
        }
        if bands.is_empty() || self.first == 0 && bands.len() <= header && room < full {
            return Ok(None);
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
        Ok(())
    }
}
