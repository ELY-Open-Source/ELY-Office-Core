//! A block of a text document belongs to the body or to the story of exactly one table cell.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use crate::{CellAddress, Model, ModelError, Object, ObjectId, Table, TableError, Transaction};

const MAX_DEPTH: usize = 16;

/// What holds an object that is not in the body order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Cell(CellAddress),
    Chart(ObjectId),
}

impl Owner {
    pub fn object(self) -> ObjectId {
        match self {
            Self::Cell(cell) => cell.table,
            Self::Chart(chart) => chart,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Index in `Model::order`.
    Body(usize),
    /// Index in the story of a table cell.
    Cell { cell: CellAddress, index: usize },
    /// Data of this chart, which is not part of the visible document.
    ChartData(ObjectId),
}

/// Blocks in reading order. A table comes before the blocks of its cells.
pub struct Walk<'a> {
    model: &'a Model,
    pending: Vec<std::slice::Iter<'a, ObjectId>>,
}

impl Iterator for Walk<'_> {
    type Item = ObjectId;

    fn next(&mut self) -> Option<ObjectId> {
        loop {
            let Some(&id) = self.pending.last_mut()?.next() else {
                self.pending.pop();
                continue;
            };
            if let Ok(Object::Table(table)) = self.model.object(id) {
                let stories = table.stories().rev().map(|(_, story)| story.iter());
                self.pending.extend(stories);
            }
            return Some(id);
        }
    }
}

impl From<TableError> for ModelError {
    fn from(error: TableError) -> Self {
        match error {
            TableError::ResourceLimit | TableError::NestingLimit => Self::ResourceLimit,
            _ => Self::InvalidLocation,
        }
    }
}

impl Model {
    /// Every block of the body and of all table cells, at any depth.
    pub fn walk(&self) -> Walk<'_> {
        self.walk_from(self.order())
    }

    fn walk_from<'a>(&'a self, roots: &'a [ObjectId]) -> Walk<'a> {
        Walk {
            model: self,
            pending: vec![roots.iter()],
        }
    }

    /// The cell that holds this block directly.
    pub fn cell_of(&self, id: ObjectId) -> Option<CellAddress> {
        match self.owners.get(&id) {
            Some(&Owner::Cell(cell)) => Some(cell),
            _ => None,
        }
    }

    pub fn story(&self, cell: CellAddress) -> Result<&[ObjectId], ModelError> {
        crate::EditTarget::Cell(cell).check(self)?;
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        Ok(table.story(cell.row, cell.column))
    }

    pub fn place(&self, id: ObjectId) -> Result<Place, ModelError> {
        let missing = ModelError::MissingObject(id);
        let cell = match self.owners.get(&id) {
            None => return self.order.index_of(&id).map(Place::Body).ok_or(missing),
            Some(&Owner::Chart(chart)) => return Ok(Place::ChartData(chart)),
            Some(&Owner::Cell(cell)) => cell,
        };
        let index = self.story(cell)?.iter().position(|&key| key == id);
        Ok(Place::Cell {
            cell,
            index: index.ok_or(missing)?,
        })
    }

    /// The blocks of the same cell, or the whole body.
    pub(crate) fn siblings(&self, id: ObjectId) -> Result<&[ObjectId], ModelError> {
        match self.cell_of(id) {
            Some(cell) => self.story(cell),
            None => Ok(self.order()),
        }
    }

    fn table_mut(&mut self, id: ObjectId) -> Result<&mut Table, ModelError> {
        let entry = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        match Arc::make_mut(&mut entry.object) {
            Object::Table(table) => Ok(table),
            _ => Err(ModelError::InvalidLocation),
        }
    }

    fn document_table(&self, id: ObjectId) -> Result<&Table, ModelError> {
        match self.object(id)? {
            Object::Table(table)
                if self.slide_of(id)?.is_none()
                    && self.sheet(id).is_none()
                    && !matches!(self.owners.get(&id), Some(Owner::Chart(_))) =>
            {
                Ok(table)
            }
            _ => Err(ModelError::InvalidLocation),
        }
    }

    /// Number of tables around the blocks of this table, itself included.
    fn table_depth(&self, mut table: ObjectId) -> usize {
        let mut depth = 1;
        while let Some(cell) = self.cell_of(table) {
            depth += 1;
            table = cell.table;
        }
        depth
    }

    fn attach(&mut self, cell: CellAddress, index: usize, id: ObjectId) -> Result<(), ModelError> {
        let table = self.table_mut(cell.table)?;
        table.story_mut(cell.row, cell.column).insert(index, id);
        self.owners.insert(id, Owner::Cell(cell));
        Ok(())
    }

    fn push_block(&mut self, cell: CellAddress, object: Object) -> Result<ObjectId, ModelError> {
        let id = self.create(object, None)?;
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        let end = table.story(cell.row, cell.column).len();
        self.attach(cell, end, id)?;
        Ok(id)
    }

    /// The length of a story that can take blocks. Plain cell text has to become blocks first.
    fn open_story(&self, cell: CellAddress) -> Result<usize, ModelError> {
        let invalid = ModelError::InvalidCell(cell);
        let table = self.document_table(cell.table)?;
        if !table.is_anchor(cell.row, cell.column) || !table.takes_story(cell.row, cell.column) {
            return Err(invalid);
        }
        Ok(table.story(cell.row, cell.column).len())
    }

    /// A table with blocks in any cell needs at least one in every cell when the edit ends.
    pub fn insert_in_cell(
        &mut self,
        cell: CellAddress,
        index: usize,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        let len = self.open_story(cell)?;
        if index > len {
            return Err(ModelError::InvalidPosition { index, len });
        }
        if let Object::Table(table) = &object
            && self.table_depth(cell.table) + table.nesting() > MAX_DEPTH
        {
            return Err(ModelError::ResourceLimit);
        }
        let id = self.create(object, None)?;
        self.attach(cell, index, id)?;
        Ok(id)
    }

    /// Turns the text and nested tables of plain cells into blocks. Other tables stay as they are.
    pub fn adopt_cells(&mut self, id: ObjectId) -> Result<(), ModelError> {
        if self.document_table(id)?.has_stories() {
            return Ok(());
        }
        self.comments.check_object(id, None)?;
        let mut next = self.fork();
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            next.adopt(id, &mut pending)?;
        }
        *self = next;
        Ok(())
    }

    fn adopt(&mut self, id: ObjectId, pending: &mut Vec<ObjectId>) -> Result<(), ModelError> {
        let before = self.fork();
        let source = before.document_table(id)?;
        let anchors = source.anchors()?;
        let mut plain = source.clone();
        let mut nested = plain.take_content()?;
        self.replace(id, Object::Table(plain))?;
        for (row, column) in anchors {
            let cell = CellAddress {
                table: id,
                row,
                column,
            };
            let old = source.cell(row, column);
            let text = old.map_or("", |cell| cell.text.as_str());
            let tables = nested.remove(&(row, column)).unwrap_or_default();
            let mut tables = tables.into_iter().peekable();
            let mut start = 0;
            for (index, line) in text.split('\n').enumerate() {
                while let Some((_, child)) = tables.next_if(|(at, _)| *at as usize <= index) {
                    pending.push(self.push_block(cell, Object::Table(child))?);
                }
                let block = self.push_block(cell, Object::Paragraph(line.into()))?;
                if let Some(style) = old.and_then(|cell| cell.style) {
                    self.set_style(block, Some(style))?;
                }
                let bytes = start..start + line.len();
                self.copy_cell_fonts(&before, cell, &bytes, block)?;
                start = bytes.end + 1;
            }
            if tables.peek().is_some() {
                for (_, child) in tables {
                    pending.push(self.push_block(cell, Object::Table(child))?);
                }
                self.push_block(cell, Object::Paragraph(String::new()))?;
            }
        }
        Ok(())
    }

    /// A replaced table keeps exactly the blocks it had, in any of its cells.
    pub(crate) fn check_stories(
        &self,
        id: Option<ObjectId>,
        object: &Object,
    ) -> Result<(), ModelError> {
        let new = match object {
            Object::Table(table) => Some(table),
            _ => None,
        };
        let Some(id) = id else {
            return match new {
                Some(table) if table.has_stories() => Err(ModelError::InvalidLocation),
                _ => Ok(()),
            };
        };
        let old = match self.object(id)? {
            Object::Table(table) => Some(table),
            _ => None,
        };
        let same = |a: &Table, b: &Table| match (a.document_layout(), b.document_layout()) {
            (Some(a), Some(b)) => std::ptr::eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if old
            .zip(new)
            .map_or(old.is_none() && new.is_none(), |(a, b)| same(a, b))
        {
            return Ok(());
        }
        let lost = |(row, column)| {
            ModelError::CellContent(CellAddress {
                table: id,
                row,
                column,
            })
        };
        let mut found = BTreeSet::new();
        for (at, story) in new.into_iter().flat_map(Table::stories) {
            for &block in story {
                if self.cell_of(block).is_none_or(|cell| cell.table != id) || !found.insert(block) {
                    return Err(lost(at));
                }
            }
        }
        for (at, story) in old.into_iter().flat_map(Table::stories) {
            if story.iter().any(|block| !found.contains(block)) {
                return Err(lost(at));
            }
        }
        Ok(())
    }

    /// The blocks whose cell has another address in the new version of their table.
    pub(crate) fn moved_blocks(
        &self,
        id: ObjectId,
        object: &Object,
    ) -> Vec<(ObjectId, CellAddress)> {
        let Object::Table(table) = object else {
            return Vec::new();
        };
        let mut moved = Vec::new();
        for ((row, column), story) in table.stories() {
            let cell = CellAddress {
                table: id,
                row,
                column,
            };
            let changed = |block: &&ObjectId| self.cell_of(**block) != Some(cell);
            moved.extend(story.iter().filter(changed).map(|&block| (block, cell)));
        }
        moved
    }

    pub(crate) fn check_cells(&self, id: ObjectId) -> Result<(), ModelError> {
        let Object::Table(table) = self.object(id)? else {
            return Ok(());
        };
        if self.cell_of(id).is_some() && self.table_depth(id) + table.nesting() > MAX_DEPTH + 1 {
            return Err(ModelError::ResourceLimit);
        }
        if !table.has_stories() {
            return Ok(());
        }
        for (row, column) in table.anchors()? {
            self.check_cell_end(CellAddress {
                table: id,
                row,
                column,
            })?;
        }
        Ok(())
    }

    /// A lone picture or equation stands for the paragraph around it, so only a table cannot be last.
    pub(crate) fn check_cell_end(&self, cell: CellAddress) -> Result<(), ModelError> {
        let refused = ModelError::CellContent(cell);
        let Some(&last) = self.story(cell)?.last() else {
            return Err(refused);
        };
        match self.object(last)? {
            Object::Table(_) => Err(refused),
            _ => Ok(()),
        }
    }

    /// Deletes blocks that are out of every list already, with everything inside them.
    fn discard(&mut self, roots: &[ObjectId]) -> Result<(), ModelError> {
        let mut all: Vec<_> = self.walk_from(roots).collect();
        let data: Vec<_> = all
            .iter()
            .filter_map(|&id| self.chart_data_table(id))
            .collect();
        all.extend(data);
        let inside: BTreeSet<_> = all.iter().copied().collect();
        for &id in &all {
            if let Some(source) = self.dependents(id)?.find(|key| !inside.contains(key)) {
                return Err(ModelError::ObjectInUse { target: id, source });
            }
        }
        // A picture leaves before the paragraph that holds its anchor.
        all.sort_by_key(|id| self.objects[id].picture_anchor.is_none());
        for id in all {
            self.detach(id)?;
            self.owners.remove(&id);
            self.chart_tables.remove(&id);
        }
        Ok(())
    }

    /// Removes a block of a cell, or a table together with its cells.
    pub(crate) fn remove_tree(&mut self, id: ObjectId) -> Result<Object, ModelError> {
        let mut next = self.fork();
        let object = self.object(id)?.clone();
        match next.place(id)? {
            Place::Body(index) => {
                next.edit_order().remove(index);
            }
            Place::Cell { cell, index } => {
                let story = next.table_mut(cell.table)?.story_mut(cell.row, cell.column);
                if story.len() == 1 {
                    return Err(ModelError::CellContent(cell));
                }
                story.remove(index);
            }
            Place::ChartData(source) => {
                return Err(ModelError::ObjectInUse { target: id, source });
            }
        }
        next.discard(&[id])?;
        *self = next;
        Ok(object)
    }

    /// Applies a change of rows, columns or merged cells. The blocks of deleted cells go with them.
    pub fn edit_table(
        &mut self,
        id: ObjectId,
        edit: impl FnOnce(&mut Table) -> Result<(), TableError>,
    ) -> Result<(), ModelError> {
        let Object::Table(old) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let mut table = old.clone();
        edit(&mut table)?;
        if !old.has_stories() {
            return self.replace(id, Object::Table(table));
        }
        let kept: BTreeSet<_> = table
            .stories()
            .flat_map(|(_, story)| story.iter().copied())
            .collect();
        let mut next = self.fork();
        let mut gone = Vec::new();
        for ((row, column), story) in old.stories() {
            let before = gone.len();
            gone.extend(story.iter().copied().filter(|id| !kept.contains(id)));
            if gone.len() > before {
                let story = next.table_mut(id)?.story_mut(row, column);
                story.retain(|id| kept.contains(id));
            }
        }
        next.discard(&gone)?;
        next.replace(id, Object::Table(table))?;
        let Object::Table(table) = next.object(id)? else {
            return Err(ModelError::InternalError);
        };
        let mut anchors = table.anchors()?;
        anchors.retain(|&(row, column)| table.story(row, column).is_empty());
        for (row, column) in anchors {
            let cell = CellAddress {
                table: id,
                row,
                column,
            };
            next.push_block(cell, Object::Paragraph(String::new()))?;
        }
        *self = next;
        Ok(())
    }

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

    /// Joins the stories in reading order. A cell with only an empty paragraph adds nothing.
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
        let mut blank = BTreeSet::new();
        for ((row, column), story) in table.stories() {
            if rows.contains(&row)
                && columns.contains(&column)
                && let &[only] = story
                && self.is_blank(only)?
            {
                blank.insert(only);
            }
        }
        self.edit_table(cell.table, |table| {
            table.merge(cell.row, cell.column, row_span, column_span)?;
            if !table.story(cell.row, cell.column).is_empty() {
                let story = table.story_mut(cell.row, cell.column);
                if story.iter().all(|id| blank.contains(id)) {
                    story.truncate(1);
                } else {
                    story.retain(|id| !blank.contains(id));
                }
            }
            Ok(())
        })
    }

    /// The block and the pictures anchored in it that follow directly.
    fn group(&self, id: ObjectId, siblings: &[ObjectId], index: usize) -> Range<usize> {
        let follows = |next: &&ObjectId| {
            let anchor = self.objects[*next].picture_anchor;
            anchor.is_some_and(|(owner, _)| owner == id)
        };
        let count = siblings[index + 1..].iter().take_while(follows).count();
        index..index + 1 + count
    }

    /// Moves a block between the body and cells. The index counts without the moved blocks.
    pub fn move_block(&mut self, id: ObjectId, to: Place) -> Result<(), ModelError> {
        let from = self.place(id)?;
        if matches!(from, Place::ChartData(_)) || matches!(to, Place::ChartData(_)) {
            return Err(ModelError::InvalidLocation);
        }
        if let (Place::Body(_), Place::Body(index)) = (from, to) {
            return self.move_to(id, index);
        }
        if self.slide_of(id)?.is_some() || self.sheet(id).is_some() {
            return Err(ModelError::InvalidLocation);
        }
        if matches!(to, Place::Cell { .. })
            && matches!(self.object(id)?, Object::Paragraph(_))
            && self.paragraph_properties(id)?.section.is_some()
        {
            return Err(ModelError::InvalidLocation);
        }
        if let Place::Cell { cell, .. } = to {
            let mut outer = Some(cell);
            while let Some(cell) = outer {
                if cell.table == id {
                    return Err(ModelError::SelfReference(id));
                }
                outer = self.cell_of(cell.table);
            }
        }
        let mut next = self.fork();
        let moving = match from {
            Place::Body(index) => {
                let range = self.group(id, self.order(), index);
                let order = next.edit_order();
                range
                    .clone()
                    .map(|_| order.remove(range.start))
                    .collect::<Vec<_>>()
            }
            Place::Cell { cell, index } => {
                let range = self.group(id, self.story(cell)?, index);
                let story = next.table_mut(cell.table)?.story_mut(cell.row, cell.column);
                if story.len() == range.len() {
                    let inside = matches!(to, Place::Cell { cell: target, .. } if target == cell);
                    return if inside {
                        Ok(())
                    } else {
                        Err(ModelError::CellContent(cell))
                    };
                }
                story.drain(range).collect()
            }
            Place::ChartData(_) => return Err(ModelError::InvalidLocation),
        };
        let (index, len) = match to {
            Place::Body(index) => (index, next.order.len()),
            Place::Cell { cell, index } => (index, next.open_story(cell)?),
            Place::ChartData(_) => return Err(ModelError::InvalidLocation),
        };
        if index > len {
            return Err(ModelError::InvalidPosition { index, len });
        }
        for (offset, block) in moving.into_iter().enumerate() {
            match to {
                Place::Body(_) => {
                    next.owners.remove(&block);
                    next.edit_order().insert(index + offset, block);
                }
                Place::Cell { cell, .. } => next.attach(cell, index + offset, block)?,
                Place::ChartData(_) => return Err(ModelError::InvalidLocation),
            }
        }
        for block in next.walk_from(&[id]) {
            if matches!(next.object(block)?, Object::Table(_))
                && next.table_depth(block) > MAX_DEPTH
            {
                return Err(ModelError::ResourceLimit);
            }
        }
        *self = next;
        Ok(())
    }

    /// The table outside the visible document that holds the data of this chart.
    pub fn chart_data_table(&self, chart: ObjectId) -> Option<ObjectId> {
        self.chart_tables.get(&chart).copied()
    }

    /// Takes a table of the body out of the visible document and gives it to the chart that reads it.
    pub fn own_chart_data(&mut self, chart: ObjectId, table: ObjectId) -> Result<(), ModelError> {
        let reads = matches!(self.object(chart)?, Object::Chart(_))
            && self.object(chart)?.relations().any(|r| r.target() == table);
        if !reads || self.slide_of(chart)?.is_some() || self.document_table(table)?.has_stories() {
            return Err(ModelError::InvalidLocation);
        }
        let Place::Body(index) = self.place(table)? else {
            return Err(ModelError::InvalidLocation);
        };
        if let Some(source) = self.dependents(table)?.find(|&id| id != chart) {
            return Err(ModelError::ObjectInUse {
                target: table,
                source,
            });
        }
        if let Some(target) = self.chart_data_table(chart) {
            return Err(ModelError::ObjectInUse {
                target,
                source: chart,
            });
        }
        self.edit_order().remove(index);
        self.hold_chart_data(chart, table);
        Ok(())
    }

    fn hold_chart_data(&mut self, chart: ObjectId, table: ObjectId) {
        self.owners.insert(table, Owner::Chart(chart));
        self.chart_tables.insert(chart, table);
    }

    /// Only its owner reads a data table, and an owner stays a chart.
    pub(crate) fn check_chart_tables(
        &self,
        id: Option<ObjectId>,
        object: &Object,
    ) -> Result<(), ModelError> {
        if self.chart_tables.is_empty() {
            return Ok(());
        }
        for link in object.relations() {
            if let Some(&Owner::Chart(owner)) = self.owners.get(&link.target())
                && Some(owner) != id
            {
                return Err(ModelError::WrongTarget(link));
            }
        }
        if let Some(id) = id
            && !matches!(object, Object::Chart(_))
            && self.chart_data_table(id).is_some()
        {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }

    fn copy_chart_data(&mut self, from: ObjectId, to: ObjectId) -> Result<(), ModelError> {
        let Some(old) = self.chart_data_table(from) else {
            return Ok(());
        };
        let table = self.duplicate_entry(old, false)?;
        let entry = self
            .objects
            .get_mut(&to)
            .ok_or(ModelError::MissingObject(to))?;
        let Object::Chart(chart) = Arc::make_mut(&mut entry.object) else {
            return Err(ModelError::InternalError);
        };
        for series in &mut chart.series {
            let ranges = [Some(&mut series.values), series.categories.as_mut()];
            let ranges = ranges.into_iter().flatten().map(|range| &mut range.table);
            let name = series.name_cell.as_mut().map(|cell| &mut cell.table);
            for target in ranges.chain(name).filter(|target| **target == old) {
                *target = table;
            }
        }
        self.incoming.remove(&(old, to));
        self.incoming.insert((table, to));
        self.hold_chart_data(to, table);
        Ok(())
    }

    /// Copies a block with the blocks in its cells and the data of charts to the end of the body.
    pub(crate) fn duplicate_tree(&mut self, id: ObjectId) -> Result<ObjectId, ModelError> {
        let mut next = self.fork();
        let copy = next.duplicate_entry(id, true)?;
        let mut made = BTreeMap::new();
        let mut pending = vec![(id, copy)];
        while let Some((from, to)) = pending.pop() {
            next.copy_chart_data(from, to)?;
            let Object::Table(table) = self.object(from)? else {
                continue;
            };
            for ((row, column), story) in table.stories() {
                let cell = CellAddress {
                    table: to,
                    row,
                    column,
                };
                for (index, &block) in story.iter().enumerate() {
                    let copy = next.duplicate_entry(block, false)?;
                    next.attach(cell, index, copy)?;
                    made.insert(block, copy);
                    pending.push((block, copy));
                }
            }
        }
        for &copy in made.values() {
            let Some((owner, byte)) = next.objects[&copy].picture_anchor else {
                continue;
            };
            if let Some(&paragraph) = made.get(&owner) {
                next.objects
                    .get_mut(&copy)
                    .ok_or(ModelError::MissingObject(copy))?
                    .picture_anchor = Some((paragraph, byte));
                next.incoming.remove(&(owner, copy));
                next.incoming.insert((paragraph, copy));
            }
        }
        *self = next;
        Ok(copy)
    }
}

impl Transaction<'_> {
    /// A table with blocks in any cell needs at least one in every cell when the edit ends.
    pub fn insert_in_cell(
        &mut self,
        cell: CellAddress,
        index: usize,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        self.0.insert_in_cell(cell, index, object)
    }

    /// Turns the text and nested tables of plain cells into blocks. Other tables stay as they are.
    pub fn adopt_cells(&mut self, table: ObjectId) -> Result<(), ModelError> {
        self.0.adopt_cells(table)
    }

    /// Applies a change of rows, columns or merged cells. The blocks of deleted cells go with them.
    pub fn edit_table(
        &mut self,
        table: ObjectId,
        edit: impl FnOnce(&mut Table) -> Result<(), TableError>,
    ) -> Result<(), ModelError> {
        self.0.edit_table(table, edit)
    }

    /// Joins the stories in reading order. A cell with only an empty paragraph adds nothing.
    pub fn merge_cells(
        &mut self,
        cell: CellAddress,
        row_span: u32,
        column_span: u32,
    ) -> Result<(), ModelError> {
        self.0.merge_cells(cell, row_span, column_span)
    }

    /// Moves a block between the body and cells. The index counts without the moved blocks.
    pub fn move_block(&mut self, id: ObjectId, to: Place) -> Result<(), ModelError> {
        self.0.move_block(id, to)
    }

    /// Takes a table of the body out of the visible document and gives it to the chart that reads it.
    pub fn own_chart_data(&mut self, chart: ObjectId, table: ObjectId) -> Result<(), ModelError> {
        self.0.own_chart_data(chart, table)
    }
}
