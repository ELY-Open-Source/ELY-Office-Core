use std::collections::BTreeMap;

use eoc_model::{
    Alignment, CommentTarget, Drawing, EditTarget, Object, ObjectId, ParagraphFlow, Shape,
};

use super::{Pager, PaginationError, Result, emu, runs::Content};
use crate::{ListLabel, list_labels};

struct Body<'a> {
    inline: BTreeMap<ObjectId, Vec<(usize, ObjectId)>>,
    anchors: BTreeMap<ObjectId, Vec<(usize, ObjectId)>>,
    labels: BTreeMap<ObjectId, ListLabel>,
    comments: BTreeMap<ObjectId, Vec<(&'a str, &'a str)>>,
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
        let (lines, required) = self.fixed_lines(&content, width, Alignment::Start, None)?;
        let oversized = required > height
            || lines
                .iter()
                .any(|l| !super::output::fits(&content.text, &l.line, width));
        if oversized && self.options.show_full_content {
            self.flush_gap();
            return self.block(
                &mut content,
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
                if start < text.len() {
                    self.charge(size_of::<super::BodyOverflow>())?;
                    self.page().overflow.push(super::BodyOverflow {
                        object: id,
                        cell: None,
                        path: Vec::new(),
                        bytes: start..text.len(),
                        cause: super::OverflowCause::TextBox,
                    });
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

    fn object(&mut self, id: ObjectId, context: &Body<'_>) -> Result<()> {
        let model = self.model;
        match model.object(id)? {
            Object::Paragraph(_) => {
                let (format, flow) = model.resolved_paragraph(id)?;
                let label = context.labels.get(&id);
                let mut content = Content::paragraph(
                    model,
                    id,
                    &self.options.default_style,
                    self.options.review,
                    label,
                    flow.numbering
                        .as_ref()
                        .map(|n| &n.levels[usize::from(n.level)]),
                )?;
                if let Some(pictures) = context.inline.get(&id) {
                    self.prepare_inline(&mut content, pictures)?;
                }
                self.block(
                    &mut content,
                    &flow,
                    format.alignment.unwrap_or(Alignment::Start),
                    label,
                    context.anchors.get(&id).map_or(&[], Vec::as_slice),
                )?;
            }
            Object::Table(table) => {
                self.flush_gap();
                self.table(id, table)?;
            }
            Object::Drawing(drawing) => {
                if model.drawing_style(id)?.is_some_and(|s| {
                    !s.transform_only() || !matches!(drawing.shape, Shape::Picture(_))
                }) {
                    return Err(PaginationError::Unsupported(id));
                }
                match &drawing.shape {
                    Shape::Picture(_) => self.picture(id, drawing)?,
                    Shape::TextBox(text) => self.text_box(id, drawing, text)?,
                    _ => return Err(PaginationError::Unsupported(id)),
                }
            }
            Object::Equation(value) => self.equation(id, value)?,
            Object::Chart(_) => return Err(PaginationError::Unsupported(id)),
        }
        if let Some(thread) = context.comments.get(&id) {
            let first_line = self.first_line;
            for (author, text) in thread {
                let mut note = Content::plain(id, &format!("{author}\t{text}"));
                note.color = [66, 77, 102];
                self.block(
                    &mut note,
                    &ParagraphFlow::default(),
                    Alignment::Start,
                    None,
                    &[],
                )?;
            }
            self.first_line = first_line;
        }
        Ok(())
    }

    fn group_end(&self, ids: &[ObjectId]) -> Result<usize> {
        let mut end = 1;
        while end < ids.len() {
            let id = ids[end - 1];
            let next = ids[end];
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

    fn group(&mut self, ids: &[ObjectId], context: &Body<'_>) -> Result<()> {
        let origin = (self.pages.len(), self.column);
        let saved = (ids.len() > 1 && self.y > self.region.top).then(|| self.save_position());
        let balancing = ids.len() > 1 && self.column_bottom() < emu(self.layout.body_y.end);
        for &id in ids {
            self.object(id, context)?;
        }
        if self.first_line == origin {
            return Ok(());
        }
        if let Some(saved) = saved {
            self.restore_position(&saved);
            self.next_column()?;
            let top = (self.pages.len(), self.column);
            for &id in ids {
                self.object(id, context)?;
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

    fn fill_section(&mut self, ids: &[ObjectId], context: &Body<'_>, last: bool) -> Result<()> {
        let balance =
            self.layout.columns.len() > 1 && !self.model.word_settings().enabled("noColumnBalance");
        let mut resume = balance.then(|| (self.save_position(), ids));
        let mut remaining = ids;
        while !remaining.is_empty() {
            let end = self.group_end(remaining)?;
            let page = self.pages.len();
            let checkpoint = balance.then(|| self.save_position());
            self.group(&remaining[..end], context)?;
            if page != self.pages.len() {
                resume = checkpoint.map(|position| (position, remaining));
            }
            remaining = &remaining[end..];
        }
        self.end_notes(last)?;
        let Some((position, tail)) = resume else {
            return Ok(());
        };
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
            self.restore_position(&position);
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
            self.restore_position(&position);
            self.balance = Some((target, high));
            self.refill(tail, context, last)?;
        }
        Ok(())
    }

    fn refill(&mut self, mut ids: &[ObjectId], context: &Body<'_>, last: bool) -> Result<()> {
        while !ids.is_empty() {
            let end = self.group_end(ids)?;
            self.group(&ids[..end], context)?;
            ids = &ids[end..];
        }
        self.end_notes(last)
    }

    pub(super) fn body(&mut self) -> Result<()> {
        let model = self.model;
        let mut comments: BTreeMap<_, Vec<_>> = BTreeMap::new();
        if self.options.comments {
            for (id, comment) in model.comments() {
                let object = match comment.target {
                    CommentTarget::Text { paragraph, .. } => paragraph,
                    CommentTarget::Cell(cell) => cell.table,
                    CommentTarget::Slide { .. } => return Err(PaginationError::InvalidGeometry),
                };
                let list = comments.entry(object).or_default();
                list.push((comment.author.as_str(), comment.text.as_str()));
                for reply in &model.comment_thread(id)?.replies {
                    list.push((reply.author.as_str(), reply.text.as_str()));
                }
            }
        }
        let mut anchors = BTreeMap::<_, Vec<_>>::new();
        let mut inline = BTreeMap::<_, Vec<_>>::new();
        let mut ids = Vec::new();
        for &id in model.order() {
            if let Some((paragraph, at)) = model.picture_anchor(id)? {
                let Object::Drawing(drawing) = model.object(id)? else {
                    return Err(PaginationError::InvalidGeometry);
                };
                let mode = model.picture_layout(id)?.map_or_else(
                    || eoc_model::PictureLayout::for_drawing(drawing).wrap,
                    |layout| layout.wrap,
                );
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
            ids.push(id);
        }
        for group in anchors.values_mut().chain(inline.values_mut()) {
            group.sort_by_key(|&(at, _)| at);
        }
        let context = Body {
            anchors,
            inline,
            labels: list_labels(model)?
                .into_iter()
                .map(|label| (label.paragraph, label))
                .collect(),
            comments,
        };
        let mut start = 0;
        for (index, &id) in ids.iter().enumerate() {
            if self.owner != Some(id)
                && matches!(model.object(id)?, Object::Paragraph(_))
                && let Some(section) = model.paragraph_properties(id)?.section.as_deref()
            {
                self.fill_section(&ids[start..index], &context, false)?;
                self.section(id, section)?;
                start = index;
            }
        }
        self.fill_section(&ids[start..], &context, true)
    }
}
