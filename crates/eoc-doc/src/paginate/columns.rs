use super::{
    OutputPage, Pager, PaginationError, PrintedRect, Result, decoration::OpenBox, emu,
    notes::Notes, spacing::Previous,
};
use crate::{PageLayout, PlacedPicture};
use eoc_model::{PageAlignment, VerticalOrigin, WrapMode};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Cursor {
    lines: usize,
    flow: usize,
    fragments: usize,
    rects: usize,
    images: usize,
    equations: usize,
    unfinished: usize,
    unread: usize,
    overflow: usize,
    markers: usize,
}

impl Cursor {
    fn at(page: &OutputPage) -> Self {
        Self {
            lines: page.lines.len(),
            flow: page.flow.len(),
            fragments: page.fragments.len(),
            rects: page.rects.len(),
            images: page.images.len(),
            equations: page.equations.len(),
            unfinished: page.unfinished.len(),
            unread: page.unread.len(),
            overflow: page.overflow.len(),
            markers: page.marker_printer_fallbacks.len(),
        }
    }

    pub(super) fn restore(self, page: &mut OutputPage) {
        page.lines.truncate(self.lines);
        page.flow.truncate(self.flow);
        page.fragments.truncate(self.fragments);
        page.rects.truncate(self.rects);
        page.images.truncate(self.images);
        page.equations.truncate(self.equations);
        page.unfinished.truncate(self.unfinished);
        page.unread.truncate(self.unread);
        page.overflow.truncate(self.overflow);
        page.marker_printer_fallbacks.truncate(self.markers);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Begins {
    #[default]
    Flow,
    /// A break in or before the paragraph that follows.
    OwnBreak,
    Section,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Region {
    pub top: i64,
    pub used: i64,
    /// Where the columns end with the spacing after their last paragraphs.
    pub spaced: i64,
    separated_to: i64,
    start: Cursor,
    pub(super) active: bool,
    /// What brought the text to the top of this page or column.
    pub(super) begins: Begins,
}

#[derive(Clone, PartialEq)]
pub(super) struct Fixed {
    pub(super) page: usize,
    start: Cursor,
    end: Cursor,
}

#[derive(Clone, PartialEq)]
pub(super) struct ClosedColumn {
    pub(super) page: usize,
    start: Cursor,
    end: Cursor,
    alignment: PageAlignment,
    spare: i64,
    used: i64,
}

#[derive(Clone, PartialEq)]
pub(super) struct Resume {
    pub(super) page: usize,
    pub(super) cursor: Cursor,
    pub(super) layout: PageLayout,
    pub(super) region: Region,
    pub(super) closed: usize,
    pub(super) fixed: usize,
    pub(super) column: usize,
    pub(super) y: i64,
    pub(super) previous: Option<Previous>,
    open_box: Option<OpenBox>,
    pub(super) pictures: Vec<PlacedPicture>,
    pub(super) notes: Notes,
    pub(super) budget: usize,
}

impl Pager<'_> {
    pub(super) fn fixed_start(&self) -> Cursor {
        Cursor::at(self.pages.last().unwrap())
    }

    pub(super) fn fixed_end(&mut self, start: Cursor) -> Result<()> {
        if self.section.vertical_alignment != PageAlignment::Top {
            self.charge(size_of::<Fixed>())?;
            self.fixed.push(Fixed {
                page: self.pages.len() - 1,
                start,
                end: self.fixed_start(),
            });
        }
        Ok(())
    }

    pub(super) fn save_position(&self) -> Resume {
        Resume {
            page: self.pages.len(),
            cursor: Cursor::at(self.pages.last().unwrap()),
            layout: self.layout.clone(),
            region: self.region,
            closed: self.closed.len(),
            fixed: self.fixed.len(),
            column: self.column,
            y: self.y,
            previous: self.previous,
            open_box: self.open_box,
            pictures: self.pictures.clone(),
            notes: self.notes.clone(),
            budget: self.budget,
        }
    }

    pub(super) fn restore_position(&mut self, saved: &Resume) {
        self.pages.truncate(saved.page);
        saved.cursor.restore(self.page());
        self.layout.clone_from(&saved.layout);
        self.region = saved.region;
        self.closed.truncate(saved.closed);
        self.fixed.truncate(saved.fixed);
        self.column = saved.column;
        self.y = saved.y;
        self.previous = saved.previous;
        self.open_box = saved.open_box;
        self.pictures.clone_from(&saved.pictures);
        self.notes.clone_from(&saved.notes);
        self.budget = saved.budget;
    }

    pub(super) fn column_bottom(&self) -> i64 {
        let end = emu(self.layout.body_y.end);
        match self.balance {
            Some((target, height)) if self.pages.len() == target => {
                end.min(self.region.top + height)
            }
            _ => end,
        }
    }

    pub(super) fn begin_region(&mut self, top: i64, column: usize) {
        self.region = Region {
            top,
            used: top,
            spaced: top,
            separated_to: top,
            start: Cursor::at(self.page()),
            active: true,
            begins: Begins::Flow,
        };
        self.y = top;
        self.column = column;
        self.previous = None;
    }

    /// Word drops the space before a paragraph at the top of a page and of a column that begins there.
    /// It stays where a section begins and, before mode 15, after a break of the paragraph itself.
    pub(super) fn drops_space_before(&self) -> bool {
        self.model.has_word_settings()
            && self.y == self.region.top
            && match self.region.begins {
                Begins::Section => false,
                Begins::OwnBreak => self.model.word_settings().mode() == 15,
                Begins::Flow => self.region.top == emu(self.layout.body_y.start),
            }
    }

    pub(super) fn close_column(&mut self) -> Result<()> {
        if !self.region.active {
            return Ok(());
        }
        self.close_box(false)?;
        // Word keeps the spacing after the last paragraph when it centers or stretches a page.
        let after = self
            .previous
            .filter(|_| self.model.has_word_settings())
            .map_or(0, |previous| previous.after);
        let used = self.y + after;
        let spare = self.vertical().end - used;
        let alignment = match self.section.vertical_alignment {
            PageAlignment::Center | PageAlignment::Bottom
                if self.model.has_word_settings() && self.notes.holds_text() =>
            {
                PageAlignment::Top
            }
            stated => stated,
        };
        if alignment != PageAlignment::Top && spare > 0 {
            let end = Cursor::at(self.page());
            self.charge(size_of::<ClosedColumn>())?;
            self.closed.push(ClosedColumn {
                page: self.pages.len() - 1,
                start: self.region.start,
                end,
                alignment,
                spare,
                used,
            });
        }
        self.region.used = self.region.used.max(self.y);
        self.region.spaced = self.region.spaced.max(used);
        if self.section.separator {
            self.region.separated_to = if self.model.has_word_settings() {
                self.region.spaced
            } else {
                self.region.used
            };
        }
        self.region.start = Cursor::at(self.page());
        Ok(())
    }

    pub(super) fn enter_column(&mut self) {
        self.column += 1;
        self.previous = None;
        self.y = self.region.top;
        self.region.start = Cursor::at(self.page());
        self.region.begins = Begins::Flow;
    }

    pub(super) fn close_region(&mut self, end_of_page: bool) -> Result<()> {
        if !self.region.active {
            return Ok(());
        }
        self.close_column()?;
        self.region.active = false;
        let word = self.model.has_word_settings();
        let bottom = if word {
            // Word 16.0.20625: as far as the longest column with the spacing after its last paragraph.
            self.region.separated_to
        } else if end_of_page && self.section.separator {
            emu(self.layout.body_y.end)
        } else {
            self.region.separated_to.min(emu(self.layout.body_y.end))
        };
        // Word draws them between the columns that hold something.
        let count = if word {
            self.column.min(self.layout.separators.len())
        } else {
            self.layout.separators.len()
        };
        if bottom > self.region.top && !self.page().parity_blank {
            for i in 0..count {
                let middle = emu(self.layout.separators[i]);
                let [left, right] = if word {
                    // 0.75 points wide, each edge on a dot of 1/600 inch.
                    const DOT: i64 = 1_524;
                    [-9_525, 9_525]
                        .map(|width| (2 * middle + width + DOT).div_euclid(2 * DOT) * DOT)
                } else {
                    [middle, middle + emu(1)]
                };
                self.rect(
                    self.pages.len() - 1,
                    PrintedRect {
                        x: left,
                        y: self.region.top,
                        width: right - left,
                        height: bottom - self.region.top,
                        color: [0; 3],
                    },
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn limit_columns(&mut self, top: i64) {
        for column in self
            .closed
            .iter_mut()
            .rev()
            .take_while(|c| c.page + 1 == self.pages.len())
        {
            column.spare = column.spare.min((top - column.used).max(0));
        }
    }

    pub(super) fn align_columns(&mut self) -> Result<()> {
        for column in &self.closed {
            let page = &mut self.pages[column.page];
            let start = column.start;
            let end = column.end;
            let first = self.fixed.partition_point(|item| item.page < column.page);
            let count = self.fixed[first..].partition_point(|item| item.page == column.page);
            let fixed = &self.fixed[first..first + count];
            let is_fixed = |index: usize, get: fn(Cursor) -> usize| {
                let n = fixed.partition_point(|v| get(v.end) <= index);
                fixed.get(n).is_some_and(|v| get(v.start) <= index)
            };
            let mut stops = Vec::new();
            let lines = &mut page.lines[start.lines..end.lines];
            if column.alignment == PageAlignment::Justify {
                let mut last = None;
                for (n, line) in lines.iter().enumerate() {
                    if is_fixed(start.lines + n, |c| c.lines) {
                        continue;
                    }
                    if last != Some(line.object) {
                        stops.push(line.bounds().top);
                    }
                    last = Some(line.object);
                }
                if stops.len() == 1 && lines.iter().all(|line| line.cell.is_none()) {
                    stops.extend(lines.iter().map(|line| line.bounds().top));
                }
                stops.sort_unstable();
                stops.dedup();
            }
            let delta = |top: i64| -> i64 {
                match column.alignment {
                    PageAlignment::Top => 0,
                    PageAlignment::Center => column.spare / 2,
                    PageAlignment::Bottom => column.spare,
                    PageAlignment::Justify if stops.len() > 1 => {
                        let rank = stops.partition_point(|&y| y <= top).saturating_sub(1);
                        (i128::from(column.spare) * rank as i128 / (stops.len() - 1) as i128) as i64
                    }
                    PageAlignment::Justify => 0,
                }
            };
            for (i, line) in lines.iter_mut().enumerate() {
                if !is_fixed(start.lines + i, |c| c.lines) {
                    line.baseline += delta(line.bounds().top);
                }
            }
            for (i, rect) in page.rects[start.rects..end.rects].iter_mut().enumerate() {
                if !is_fixed(start.rects + i, |c| c.rects) {
                    rect.y += delta(rect.y);
                }
            }
            for (i, fragment) in page.fragments[start.fragments..end.fragments]
                .iter_mut()
                .enumerate()
            {
                if !is_fixed(start.fragments + i, |c| c.fragments) {
                    let shift = delta(fragment.bounds.top);
                    fragment.bounds.top += shift;
                    fragment.bounds.bottom += shift;
                }
            }
            for image in &mut page.images[start.images..end.images] {
                if self
                    .model
                    .picture_layout(image.object)?
                    .is_some_and(|layout| {
                        layout.wrap != WrapMode::Inline
                            && matches!(
                                layout.vertical,
                                VerticalOrigin::Page | VerticalOrigin::Margin
                            )
                    })
                {
                    continue;
                }
                let shift = delta(image.y);
                image.y += shift;
                image.bounds.top += shift;
                image.bounds.bottom += shift;
                if image.bounds.bottom > page.height {
                    return Err(PaginationError::Overflow(image.object));
                }
            }
            for item in &mut page.unfinished[start.unfinished..end.unfinished] {
                let shift = delta(item.bounds.top);
                item.bounds.top += shift;
                item.bounds.bottom += shift;
            }
            for item in &mut page.unread[start.unread..end.unread] {
                let shift = delta(item.bounds.top);
                item.bounds.top += shift;
                item.bounds.bottom += shift;
            }
            for equation in &mut page.equations[start.equations..end.equations] {
                let shift = delta(equation.y);
                equation.y += shift;
                equation.baseline += shift;
            }
        }
        Ok(())
    }
}
