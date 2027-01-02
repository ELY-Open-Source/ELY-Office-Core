use std::collections::VecDeque;
use std::ops::Range;

use eoc_model::{FootnotePosition, PageAlignment};

use super::super::emu;
use super::text::{Row, Separator, Task};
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
    /// The separator, once the first row has selected it.
    rule: Option<Separator>,
    /// One separator stands above all bands, as in Word.
    joined: bool,
    /// From mode 15 on Word draws the same short line above a note that goes on.
    short: bool,
}

/// Word leaves half an inch between columns of notes that the section states for notes alone.
const GAP: u32 = 720;

impl Area {
    fn new(pager: &Pager<'_>) -> Result<Self> {
        let settings = pager.note_settings();
        let stated = usize::from(settings.footnote_columns.unwrap_or_default());
        let columns = &pager.layout.columns;
        let word = pager.model.has_word_settings();
        // From mode 15 on the notes of a page fill their columns in turn, whatever column refers to them.
        let (count, shared) = if word && pager.model.word_settings().mode() == 15 {
            let count = if stated == 0 { columns.len() } else { stated };
            (count, count > 1 || columns.len() > 1)
        } else {
            (stated, stated != 0 && stated != columns.len())
        };
        let bands = if shared && word && count == columns.len() {
            columns.iter().map(|c| emu(c.start)..emu(c.end)).collect()
        } else if shared {
            if count > 45 {
                return Err(PaginationError::ResourceLimit);
            }
            let left = emu(pager.layout.body_x.start);
            let right = emu(pager.layout.body_x.end);
            let between = columns
                .windows(2)
                .map(|pair| emu(pair[1].start.saturating_sub(pair[0].end)))
                .min()
                .unwrap_or(0);
            let gap = if word { emu(GAP) } else { between };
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
            bottom: emu(pager.layout.body_y.end),
            bands,
            rows: Vec::new(),
            height: 0,
            gap: 0,
            rule: None,
            joined: shared && word,
            short: word && pager.model.word_settings().mode() == 15,
        })
    }

    /// Word leaves the text of a page with notes at its foot at the top, unless it stretches the page.
    pub(super) fn holds_text(&self) -> bool {
        !self.beneath
    }

    pub(super) fn placed(&self) -> usize {
        self.rows.len()
    }

    fn rule_height(&self) -> Option<i64> {
        self.rule.as_ref().map(|rule| rule.height)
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
        let text = room - self.rule_height().unwrap_or(0);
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
            .rule_height()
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
        // Word breaks the lines anew in each column. Here the narrowest one decides for all.
        let widths = self.bands.iter().map(|band| band.end - band.start);
        let width = widths.min().ok_or(PaginationError::InvalidGeometry)?;
        while let Some(task) = tasks.front_mut() {
            let row = task.row(pager, width)?;
            let h = row.height();
            if h > emu(pager.layout.body_y.end - pager.layout.body_y.start) {
                return Err(task.overflow());
            }
            let mut gap = row.gap(self.rows.last().map(|(.., previous)| previous));
            if self.rows.is_empty() {
                self.rule = pager.separator(if row.continuation() && !self.short {
                    &rules.footnote_continuation
                } else {
                    &rules.footnote
                })?;
                if fresh {
                    // An empty track gives up spacing before it refuses its first row.
                    if let Some(rule) = &mut self.rule {
                        rule.height = rule.height.min((room - h).max(0));
                    }
                    gap = gap.min((room - h - self.rule_height().unwrap_or(0)).max(0));
                }
            }
            let sum = self
                .sum()
                .checked_add(gap)
                .and_then(|sum| sum.checked_add(h))
                .ok_or(PaginationError::ResourceLimit)?;
            self.rows.push((sum, gap, row));
            let text = room - self.rule_height().unwrap_or(0);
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
        for (index, band) in self.bands.iter().enumerate() {
            if first == self.rows.len() {
                break;
            }
            let end = self.end(first, self.height);
            let whole = self.rows[first].2.continuation() && !self.short;
            if !self.joined {
                pager.draw_separator(band, top, self.rule.as_ref(), whole)?;
            } else if index == 0 {
                let body = emu(pager.layout.body_x.start)..emu(pager.layout.body_x.end);
                pager.draw_separator(&body, top, self.rule.as_ref(), whole)?;
            }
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
        // Notes stand at the end of the page even where the columns above them are balanced.
        let end = emu(self.layout.body_y.end);
        let room = end - occupied;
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
        area.bottom = end;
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
            let bottom = area.bottom;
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
