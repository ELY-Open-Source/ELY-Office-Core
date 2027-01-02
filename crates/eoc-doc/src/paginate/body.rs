use std::collections::BTreeMap;

use eoc_model::{
    Alignment, Drawing, EditTarget, Object, ObjectId, ParagraphFlow, SectionBreak, Shape,
};

use super::{Pager, PaginationError, Result, emu, runs::Content};
use crate::{ListLabel, list_labels};

pub(super) struct Body {
    pub ids: Vec<ObjectId>,
    pub sections: Vec<std::ops::Range<usize>>,
    pub inline: BTreeMap<ObjectId, Vec<(usize, ObjectId)>>,
    pub anchors: BTreeMap<ObjectId, Vec<(usize, ObjectId)>>,
    pub labels: BTreeMap<ObjectId, ListLabel>,
    /// Paragraphs that hold nothing but the end of their section. Word gives them no height.
    pub ends: std::collections::BTreeSet<ObjectId>,
    decorations: super::decoration::Decorations,
    pub(super) frames: super::frames::Frames,
}

impl Pager<'_> {
    fn text_box(&mut self, id: ObjectId, drawing: &Drawing, text: &str) -> Result<()> {
        let width = i64::try_from(drawing.width_emu).map_err(|_| PaginationError::Overflow(id))?;
        let height =
            i64::try_from(drawing.height_emu).map_err(|_| PaginationError::Overflow(id))?;
        let x = drawing.left_emu;
        let mut y = drawing.top_emu;
        if x < 0 || y < 0 || width > self.page().width - x || height > self.page().height - y {
            return Err(PaginationError::Overflow(id));
        }
        self.charge(text.len())?;
        let mut content = Content::plain(id, text);
        content.styled(
            &self.options.default_style,
            self.model.layout_formats(EditTarget::Object(id))?,
        );
        let visible = content.filter_hidden(self.options.show_hidden)?;
        if content.text.is_empty() && !text.is_empty() {
            return Ok(());
        }
        let (lines, required) = self.fixed_lines(&content, width, Alignment::Start, None, None)?;
        let oversized = required > height
            || lines
                .iter()
                .any(|l| !super::output::fits(&content.text, &l.line, width));
        if oversized && self.options.show_full_content {
            self.flush_gap();
            return self.block(
                content,
                &ParagraphFlow::default(),
                Alignment::Start,
                None,
                &[],
            );
        }
        let fixed = self.fixed_start();
        let bottom = y + height;
        for line in lines {
            let h = line.line.thickness;
            if h > bottom - y || !super::output::fits(&content.text, &line.line, width) {
                let start = line.line.bytes.start;
                let mut overflow = |bytes| {
                    self.charge(size_of::<super::BodyOverflow>())?;
                    self.page().overflow.push(super::BodyOverflow {
                        object: id,
                        cell: None,
                        path: Vec::new(),
                        bytes,
                        cause: super::OverflowCause::TextBox,
                    });
                    Ok::<_, PaginationError>(())
                };
                if visible.is_empty() && start < text.len() {
                    overflow(start..text.len())?;
                }
                for range in &visible {
                    let offset = start.saturating_sub(range.start);
                    if offset < range.original.len() {
                        overflow(range.original.start + offset..range.original.end)?;
                    }
                }
                break;
            }
            self.emit(
                self.pages.len() - 1,
                &content,
                line,
                x..x + width,
                y,
                Alignment::Start,
            )?;
            y += h;
        }
        self.fixed_end(fixed)
    }

    /// Word shows the end of a section that stands alone behind the line before it.
    fn section_end(&mut self, id: ObjectId, flow: &ParagraphFlow) -> Result<()> {
        let content = Content::paragraph(self.model, id, self.options, None, None)?;
        let mut band = self.horizontal();
        let width = band.end - band.start;
        let (mut lines, height) =
            self.fixed_lines(&content, width, Alignment::Start, None, flow.line)?;
        let Some(mut line) = lines.pop_front() else {
            return Ok(());
        };
        let mut y = self.y;
        let page = self.page();
        if let Some(before) = page.lines.last() {
            band.start = before.x + before.line.advance;
            band.end = band.end.max(band.start + 1);
            y = before.baseline - before.line.ascent;
            line.line.ascent = before.line.ascent;
        }
        y = y.min(page.height - height).max(0);
        self.emit(
            self.pages.len() - 1,
            &content,
            line,
            band,
            y,
            Alignment::Start,
        )
    }

    pub(super) fn paragraph_through(
        &mut self,
        id: ObjectId,
        context: &Body,
        pending: &mut Option<super::flow::Continuation>,
        through: usize,
    ) -> Result<()> {
        let (mut format, mut flow) = self.resolved_paragraph(id)?;
        if context.ends.contains(&id) {
            return self.section_end(id, &flow);
        }
        self.center_equations(context.inline.get(&id), &mut format, &mut flow)?;
        let label = context.labels.get(&id);
        let fresh = if pending.is_none() {
            let mut content = Content::paragraph(
                self.model,
                id,
                self.options,
                label,
                flow.numbering
                    .as_ref()
                    .map(|n| &n.levels[usize::from(n.level)]),
            )?;
            self.show_fields(&mut content)?;
            if let Some(pictures) = context.inline.get(&id) {
                // How a list label and a divided equation share a line is not measured.
                let width = label.is_none().then(|| {
                    let column = self.horizontal();
                    let indents = [flow.start, flow.end].map(|n| emu(n.unwrap_or(0)));
                    column.end - column.start - indents[0] - indents[1]
                });
                self.prepare_inline(&mut content, pictures, width)?;
            }
            content.decoration = context.decoration(self.model, id, &flow)?;
            Some(content)
        } else {
            None
        };
        self.block_through(
            fresh,
            &flow,
            format.alignment.unwrap_or(Alignment::Start),
            label,
            context.anchors.get(&id).map_or(&[], Vec::as_slice),
            (pending, through),
        )
    }

    pub(super) fn object(&mut self, id: ObjectId, context: &Body) -> Result<()> {
        let model = self.model;
        match model.object(id)? {
            Object::Paragraph(_) if self.framed_text(id, context)? => {}
            Object::Paragraph(_) => self.paragraph_through(id, context, &mut None, usize::MAX)?,
            Object::Table(table) => {
                self.table_through(id, table, context, (&mut None, usize::MAX))?;
            }
            Object::Drawing(drawing) => {
                if model.drawing_style(id)?.is_some_and(|s| {
                    !s.transform_only() || !matches!(drawing.shape, Shape::Picture(_))
                }) {
                    return Err(PaginationError::Unsupported(id));
                }
                match &drawing.shape {
                    Shape::Picture(_) => self.picture(id)?,
                    Shape::TextBox(text) => self.text_box(id, drawing, text)?,
                    _ => return Err(PaginationError::Unsupported(id)),
                }
            }
            Object::Equation(value) => self.equation(id, value)?,
            Object::Chart(_) => return Err(PaginationError::Unsupported(id)),
        }
        self.unread_after(Some(id))
    }

    pub(super) fn group_end(&self, ids: &[ObjectId], context: &Body) -> Result<usize> {
        let mut end = 1;
        while end < ids.len() {
            let id = ids[end - 1];
            let next = ids[end];
            // A frame stays with the paragraph it stands at.
            if context.frames.holds(id) && matches!(self.model.object(next)?, Object::Paragraph(_))
            {
                end += 1;
                continue;
            }
            if !matches!(self.model.object(id)?, Object::Paragraph(_))
                || !matches!(self.model.object(next)?, Object::Paragraph(_))
                || !self.model.paragraph_properties(id)?.breaks.is_empty()
                || self.model.resolved_paragraph(id)?.1.keep_next != Some(true)
            {
                break;
            }
            let flow = self.model.resolved_paragraph(next)?.1;
            if flow.page_break_before == Some(true) || flow.column_break_before == Some(true) {
                break;
            }
            end += 1;
        }
        Ok(end)
    }

    pub(super) fn group(&mut self, ids: &[ObjectId], context: &Body) -> Result<()> {
        let origin = (self.pages.len(), self.column);
        let saved = (ids.len() > 1 && self.y > self.region.top).then(|| self.save_position());
        let balancing = ids.len() > 1 && self.column_bottom() < emu(self.layout.body_y.end);
        for &id in ids {
            self.object(id, context).map_err(|error| error.of(id))?;
        }
        if self.first_line == origin {
            return Ok(());
        }
        if let Some(saved) = saved {
            self.restore_position(&saved);
            self.next_column()?;
            let top = (self.pages.len(), self.column);
            for &id in ids {
                self.object(id, context).map_err(|error| error.of(id))?;
            }
            if self.first_line == top {
                return Ok(());
            }
        }
        if balancing {
            return Err(PaginationError::Overflow(ids[0]));
        }
        Ok(())
    }

    /// Whether the columns of this section end level. Word does this only where the next section goes on
    /// below them, and knows an exception before mode 15 alone.
    pub(super) fn levels_columns(&self, next: Option<ObjectId>) -> Result<bool> {
        if self.layout.columns.len() < 2 {
            return Ok(false);
        }
        let settings = self.model.word_settings();
        let off = settings.enabled("noColumnBalance");
        if !self.model.has_word_settings() {
            return Ok(!off);
        }
        let Some(next) = next else {
            return Ok(false);
        };
        let section = self.model.paragraph_properties(next)?.section.as_deref();
        let goes_on = section.is_some_and(|section| {
            section.start == SectionBreak::Continuous && section.page == self.section.page
        });
        Ok(goes_on && !(off && settings.mode() != 15))
    }

    pub(super) fn fill_section(
        &mut self,
        ids: &[ObjectId],
        context: &Body,
        next: Option<ObjectId>,
    ) -> Result<()> {
        let balance = self.levels_columns(next)?;
        let last = next.is_none();
        let mut resume = balance.then(|| (self.save_position(), ids));
        let mut remaining = ids;
        while !remaining.is_empty() {
            eoc_model::tasks::checkpoint()?;
            let end = self.group_end(remaining, context)?;
            let page = self.pages.len();
            let checkpoint = balance.then(|| self.save_position());
            self.group(&remaining[..end], context)?;
            if page != self.pages.len() {
                resume = checkpoint.map(|position| (position, remaining));
            }
            remaining = &remaining[end..];
        }
        match resume {
            Some((position, tail)) => self.balance_tail(tail, context, last, &position),
            None => self.end_notes(last),
        }
    }

    pub(super) fn balance_tail(
        &mut self,
        tail: &[ObjectId],
        context: &Body,
        last: bool,
        position: &super::columns::Resume,
    ) -> Result<()> {
        self.end_notes(last)?;
        let target = self.pages.len();
        let full = emu(self.layout.body_y.end) - self.region.top;
        if self.region.used.max(self.y) <= self.region.top || full <= 1 {
            return Ok(());
        }
        // Reflow the last page at each height because unequal columns can change line breaks.
        let mut low = 1;
        let mut high = full;
        let mut current = full;
        while low < high {
            let height = low + (high - low) / 2;
            self.restore_position(position);
            self.balance = Some((target, height));
            match self.refill(tail, context, last) {
                Ok(())
                    if self.pages.len() <= target
                        && self.region.used.max(self.y) <= self.column_bottom() =>
                {
                    high = height;
                    current = height;
                }
                Ok(()) | Err(PaginationError::Overflow(_)) => {
                    low = height + 1;
                    current = 0;
                }
                Err(err) => return Err(err),
            }
        }
        if current != high {
            self.restore_position(position);
            self.balance = Some((target, high));
            self.refill(tail, context, last)?;
        }
        Ok(())
    }

    fn refill(&mut self, mut ids: &[ObjectId], context: &Body, last: bool) -> Result<()> {
        while !ids.is_empty() {
            let end = self.group_end(ids, context)?;
            self.group(&ids[..end], context)?;
            ids = &ids[end..];
        }
        self.end_notes(last)
    }

    pub(super) fn enter_section(&mut self, id: ObjectId) -> Result<()> {
        let mut section = self
            .model
            .paragraph_properties(id)?
            .section
            .as_deref()
            .ok_or(PaginationError::InvalidGeometry)?
            .clone();
        super::review::reserve(&mut section, self.comments, self.options.review_view())?;
        self.section(id, &section)
    }

    pub(super) fn body(&mut self) -> Result<()> {
        let context = Body::new(self.model, self.owner)?;
        self.unread_after(None)?;
        for range in &context.sections {
            if range.start != 0 {
                self.enter_section(context.ids[range.start])?;
            }
            self.fill_section(
                &context.ids[range.clone()],
                &context,
                context.ids.get(range.end).copied(),
            )?;
        }
        Ok(())
    }
}

impl Body {
    pub(super) fn after(&self, id: ObjectId) -> Option<ObjectId> {
        self.decorations.next(&self.ids, id)
    }

    pub(super) fn decoration(
        &self,
        model: &eoc_model::Model,
        id: ObjectId,
        flow: &ParagraphFlow,
    ) -> Result<Option<super::decoration::Decoration>> {
        self.decorations
            .of(model, &self.ids, &self.labels, id, flow)
    }

    pub(super) fn new(model: &eoc_model::Model, owner: Option<ObjectId>) -> Result<Self> {
        Self::collect(model, owner, model.walk_text())
    }

    /// The same for the blocks of one header or footer.
    pub(super) fn of_story(model: &eoc_model::Model, blocks: &[ObjectId]) -> Result<Self> {
        Self::collect(model, None, model.walk_blocks(blocks).without_boxes())
    }

    fn collect(
        model: &eoc_model::Model,
        owner: Option<ObjectId>,
        blocks: eoc_model::Walk<'_>,
    ) -> Result<Self> {
        let mut anchors = BTreeMap::<_, Vec<_>>::new();
        let mut inline = BTreeMap::<_, Vec<_>>::new();
        let mut ids = Vec::new();
        for id in blocks {
            if let Some((paragraph, at)) = model.picture_anchor(id)? {
                let mode = match model.object(id)? {
                    Object::Equation(_) => eoc_model::WrapMode::Inline,
                    _ => super::anchors::framed(model, id)?.1.wrap,
                };
                if model
                    .drawing_style(id)?
                    .is_some_and(|s| !s.transform_only())
                {
                    return Err(PaginationError::Unsupported(id));
                }
                let group = if mode == eoc_model::WrapMode::Inline {
                    &mut inline
                } else {
                    &mut anchors
                };
                group.entry(paragraph).or_default().push((at, id));
                continue;
            }
            if model.cell_of(id).is_none() {
                ids.push(id);
            }
        }
        for group in anchors.values_mut().chain(inline.values_mut()) {
            group.sort_by_key(|&(at, _)| at);
        }
        let mut start = 0;
        let mut sections = Vec::new();
        for (index, &id) in ids.iter().enumerate() {
            if owner != Some(id)
                && matches!(model.object(id)?, Object::Paragraph(_))
                && model.paragraph_properties(id)?.section.is_some()
            {
                sections.push(start..index);
                start = index;
            }
        }
        let mut ends = std::collections::BTreeSet::new();
        if model.has_word_settings() {
            for range in sections.iter().filter(|range| range.len() > 1) {
                let [before, id] = [ids[range.end - 2], ids[range.end - 1]];
                // From mode 15 on a table keeps the paragraph below it.
                let near = match model.object(before)? {
                    Object::Paragraph(_) => true,
                    Object::Table(_) => model.word_settings().mode() != 15,
                    _ => false,
                };
                let empty = matches!(model.object(id)?, Object::Paragraph(text) if text.is_empty());
                let plain = !inline.contains_key(&id) && !anchors.contains_key(&id);
                if near && empty && plain && model.resolved_paragraph(id)?.1.numbering.is_none() {
                    ends.insert(id);
                }
            }
        }
        sections.push(start..ids.len());
        let frames = super::frames::Frames::new(model, &ids)?;
        Ok(Self {
            ids,
            sections,
            anchors,
            inline,
            ends,
            decorations: Default::default(),
            frames,
            labels: list_labels(model)?
                .into_iter()
                .map(|label| (label.paragraph, label))
                .collect(),
        })
    }
}
