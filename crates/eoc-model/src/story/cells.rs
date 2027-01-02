//! Merging and splitting cells that hold blocks, with the results Word has.
use std::ops::Range;

use crate::{
    CellAddress, Model, ModelError, Object, ObjectId, ParagraphProperties, Place, Table, TableError,
};

impl Model {
    /// An empty paragraph that nothing refers to.
    fn is_blank(&self, id: ObjectId) -> Result<bool, ModelError> {
        let entry = self.entry(id)?;
        Ok(
            matches!(entry.object.as_ref(), Object::Paragraph(text) if text.is_empty())
                && entry.revisions.is_none()
                && entry.properties.as_ref().is_none_or(|p| {
                    p.references.is_empty() && p.breaks.is_empty() && p.controls.is_empty()
                })
                && self.dependents(id)?.next().is_none(),
        )
    }

    fn is_table(&self, id: ObjectId) -> bool {
        matches!(self.object(id), Ok(Object::Table(_)))
    }

    /// Style and properties of a paragraph, as they belong to its mark. The text keeps its own.
    fn take_mark(&mut self, from: ObjectId, to: ObjectId) -> Result<(), ModelError> {
        let source = self.paragraph_properties(from)?;
        let (flow, mut mark) = (source.flow.clone(), source.mark.clone());
        let (mut style, mut format) = (self.object_style(from)?, self.paragraph_format(from)?);
        if matches!(self.object(to)?, Object::Paragraph(text) if text.is_empty()) {
            self.fit_blank(&mut style, &mut format, &mut mark)?;
        } else if self.admits(crate::NewContent::Mark(&mark)).is_err() {
            mark = crate::Format::default();
        }
        let properties = ParagraphProperties {
            flow,
            mark,
            ..self.paragraph_properties(to)?.clone()
        };
        self.set_paragraph_format(to, format)?;
        self.set_style(to, style)?;
        self.set_paragraph_properties(to, properties)
    }

    /// Joins the stories in reading order. Between two cells an empty last paragraph goes, and an
    /// empty cell only gives its paragraph mark to the text before it.
    pub fn merge_cells(
        &mut self,
        cell: CellAddress,
        row_span: u32,
        column_span: u32,
    ) -> Result<(), ModelError> {
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        let rows = cell.row..cell.row.saturating_add(row_span);
        let columns = cell.column..cell.column.saturating_add(column_span);
        let mut joined: Vec<ObjectId> = Vec::new();
        let mut marks = Vec::new();
        for ((row, column), story) in table.stories() {
            if !rows.contains(&row) || !columns.contains(&column) {
                continue;
            }
            if let Some(&last) = joined.last() {
                let held = joined.len() > 1 && self.is_table(joined[joined.len() - 2]);
                if self.is_blank(last)? && !held {
                    joined.pop();
                } else if let &[only] = story
                    && self.is_blank(only)?
                    && matches!(self.object(last)?, Object::Paragraph(_))
                {
                    marks.push((only, last));
                    continue;
                }
            }
            joined.extend(story);
        }
        let mut next = self.fork();
        for (from, to) in marks {
            next.take_mark(from, to)?;
        }
        next.edit_table(cell.table, |table| {
            table.merge(cell.row, cell.column, row_span, column_span)?;
            if !joined.is_empty() {
                *table.story_mut(cell.row, cell.column) = joined;
            }
            Ok(())
        })?;
        *self = next;
        Ok(())
    }

    /// Separates a merged cell. Its blocks are spread evenly over the first row, with more in the
    /// first cells. Blocks beside a nested table stay together in the first one.
    pub fn split_cell(&mut self, cell: CellAddress) -> Result<(), ModelError> {
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        if !table.has_stories() {
            return self.edit_table(cell.table, |table| table.split(cell.row, cell.column));
        }
        crate::EditTarget::Cell(cell).check(self)?;
        let (rows, columns) = table
            .cell(cell.row, cell.column)
            .map_or((1, 1), |cell| (cell.row_span, cell.column_span));
        let story = self.story(cell)?.to_vec();
        let mut groups: Vec<Range<usize>> = Vec::new();
        while let Some(&id) = story.get(groups.last().map_or(0, |group| group.end)) {
            let start = groups.last().map_or(0, |group| group.end);
            groups.push(self.group(id, &story, start));
        }
        if story.iter().any(|&id| self.is_table(id)) {
            groups = std::iter::once(0..story.len()).collect();
        }
        let text = |id: &ObjectId| matches!(self.object(*id), Ok(Object::Paragraph(_)));
        let model = story.iter().rev().copied().find(text);
        let mut next = self.fork();
        next.edit_table(cell.table, |table| table.split(cell.row, cell.column))?;
        if self.admits(crate::NewContent::CellWidth).is_err() {
            // The columns state the widths already. A wish of each cell is a matter of Word.
            next.edit_table(cell.table, |table| {
                let Some(mut layout) = table.document_layout().cloned() else {
                    return Ok(());
                };
                for cell in layout.cells.values_mut() {
                    cell.preferred_width = None;
                }
                table.set_document_layout(layout)
            })?;
        }
        let parts = next.parts(cell, rows, columns)?;
        for &part in &parts[1..] {
            if let Some(model) = model {
                let blank = next.story(part)?[0];
                next.take_mark(model, blank)?;
            }
        }
        let first = columns as usize;
        let (each, more) = (groups.len() / first, groups.len() % first);
        let mut taken = each + usize::from(more > 0);
        for (index, &part) in parts[..first].iter().enumerate().skip(1) {
            let count = each + usize::from(index < more);
            let blank = next.story(part)?[0];
            let mut at = 0;
            for group in &groups[taken..taken + count] {
                let place = Place::Story {
                    story: part.into(),
                    index: at,
                };
                next.move_block(story[group.start], place)?;
                at += group.len();
            }
            if count > 0 {
                next.remove_tree(blank)?;
            }
            taken += count;
        }
        *self = next;
        Ok(())
    }

    /// Inserts rows like an existing one. Empty paragraphs take the mark of the first one in the
    /// cell they are made from.
    pub fn insert_table_rows(
        &mut self,
        id: ObjectId,
        at: u32,
        count: u32,
        like: u32,
    ) -> Result<(), ModelError> {
        let mut next = self.fork();
        next.edit_table(id, |table| table.insert_rows_like(at, count, like))?;
        let table = next.document_table(id)?;
        if table.has_stories() {
            let model = if like >= at { like + count } else { like };
            let mut marks = Vec::new();
            for row in at..at + count {
                for cell in table
                    .row_cells(row)
                    .into_iter()
                    .filter(|cell| cell.0 == row)
                {
                    marks.push((table.covering_anchor(model, cell.1), cell));
                }
            }
            next.take_first_marks(id, marks)?;
        }
        *self = next;
        Ok(())
    }

    /// Inserts columns. In each row the new cells are made from the first cell that starts at this
    /// column or later, or from the last one.
    pub fn insert_table_columns(
        &mut self,
        id: ObjectId,
        at: u32,
        count: u32,
    ) -> Result<(), ModelError> {
        let table = self.document_table(id)?;
        let blocks = table.has_stories();
        let places: Vec<_> = (0..if blocks { table.rows() } else { 0 })
            .map(|row| {
                let cells = table.row_cells(row);
                let place = cells.iter().position(|cell| cell.1 >= at);
                (place.unwrap_or(cells.len()), place.is_some())
            })
            .collect();
        let mut next = self.fork();
        next.edit_table(id, |table| table.insert_columns(at, count))?;
        let table = next.document_table(id)?;
        let mut marks = Vec::new();
        for (row, (place, before)) in (0..).zip(places) {
            let cells = table.row_cells(row);
            let new = place..place + count as usize;
            let model = if before { new.end } else { place - 1 };
            marks.extend(cells[new].iter().map(|&cell| (cells[model], cell)));
        }
        next.take_first_marks(id, marks)?;
        *self = next;
        Ok(())
    }

    fn take_first_marks(
        &mut self,
        table: ObjectId,
        cells: Vec<((u32, u32), (u32, u32))>,
    ) -> Result<(), ModelError> {
        let address = |(row, column)| CellAddress { table, row, column };
        for (from, to) in cells {
            let text = |id: &ObjectId| matches!(self.object(*id), Ok(Object::Paragraph(_)));
            let model = self.story(address(from))?.iter().copied().find(text);
            if let (Some(model), &[blank]) = (model, self.story(address(to))?) {
                self.take_mark(model, blank)?;
            }
        }
        Ok(())
    }

    /// Deletes rows. A table without rows goes as a whole.
    pub fn delete_table_rows(
        &mut self,
        id: ObjectId,
        at: u32,
        count: u32,
    ) -> Result<(), ModelError> {
        if at == 0 && count == self.document_table(id)?.rows() {
            return self.remove(id).map(drop);
        }
        self.edit_table(id, |table| table.delete_rows(at, count))
    }

    /// Deletes columns. A table without columns goes as a whole.
    pub fn delete_table_columns(
        &mut self,
        id: ObjectId,
        at: u32,
        count: u32,
    ) -> Result<(), ModelError> {
        if at == 0 && count == self.document_table(id)?.columns() {
            return self.remove(id).map(drop);
        }
        self.edit_table(id, |table| table.delete_columns(at, count))
    }

    /// The cells that a merged cell was separated into, row by row.
    fn parts(
        &self,
        first: CellAddress,
        rows: u32,
        columns: u32,
    ) -> Result<Vec<CellAddress>, ModelError> {
        let Object::Table(table) = self.object(first.table)? else {
            return Err(ModelError::InvalidCell(first));
        };
        let wide =
            |table: &Table, row, column| table.cell(row, column).map_or(1, |cell| cell.column_span);
        let mut parts = Vec::new();
        for row in first.row..first.row + rows {
            let mut column = first.column;
            for _ in 0..columns {
                if !table.is_anchor(row, column) {
                    return Err(TableError::InvalidCell { row, column }.into());
                }
                parts.push(CellAddress {
                    row,
                    column,
                    ..first
                });
                column += wide(table, row, column);
            }
        }
        Ok(parts)
    }
}

impl crate::Transaction<'_> {
    /// Joins the stories in reading order, without the empty paragraphs that Word leaves out.
    pub fn merge_cells(
        &mut self,
        cell: CellAddress,
        row_span: u32,
        column_span: u32,
    ) -> Result<(), ModelError> {
        self.0.merge_cells(cell, row_span, column_span)
    }

    /// Separates a merged cell and spreads its blocks over the first row.
    pub fn split_cell(&mut self, cell: CellAddress) -> Result<(), ModelError> {
        self.0.split_cell(cell)
    }

    /// Inserts rows with the cells, properties and paragraph marks of an existing row.
    pub fn insert_table_rows(
        &mut self,
        table: ObjectId,
        at: u32,
        count: u32,
        like: u32,
    ) -> Result<(), ModelError> {
        self.0.insert_table_rows(table, at, count, like)
    }

    /// Inserts columns whose cells look like the ones they push aside.
    pub fn insert_table_columns(
        &mut self,
        table: ObjectId,
        at: u32,
        count: u32,
    ) -> Result<(), ModelError> {
        self.0.insert_table_columns(table, at, count)
    }

    /// Deletes rows. A table without rows goes as a whole.
    pub fn delete_table_rows(
        &mut self,
        table: ObjectId,
        at: u32,
        count: u32,
    ) -> Result<(), ModelError> {
        self.0.delete_table_rows(table, at, count)
    }

    /// Deletes columns with every cell they touch. A table without columns goes as a whole.
    pub fn delete_table_columns(
        &mut self,
        table: ObjectId,
        at: u32,
        count: u32,
    ) -> Result<(), ModelError> {
        self.0.delete_table_columns(table, at, count)
    }
}
