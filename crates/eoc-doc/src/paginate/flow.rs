use std::collections::VecDeque;
use std::ops::Range;

use eoc_model::{
    Alignment, Break, Drawing, Equation, LineSpacing, ObjectId, ParagraphFlow, PictureLayout,
    TabAlignment, VerticalOrigin, WrapMode,
};

use super::{
    Pager, PaginationError, PrintedEquation, PrintedImage, PrintedRect, Result, emu,
    output::fits,
    runs::{Content, Measured},
    spacing::{Previous, height, line_pitch, natural, set_height},
};
use crate::{ListLabel, WrapContext, place_picture, text_intervals};

impl Pager<'_> {
    fn band(
        &self,
        id: ObjectId,
        left: i64,
        right: i64,
        y: Range<i64>,
    ) -> Result<Option<Range<i64>>> {
        let x = self.horizontal();
        let full = x.start + left..x.end - right;
        if full.is_empty() || full.start < 0 || full.end > emu(self.section.page.width) {
            return Err(PaginationError::Overflow(id));
        }
        if self.pictures.is_empty() {
            return Ok(Some(full));
        }
        Ok(text_intervals(full, y, &self.pictures)?
            .into_iter()
            .max_by_key(|r| r.end - r.start))
    }

    fn bars(&mut self, flow: &ParagraphFlow, band: &Range<i64>, h: i64) -> Result<()> {
        let column = self.horizontal();
        for tab in flow
            .tabs
            .iter()
            .filter(|t| t.alignment == TabAlignment::Bar)
        {
            let x = if flow.bidi == Some(true) {
                column.end - emu(tab.position)
            } else {
                column.start + emu(tab.position)
            };
            if band.contains(&x) {
                self.rect(
                    self.pages.len() - 1,
                    PrintedRect {
                        x,
                        y: self.y,
                        width: emu(1).min(band.end - x),
                        height: h,
                        color: [0; 3],
                    },
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn block(
        &mut self,
        content: &mut Content,
        flow: &ParagraphFlow,
        align: Alignment,
        label: Option<&ListLabel>,
        pictures: &[(usize, ObjectId)],
    ) -> Result<()> {
        let id = content.object;
        self.charge(content.text.len())?;
        if self.y > self.vertical().start || self.column != 0 {
            if flow.page_break_before == Some(true) {
                self.new_page()?;
            } else if flow.column_break_before == Some(true) {
                self.next_column()?;
            }
        }
        self.prepare_notes(content)?;
        let mut expanded;
        let flow = if self.options.show_full_content
            && let Some(LineSpacing::Exact(size)) = flow.line
        {
            expanded = flow.clone();
            expanded.line = Some(LineSpacing::AtLeast(size));
            &expanded
        } else {
            flow
        };
        content.exact = matches!(flow.line, Some(LineSpacing::Exact(_)));
        content.rtl = flow.bidi;
        content.hyphenate(self.model, self.options, flow);
        self.character_grid(content, &self.section)?;
        let grid = if flow.snap_to_grid == Some(false) {
            None
        } else {
            line_pitch(&self.section)
        };
        let start = emu(flow.start.or_else(|| label.map(|l| l.indent)).unwrap_or(0));
        let end = emu(flow.end.unwrap_or(0));
        let shift = self.number_offset(content, label, flow)?;
        let first = emu(flow
            .first_line
            .or_else(|| label.map(|l| l.first_line))
            .unwrap_or(0))
            - shift;
        let style = self.model.object_style(id)?;
        let mark = content
            .mark_style
            .as_ref()
            .unwrap_or(&self.options.default_style)
            .clone();
        let marker = self
            .fonts
            .style_metrics_for_printer(&mark, self.options.printer.as_deref())?;
        content.marker = Some(marker);
        let mut estimate = height(self.model, marker.0, flow.line, grid, false)?.0;
        let mut anchors = super::anchors::Anchors::new(content, pictures);
        let mut byte = 0;
        let mut graphemes = 0;
        let mut lines: VecDeque<Measured> = VecDeque::new();
        let mut prior = None;
        let settings = self.model.word_settings();
        let avoid_track_hyphen = matches!(settings.mode(), 14 | 15)
            && !settings.enabled("allowHyphenationAtTrackBottom");
        let move_line = settings
            .compatibility
            .get("useWord2013TrackBottomHyphenation")
            != Some(&false);
        let mut retry_without_hyphen = false;
        let mut force_keep = flow.keep_lines == Some(true);
        let mut shape_budget = 256 * 1024 * 1024_usize;
        let mut scans = 0;
        let contextual = flow.contextual_spacing == Some(true);
        let postpone = content.breaks.get(&0) == Some(&Break::Page);
        let mut use_before = !postpone;
        let mut before = 0;
        let mut offset = 0_i64;
        loop {
            if self.refresh_notes(content, byte)? {
                anchors.project(content);
                content.hyphenate(self.model, self.options, flow);
                prior = None;
            }
            let body = self.vertical();
            let column = self.horizontal();
            scans += self.pictures.len();
            if scans > 1_048_576 {
                return Err(PaginationError::ResourceLimit);
            }
            let indent = if byte == 0 { start + first } else { start };
            let (left, right) = if flow.bidi == Some(true) {
                (end, indent)
            } else {
                (indent, end)
            };
            let y = self.y.saturating_add(before);
            let Some(mut band) = self.band(id, left, right, y..y.saturating_add(estimate))? else {
                self.y = y.saturating_add(estimate);
                before = 0;
                use_before = false;
                self.previous = None;
                if self.y >= body.end {
                    anchors.retry(self);
                    self.next_column()?;
                }
                continue;
            };
            if let Some(pitch) = content.char_pitch
                && flow.adjust_right_indent != Some(false)
            {
                let remainder = (band.end - band.start) % pitch;
                if remainder < band.end - band.start {
                    if flow.bidi == Some(true) {
                        band.start += remainder;
                    } else {
                        band.end -= remainder;
                    }
                }
            }
            let width = band.end - band.start;
            let origin = if flow.bidi == Some(true) {
                column.end - band.end
            } else {
                band.start - column.start
            };
            if prior != Some((width, origin)) {
                shape_budget = shape_budget
                    .checked_sub(content.text.len() - byte)
                    .ok_or(PaginationError::ResourceLimit)?;
                let mut p = self.paragraph(
                    content,
                    width,
                    origin,
                    flow,
                    align,
                    if byte == 0 { label } else { None },
                )?;
                content.hyphens_from(self.model, byte, &mut p);
                let first_picture = content.inline.partition_point(|(_, item)| item.byte < byte);
                for (_, item) in &content.inline[first_picture..] {
                    let mut placed = *item;
                    placed.byte -= byte;
                    p.inline_boxes.push(placed);
                }
                p.no_hyphen_on_first_line = retry_without_hyphen;
                lines = self.shape(content, byte, graphemes, &p)?;
                for measured in &mut lines {
                    let line = &mut measured.line;
                    let dimensions = height(self.model, line.metrics, flow.line, grid, false)?;
                    set_height(line, dimensions);
                }
                prior = Some((width, origin));
            }
            let line = &lines.front().ok_or(PaginationError::InvalidGeometry)?.line;
            let at_top = self.y == body.start && self.column == 0;
            let dimensions = height(self.model, line.metrics, flow.line, grid, at_top)?;
            let h = dimensions.0;
            let single = natural(line.metrics)?;
            let leading = (h - single).max(0);
            let gap = if use_before {
                self.gap(
                    style,
                    contextual,
                    self.space(flow, true, single, mark.size_emu)?,
                    leading,
                )
            } else {
                0
            };
            let after = self.space(flow, false, single, mark.size_emu)?;
            let room = body.end - self.y;
            let capacity = emu(self.layout.body_y.end - self.layout.body_y.start);
            if h > capacity || self.y == body.start && gap > capacity - h && self.previous.is_none()
            {
                return Err(PaginationError::Overflow(id));
            }
            let mut advance = gap > room - h;
            let balancing = self.column_bottom() < emu(self.layout.body_y.end);
            if (self.y > body.start || balancing) && content.breaks.is_empty() && !advance {
                if (force_keep || balancing) && flow.keep_lines == Some(true) && byte == 0 {
                    let together = lines
                        .iter()
                        .fold(gap, |n, l| n.saturating_add(l.line.thickness));
                    advance = together > room && (self.y > body.start || together <= capacity);
                }
                if flow.widow_control.unwrap_or(self.model.has_word_settings())
                    && (byte == 0 || lines.len() == 2)
                    && let Some(next) = lines.get(1)
                {
                    let pair = h.saturating_add(next.line.thickness);
                    let legal = if byte == 0 && lines.len() == 3 {
                        let three = pair.saturating_add(lines[2].line.thickness);
                        if three <= capacity { three } else { pair }
                    } else {
                        pair
                    };
                    advance |= legal <= capacity && legal > room - gap;
                }
                if advance && self.y == body.start && balancing {
                    return Err(PaginationError::Overflow(id));
                }
            }
            // MS-DOCX §2.3.7–8 applies at a page or column boundary, after other keep rules.
            if !advance
                && avoid_track_hyphen
                && line.hyphenated
                && lines
                    .get(1)
                    .is_some_and(|next| next.line.thickness > room - gap - h)
            {
                if move_line && self.y > body.start {
                    advance = true;
                } else if !retry_without_hyphen {
                    retry_without_hyphen = true;
                    prior = None;
                    continue;
                } else {
                    return Err(PaginationError::Overflow(id));
                }
            }
            if advance {
                anchors.retry(self);
                self.next_column()?;
                if retry_without_hyphen {
                    retry_without_hyphen = false;
                    prior = None;
                }
                before = 0;
                use_before = false;
                force_keep = false;
                continue;
            }
            if !self.pictures.is_empty() && (estimate < h || before != gap) {
                estimate = estimate.max(h);
                before = gap;
                continue;
            }
            let split_number =
                byte == 0 && label.is_some_and(|label| line.bytes.end < label.text.len());
            if split_number || !fits(&content.text, line, width) {
                if !self.pictures.is_empty() && width < column.end - column.start - indent - end {
                    self.y += gap + h;
                    use_before = false;
                    before = 0;
                    self.previous = None;
                    continue;
                }
                return Err(PaginationError::Overflow(id));
            }
            if anchors.due(line, lines.len() == 1) {
                let x = super::output::aligned_x(&band, line.advance, align, content.rtl);
                let top = self.y + gap;
                anchors.place(self, &lines, x, top..top + h, top + dimensions.1)?;
                before = gap;
                estimate = h;
                continue;
            }
            if !self.reserve_notes(content, line, self.y + gap + h)? {
                anchors.retry(self);
                self.next_column()?;
                prior = None;
                before = 0;
                use_before = false;
                force_keep = false;
                continue;
            }
            if byte == 0 {
                self.first_line = (self.pages.len(), self.column);
            }
            self.y += gap;
            anchors.accept(self);
            self.previous = None;
            retry_without_hyphen = false;
            let mut measured = lines.pop_front().ok_or(PaginationError::InvalidGeometry)?;
            let line = &mut measured.line;
            set_height(line, dimensions);
            line.offset = offset;
            offset = offset
                .checked_add(h)
                .ok_or(PaginationError::ResourceLimit)?;
            byte = line.bytes.end;
            graphemes = line.graphemes.end;
            let next = if line.bytes.is_empty() {
                None
            } else {
                content.breaks.get(&(byte - 1)).copied()
            };
            self.bars(flow, &band, h)?;
            self.emit(self.pages.len() - 1, content, measured, band, self.y, align)?;
            self.y += h;
            use_before = postpone
                && byte == 1
                && !self.model.word_settings().enabled("suppressSpBfAfterPgBrk");
            before = 0;
            if let Some(kind) = next {
                match kind {
                    Break::Page => self.new_page()?,
                    Break::Column => self.next_column()?,
                }
            }
            if let Some(next) = lines.front() {
                estimate = next.line.thickness;
            } else {
                self.previous = Some(Previous {
                    style,
                    after,
                    contextual,
                    leading,
                });
                break;
            }
        }
        Ok(())
    }

    pub(super) fn equation(&mut self, object: ObjectId, equation: &Equation) -> Result<()> {
        self.flush_gap();
        let inherited = self
            .model
            .object_style(object)?
            .map(|s| self.model.resolve_style(s))
            .transpose()?;
        let format = inherited
            .as_ref()
            .unwrap_or(&self.model.word_settings().default_format);
        let mut style = eoc_render::text_style(&self.options.default_style, format);
        super::typography::word_features(self.model, &mut style);
        let layout = eoc_render::math::layout(equation, self.fonts, &style)
            .map_err(|reason| PaginationError::Render { object, reason })?;
        let (mut metrics, fallback) = self
            .fonts
            .style_metrics_for_printer(&style, self.options.printer.as_deref())?;
        metrics.include(eoc_text::LineMetrics {
            ascent: layout.baseline_emu(),
            descent: layout.height_emu() - layout.baseline_emu(),
            line_gap: 0,
        });
        let (h, ascent) = height(self.model, metrics, None, line_pitch(&self.section), false)?;
        let mut scans = 0;
        let band = loop {
            self.fit(object, h)?;
            let column = self.horizontal();
            if layout.width_emu() > column.end - column.start {
                return Err(PaginationError::Overflow(object));
            }
            if let Some(area) = self.band(object, 0, 0, self.y..self.y + h)?
                && area.end - area.start >= layout.width_emu()
            {
                break area;
            }
            scans += self.pictures.len();
            if scans > 1_048_576 {
                return Err(PaginationError::ResourceLimit);
            }
            self.y += h;
        };
        let baseline = self.y + ascent;
        let y = baseline - layout.baseline_emu();
        self.charge(size_of::<PrintedEquation>())?;
        self.marker_fallback(self.pages.len() - 1, object, fallback)?;
        self.page().equations.push(PrintedEquation {
            object,
            x: band.start,
            y,
            baseline,
            layout: layout.into(),
            color: format.color_rgb.unwrap_or([0; 3]),
        });
        self.y += h;
        Ok(())
    }

    pub(super) fn picture(&mut self, object: ObjectId, drawing: &Drawing) -> Result<()> {
        let default = PictureLayout::for_drawing(drawing);
        let layout = self.model.picture_layout(object)?.unwrap_or(&default);
        let inline = layout.wrap == WrapMode::Inline;
        let (line, baseline) = if !inline
            && matches!(
                layout.vertical,
                VerticalOrigin::Page | VerticalOrigin::Margin
            ) {
            // Page anchors neither need font metrics nor consume a line at the end of a column.
            let body = self.vertical();
            (body.clone(), body.start)
        } else {
            let (metrics, fallback) = if inline {
                self.flush_gap();
                let item = self.inline_metrics(object, drawing, layout, 0)?;
                (
                    eoc_text::LineMetrics {
                        ascent: item.ascent,
                        descent: item.descent,
                        line_gap: 0,
                    },
                    None,
                )
            } else {
                let style = eoc_render::text_style(
                    &self.options.default_style,
                    &self.model.word_settings().default_format,
                );
                self.fonts
                    .style_metrics_for_printer(&style, self.options.printer.as_deref())?
            };
            let (height, ascent) =
                height(self.model, metrics, None, line_pitch(&self.section), false)?;
            self.fit(object, height)?;
            self.marker_fallback(self.pages.len() - 1, object, fallback)?;
            (self.y..self.y + height, self.y + ascent)
        };
        let x = self.horizontal();
        let end = line.end;
        let placed = place_picture(
            drawing,
            layout,
            &WrapContext {
                section: &self.section,
                style: self.model.drawing_style(object)?,
                physical: self.pages.len() as u32,
                column: self.column,
                paragraph: line.clone(),
                line,
                character: x.start..x.start,
                baseline,
                cell: None,
            },
            &self.pictures,
        )?;
        self.record_image(object, drawing, placed)?;
        if inline {
            self.y = end;
        }
        Ok(())
    }

    pub(super) fn record_image(
        &mut self,
        object: ObjectId,
        drawing: &Drawing,
        placed: crate::PlacedPicture,
    ) -> Result<()> {
        let inline = placed.wrap == WrapMode::Inline;
        let x = self.horizontal();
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
            x: placed.origin.0,
            y: placed.origin.1,
            width: i64::try_from(drawing.width_emu).map_err(|_| PaginationError::ResourceLimit)?,
            height: i64::try_from(drawing.height_emu)
                .map_err(|_| PaginationError::ResourceLimit)?,
            behind: placed.wrap == WrapMode::Behind,
            bounds,
        });
        if !inline {
            self.pictures.push(placed);
        }
        Ok(())
    }
}
