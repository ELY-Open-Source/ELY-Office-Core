//! A block of a text document belongs to the body or to exactly one story outside of it.
mod cells;
mod plain;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use crate::{
    CellAddress, CellDirection, CellLayout, Format, Model, ModelError, Object, ObjectId,
    ParagraphFlow, ParagraphFormat, ParagraphProperties, RunningPages, Table, TableError,
    TextFormat, Transaction,
};

const MAX_DEPTH: usize = 16;

/// A list of blocks outside of the body order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoryId {
    Cell(CellAddress),
    /// A header or footer of the section that this paragraph opens. The plain runs of the section stay beside it.
    Header {
        section: ObjectId,
        footer: bool,
        pages: RunningPages,
    },
    /// The text of this box.
    Box(ObjectId),
}

impl StoryId {
    /// The object that the story is a part of.
    pub fn holder(self) -> ObjectId {
        match self {
            Self::Cell(cell) => cell.table,
            Self::Header { section, .. } => section,
            Self::Box(frame) => frame,
        }
    }

    /// Why this story cannot lose its last block.
    fn emptied(self) -> ModelError {
        match self {
            Self::Cell(cell) => ModelError::CellContent(cell),
            Self::Header { .. } | Self::Box(_) => ModelError::InvalidLocation,
        }
    }
}

impl From<CellAddress> for StoryId {
    fn from(cell: CellAddress) -> Self {
        Self::Cell(cell)
    }
}

/// What holds an object that is not in the body order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    Story(StoryId),
    Chart(ObjectId),
}

impl Owner {
    pub fn object(self) -> ObjectId {
        match self {
            Self::Story(story) => story.holder(),
            Self::Chart(chart) => chart,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Index in `Model::order`.
    Body(usize),
    /// Index in a story outside of the body.
    Story { story: StoryId, index: usize },
    /// Data of this chart, which is not part of the visible document.
    ChartData(ObjectId),
}

/// Blocks in reading order. A table or a box comes before the blocks in it.
pub struct Walk<'a> {
    model: &'a Model,
    pending: Vec<std::slice::Iter<'a, ObjectId>>,
    /// Whether boxes are visited with what is in them.
    frames: bool,
}

impl Walk<'_> {
    /// Passes over the boxes and what is in them.
    pub fn without_boxes(self) -> Self {
        Self {
            frames: false,
            ..self
        }
    }
}

impl Iterator for Walk<'_> {
    type Item = ObjectId;

    fn next(&mut self) -> Option<ObjectId> {
        loop {
            let Some(&id) = self.pending.last_mut()?.next() else {
                self.pending.pop();
                continue;
            };
            match self.model.object(id) {
                Ok(Object::Table(table)) => {
                    let stories = table.stories().rev().map(|(_, story)| story.iter());
                    self.pending.extend(stories);
                }
                Ok(object) => {
                    if let Some(frame) = object.story_box() {
                        if !self.frames {
                            continue;
                        }
                        self.pending.push(frame.blocks.iter());
                    }
                }
                Err(_) => {}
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
    /// Every block of the body and of all table cells and boxes, at any depth.
    pub fn walk(&self) -> Walk<'_> {
        self.walk_from(self.order())
    }

    /// These blocks and everything in their tables and boxes.
    pub fn walk_blocks<'a>(&'a self, roots: &'a [ObjectId]) -> Walk<'a> {
        self.walk_from(roots)
    }

    pub(crate) fn walk_from<'a>(&'a self, roots: &'a [ObjectId]) -> Walk<'a> {
        Walk {
            model: self,
            pending: vec![roots.iter()],
            frames: true,
        }
    }

    /// The blocks of the text itself and of its tables, without the boxes that stand beside it.
    pub fn walk_text(&self) -> Walk<'_> {
        self.walk().without_boxes()
    }

    /// The story outside of the body that holds this block directly.
    pub fn story_of(&self, id: ObjectId) -> Option<StoryId> {
        match self.owners.get(&id) {
            Some(&Owner::Story(story)) => Some(story),
            _ => None,
        }
    }

    /// The cell that holds this block directly.
    pub fn cell_of(&self, id: ObjectId) -> Option<CellAddress> {
        match self.story_of(id)? {
            StoryId::Cell(cell) => Some(cell),
            StoryId::Header { .. } | StoryId::Box(_) => None,
        }
    }

    /// The layout of the cell around a block, which also holds what its table style gives to text.
    pub(crate) fn cell_layout(&self, id: ObjectId) -> Option<&CellLayout> {
        let cell = self.cell_of(id)?;
        let Ok(Object::Table(table)) = self.object(cell.table) else {
            return None;
        };
        let layout = table.document_layout()?;
        layout.cells.get(&(cell.row, cell.column))
    }

    /// Text defaults of a block: the document, then the table style, then its paragraph style.
    pub fn block_format(&self, id: ObjectId) -> Result<Format, ModelError> {
        let mut format = self.default_text_format();
        if let Some(layout) = self.cell_layout(id) {
            format.overlay(&layout.format);
        }
        if let Some(style) = self.object_style(id)? {
            format.overlay(&self.style_level(style)?);
        }
        Ok(format)
    }

    pub fn story(&self, story: impl Into<StoryId>) -> Result<&[ObjectId], ModelError> {
        match story.into() {
            StoryId::Cell(cell) => {
                crate::EditTarget::Cell(cell).check(self)?;
                let Object::Table(table) = self.object(cell.table)? else {
                    return Err(ModelError::InvalidCell(cell));
                };
                Ok(table.story(cell.row, cell.column))
            }
            StoryId::Header {
                section,
                footer,
                pages,
            } => {
                let blocks = self.running.get(&(section, footer, pages));
                Ok(blocks.map_or(&[], Vec::as_slice))
            }
            StoryId::Box(id) => {
                let frame = self.object(id)?.story_box();
                Ok(&frame.ok_or(ModelError::InvalidLocation)?.blocks)
            }
        }
    }

    /// Whether every block of a header or footer still says what it said before, perhaps in another section.
    /// Writers ask this as long as they cannot write such blocks.
    pub fn keeps_running_blocks(&self, before: &Self) -> bool {
        self.running.iter().all(|(key, blocks)| {
            let first = blocks.first().and_then(|&id| before.running_story(id));
            let known = match first {
                Some(story) => before
                    .story(story)
                    .is_ok_and(|old| old == blocks.as_slice()),
                // Blocks that were added to a section of the file have no part yet.
                None => before.section(key.0).is_none(),
            };
            known
                && self.walk_from(blocks).all(|id| {
                    let old = before.objects.get(&id);
                    old.is_none_or(|old| self.objects.get(&id) == Some(old))
                })
        })
    }

    /// Whether any header or footer is held as blocks.
    pub fn has_running_stories(&self) -> bool {
        !self.running.is_empty()
    }

    /// The header or footer that holds this block at any depth.
    pub fn running_story(&self, mut id: ObjectId) -> Option<StoryId> {
        loop {
            match self.story_of(id)? {
                StoryId::Cell(cell) => id = cell.table,
                StoryId::Box(frame) => id = frame,
                story @ StoryId::Header { .. } => return Some(story),
            }
        }
    }

    /// The innermost box around a block, also when it stands in a table there.
    pub fn box_of(&self, mut id: ObjectId) -> Option<ObjectId> {
        loop {
            match self.story_of(id)? {
                StoryId::Cell(cell) => id = cell.table,
                StoryId::Box(frame) => return Some(frame),
                StoryId::Header { .. } => return None,
            }
        }
    }

    /// Every box, also in headers and footers.
    pub fn boxes(&self) -> Vec<ObjectId> {
        let held = |entry: &crate::Entry| entry.object.story_box().is_some();
        let found = self.objects.iter().filter(|(_, entry)| held(entry));
        found.map(|(&id, _)| id).collect()
    }

    /// The blocks that stand directly in a box.
    pub fn box_blocks(&self, id: ObjectId) -> &[ObjectId] {
        let object = self.objects.get(&id).map(|entry| entry.object.as_ref());
        object
            .and_then(Object::story_box)
            .map_or(&[], crate::StoryBox::blocks)
    }

    /// Whether every box and its blocks still are what they were before. Writers ask this as long as they
    /// cannot write them. A box may move along with the text that it is anchored in.
    pub fn keeps_boxes(&self, before: &Self) -> bool {
        let same = |id: &ObjectId| {
            let (Some(a), Some(b)) = (before.objects.get(id), self.objects.get(id)) else {
                return false;
            };
            a.object == b.object
                && a.picture_layout == b.picture_layout
                && a.picture_layer == b.picture_layer
                && a.drawing_style == b.drawing_style
        };
        let kept = |id: ObjectId| before.objects.get(&id) == self.objects.get(&id);
        let frames = self.boxes();
        frames == before.boxes()
            && frames.iter().all(same)
            && (frames.iter()).all(|&id| self.walk_blocks(self.box_blocks(id)).all(kept))
    }

    /// Removes a header or footer with all its blocks.
    pub(crate) fn drop_running(
        &mut self,
        key: (ObjectId, bool, RunningPages),
    ) -> Result<(), ModelError> {
        if let Some(blocks) = self.running.remove(&key) {
            self.discard(&blocks)?;
        }
        Ok(())
    }

    /// Headers of a section go with its settings to another paragraph, except those that `keep` refuses.
    pub(crate) fn move_headers(
        &mut self,
        from: ObjectId,
        to: ObjectId,
        keep: impl Fn(bool, RunningPages) -> bool,
    ) -> Result<(), ModelError> {
        for footer in [false, true] {
            for pages in [RunningPages::Odd, RunningPages::Even, RunningPages::First] {
                let key = (from, footer, pages);
                if !keep(footer, pages) {
                    self.drop_running(key)?;
                } else if from != to
                    && let Some(blocks) = self.running.remove(&key)
                {
                    let story = StoryId::Header {
                        section: to,
                        footer,
                        pages,
                    };
                    for &id in &blocks {
                        self.owners.insert(id, Owner::Story(story));
                    }
                    self.running.insert((to, footer, pages), blocks);
                }
            }
        }
        Ok(())
    }

    fn story_mut(&mut self, story: StoryId) -> Result<&mut Vec<ObjectId>, ModelError> {
        match story {
            StoryId::Cell(cell) => Ok(self.table_mut(cell.table)?.story_mut(cell.row, cell.column)),
            StoryId::Header {
                section,
                footer,
                pages,
            } => Ok(self.running.entry((section, footer, pages)).or_default()),
            StoryId::Box(id) => {
                let entry = self.objects.get_mut(&id);
                let object = &mut entry.ok_or(ModelError::MissingObject(id))?.object;
                match Arc::make_mut(object) {
                    Object::Drawing(crate::Drawing {
                        shape: crate::Shape::StoryBox(frame),
                        ..
                    }) => Ok(&mut frame.blocks),
                    _ => Err(ModelError::InvalidLocation),
                }
            }
        }
    }

    pub fn place(&self, id: ObjectId) -> Result<Place, ModelError> {
        let missing = ModelError::MissingObject(id);
        let story = match self.owners.get(&id) {
            None => return self.order.index_of(&id).map(Place::Body).ok_or(missing),
            Some(&Owner::Chart(chart)) => return Ok(Place::ChartData(chart)),
            Some(&Owner::Story(story)) => story,
        };
        let index = self.story(story)?.iter().position(|&key| key == id);
        Ok(Place::Story {
            story,
            index: index.ok_or(missing)?,
        })
    }

    /// The blocks of the same story, or the whole body.
    pub(crate) fn siblings(&self, id: ObjectId) -> Result<&[ObjectId], ModelError> {
        match self.story_of(id) {
            Some(story) => self.story(story),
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

    pub(crate) fn document_table(&self, id: ObjectId) -> Result<&Table, ModelError> {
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

    /// Number of stories around the blocks of this object, its own included.
    fn story_depth(&self, mut holder: ObjectId) -> usize {
        let mut depth = 1;
        while let Some(story) = self.story_of(holder) {
            depth += 1;
            holder = story.holder();
        }
        depth
    }

    /// Puts an object under an id that another state of the same document has given it.
    pub(crate) fn insert_as(
        &mut self,
        id: ObjectId,
        object: Object,
        place: Place,
    ) -> Result<(), ModelError> {
        if self.entry(id).is_ok() {
            return Err(ModelError::InvalidLocation);
        }
        self.validate(None, &object, None)?;
        match place {
            Place::Body(index) => {
                self.store(id, object, None);
                self.edit_order().insert(index, id);
            }
            Place::Story { story, index } => {
                self.store(id, object, None);
                self.attach(story, index, id)?;
            }
            Place::ChartData(_) => return Err(ModelError::InvalidLocation),
        }
        Ok(())
    }

    /// Gives the text of a paragraph its runs, also where they are those of a divided one.
    pub(crate) fn rebind(
        &mut self,
        id: ObjectId,
        runs: crate::runs::Runs,
    ) -> Result<(), ModelError> {
        let entry = self.objects.get_mut(&id);
        let entry = entry.ok_or(ModelError::MissingObject(id))?;
        match &mut entry.divided {
            Some(divided) => Arc::make_mut(divided).bind(runs),
            None => entry.runs = runs,
        }
        Ok(())
    }

    fn attach(&mut self, story: StoryId, index: usize, id: ObjectId) -> Result<(), ModelError> {
        self.story_mut(story)?.insert(index, id);
        self.owners.insert(id, Owner::Story(story));
        Ok(())
    }

    fn push_block(&mut self, cell: CellAddress, object: Object) -> Result<ObjectId, ModelError> {
        let id = self.create(object, None)?;
        let Object::Table(table) = self.object(cell.table)? else {
            return Err(ModelError::InvalidCell(cell));
        };
        let end = table.story(cell.row, cell.column).len();
        self.attach(cell.into(), end, id)?;
        Ok(id)
    }

    /// The length of a story that can take blocks. Plain cell text has to become blocks first.
    fn open_story(&self, story: StoryId) -> Result<usize, ModelError> {
        match story {
            StoryId::Cell(cell) => {
                let table = self.document_table(cell.table)?;
                let (row, column) = (cell.row, cell.column);
                if !table.is_anchor(row, column) || !table.takes_story(row, column) {
                    return Err(ModelError::InvalidCell(cell));
                }
                Ok(table.story(row, column).len())
            }
            StoryId::Header { section, .. } => {
                if self.paragraph_properties(section)?.section.is_none() {
                    return Err(ModelError::InvalidLocation);
                }
                Ok(self.story(story)?.len())
            }
            StoryId::Box(_) => Ok(self.story(story)?.len()),
        }
    }

    /// A table with blocks in any cell needs at least one in every cell when the edit ends.
    pub fn insert_in_cell(
        &mut self,
        cell: CellAddress,
        index: usize,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        self.insert_in_story(cell.into(), index, object)
    }

    pub fn insert_in_story(
        &mut self,
        story: StoryId,
        index: usize,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        let len = self.open_story(story)?;
        if index > len {
            return Err(ModelError::InvalidPosition { index, len });
        }
        if let Object::Table(table) = &object
            && self.story_depth(story.holder()) + table.nesting() > MAX_DEPTH
        {
            return Err(ModelError::ResourceLimit);
        }
        let id = self.create(object, None)?;
        self.attach(story, index, id)?;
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
            let layout = source.document_layout();
            let layout = layout.and_then(|layout| layout.cells.get(&(row, column)));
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
                if let Some(layout) = layout {
                    self.give_cell_properties(block, layout)?;
                }
                let bytes = start..start + line.len();
                self.copy_cell_fonts(&before, cell, &bytes, block)?;
                start = bytes.end + 1;
            }
            if tables.peek().is_some() {
                for (_, child) in tables {
                    pending.push(self.push_block(cell, Object::Table(child))?);
                }
                let last = self.push_block(cell, Object::Paragraph(String::new()))?;
                if let Some(layout) = layout {
                    self.give_cell_properties(last, layout)?;
                }
            }
        }
        Ok(())
    }

    /// What a plain cell sets for all its text becomes the paragraph's own.
    fn give_cell_properties(
        &mut self,
        id: ObjectId,
        layout: &CellLayout,
    ) -> Result<(), ModelError> {
        if layout.horizontal.is_some() {
            let format = ParagraphFormat {
                alignment: layout.horizontal,
                ..ParagraphFormat::default()
            };
            self.set_paragraph_format(id, format)?;
        }
        let rtl = layout.direction == CellDirection::RightToLeft;
        let properties = ParagraphProperties {
            flow: ParagraphFlow {
                line: layout.line,
                bidi: rtl.then_some(true),
                ..ParagraphFlow::default()
            },
            mark: layout.format.clone(),
            ..ParagraphProperties::default()
        };
        self.set_paragraph_properties(id, properties)?;
        let bytes = 0..crate::EditTarget::Object(id).text(self)?.len();
        if layout.format != Format::default() && !bytes.is_empty() {
            let format = layout.format.clone();
            self.record_text_formats(id, &[TextFormat { bytes, format }])?;
        }
        Ok(())
    }

    /// Gives the paragraphs in the cells what the table style sets, to write the table without it.
    pub fn settle_cells(&mut self, id: ObjectId) -> Result<(), ModelError> {
        let table = self.document_table(id)?;
        if !table.has_text_defaults() {
            return Ok(());
        }
        let blocks: Vec<_> = table
            .stories()
            .flat_map(|(_, story)| story)
            .copied()
            .collect();
        let mut table = table.clone();
        let mut layout = table.document_layout().cloned().unwrap_or_default();
        for cell in layout.cells.values_mut() {
            cell.horizontal = None;
            cell.line = None;
            cell.flow = None;
            cell.format = Format::default();
        }
        table.set_document_layout(layout)?;
        let mut next = self.fork();
        for block in blocks {
            if !matches!(self.object(block)?, Object::Paragraph(_)) {
                continue;
            }
            let (format, flow) = self.resolved_paragraph(block)?;
            let formats = self.layout_formats(crate::EditTarget::Object(block))?;
            let mut properties = self.paragraph_properties(block)?.clone();
            let mut mark = self.block_format(block)?;
            mark.overlay(&properties.mark);
            properties.flow = flow;
            properties.mark = mark;
            next.set_paragraph_format(block, format)?;
            next.set_paragraph_properties(block, properties)?;
            next.objects
                .get_mut(&block)
                .ok_or(ModelError::MissingObject(block))?
                .formats = None;
            next.record_text_formats(block, &formats)?;
        }
        next.replace(id, Object::Table(table))?;
        *self = next;
        Ok(())
    }

    /// A replaced table keeps exactly the blocks it had, in any of its cells.
    pub(crate) fn check_stories(
        &self,
        id: Option<ObjectId>,
        object: &Object,
    ) -> Result<(), ModelError> {
        let kept = match id {
            Some(id) => self.object(id)?.story_box(),
            None => None,
        };
        let held = |frame: Option<&crate::StoryBox>| frame.map_or(Vec::new(), |f| f.blocks.clone());
        if held(kept) != held(object.story_box()) {
            return Err(ModelError::InvalidLocation);
        }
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
        if self.story_of(id).is_some() && self.story_depth(id) + table.nesting() > MAX_DEPTH + 1 {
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
        self.release_reviewed(&all)?;
        // A picture leaves before the paragraph that holds its anchor.
        all.sort_by_key(|id| self.objects[id].picture_anchor.is_none());
        for id in all {
            self.detach(id)?;
            self.owners.remove(&id);
            self.chart_tables.remove(&id);
        }
        Ok(())
    }

    /// Removes a block of a story, or a table together with its cells.
    pub(crate) fn remove_tree(&mut self, id: ObjectId) -> Result<Object, ModelError> {
        let mut next = self.fork();
        let object = self.object(id)?.clone();
        match next.place(id)? {
            Place::Body(index) => {
                next.edit_order().remove(index);
            }
            Place::Story { story, index } => {
                let blocks = next.story_mut(story)?;
                if blocks.len() == 1 {
                    return Err(story.emptied());
                }
                blocks.remove(index);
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

    /// The block and the pictures anchored in it that follow directly.
    fn group(&self, id: ObjectId, siblings: &[ObjectId], index: usize) -> Range<usize> {
        let follows = |next: &&ObjectId| {
            let anchor = self.objects[*next].picture_anchor;
            anchor.is_some_and(|(owner, _)| owner == id)
        };
        let count = siblings[index + 1..].iter().take_while(follows).count();
        index..index + 1 + count
    }

    /// Moves a block between the body and other stories. The index counts without the moved blocks.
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
        if matches!(to, Place::Story { .. })
            && matches!(self.object(id)?, Object::Paragraph(_))
            && self.paragraph_properties(id)?.section.is_some()
        {
            return Err(ModelError::InvalidLocation);
        }
        if let Place::Story { story, .. } = to {
            let mut outer = Some(story);
            while let Some(story) = outer {
                if story.holder() == id {
                    return Err(ModelError::SelfReference(id));
                }
                outer = self.story_of(story.holder());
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
            Place::Story { story, index } => {
                let range = self.group(id, self.story(story)?, index);
                let blocks = next.story_mut(story)?;
                if blocks.len() == range.len() {
                    let inside =
                        matches!(to, Place::Story { story: target, .. } if target == story);
                    return if inside { Ok(()) } else { Err(story.emptied()) };
                }
                blocks.drain(range).collect()
            }
            Place::ChartData(_) => return Err(ModelError::InvalidLocation),
        };
        let (index, len) = match to {
            Place::Body(index) => (index, next.order.len()),
            Place::Story { story, index } => (index, next.open_story(story)?),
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
                Place::Story { story, .. } => next.attach(story, index + offset, block)?,
                Place::ChartData(_) => return Err(ModelError::InvalidLocation),
            }
        }
        for block in next.walk_from(&[id]) {
            if matches!(next.object(block)?, Object::Table(_))
                && next.story_depth(block) > MAX_DEPTH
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
            for target in series.tables_mut().filter(|target| **target == old) {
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
            if let Some(frame) = self.object(from)?.story_box() {
                for (index, &block) in frame.blocks.iter().enumerate() {
                    let copy = next.duplicate_entry(block, false)?;
                    next.attach(StoryId::Box(to), index, copy)?;
                    made.insert(block, copy);
                    pending.push((block, copy));
                }
                continue;
            }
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
                    next.attach(cell.into(), index, copy)?;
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
        let id = self.0.insert_in_cell(cell, index, object)?;
        self.mark_added(id);
        Ok(id)
    }

    pub fn insert_in_story(
        &mut self,
        story: StoryId,
        index: usize,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        self.admit_object(&object)?;
        let id = self.0.insert_in_story(story, index, object)?;
        self.mark_added(id);
        Ok(id)
    }

    /// Turns the text and nested tables of plain cells into blocks. Other tables stay as they are.
    pub fn adopt_cells(&mut self, table: ObjectId) -> Result<(), ModelError> {
        self.0.adopt_cells(table)
    }

    /// Gives the paragraphs in the cells what the table style sets, to write the table without it.
    pub fn settle_cells(&mut self, table: ObjectId) -> Result<(), ModelError> {
        self.0.settle_cells(table)
    }

    /// Applies a change of rows, columns or merged cells. The blocks of deleted cells go with them.
    pub fn edit_table(
        &mut self,
        table: ObjectId,
        edit: impl FnOnce(&mut Table) -> Result<(), TableError>,
    ) -> Result<(), ModelError> {
        self.0.edit_table(table, edit)
    }

    /// Moves a block between the body and other stories. The index counts without the moved blocks.
    pub fn move_block(&mut self, id: ObjectId, to: Place) -> Result<(), ModelError> {
        self.0.move_block(id, to)
    }

    /// Takes a table of the body out of the visible document and gives it to the chart that reads it.
    pub fn own_chart_data(&mut self, chart: ObjectId, table: ObjectId) -> Result<(), ModelError> {
        self.0.own_chart_data(chart, table)
    }
}
