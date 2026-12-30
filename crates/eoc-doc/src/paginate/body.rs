use std::collections::BTreeMap;

use eoc_model::{
    Alignment, CommentTarget, Drawing, DrawingStyle, EditTarget, Object, ObjectId, ParagraphFlow,
    ReferenceKind, Shape,
};

use super::{Pager, PaginationError, Result, runs::Content};
use crate::list_labels;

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
        if required > height {
            return Err(PaginationError::Overflow(id));
        }
        for line in lines {
            let h = line.line.thickness;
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
        Ok(())
    }

    pub(super) fn body(&mut self) -> Result<()> {
        let model = self.model;
        let mut notes: BTreeMap<_, Vec<_>> = BTreeMap::new();
        if self.options.comments {
            for (id, comment) in model.comments() {
                let object = match comment.target {
                    CommentTarget::Text { paragraph, .. } => paragraph,
                    CommentTarget::Cell(cell) => cell.table,
                    CommentTarget::Slide { .. } => return Err(PaginationError::InvalidGeometry),
                };
                let list = notes.entry(object).or_default();
                list.push((&comment.author, &comment.text));
                for reply in &model.comment_thread(id)?.replies {
                    list.push((&reply.author, &reply.text));
                }
            }
        }
        let labels: BTreeMap<_, _> = list_labels(model)?
            .into_iter()
            .map(|label| (label.paragraph, label))
            .collect();
        for &id in model.order() {
            match model.object(id)? {
                Object::Paragraph(_) => {
                    let props = model.paragraph_properties(id)?;
                    if let Some(section) = props.section.as_deref() {
                        self.section(id, section)?;
                    }
                    if props.references.iter().any(|reference| {
                        matches!(
                            reference.kind,
                            ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_)
                        )
                    }) {
                        return Err(PaginationError::Unsupported(id));
                    }
                    let (format, flow) = model.resolved_paragraph(id)?;
                    let label = labels.get(&id);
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
                    self.block(
                        &mut content,
                        &flow,
                        format.alignment.unwrap_or(Alignment::Start),
                        label,
                    )?;
                }
                Object::Table(table) => {
                    self.flush_gap();
                    self.table(id, table)?;
                }
                Object::Drawing(drawing) => {
                    if model
                        .drawing_style(id)?
                        .is_some_and(|s| *s != DrawingStyle::default())
                    {
                        return Err(PaginationError::Unsupported(id));
                    }
                    match &drawing.shape {
                        Shape::Picture(_) => self.picture(id, drawing)?,
                        Shape::TextBox(text) => self.text_box(id, drawing, text)?,
                        _ => return Err(PaginationError::Unsupported(id)),
                    }
                }
                Object::Equation(value) => self.equation(id, value)?,
                Object::Chart(_) => {
                    return Err(PaginationError::Unsupported(id));
                }
            }
            if let Some(thread) = notes.remove(&id) {
                for (author, text) in thread {
                    let mut note = Content::plain(id, &format!("{author}\t{text}"));
                    note.color = [66, 77, 102];
                    self.block(&mut note, &ParagraphFlow::default(), Alignment::Start, None)?;
                }
            }
        }
        Ok(())
    }
}
