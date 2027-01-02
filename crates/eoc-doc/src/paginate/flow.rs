use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, Break, Equation, LineSpacing, Object, ObjectId, ParagraphFlow, SlideRect, StyleId,
    TabAlignment, VerticalOrigin, WrapMode,
};

use super::{
    Pager, PaginationError, PrintedEquation, PrintedImage, PrintedRect, Result,
    anchors::{Anchors, framed, side},
    columns::Begins,
    decoration::Row,
    emu,
    output::fits,
    runs::{Content, Measured},
    spacing::{Previous, height, line_pitch, natural, reserve_marks, set_height, sizes},
};
use crate::wrap::place_frame;
use crate::{ListLabel, PlacedPicture, WrapContext, text_intervals};

pub(super) struct Continuation {
    content: Content,
    anchors: Anchors,
    style: Option<StyleId>,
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
    /// Whether the upper edge of its box is drawn.
    boxed: bool,
    /// Page and column of the line in progress.
    place: (usize, usize),
    /// Parts of that line that are done, and the height and ascent of the text in them.
    part: usize,
    row: Option<(i64, i64)>,
    force_keep: bool,
    retry_without_hyphen: bool,
    shape_budget: usize,
    scans: usize,
}

pub(super) type Formula = (Arc<eoc_render::math::MathLayout>, [u8; 3]);

/// Whether the line ends inside a word, because not even one word has room.
fn cuts(text: &str, line: &eoc_text::LineBox) -> bool {
    let at = line.bytes.end;
    let (Some(before), Some(after)) = (
        text.get(..at).and_then(|text| text.chars().next_back()),
        text.get(at..).and_then(|text| text.chars().next()),
    ) else {
        return false;
    };
    // East Asian text breaks between any two characters.
    let word = |c: char| c.is_alphanumeric() && u32::from(c) < 0x2e80;
    !line.hyphenated && word(before) && word(after)
}

impl Pager<'_> {
    /// The free parts of a line from left to right. Word writes into every part that is wide enough.
    fn bands(&self, id: ObjectId, left: i64, right: i64, y: Range<i64>) -> Result<Vec<Range<i64>>> {
        if !self.model.has_word_settings() || self.pictures.is_empty() {
            return Ok(self.band(id, left, right, y)?.into_iter().collect());
        }
        let x = self.horizontal();
        let full = x.start + left..x.end - right;
        if full.is_empty() || full.start < 0 || full.end > emu(self.section.page.width) {
            return Err(PaginationError::Overflow(id));
        }
        // Measured in Word: before mode 15 a place beside a text frame needs one inch. Everywhere else
        // the next word has to fit.
        let older = self.model.word_settings().mode() != 15;
        let mut free = text_intervals(full, y, &self.pictures)?;
        free.retain(|part| {
            let narrow = part.end - part.start < emu(1440);
            !(older && narrow && self.pictures.iter().any(|item| item.frames(part)))
        });
        Ok(free)
    }

    /// The first place below `y` where an object beside the text ends.
    fn below_object(&self, y: Range<i64>) -> i64 {
        let solid =
            |item: &&PlacedPicture| !matches!(item.wrap, WrapMode::Behind | WrapMode::InFront);
        let ends = self.pictures.iter().filter(solid);
        let ends = ends.map(PlacedPicture::wrap_bottom);
        ends.filter(|end| *end > y.start).min().unwrap_or(y.end)
    }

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
        if !self.in_header() && (self.y != self.vertical().start || self.column != 0) {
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
        content.rtl = self.direction(flow);
        content.hyphenate(self.model, self.options, flow);
        self.character_grid(&mut content, &self.section)?;
        let shift = self.number_offset(&content, label, flow)?;
        let first = emu(flow
            .first_line
            .or_else(|| label.map(|l| l.first_line))
            .unwrap_or(0))
            - shift;
        let column = self.horizontal();
        let start = emu(flow.start.or_else(|| label.map(|l| l.indent)).unwrap_or(0));
        let room = column.end - column.start - start - first.max(0) - emu(flow.end.unwrap_or(0));
        for (id, item) in &mut content.inline {
            // Word gives a wide equation a line of its own and lets it run over the edge.
            if matches!(self.model.object(*id)?, Object::Equation(_)) {
                item.advance = item.advance.min(room.max(1));
                item.gap = item.gap.min(item.advance - 1);
            }
        }
        let style = self.model.object_style(id)?;
        let mark = content
            .mark_style
            .as_ref()
            .unwrap_or(&self.options.default_style);
        let marker = self.mark_metrics(mark)?;
        content.marker = Some(marker);
        let estimate = height(self.model, (marker.0, marker.0), flow.line, grid, false)?.0;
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
            boxed: false,
            place: (0, 0),
            part: 0,
            row: None,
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
        let word = self.model.has_word_settings();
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
            // Word indents a first line from the edge of an object beside it, not from the margin.
            let inward = if state.byte == 0 && word && !self.pictures.is_empty() {
                state.first.max(0)
            } else {
                0
            };
            let indent = if state.byte == 0 {
                start + state.first - inward
            } else {
                start
            };
            let (left, right) = if flow.bidi == Some(true) {
                (end, indent)
            } else {
                (indent, end)
            };
            if state.place != (self.pages.len(), self.column) {
                state.place = (self.pages.len(), self.column);
                state.part = 0;
                state.row = None;
            }
            let y = self.y.saturating_add(state.before);
            let room = y..y.saturating_add(state.estimate);
            let mut bands = self.bands(id, left, right, room.clone())?;
            if flow.bidi == Some(true) {
                bands.reverse();
            }
            let Some(mut band) = bands.get(state.part).cloned() else {
                state.part = 0;
                if let Some((height, _)) = state.row.take() {
                    self.y += height;
                } else {
                    self.y = if word {
                        self.below_object(room)
                    } else {
                        room.end
                    };
                    state.before = 0;
                    state.use_before = false;
                    self.previous = None;
                }
                if self.y >= body.end {
                    state.anchors.retry(self);
                    self.next_column()?;
                }
                continue;
            };
            let free = band.clone();
            // Line numbers stand beside the column and not beside an indent.
            let beside_text = [free.start - left, free.end + right];
            let inward = inward.min(band.end - band.start - 1);
            if flow.bidi == Some(true) {
                band.end -= inward;
            } else {
                band.start += inward;
            }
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
                    reserve_marks(self.model, line, flow.line, grid)?;
                    let dimensions = height(self.model, sizes(line), flow.line, grid, false)?;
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
            let dimensions = height(self.model, sizes(line), flow.line, grid, at_top)?;
            let h = dimensions.0;
            let single = natural(line.metrics)?;
            let look = content.decoration;
            let first = state.byte == 0 && !state.boxed;
            let lead = look.filter(|_| first).map_or(0, |look| look.above());
            let foot = look.map_or(0, |look| look.below());
            // Automatic spacing counts from the text above, so the first text of a document has none.
            let automatic = word && flow.before_auto == Some(true) && self.y == self.region.top;
            let space = if state.use_before && !automatic && !self.drops_space_before() {
                self.gap_before(self.previous, state.style, flow, single)?
            } else {
                0
            };
            let gap = space + lead;
            let after = self.space(flow, false, single)?;
            let room = body.end - self.y;
            let capacity = emu(self.layout.body_y.end - self.layout.body_y.start);
            if h > capacity || self.y == body.start && gap > capacity - h && self.previous.is_none()
            {
                return Err(PaginationError::Overflow(id));
            }
            let balancing = self.column_bottom() < emu(self.layout.body_y.end);
            let edge = self.foot((content, line), flow, (after, foot), grid, balancing);
            let count = state.lines.len();
            let tail = edge.below(h, single, count == 1);
            let mut advance = gap > room - h - tail;
            if (self.y > body.start || balancing) && content.breaks.is_empty() && !advance {
                let below = |line: &eoc_text::LineBox, last| -> Result<i64> {
                    Ok(edge.below(line.thickness, natural(line.metrics)?, last))
                };
                if (state.force_keep || balancing)
                    && flow.keep_lines == Some(true)
                    && state.byte == 0
                {
                    let last = match state.lines.back() {
                        Some(last) => below(&last.line, true)?,
                        None => 0,
                    };
                    let together = state
                        .lines
                        .iter()
                        .fold(gap + last, |n, l| n.saturating_add(l.line.thickness));
                    advance = together > room && (self.y > body.start || together <= capacity);
                }
                if flow.widow_control.unwrap_or(self.model.has_word_settings())
                    && (state.byte == 0 || state.lines.len() == 2)
                    && let Some(next) = state.lines.get(1)
                {
                    let two = h.saturating_add(next.line.thickness);
                    let pair = two + below(&next.line, count == 2)?;
                    let legal = if state.byte == 0 && count == 3 {
                        let third = &state.lines[2].line;
                        let three = two.saturating_add(third.thickness) + below(third, true)?;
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
            let beside = word && free.end - free.start < column.end - column.start - left - right;
            if beside
                && (split_number || !fits(&content.text, line, width) || cuts(&content.text, line))
            {
                state.part += 1;
                continue;
            }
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
            let bottom = self.y + gap + h + if word { tail } else { 0 };
            if !self.reserve_notes(content, line, bottom)? {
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
            if let Some(look) = look {
                let top = self.y + gap;
                let raised = (dimensions.1 - line.metrics.ascent).max(0);
                // The part of the gap that belongs to the paragraph before is shaded already.
                let own = space
                    - self
                        .previous
                        .map_or(0, |previous| previous.after.min(space));
                let exact = matches!(flow.line, Some(LineSpacing::Exact(_)));
                let row = Row {
                    y: top..top + h,
                    band: free,
                    first: first.then_some((own + lead, if exact { 0 } else { raised })),
                    last: state.lines.len() == 1,
                };
                self.decorate(&look, &row)?;
                state.boxed = true;
            }
            // Word 16 draws an equation that stands alone lower by the space before its paragraph once
            // more, without room for it, but not at the top of a column. Measured in 35 files.
            let above = self.previous.map_or(0, |previous| previous.after);
            let twice = if word && self.y > body.start && self.only_equations(&content.inline)? {
                space - above.min(space)
            } else {
                0
            };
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
            let ascent = measured.line.ascent;
            let drop = state.row.map_or(0, |(_, row)| (row - ascent).max(0));
            let at = self.y + drop;
            let drawn = self.page().equations.len();
            self.emit(self.pages.len() - 1, content, measured, band, at, align)?;
            if self.section.line_numbers.is_some()
                && state.row.is_none()
                && flow.frame.is_none()
                && flow.suppress_line_numbers != Some(true)
                && self.region.active
                && let Some(line) = self.page().flow.last_mut()
            {
                line.counted = Some(beside_text);
            }
            for equation in &mut self.page().equations[drawn..] {
                equation.y += twice;
                equation.baseline += twice;
            }
            let row = state.row.map_or(h, |(height, _)| height.max(h + drop));
            if next.is_none() && !state.lines.is_empty() && state.part + 1 < bands.len() {
                state.row = Some((row, state.row.map_or(ascent, |(_, before)| before)));
                state.part += 1;
            } else {
                self.y += row;
                state.row = None;
                state.part = 0;
            }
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
                if let Some(look) = look {
                    self.end_decoration(&look, after)?;
                }
                self.previous = Some(Previous {
                    style: state.style,
                    after,
                    contextual,
                    numbered: flow.numbering.is_some(),
                    automatic: flow.after_auto == Some(true),
                });
                return Ok(());
            }
        }
        *pending = Some(state);
        Ok(())
    }

    /// The formula with its color, the line it needs, and the height of text in that line.
    pub(super) fn math(
        &mut self,
        object: ObjectId,
        equation: &Equation,
    ) -> Result<(
        Formula,
        (eoc_text::LineMetrics, eoc_text::LineMetrics),
        Option<eoc_text::FontId>,
    )> {
        let style = self.model.object_style(object)?;
        let inherited = match (style, self.model.picture_anchor(object)?) {
            (Some(style), _) => Some(self.model.resolve_style(style)?),
            // In the text of a paragraph it has the size and the color that its style gives to text.
            (None, Some((paragraph, _))) => Some(self.model.block_format(paragraph)?),
            (None, None) => None,
        };
        let format = inherited.as_ref().unwrap_or(self.model.default_format());
        let mut style = eoc_render::text_style(&self.options.default_style, format);
        super::typography::word_features(self.model, &mut style);
        let alone = self.model.equation_stands_alone(object)?;
        let sizes = self.model.equation_sizes(object)?;
        // Word sets every equation in this font, whatever the font of the paragraph is.
        let mut letters = style.clone();
        if self.model.has_word_settings() {
            letters.families.insert(0, "Cambria Math".into());
        }
        let layout = eoc_render::math::sized(equation, sizes, self.fonts, &letters, alone)
            .map_err(|reason| PaginationError::Render { object, reason })?;
        if let Some(size) = equation.first_size(sizes) {
            style.size_emu = i64::from(size.get()) * (eoc_model::EMU_PER_PT / 100);
        }
        let line = if alone {
            self.equation_line(&style)
        } else {
            style
        };
        let (text, fallback) = self.mark_metrics(&line)?;
        let metrics = self.around(&layout, text);
        let color = format.color_rgb.unwrap_or([0; 3]);
        Ok(((Arc::new(layout), color), (metrics, text), fallback))
    }

    /// What a line needs with this equation in it.
    pub(super) fn around(
        &self,
        layout: &eoc_render::math::MathLayout,
        text: eoc_text::LineMetrics,
    ) -> eoc_text::LineMetrics {
        let mut metrics = text;
        metrics.include(eoc_text::LineMetrics {
            ascent: if self.model.has_word_settings() {
                layout.line_ascent_emu().max(layout.baseline_emu())
            } else {
                layout.baseline_emu()
            },
            descent: layout.height_emu() - layout.baseline_emu(),
            line_gap: 0,
        });
        metrics
    }

    pub(super) fn print_math(
        &mut self,
        object: ObjectId,
        (layout, color): Formula,
        x: i64,
        baseline: i64,
    ) -> Result<()> {
        self.charge(size_of::<PrintedEquation>())?;
        let end = x + layout.width_emu();
        self.beside_page(self.pages.len() - 1, object, x..end, 0..0)?;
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
        let defaults = &self.model.word_settings().default_flow;
        let [left, right] = self.model.word_settings().equation_margins.map(emu);
        let column = self.horizontal();
        let room = column.end - column.start - left - right;
        if let Some(lines) = self.equation_lines(object, room)? {
            for (formula, offset, line) in lines {
                let pitch = line_pitch(&self.section);
                let metrics = (line, metrics.1);
                let (h, ascent) = height(self.model, metrics, defaults.line, pitch, false)?;
                self.fit(object, h)?;
                let x = self.horizontal().start + left + offset;
                self.print_math(object, formula, x, self.y + ascent)?;
                self.y += h;
            }
            return self.marker_fallback(self.pages.len() - 1, object, fallback);
        }
        let (h, ascent) = height(
            self.model,
            metrics,
            defaults.line,
            line_pitch(&self.section),
            false,
        )?;
        let mut scans = 0;
        let band = loop {
            self.fit(object, h)?;
            let column = self.horizontal();
            // Word lets a wide equation run over the edge of its column.
            if width > column.end - column.start {
                break column;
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
        let spare = (band.end - band.start - width - left - right).max(0);
        let x = band.start
            + left
            + match side(self.model.equation_alignment(object)?) {
                Alignment::Start => 0,
                Alignment::End => spare,
                _ => spare / 2,
            };
        self.print_math(object, formula, x, self.y + ascent)?;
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
            let (height, ascent) = height(
                self.model,
                (metrics, metrics),
                None,
                line_pitch(&self.section),
                false,
            )?;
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
        let beside = bounds.left < 0 || bounds.right > emu(self.section.page.width);
        if beside && !inline
            || bounds.top < 0
            || bounds.bottom > emu(self.section.page.height)
            || inline && placed.advance > x.end - x.start
        {
            return Err(PaginationError::Overflow(object));
        }
        let page = self.pages.len() - 1;
        self.beside_page(page, object, bounds.left..bounds.right, 0..0)?;
        self.charge(size_of::<PrintedImage>())?;
        self.page().images.push(PrintedImage {
            object,
            x: placed.origin.0,
            y: placed.origin.1,
            width: i64::try_from(frame.width_emu).map_err(|_| PaginationError::ResourceLimit)?,
            height: i64::try_from(frame.height_emu).map_err(|_| PaginationError::ResourceLimit)?,
            behind: placed.behind,
            repeated: false,
            bounds,
        });
        if !inline {
            self.pictures.push(placed);
        }
        Ok(())
    }
}
