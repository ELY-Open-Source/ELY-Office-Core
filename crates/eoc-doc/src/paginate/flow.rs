use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, Break, Equation, LineSpacing, Object, ObjectId, ParagraphFlow, SlideRect, StyleId,
    TabAlignment, VerticalOrigin, WrapMode,
};

use super::{
    Pager, PaginationError, PrintedEquation, PrintedImage, PrintedRect, Result,
    anchors::{Anchors, framed},
    columns::Begins,
    emu,
    output::fits,
    runs::{Content, Measured},
    spacing::{Previous, height, line_pitch, natural, set_height},
};
use crate::wrap::place_frame;
use crate::{ListLabel, WrapContext, text_intervals};

pub(super) struct Continuation {
    content: Content,
    anchors: Anchors,
    style: Option<StyleId>,
    mark_size: i64,
    first: i64,
    byte: usize,
    graphemes: usize,
    lines: VecDeque<Measured>,
    prior: Option<(i64, i64)>,
    estimate: i64,
    offset: i64,
    postpone: bool,
    use_before: bool,
    before: i64,
    force_keep: bool,
    retry_without_hyphen: bool,
    shape_budget: usize,
    scans: usize,
}

pub(super) type Formula = (Arc<eoc_render::math::MathLayout>, [u8; 3]);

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
        content: Content,
        flow: &ParagraphFlow,
        align: Alignment,
        label: Option<&ListLabel>,
        pictures: &[(usize, ObjectId)],
    ) -> Result<()> {
        self.block_through(
            Some(content),
            flow,
            align,
            label,
            pictures,
            (&mut None, usize::MAX),
        )
    }

    // ECMA-376-4 §14.8.3.38 keeps the mark on the page that a final page break ends.
    // The last paragraph of a section or of the document still opens the next page.
    fn ends_before_mark(&self, id: ObjectId) -> Result<bool> {
        if !self.model.has_word_settings()
            || self
                .model
                .word_settings()
                .enabled("splitPgBreakAndParaMark")
        {
            return Ok(false);
        }
        let mut rest = self.model.order().iter().skip_while(|&&other| other != id);
        rest.next();
        for &next in rest {
            match self.model.object(next)? {
                Object::Drawing(_) => {}
                Object::Paragraph(_) => {
                    return Ok(self.model.paragraph_properties(next)?.section.is_none());
                }
                _ => return Ok(true),
            }
        }
        Ok(false)
    }

    fn start_block(
        &mut self,
        mut content: Content,
        flow: &ParagraphFlow,
        label: Option<&ListLabel>,
        pictures: &[(usize, ObjectId)],
        grid: Option<i64>,
    ) -> Result<Continuation> {
        let id = content.object;
        self.charge(content.text.len())?;
        if self.y > self.vertical().start || self.column != 0 {
            if flow.page_break_before == Some(true) {
                self.new_page()?;
                self.region.begins = Begins::OwnBreak;
            } else if flow.column_break_before == Some(true) {
                self.next_column()?;
                self.region.begins = Begins::OwnBreak;
            }
        }
        self.prepare_notes(&mut content)?;
        content.exact = matches!(flow.line, Some(LineSpacing::Exact(_)));
        content.rtl = flow.bidi;
        content.hyphenate(self.model, self.options, flow);
        self.character_grid(&mut content, &self.section)?;
        let shift = self.number_offset(&content, label, flow)?;
        let first = emu(flow
            .first_line
            .or_else(|| label.map(|l| l.first_line))
            .unwrap_or(0))
            - shift;
        let style = self.model.object_style(id)?;
        let mark = content
            .mark_style
            .as_ref()
            .unwrap_or(&self.options.default_style);
        let mark_size = mark.size_emu;
        let marker = self.mark_metrics(mark)?;
        content.marker = Some(marker);
        let estimate = height(self.model, marker.0, flow.line, grid, false)?.0;
        let anchors = Anchors::new(&content, pictures);
        let postpone = match content.breaks.get(&0) {
            Some(Break::Page) => true,
            Some(Break::Column) => self.model.has_word_settings(),
            None => false,
        };
        Ok(Continuation {
            content,
            anchors,
            style,
            mark_size,
            first,
            estimate,
            postpone,
            byte: 0,
            graphemes: 0,
            lines: VecDeque::new(),
            prior: None,
            offset: 0,
            use_before: !postpone,
            before: 0,
            force_keep: flow.keep_lines == Some(true),
            retry_without_hyphen: false,
            shape_budget: 256 * 1024 * 1024,
            scans: 0,
        })
    }

    pub(super) fn block_through(
        &mut self,
        fresh: Option<Content>,
        flow: &ParagraphFlow,
        align: Alignment,
        label: Option<&ListLabel>,
        pictures: &[(usize, ObjectId)],
        (pending, through): (&mut Option<Continuation>, usize),
    ) -> Result<()> {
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
        let grid = if flow.snap_to_grid == Some(false) {
            None
        } else {
            line_pitch(&self.section)
        };
        let mut state = match (fresh, pending.take()) {
            (Some(content), None) => self.start_block(content, flow, label, pictures, grid)?,
            (None, Some(state)) => state,
            _ => return Err(PaginationError::InvalidGeometry),
        };
        let content = &mut state.content;
        let id = content.object;
        let start = emu(flow.start.or_else(|| label.map(|l| l.indent)).unwrap_or(0));
        let end = emu(flow.end.unwrap_or(0));
        let settings = self.model.word_settings();
        let avoid_track_hyphen = matches!(settings.mode(), 14 | 15)
            && !settings.enabled("allowHyphenationAtTrackBottom");
        let move_line = settings
            .compatibility
            .get("useWord2013TrackBottomHyphenation")
            != Some(&false);
        let contextual = flow.contextual_spacing == Some(true);
        let mut retry_at = None;
        let mut retries = Vec::new();
        while self.pages.len() <= through {
            if self.refresh_notes(content, state.byte)? {
                state.anchors.project(content, pictures);
                content.hyphenate(self.model, self.options, flow);
                state.prior = None;
            }
            let body = self.vertical();
            let column = self.horizontal();
            state.scans += self.pictures.len();
            if state.scans > 1_048_576 {
                return Err(PaginationError::ResourceLimit);
            }
            let indent = if state.byte == 0 {
                start + state.first
            } else {
                start
            };
            let (left, right) = if flow.bidi == Some(true) {
                (end, indent)
            } else {
                (indent, end)
            };
            let y = self.y.saturating_add(state.before);
            let Some(mut band) = self.band(id, left, right, y..y.saturating_add(state.estimate))?
            else {
                self.y = y.saturating_add(state.estimate);
                state.before = 0;
                state.use_before = false;
                self.previous = None;
                if self.y >= body.end {
                    state.anchors.retry(self);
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
            if state.prior != Some((width, origin)) {
                state.shape_budget = state
                    .shape_budget
                    .checked_sub(content.text.len() - state.byte)
                    .ok_or(PaginationError::ResourceLimit)?;
                let mut p = self.paragraph(
                    content,
                    width,
                    origin,
                    flow,
                    align,
                    if state.byte == 0 { label } else { None },
                )?;
                content.hyphens_from(self.model, state.byte, &mut p);
                let first_picture = content
                    .inline
                    .partition_point(|(_, item)| item.byte < state.byte);
                for (_, item) in &content.inline[first_picture..] {
                    let mut placed = *item;
                    placed.byte -= state.byte;
                    p.inline_boxes.push(placed);
                }
                p.no_hyphen_on_first_line = state.retry_without_hyphen;
                state.lines = self.shape_body(content, state.byte, state.graphemes, p)?;
                for measured in &mut state.lines {
                    let line = &mut measured.line;
                    let dimensions = height(self.model, line.metrics, flow.line, grid, false)?;
                    set_height(line, dimensions);
                }
                state.prior = Some((width, origin));
            }
            let line = &state
                .lines
                .front()
                .ok_or(PaginationError::InvalidGeometry)?
                .line;
            let at_top = self.y == body.start && self.column == 0;
            let dimensions = height(self.model, line.metrics, flow.line, grid, at_top)?;
            let h = dimensions.0;
            let single = natural(line.metrics)?;
            let gap = if state.use_before && !self.drops_space_before() {
                self.gap(
                    self.previous,
                    state.style,
                    contextual,
                    self.space(flow, true, single, state.mark_size)?,
                )
            } else {
                0
            };
            let after = self.space(flow, false, single, state.mark_size)?;
            let room = body.end - self.y;
            let capacity = emu(self.layout.body_y.end - self.layout.body_y.start);
            if h > capacity || self.y == body.start && gap > capacity - h && self.previous.is_none()
            {
                return Err(PaginationError::Overflow(id));
            }
            let mut advance = gap > room - h;
            let balancing = self.column_bottom() < emu(self.layout.body_y.end);
            if (self.y > body.start || balancing) && content.breaks.is_empty() && !advance {
                if (state.force_keep || balancing)
                    && flow.keep_lines == Some(true)
                    && state.byte == 0
                {
                    let together = state
                        .lines
                        .iter()
                        .fold(gap, |n, l| n.saturating_add(l.line.thickness));
                    advance = together > room && (self.y > body.start || together <= capacity);
                }
                if flow.widow_control.unwrap_or(self.model.has_word_settings())
                    && (state.byte == 0 || state.lines.len() == 2)
                    && let Some(next) = state.lines.get(1)
                {
                    let pair = h.saturating_add(next.line.thickness);
                    let legal = if state.byte == 0 && state.lines.len() == 3 {
                        let three = pair.saturating_add(state.lines[2].line.thickness);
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
                && state
                    .lines
                    .get(1)
                    .is_some_and(|next| next.line.thickness > room - gap - h)
            {
                if move_line && self.y > body.start {
                    advance = true;
                } else if !state.retry_without_hyphen {
                    state.retry_without_hyphen = true;
                    state.prior = None;
                    continue;
                } else {
                    return Err(PaginationError::Overflow(id));
                }
            }
            if advance {
                state.anchors.retry(self);
                self.next_column()?;
                if state.retry_without_hyphen {
                    state.retry_without_hyphen = false;
                    state.prior = None;
                }
                state.before = 0;
                state.use_before = false;
                state.force_keep = false;
                continue;
            }
            if !self.pictures.is_empty() && (state.estimate < h || state.before != gap) {
                let here = (
                    state.byte,
                    self.pages.len(),
                    self.column,
                    self.y,
                    self.pictures.len(),
                );
                if retry_at != Some(here) {
                    retries.clear();
                    retry_at = Some(here);
                }
                let trial = (
                    state.estimate,
                    state.before,
                    h,
                    gap,
                    line.bytes.end,
                    state.retry_without_hyphen,
                );
                if retries.len() >= 64 || retries.contains(&trial) {
                    eprintln!(
                        "stage=float_reflow paragraph={id:?} page={} column={} byte={} passes={} code=UnstablePlacement",
                        self.pages.len(),
                        self.column,
                        state.byte,
                        retries.len()
                    );
                    return Err(PaginationError::UnstablePlacement {
                        paragraph: id,
                        byte: state.byte,
                    });
                }
                retries.push(trial);
                state.estimate = state.estimate.max(h);
                state.before = gap;
                continue;
            }
            let split_number =
                state.byte == 0 && label.is_some_and(|label| line.bytes.end < label.text.len());
            if split_number || !fits(&content.text, line, width) {
                if !self.pictures.is_empty() && width < column.end - column.start - indent - end {
                    self.y += gap + h;
                    state.use_before = false;
                    state.before = 0;
                    self.previous = None;
                    continue;
                }
                return Err(PaginationError::Overflow(id));
            }
            if state.anchors.due(line, state.lines.len() == 1) {
                let x = super::output::aligned_x(&band, (&content.text, line), align, content.rtl);
                let top = self.y + gap;
                if state
                    .anchors
                    .place(self, &state.lines, x, top..top + h, top + dimensions.1)?
                {
                    state.before = gap;
                    state.estimate = h;
                } else {
                    state.anchors.retry(self);
                    self.next_column()?;
                    state.prior = None;
                    state.before = 0;
                    state.use_before = false;
                    state.force_keep = false;
                }
                continue;
            }
            if !self.reserve_notes(content, line, self.y + gap + h)? {
                state.anchors.retry(self);
                self.next_column()?;
                state.prior = None;
                state.before = 0;
                state.use_before = false;
                state.force_keep = false;
                continue;
            }
            if state.byte == 0 {
                self.first_line = (self.pages.len(), self.column);
            }
            self.y += gap;
            state.anchors.accept(self);
            self.previous = None;
            state.retry_without_hyphen = false;
            let mut measured = state
                .lines
                .pop_front()
                .ok_or(PaginationError::InvalidGeometry)?;
            let line = &mut measured.line;
            set_height(line, dimensions);
            line.offset = state.offset;
            state.offset = state
                .offset
                .checked_add(h)
                .ok_or(PaginationError::ResourceLimit)?;
            state.byte = line.bytes.end;
            state.graphemes = line.graphemes.end;
            let next = if line.bytes.is_empty() {
                None
            } else {
                content.breaks.get(&(state.byte - 1)).copied()
            };
            self.bars(flow, &band, h)?;
            self.emit(self.pages.len() - 1, content, measured, band, self.y, align)?;
            self.y += h;
            state.use_before = state.postpone
                && state.byte == 1
                && !self.model.word_settings().enabled("suppressSpBfAfterPgBrk");
            state.before = 0;
            if let Some(kind) = next {
                match kind {
                    Break::Page => self.new_page()?,
                    Break::Column => self.next_column()?,
                }
                if kind == Break::Page
                    && state.byte == content.text.len()
                    && self.ends_before_mark(id)?
                {
                    self.previous = None;
                    return Ok(());
                }
                self.region.begins = Begins::OwnBreak;
            }
            if let Some(next) = state.lines.front() {
                state.estimate = next.line.thickness;
            } else {
                self.previous = Some(Previous {
                    style: state.style,
                    after,
                    contextual,
                });
                return Ok(());
            }
        }
        *pending = Some(state);
        Ok(())
    }

    /// The formula with its color, and the line it needs.
    pub(super) fn math(
        &mut self,
        object: ObjectId,
        equation: &Equation,
    ) -> Result<(Formula, eoc_text::LineMetrics, Option<eoc_text::FontId>)> {
        let inherited = self
            .model
            .object_style(object)?
            .map(|s| self.model.resolve_style(s))
            .transpose()?;
        let format = inherited.as_ref().unwrap_or(self.model.default_format());
        let mut style = eoc_render::text_style(&self.options.default_style, format);
        super::typography::word_features(self.model, &mut style);
        let layout = eoc_render::math::layout(equation, self.fonts, &style)
            .map_err(|reason| PaginationError::Render { object, reason })?;
        let (mut metrics, fallback) = self.mark_metrics(&style)?;
        metrics.include(eoc_text::LineMetrics {
            ascent: layout.baseline_emu(),
            descent: layout.height_emu() - layout.baseline_emu(),
            line_gap: 0,
        });
        let color = format.color_rgb.unwrap_or([0; 3]);
        Ok(((Arc::new(layout), color), metrics, fallback))
    }

    pub(super) fn print_math(
        &mut self,
        object: ObjectId,
        (layout, color): Formula,
        x: i64,
        baseline: i64,
    ) -> Result<()> {
        self.charge(size_of::<PrintedEquation>())?;
        self.page().equations.push(PrintedEquation {
            object,
            x,
            y: baseline - layout.baseline_emu(),
            baseline,
            layout,
            color,
            repeated: false,
        });
        Ok(())
    }

    pub(super) fn equation(&mut self, object: ObjectId, equation: &Equation) -> Result<()> {
        self.flush_gap();
        let (formula, metrics, fallback) = self.math(object, equation)?;
        let width = formula.0.width_emu();
        let (h, ascent) = height(self.model, metrics, None, line_pitch(&self.section), false)?;
        let mut scans = 0;
        let band = loop {
            self.fit(object, h)?;
            let column = self.horizontal();
            if width > column.end - column.start {
                return Err(PaginationError::Overflow(object));
            }
            if let Some(area) = self.band(object, 0, 0, self.y..self.y + h)?
                && area.end - area.start >= width
            {
                break area;
            }
            scans += self.pictures.len();
            if scans > 1_048_576 {
                return Err(PaginationError::ResourceLimit);
            }
            self.y += h;
        };
        self.marker_fallback(self.pages.len() - 1, object, fallback)?;
        self.print_math(object, formula, band.start, self.y + ascent)?;
        self.y += h;
        Ok(())
    }

    pub(super) fn picture(&mut self, object: ObjectId) -> Result<()> {
        let (frame, layout) = framed(self.model, object)?;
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
                let item = self.inline_metrics(object, frame, &layout, 0)?;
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
                    self.model.default_format(),
                );
                self.mark_metrics(&style)?
            };
            let (height, ascent) =
                height(self.model, metrics, None, line_pitch(&self.section), false)?;
            self.fit(object, height)?;
            self.marker_fallback(self.pages.len() - 1, object, fallback)?;
            (self.y..self.y + height, self.y + ascent)
        };
        let x = self.horizontal();
        let end = line.end;
        let placed = place_frame(
            frame,
            &layout,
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
        if super::anchors::leaves_page(&layout, &placed, self.page().height)
            && self.y > self.vertical().start
        {
            self.next_column()?;
            return self.picture(object);
        }
        self.record_image(object, frame, placed)?;
        if inline {
            self.y = end;
        }
        Ok(())
    }

    pub(super) fn record_image(
        &mut self,
        object: ObjectId,
        frame: SlideRect,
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
            width: i64::try_from(frame.width_emu).map_err(|_| PaginationError::ResourceLimit)?,
            height: i64::try_from(frame.height_emu).map_err(|_| PaginationError::ResourceLimit)?,
            behind: placed.wrap == WrapMode::Behind,
            repeated: false,
            bounds,
        });
        if !inline {
            self.pictures.push(placed);
        }
        Ok(())
    }
}
