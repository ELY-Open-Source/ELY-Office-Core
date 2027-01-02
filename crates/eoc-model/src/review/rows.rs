//! Changes that cover the last paragraph end of a cell. A row goes when all of its cells lose that.

use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::ops::Bound::{Excluded, Unbounded};

use super::track::sequence;
use super::{RevisionId, install, review_end};
use crate::{
    Capability, EditTarget, Model, ModelError, Object, ObjectId, ReferenceKind, Table, Transaction,
};

impl Model {
    /// The paragraph beside this one in reading order, also in the next cell of the same table.
    pub(super) fn paragraph_near(
        &self,
        id: ObjectId,
        forward: bool,
    ) -> Result<Option<ObjectId>, ModelError> {
        let Some(cell) = self
            .cell_of(id)
            .filter(|_| self.beside(id, forward) == Ok(None))
        else {
            return self.paragraph_beside(id, forward);
        };
        let at = (cell.row, cell.column);
        let layout = self.document_table(cell.table)?.document_layout();
        let cells = layout.map(|layout| &layout.cells);
        let mut stories = cells.into_iter().flat_map(|cells| {
            let (before, after) = match forward {
                true => (None, Some(cells.range((Excluded(at), Unbounded)))),
                false => (Some(cells.range(..at).rev()), None),
            };
            let all = before
                .into_iter()
                .flatten()
                .chain(after.into_iter().flatten());
            all.map(|(_, cell)| &cell.story)
        });
        let Some(story) = stories.find(|story| !story.is_empty()) else {
            return Ok(None);
        };
        let stands = |id: &&ObjectId| {
            let entry = self.entry(**id);
            entry.is_ok_and(|entry| entry.picture_anchor.is_none())
        };
        let near = match forward {
            true => story.iter().find(stands),
            false => story.iter().rev().find(stands),
        };
        let text = |id: &ObjectId| matches!(self.object(*id), Ok(Object::Paragraph(_)));
        Ok(near.copied().filter(text))
    }

    /// Whether the last paragraph end of a cell is the one of this paragraph.
    pub(super) fn ends_cell(&self, id: ObjectId) -> Result<bool, ModelError> {
        Ok(self.cell_of(id).is_some() && self.beside(id, true)?.is_none())
    }

    /// The paragraph that the text of a cell runs on into when the last end of the cell goes: in the
    /// next cell, in the next row or behind the table. None when that is not possible.
    pub(super) fn behind_cell(&self, id: ObjectId) -> Result<Option<ObjectId>, ModelError> {
        let Some(cell) = self.cell_of(id) else {
            return Ok(None);
        };
        let table = self.document_table(cell.table)?;
        let cells = table.row_cells(cell.row);
        if span(table, (cell.row, cell.column)).len() > 1
            || cells.len() > 1 && !table.can_delete_cell(cell.row, cell.column)
            || cells.len() == 1 && cells[0].0 != cell.row
        {
            return Ok(None);
        }
        // Changes that were not read may take the whole row away.
        for &(row, column) in &cells {
            if let Some(&last) = table.story(row, column).last()
                && self.capability(last)? != Capability::Editable
            {
                return Ok(None);
            }
        }
        let layout = table.document_layout().map(|layout| &layout.cells);
        let mut later = layout.into_iter().flat_map(|cells| {
            let at = (cell.row, cell.column);
            cells
                .range((Excluded(at), Unbounded))
                .map(|(_, c)| &c.story)
        });
        let next = match later.find(|story| !story.is_empty()) {
            Some(story) => story.first().copied(),
            None => self.beside(cell.table, true)?,
        };
        Ok(next.filter(|&id| matches!(self.object(id), Ok(Object::Paragraph(_)))))
    }

    /// Cells whose text ran on into another cell or behind the table since then. Each pair holds the
    /// last paragraph of the cell and the one that it was joined with.
    pub fn cells_left_in(&self, after: &Self) -> Result<Vec<(ObjectId, ObjectId)>, ModelError> {
        let mut found = Vec::new();
        for id in after.walk() {
            let mut last = id;
            for piece in after.joined_paragraphs(id)? {
                if self.entry(last).is_err() {
                    break;
                }
                if self.entry(piece.id).is_err() {
                    continue;
                }
                let inside = self.cell_of(last);
                if inside.is_some() && inside != self.cell_of(piece.id) {
                    found.push((last, piece.id));
                }
                last = piece.id;
            }
        }
        let order: Vec<_> = self.walk().collect();
        found.sort_by_key(|(last, _)| order.iter().position(|id| id == last));
        found.reverse();
        Ok(found)
    }

    /// This state after the text of a cell ran on, before its last paragraph was joined.
    pub fn without_cell_of(&self, id: ObjectId) -> Result<Self, ModelError> {
        let mut model = self.fork();
        model.change(|tx| tx.leave_cell(id).map(drop))?;
        Ok(model)
    }

    /// Rows that go as a whole with a decision, from the last to the first of each table.
    pub(super) fn closing_rows(
        &self,
        changed: &[ObjectId],
        accept: bool,
        chosen: &impl Fn(RevisionId) -> bool,
    ) -> Result<Vec<(ObjectId, u32)>, ModelError> {
        let mut tables = BTreeMap::<ObjectId, BTreeSet<u32>>::new();
        for &id in changed {
            if let Some(cell) = self.cell_of(id)
                && self.ends_cell(id)?
                && sequence(self, id)?.decide(accept, chosen)
            {
                let rows = tables.entry(cell.table).or_default();
                rows.extend(span(
                    self.document_table(cell.table)?,
                    (cell.row, cell.column),
                ));
            }
        }
        let mut closing = Vec::new();
        for (id, mut rows) in tables {
            let table = self.document_table(id)?;
            let cells = |row: u32| table.row_cells(row);
            let mut known = BTreeMap::new();
            for at in rows.iter().flat_map(|&row| cells(row)) {
                if let btree_map::Entry::Vacant(cell) = known.entry(at) {
                    cell.insert(self.empties(table.story(at.0, at.1), accept, chosen)?);
                }
            }
            loop {
                let count = rows.len();
                // A cell over several rows goes only with all of them.
                let goes = |at: &(u32, u32)| {
                    known.get(at) == Some(&true) && span(table, *at).all(|row| rows.contains(&row))
                };
                let kept = rows.iter().filter(|&&row| cells(row).iter().all(goes));
                rows = kept.copied().collect();
                if rows.len() == count {
                    break;
                }
            }
            closing.extend(rows.into_iter().rev().map(|row| (id, row)));
        }
        Ok(closing)
    }

    /// Paragraphs whose inserted end Word does not look at, because another cell of the row has none.
    pub(super) fn loose_ends(&self, ids: &[ObjectId]) -> Result<BTreeSet<ObjectId>, ModelError> {
        let mut loose = BTreeSet::new();
        for &id in ids {
            let Some(cell) = self.cell_of(id).filter(|_| self.ends_cell(id) == Ok(true)) else {
                continue;
            };
            let table = self.document_table(cell.table)?;
            for (row, column) in table.row_cells(cell.row) {
                let last = table.story(row, column).last();
                let revisions = last.and_then(|&last| self.revisions(last).ok());
                if revisions.is_none_or(|all| review_end(all).inserted.is_none()) {
                    loose.insert(id);
                }
            }
        }
        Ok(loose)
    }

    /// Everything that stands in the cells of a row.
    pub(super) fn row_blocks(
        &self,
        table: ObjectId,
        row: u32,
    ) -> Result<Vec<ObjectId>, ModelError> {
        let stories = self.document_table(table)?.stories();
        let stories = stories.filter(|((at, _), _)| *at == row);
        Ok(stories.flat_map(|(_, story)| story).copied().collect())
    }

    /// A row with protected text cannot go.
    pub(super) fn check_row(&self, table: ObjectId, row: u32) -> Result<(), ModelError> {
        for id in self.row_blocks(table, row)? {
            if self.capability(id)? == Capability::ReadOnly {
                self.check_edit_target(EditTarget::Object(id))?;
            }
        }
        Ok(())
    }

    /// Whether a decision takes all text and all paragraph ends of a cell away.
    fn empties(
        &self,
        story: &[ObjectId],
        accept: bool,
        chosen: &impl Fn(RevisionId) -> bool,
    ) -> Result<bool, ModelError> {
        for &id in story {
            if !matches!(self.object(id)?, Object::Paragraph(_)) {
                return Ok(false);
            }
            let mut sequence = sequence(self, id)?;
            let marks = &self.paragraph_properties(id)?.references;
            let note = |kind: &ReferenceKind| {
                matches!(kind, ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_))
            };
            if !sequence.decide(accept, chosen)
                || !sequence.is_blank()
                || marks.iter().any(|mark| note(&mark.kind))
            {
                return Ok(false);
            }
        }
        Ok(!story.is_empty())
    }

    /// Rows with open changes that went since then, from the last to the first of each table, where
    /// nothing else of its grid is different. A table that went has lost all of them.
    pub fn rows_gone_in(&self, after: &Self) -> Result<Vec<(ObjectId, Vec<u32>)>, ModelError> {
        let mut result = Vec::new();
        for id in self.walk() {
            let Object::Table(old) = self.object(id)? else {
                continue;
            };
            let left = match after.object(id) {
                Ok(Object::Table(new)) if new.columns() == old.columns() => new.rows(),
                Ok(_) => continue,
                Err(_) => 0,
            };
            if left >= old.rows() || !old.has_stories() {
                continue;
            }
            let text = |id: ObjectId| matches!(self.object(id), Ok(Object::Paragraph(_)));
            let gone = |&(row, column): &(u32, u32)| {
                let mut story = old.story(row, column).iter();
                span(old, (row, column)).len() == 1
                    && story.all(|&id| text(id) && after.entry(id).is_err())
            };
            let open = |row: &u32| {
                let cells = old.row_cells(*row).into_iter();
                let mut ids = cells.flat_map(|(row, column)| old.story(row, column));
                ids.any(|&id| self.revisions(id).is_ok_and(|changes| !changes.is_empty()))
            };
            let rows = (0..old.rows()).rev();
            let rows: Vec<_> = rows
                .filter(|&row| {
                    let cells = old.row_cells(row);
                    !cells.is_empty() && cells.iter().all(|at| at.0 == row && gone(at))
                })
                .collect();
            if rows.len() == (old.rows() - left) as usize && rows.iter().any(open) {
                result.push((id, rows));
            }
        }
        Ok(result)
    }

    /// This state without the rows that `rows_gone_in` found.
    pub fn without_rows(&self, gone: &[(ObjectId, Vec<u32>)]) -> Result<Self, ModelError> {
        let mut model = self.fork();
        for (table, rows) in gone {
            for &row in rows {
                model.change(|tx| tx.close_row(*table, row))?;
            }
        }
        Ok(model)
    }
}

impl Transaction<'_> {
    /// Moves everything in the cell of this paragraph in front of what follows, and takes the cell
    /// away. Returns the paragraph that follows now.
    pub(super) fn leave_cell(&mut self, id: ObjectId) -> Result<ObjectId, ModelError> {
        let model = self.model();
        let next = model.behind_cell(id)?.ok_or(ModelError::InvalidLocation)?;
        let cell = model.cell_of(id).ok_or(ModelError::InvalidLocation)?;
        let alone = model.document_table(cell.table)?.row_cells(cell.row).len() == 1;
        let blocks = model.story(cell)?.to_vec();
        // A cell is never without a paragraph, also not before it goes.
        self.insert_in_cell(cell, blocks.len(), Object::Paragraph(String::new()))?;
        for block in blocks {
            let anchored = self.model().picture_anchor(block)?.is_some();
            if !anchored || self.model().cell_of(block) == Some(cell) {
                let place = self.model().place(next)?;
                self.move_block(block, place)?;
            }
        }
        if alone {
            self.delete_table_rows(cell.table, cell.row, 1)?;
        } else {
            self.edit_table(cell.table, |table| {
                table.delete_block_cell(cell.row, cell.column)
            })?;
        }
        Ok(next)
    }

    /// Takes a row away with its comments, and the table with its last row.
    pub(super) fn close_row(&mut self, table: ObjectId, row: u32) -> Result<(), ModelError> {
        for id in self.model().row_blocks(table, row)? {
            // What was open on this text went with the decision about the row.
            if matches!(self.model().object(id)?, Object::Paragraph(_)) {
                install(self.0, id, Vec::new())?;
            }
            let comments: Vec<_> = self.0.comments.paragraph_comments(id).collect();
            for comment in comments {
                self.remove_comment(comment)?;
            }
        }
        self.delete_table_rows(table, row, 1)
    }
}

fn span(table: &Table, (row, column): (u32, u32)) -> std::ops::Range<u32> {
    row..row + table.cell(row, column).map_or(1, |cell| cell.row_span)
}
