use std::collections::VecDeque;
use std::ops::Range;

use eoc_model::{FootnotePosition, PageAlignment};

use super::super::emu;
use super::text::{Row, Task};
use super::{Pager, PaginationError, Result};

#[derive(Clone, PartialEq)]
pub(super) struct Area {
    pub(super) shared: bool,
    pub(super) reserved: i64,
    beneath: bool,
    alignment: PageAlignment,
    bottom: i64,
    bands: Vec<Range<i64>>,
    /// Each row with the running height and the spacing above it.
    rows: Vec<(i64, i64, Row)>,
    height: i64,
    gap: i64,
    /// Separator height, once the first row has selected the separator.
    rule: Option<i64>,
}

impl Area {
    fn new(pager: &Pager<'_>) -> Result<Self> {
        let settings = pager.note_settings();
        let count = usize::from(settings.footnote_columns.unwrap_or_default());
        let shared = count != 0 && count != pager.layout.columns.len();
        let bands = if shared {
            if count > 45 {
                return Err(PaginationError::ResourceLimit);
            }
            let left = emu(pager.layout.body_x.start);
            let right = emu(pager.layout.body_x.end);
            let gap = pager
                .layout
                .columns
                .windows(2)
                .map(|pair| emu(pair[1].start.saturating_sub(pair[0].end)))
                .min()
                .unwrap_or(0);
            let count = count as i64;
            let width = (right - left - gap * (count - 1)) / count;
            if width <= 0 {
                return Err(PaginationError::InvalidGeometry);
            }
            (0..count)
                .map(|i| {
                    let x = left + i * (width + gap);
                    x..x + width
                })
                .collect()
        } else {
            vec![pager.horizontal()]
        };
        Ok(Self {
            shared,
            reserved: 0,
            beneath: settings.footnote_position == Some(FootnotePosition::BeneathText),
            alignment: pager.section.vertical_alignment,
            bottom: pager.column_bottom(),
            bands,
            rows: Vec::new(),
            height: 0,
            gap: 0,
            rule: None,
        })
    }

    pub(super) fn placed(&self) -> usize {
        self.rows.len()
    }

    fn sum(&self) -> i64 {
        self.rows.last().map_or(0, |row| row.0)
    }

    fn end(&self, first: usize, depth: i64) -> usize {
        let previous = self.rows[..first].last().map_or(0, |row| row.0);
        self.rows
            .partition_point(|(sum, ..)| sum - previous <= depth)
    }

    fn fits(&self, depth: i64) -> bool {
        let mut end = 0;
        for _ in &self.bands {
            end = self.end(end, depth);
            if end == self.rows.len() {
                return true;
            }
        }
        false
    }

    // Use cumulative row heights to balance independently specified footnote columns.
    fn balance(&mut self, room: i64, pending: bool) {
        let text = room - self.rule.unwrap_or(0);
        let count = self.bands.len() as i64;
        let mut lower = (self.sum() + count - 1) / count;
        let mut upper = text.min(self.sum());
        while lower < upper {
            let mid = lower + (upper - lower) / 2;
            if self.fits(mid) {
                upper = mid;
            } else {
                lower = mid + 1;
            }
        }
        self.height = lower;
        self.gap = self
            .rule
            .unwrap_or_else(|| (room - self.height).min(emu(10)));
        self.reserved = if pending {
            room
        } else {
            self.height + self.gap
        };
    }

    fn fill(
        &mut self,
        pager: &mut Pager<'_>,
        tasks: &mut VecDeque<Task>,
        room: i64,
        fresh: bool,
    ) -> Result<()> {
        let model = pager.model;
        let rules = &model.word_settings().note_rules;
        let width = self.bands[0].end - self.bands[0].start;
        while let Some(task) = tasks.front_mut() {
            let row = task.row(pager, width)?;
            let h = row.height();
            if h > emu(pager.layout.body_y.end - pager.layout.body_y.start) {
                return Err(task.overflow());
            }
            let mut gap = row.gap(self.rows.last().map(|(.., previous)| previous));
            if self.rows.is_empty() {
                self.rule = pager.rule_height(if row.continuation() {
                    &rules.footnote_continuation
                } else {
                    &rules.footnote
                })?;
                if fresh {
                    // An empty track gives up spacing before it refuses its first row.
                    self.rule = self.rule.map(|rule| rule.min((room - h).max(0)));
                    gap = gap.min((room - h - self.rule.unwrap_or(0)).max(0));
                }
            }
            let sum = self
                .sum()
                .checked_add(gap)
                .and_then(|sum| sum.checked_add(h))
                .ok_or(PaginationError::ResourceLimit)?;
            self.rows.push((sum, gap, row));
            let text = room - self.rule.unwrap_or(0);
            let fits = if self.bands.len() == 1 {
                sum <= text
            } else {
                self.fits(text)
            };
            if !fits {
                self.rows.pop();
                break;
            }
            if task.advance() {
                tasks.pop_front();
            }
        }
        Ok(())
    }

    fn emit(self, pager: &mut Pager<'_>, top: i64) -> Result<()> {
        let mut first = 0;
        for band in &self.bands {
            if first == self.rows.len() {
                break;
            }
            let end = self.end(first, self.height);
            let middle = self.rule.map_or(0, |rule| rule / 2);
            pager.note_rule(band, top + middle, self.rows[first].2.continuation())?;
            let mut y = top + self.gap;
            for (_, gap, row) in &self.rows[first..end] {
                y += gap;
                row.emit(pager, band.clone(), y)?;
                y += row.height();
            }
            first = end;
        }
        if first != self.rows.len() {
            return Err(PaginationError::InvalidGeometry);
        }
        Ok(())
    }
}

impl Pager<'_> {
    pub(super) fn place_footnotes(
        &mut self,
        mut tasks: VecDeque<Task>,
        bottom: i64,
        continuation: bool,
    ) -> Result<bool> {
        let mut area = match self.notes.area.take() {
            Some(area) => area,
            None => Area::new(self)?,
        };
        let top = self.vertical().start;
        let occupied = if area.shared {
            bottom.max(self.notes.previous_bottom)
        } else {
            bottom
        };
        let room = self.column_bottom() - occupied;
        let before = area.rows.len();
        let budget = self.budget;
        area.fill(self, &mut tasks, room, continuation && occupied <= top)?;
        if area.rows.len() == before {
            if continuation {
                return Err(tasks
                    .front()
                    .ok_or(PaginationError::InvalidGeometry)?
                    .overflow());
            }
            // A one-line track may have room for the reference alone. Start the note on the next one.
            if self.y > top || before != 0 || area.shared && self.notes.previous_bottom > top {
                self.budget = budget;
                if before != 0 {
                    self.notes.area = Some(area);
                }
                return Ok(false);
            }
        }
        area.balance(room, !tasks.is_empty());
        area.bottom = self.column_bottom();
        self.notes.area = Some(area);
        self.notes.has_footnotes = true;
        self.notes.pending.extend(tasks);
        Ok(true)
    }

    pub(in crate::paginate) fn flush_notes(&mut self, leave_page: bool) -> Result<()> {
        self.notes.previous_bottom = self.notes.previous_bottom.max(self.y);
        if !leave_page && self.notes.area.as_ref().is_some_and(|area| area.shared) {
            return Ok(());
        }
        if let Some(area) = self.notes.area.take() {
            let occupied = if area.shared {
                self.notes.previous_bottom
            } else {
                self.y
            };
            let bottom = self.column_bottom().min(area.bottom);
            let max_top = bottom - area.height - area.gap;
            let top = if area.beneath {
                let spare = (bottom - area.reserved - occupied).max(0);
                occupied.min(max_top)
                    + match area.alignment {
                        PageAlignment::Top => 0,
                        PageAlignment::Center => spare / 2,
                        PageAlignment::Justify | PageAlignment::Bottom => spare,
                    }
            } else {
                max_top
            };
            if area.shared {
                self.limit_columns(top);
            }
            area.emit(self, top)?;
        }
        if leave_page {
            self.notes.has_footnotes = false;
            self.notes.previous_bottom = 0;
        }
        Ok(())
    }
}
