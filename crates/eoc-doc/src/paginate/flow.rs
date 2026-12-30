use std::collections::VecDeque;
use std::ops::Range;

use eoc_model::{
    Alignment, Break, Drawing, LineSpacing, ListSuffix, ObjectId, ParagraphFlow, PictureLayout,
    TabAlignment, TabLeader, WrapMode,
};
use eoc_text::LineBox;

use super::{Pager, PaginationError, PrintedImage, Result, emu, output::fits, runs::Content};
use crate::{ListLabel, WrapContext, place_picture, text_intervals};

fn tabs(
    flow: &ParagraphFlow,
    label: Option<&ListLabel>,
    indent: i64,
    id: ObjectId,
) -> Result<Vec<i64>> {
    let mut stops = Vec::new();
    if let Some(label) = label
        && label.suffix == ListSuffix::Tab
        && emu(label.indent) > indent
    {
        stops.push(emu(label.indent) - indent);
    }
    for tab in &flow.tabs {
        if tab.alignment == TabAlignment::Clear {
            continue;
        }
        if tab.alignment != TabAlignment::Start || tab.leader != TabLeader::None {
            return Err(PaginationError::Unsupported(id));
        }
        if emu(tab.position) > indent {
            stops.push(emu(tab.position) - indent);
        }
    }
    stops.sort_unstable();
    stops.dedup();
    Ok(stops)
}

impl Pager<'_> {
    fn band(&self, id: ObjectId, left: i64, right: i64, height: i64) -> Result<Option<Range<i64>>> {
        let x = self.horizontal();
        let full = x.start + left..x.end - right;
        if full.is_empty() || full.start < 0 || full.end > emu(self.section.page.width) {
            return Err(PaginationError::Overflow(id));
        }
        if self.pictures.is_empty() {
            return Ok(Some(full));
        }
        Ok(
            text_intervals(full, self.y..self.y + height, &self.pictures)?
                .into_iter()
                .max_by_key(|r| r.end - r.start),
        )
    }

    pub(super) fn block(
        &mut self,
        content: &Content,
        flow: &ParagraphFlow,
        align: Alignment,
        label: Option<&ListLabel>,
    ) -> Result<()> {
        let id = content.object;
        self.charge(content.text.len())?;
        let height = content.height(&self.options.default_style)?;
        let h = match flow.line {
            Some(LineSpacing::Auto(factor)) => {
                (i128::from(height) * i128::from(factor) / 240) as i64
            }
            Some(LineSpacing::Exact(h)) => emu(h),
            Some(LineSpacing::AtLeast(h)) => height.max(emu(h)),
            None => height,
        };
        if self.y > self.vertical().start || self.column != 0 {
            if flow.page_break_before == Some(true) {
                self.new_page()?;
            } else if flow.column_break_before == Some(true) {
                self.next_column()?;
            }
        }
        let left = emu(flow.start.or_else(|| label.map(|l| l.indent)).unwrap_or(0));
        let right = emu(flow.end.unwrap_or(0));
        let first = emu(flow
            .first_line
            .or_else(|| label.map(|l| l.first_line))
            .unwrap_or(0));
        let before = emu(flow.before.unwrap_or(0));
        let after = emu(flow.after.unwrap_or(0));
        self.fit(id, before + h)?;
        self.y += before;
        let mut byte = 0;
        let mut graphemes = 0;
        let mut lines: VecDeque<LineBox> = VecDeque::new();
        let mut prior = None;
        let keep_next = flow.keep_next == Some(true) && self.model.order().last() != Some(&id);
        let mut force_keep = flow.keep_lines == Some(true) || keep_next;
        let mut shape_budget = 256 * 1024 * 1024_usize;
        let mut scans = 0;
        loop {
            self.fit(id, h)?;
            if !self.pictures.is_empty() {
                scans += self.pictures.len();
                if scans > 1_048_576 {
                    return Err(PaginationError::ResourceLimit);
                }
            }
            let indent = if byte == 0 { left + first } else { left };
            let Some(band) = self.band(id, indent, right, h)? else {
                self.y += h;
                continue;
            };
            let width = band.end - band.start;
            if prior != Some((width, indent)) {
                shape_budget = shape_budget
                    .checked_sub(content.text.len() - byte)
                    .ok_or(PaginationError::ResourceLimit)?;
                let stops = tabs(flow, label, indent, id)?;
                lines = self.shape(content, byte, graphemes, width, h, &stops)?;
                prior = Some((width, indent));
            }
            let vertical = self.vertical();
            let room = (vertical.end - self.y) / h;
            let capacity = (vertical.end - vertical.start) / h;
            let count = lines.len() as i64;
            if self.y > vertical.start && content.breaks.is_empty() {
                let mut needed = count;
                if keep_next {
                    needed += 1 + (after + h - 1) / h;
                }
                let together = force_keep && byte == 0 && needed > room && needed <= capacity;
                let widow = flow.widow_control == Some(true)
                    && room == 1
                    && capacity > 1
                    && count > 1
                    && (byte == 0 || count == 2);
                if together || widow {
                    force_keep = false;
                    self.next_column()?;
                    continue;
                }
            }
            let line = lines.pop_front().ok_or(PaginationError::InvalidGeometry)?;
            let column = self.horizontal();
            if width < column.end - column.start - indent - right
                && !fits(&content.text, &line, width)
            {
                lines.push_front(line);
                self.y += h;
                continue;
            }
            byte = line.bytes.end;
            graphemes = line.graphemes.end;
            let next = if line.bytes.is_empty() {
                None
            } else {
                byte.checked_sub(1)
                    .and_then(|pos| content.breaks.get(&pos))
                    .copied()
            };
            self.emit(self.pages.len() - 1, content, line, band, self.y, align)?;
            self.y += h;
            if let Some(kind) = next {
                match kind {
                    Break::Page => self.new_page()?,
                    Break::Column => self.next_column()?,
                }
            }
            if lines.is_empty() {
                break;
            }
        }
        self.y = (self.y + after).min(self.vertical().end);
        Ok(())
    }

    pub(super) fn picture(&mut self, object: ObjectId, drawing: &Drawing) -> Result<()> {
        let default = PictureLayout::for_drawing(drawing);
        let layout = self.model.picture_layout(object)?.unwrap_or(&default);
        let inline = layout.wrap == WrapMode::Inline;
        let [top, _, bottom, _] = layout.distances.map(i64::from);
        let h = i64::try_from(drawing.height_emu).map_err(|_| PaginationError::ResourceLimit)?;
        let height = if inline {
            h.checked_add(top + bottom)
                .ok_or(PaginationError::ResourceLimit)?
        } else {
            self.options.default_style.size_emu.max(1)
        };
        self.fit(object, height)?;
        let x = self.horizontal();
        let line = self.y..self.y + height;
        let placed = place_picture(
            drawing,
            layout,
            &WrapContext {
                section: &self.section,
                physical: self.pages.len() as u32,
                column: self.column,
                paragraph: line.clone(),
                line,
                character: x.start..x.start,
                baseline: self.y + if inline { top + h } else { height * 4 / 5 },
                cell: None,
            },
            &self.pictures,
        )?;
        let bounds = placed.bounds;
        if bounds.left < 0
            || bounds.top < 0
            || bounds.right > emu(self.section.page.width)
            || bounds.bottom > emu(self.section.page.height)
            || inline && placed.advance > x.end - x.start
        {
            return Err(PaginationError::Overflow(object));
        }
        self.charge(size_of::<PrintedImage>())?;
        self.page().images.push(PrintedImage {
            object,
            x: bounds.left,
            y: bounds.top,
            width: bounds.right - bounds.left,
            height: bounds.bottom - bounds.top,
            behind: layout.wrap == WrapMode::Behind,
        });
        if inline {
            self.y += height;
        } else {
            self.pictures.push(placed);
        }
        Ok(())
    }
}
