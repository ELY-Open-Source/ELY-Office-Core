//! The inverse of `Model::adopt_cells` for cells that only hold simple paragraphs and tables.
use crate::{
    Cell, CellAddress, CellDirection, CellLayout, CommentTarget, Format, Model, ModelError, Object,
    ObjectId, ParagraphFlow, ParagraphFormat, ParagraphProperties, Table,
};

/// Properties that all paragraphs of a cell must share.
#[derive(PartialEq)]
struct Shared {
    format: ParagraphFormat,
    flow: ParagraphFlow,
}

impl Shared {
    /// Returns false for properties that a plain cell cannot hold.
    fn apply(self, cell: &mut CellLayout) -> bool {
        let Self { format, flow } = self;
        let known = ParagraphFormat {
            alignment: format.alignment,
            ..ParagraphFormat::default()
        };
        let rest = ParagraphFlow {
            line: flow.line,
            bidi: flow.bidi,
            ..ParagraphFlow::default()
        };
        let rtl = flow.bidi == Some(true);
        if format != known || flow != rest || rtl && cell.direction != CellDirection::LeftToRight {
            return false;
        }
        cell.horizontal = format.alignment.or(cell.horizontal);
        cell.line = flow.line.or(cell.line);
        if rtl {
            cell.direction = CellDirection::RightToLeft;
        }
        true
    }
}

impl Model {
    /// The table with the text and nested tables of its cells in one value, as it was before
    /// `adopt_cells`. `CellContent` names the first cell with blocks that only a story can hold.
    pub fn plain_table(&self, id: ObjectId) -> Result<Table, ModelError> {
        let table = self.document_table(id)?;
        let Some(source) = table.document_layout().filter(|_| table.has_stories()) else {
            return Ok(table.clone());
        };
        let mut layout = source.clone();
        let mut texts = Vec::new();
        for (&(row, column), style) in &mut layout.cells {
            if !style.story.is_empty() {
                let cell = CellAddress {
                    table: id,
                    row,
                    column,
                };
                texts.push(((row, column), self.plain_cell(cell, style)?));
            }
        }
        let mut result = table.clone();
        // A nested table must fit the number of lines, so the text comes first.
        let mut bare = layout.clone();
        for style in bare.cells.values_mut() {
            style.nested = Vec::new();
        }
        result.set_document_layout(bare)?;
        for ((row, column), text) in texts {
            let old = result.cell(row, column).cloned().unwrap_or_default();
            let cell = Cell { text, ..old };
            if cell != Cell::default() {
                result.set(row, column, cell)?;
            }
        }
        result.set_document_layout(layout)?;
        Ok(result)
    }

    fn plain_cell(&self, cell: CellAddress, style: &mut CellLayout) -> Result<String, ModelError> {
        let refused = ModelError::CellContent(cell);
        if style.flow.is_some() {
            return Err(refused);
        }
        let (mut shared, mut format) = (None, None);
        let mut text = String::new();
        let mut count = 0;
        for id in std::mem::take(&mut style.story) {
            match self.object(id)? {
                Object::Paragraph(line) => {
                    let Some((found, run)) = self.plain_paragraph(id, line)? else {
                        return Err(refused);
                    };
                    if shared.as_ref().is_some_and(|first| *first != found)
                        || run.is_some() && format.is_some() && run != format
                    {
                        return Err(refused);
                    }
                    shared = Some(found);
                    format = run.or(format);
                    if count > 0 {
                        text.push('\n');
                    }
                    text.push_str(line);
                    count += 1;
                }
                Object::Table(_) => style.nested.push((count, self.plain_table(id)?)),
                _ => return Err(refused),
            }
        }
        style.format.overlay(&format.unwrap_or_default());
        if shared.is_some_and(|shared| shared.apply(style)) {
            Ok(text)
        } else {
            Err(refused)
        }
    }

    /// The shared properties and the one format of the text, which an empty line can leave open.
    fn plain_paragraph(
        &self,
        id: ObjectId,
        text: &str,
    ) -> Result<Option<(Shared, Option<Format>)>, ModelError> {
        let properties = self.paragraph_properties(id)?;
        let rest = ParagraphProperties {
            flow: properties.flow.clone(),
            mark: properties.mark.clone(),
            ..ParagraphProperties::default()
        };
        let mark = Some(&properties.mark).filter(|mark| **mark != Format::default());
        let format = match self.text_formats(id)? {
            [] if text.is_empty() => mark.cloned(),
            [] => Some(Format::default()),
            [run] if run.bytes == (0..text.len()) => Some(run.format.clone()),
            _ => return Ok(None),
        };
        // The mark of a paragraph shows only when it makes the last line taller.
        let hidden = mark.is_none() || mark == format.as_ref();
        let noted = self.comments().any(|(_, comment)| {
            matches!(comment.target, CommentTarget::Text { paragraph, .. } if paragraph == id)
        });
        if *properties != rest
            || !hidden
            || noted
            || text.contains('\n')
            || self.object_style(id)?.is_some()
            || !self.revisions(id)?.is_empty()
        {
            return Ok(None);
        }
        let shared = Shared {
            format: self.paragraph_format(id)?,
            flow: properties.flow.clone(),
        };
        Ok(Some((shared, format)))
    }
}
