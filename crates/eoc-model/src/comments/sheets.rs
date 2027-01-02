use std::collections::BTreeMap;

use crate::{CellKind, ChangeSet, Table};

use super::*;

impl Model {
    pub fn cell_comments(
        &self,
        table: ObjectId,
    ) -> impl Iterator<Item = (CellAddress, CommentId)> + '_ {
        self.comments.sheet_entries(table)
    }
}

impl Comments {
    pub(super) fn sheet_entries(
        &self,
        table: ObjectId,
    ) -> impl Iterator<Item = (CellAddress, CommentId)> + '_ {
        let edge = |n| CellAddress {
            table,
            row: n,
            column: n,
        };
        self.cells
            .range(edge(0)..=edge(u32::MAX))
            .map(|(&at, &id)| (at, id))
    }

    fn copy(&mut self, source: CommentId, to: CellAddress) -> Result<(), ModelError> {
        let visible = self.notes.get(&source).copied();
        if visible.is_none() && !self.cell_threads {
            return Err(ModelError::ReadOnly);
        }
        if self.cells.contains_key(&to) {
            return Err(ModelError::DuplicateCell(to));
        }
        let original = self
            .by_id
            .get(&source)
            .ok_or(ModelError::MissingComment(source))?;
        let id = CommentId(allocate(&NEXT_ID)?);
        let mut copy = original.as_ref().clone();
        copy.target = CommentTarget::Cell(to);
        self.cells.insert(to, id);
        if let Some(visible) = visible {
            self.notes.insert(id, visible);
            let first = self.sources.get(&source).copied().unwrap_or(source);
            self.sources.insert(id, first);
        } else {
            let thread = self.threads.get(&source).cloned().unwrap_or_default();
            self.threads.insert(id, thread);
        }
        self.by_id.insert(id, Arc::new(copy));
        Ok(())
    }

    pub(crate) fn duplicate(
        &mut self,
        source: ObjectId,
        copy: ObjectId,
        worksheet: bool,
    ) -> Result<(), ModelError> {
        if !worksheet {
            return self.check_object(source, None);
        }
        let mut next = self.clone();
        for (at, id) in self.sheet_entries(source) {
            next.copy(id, CellAddress { table: copy, ..at })?;
        }
        *self = next;
        Ok(())
    }
}

impl Transaction<'_> {
    /// Apply the sheet projection and its comment anchors together, including simultaneous swaps.
    pub fn replace_commented_sheets(
        &mut self,
        tables: BTreeMap<ObjectId, Table>,
        changes: &[(CommentId, Option<CellAddress>)],
        copy: bool,
    ) -> Result<(), ModelError> {
        let model = self.model();
        model.check_complete()?;
        let mut next = model.fork();
        for &table in tables.keys() {
            if model.sheet(table).is_none() {
                return Err(ModelError::InvalidLocation);
            }
        }
        // Remove all old keys first so overlapping moves do not depend on traversal order.
        for &(id, target) in changes {
            let root = model.comment(id)?;
            let CommentTarget::Cell(from) = root.target else {
                return Err(ModelError::InvalidLocation);
            };
            if model.sheet(from.table).is_none() || !copy && !tables.contains_key(&from.table) {
                return Err(ModelError::InvalidLocation);
            }
            root.target.check_permission(model)?;
            if !copy && next.comments.cells.remove(&from) != Some(id) {
                return Err(ModelError::DuplicateCell(from));
            }
            if let Some(to) = target {
                let dest = tables.get(&to.table).ok_or(ModelError::InvalidCell(to))?;
                if !dest.is_anchor(to.row, to.column) {
                    return Err(ModelError::InvalidCell(to));
                }
                let Object::Table(source) = model.object(from.table)? else {
                    return Err(ModelError::InvalidCell(from));
                };
                let kind = source.cell_kind(from.row, from.column);
                if kind != dest.cell_kind(to.row, to.column)
                    || kind != CellKind::Formula && !same_input(source, from, dest, to)
                {
                    return Err(ModelError::CommentInUse(id));
                }
            } else if copy || !next.comments.notes.contains_key(&id) && !next.comments.cell_threads
            {
                return Err(ModelError::ReadOnly);
            }
        }
        for &(id, target) in changes {
            let Some(to) = target else {
                next.comments.notes.remove(&id);
                next.comments.threads.remove(&id);
                next.comments.sources.remove(&id);
                next.comments.by_id.remove(&id);
                continue;
            };
            if copy {
                next.comments.copy(id, to)?;
            } else {
                if next.comments.cells.insert(to, id).is_some() {
                    return Err(ModelError::DuplicateCell(to));
                }
                let root = next
                    .comments
                    .by_id
                    .get_mut(&id)
                    .ok_or(ModelError::MissingComment(id))?;
                Arc::make_mut(root).target = CommentTarget::Cell(to);
            }
        }
        // Check new merge anchors and both sets of protections before publishing text splices.
        for (&id, table) in &tables {
            next.replace(id, Object::Table(table.clone()))?;
        }
        model.check_changes(&next, &ChangeSet::between(model, &next))?;
        self.0.comments = next.comments;
        for (id, table) in tables {
            self.replace(id, Object::Table(table))?;
        }
        Ok(())
    }
}

fn same_input(source: &Table, from: CellAddress, dest: &Table, to: CellAddress) -> bool {
    source.value(from.row, from.column) == dest.value(to.row, to.column)
}
