use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_doc::{OutputPage, PrintedImage, PrintedLine};
use eoc_model::{
    CellAddress, CommentId, EditTarget, Model, ModelError, Numbering, Object, ObjectId,
    PictureLayout, ReferenceKind, Shape, Table, TextFormat, TextReference, WrapMode,
};

use super::{Key, Node, Result, Role, Tree, TreeError, equation, language, numbering};

type Path = Vec<(usize, u32, u32)>;

// Slots that follow a paragraph at the same position.
const FLOATING: usize = 1;
const NOTES: usize = 2;
const COMMENTS: usize = usize::MAX / 2;

/// Consecutive clusters of one printed line that belong to one element.
#[derive(Debug)]
pub(crate) struct Segment {
    pub clusters: Range<usize>,
    pub node: Node,
    pub key: Key,
    /// Set where the text differs from the language of its paragraph.
    pub language: Option<Arc<str>>,
}

#[derive(Debug)]
pub(crate) enum LineTags {
    /// A page header or footer. It carries no document content.
    Running {
        header: bool,
    },
    Repeated,
    Content(Vec<Segment>),
}

#[derive(Debug, Default)]
pub(crate) struct PageTags {
    pub lines: Vec<LineTags>,
    pub images: Vec<(Node, Key)>,
    pub equations: Vec<(Node, Key)>,
}

#[derive(Debug)]
pub(crate) struct Tagged {
    pub tree: Tree,
    pub pages: Vec<PageTags>,
    /// Keyed by the paragraph and the first source byte of the hyperlink.
    pub links: BTreeMap<(ObjectId, usize), Node>,
    pub headings: BTreeMap<ObjectId, u8>,
}

struct Block {
    node: Node,
    /// Receives floating pictures and notes anchored in this paragraph.
    parent: Node,
    label: Option<Node>,
    /// The display text starts with a generated number or bullet.
    numbered: bool,
    language: Option<Option<Arc<str>>>,
    cursor: usize,
    sequence: usize,
}

struct Level {
    instance: String,
    level: u8,
    list: Node,
    body: Node,
}

/// Open lists of the body or of one cell, whose lines may alternate with those of other cells.
#[derive(Default)]
struct Lists {
    levels: Vec<Level>,
    last_item: Option<usize>,
}

/// Text whose paragraphs are separated by line feeds, in a cell or a text box.
struct Lines {
    parent: Node,
    /// Fixed position of a text box, or None for paragraphs between nested tables.
    at: Option<usize>,
    scanned: usize,
    paragraph: usize,
    current: Option<(usize, Node)>,
    language: Option<Arc<str>>,
}

#[derive(Clone, Copy)]
enum Place {
    Loose,
    Body,
    Note(usize),
    Comment(CommentId, Option<usize>),
}

struct Builder<'a> {
    model: &'a Model,
    base: Option<Arc<str>>,
    cancelled: &'a mut dyn FnMut() -> bool,
    out: Tagged,
    positions: BTreeMap<ObjectId, usize>,
    blocks: BTreeMap<ObjectId, Block>,
    lists: BTreeMap<Option<CellAddress>, Lists>,
    tables: BTreeMap<(CellAddress, Path), Node>,
    rows: BTreeMap<(Node, u32), Node>,
    cells: BTreeMap<(CellAddress, Path), Lines>,
    boxes: BTreeMap<ObjectId, Lines>,
    notes: BTreeMap<(ObjectId, usize), (Node, Node)>,
    comments: BTreeMap<(CommentId, Option<usize>), Node>,
    formats: Option<(EditTarget, Vec<TextFormat>)>,
}

pub(crate) fn build(
    model: &Model,
    pages: &[&OutputPage],
    base: Option<Arc<str>>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Tagged> {
    let mut positions = BTreeMap::new();
    let mut next = 0;
    for id in model.walk_text() {
        if model.picture_anchor(id)?.is_none() {
            positions.insert(id, next);
            next += 1;
        }
    }
    let mut builder = Builder {
        model,
        base,
        cancelled,
        out: Tagged {
            tree: Tree::new(),
            pages: Vec::new(),
            links: BTreeMap::new(),
            headings: BTreeMap::new(),
        },
        positions,
        blocks: BTreeMap::new(),
        lists: BTreeMap::new(),
        tables: BTreeMap::new(),
        rows: BTreeMap::new(),
        cells: BTreeMap::new(),
        boxes: BTreeMap::new(),
        notes: BTreeMap::new(),
        comments: BTreeMap::new(),
        formats: None,
    };
    for &page in pages {
        builder.page(page)?;
    }
    Ok(builder.out)
}

fn resolve<'a>(
    model: &'a Model,
    address: CellAddress,
    path: &[(usize, u32, u32)],
) -> Result<(&'a Table, u32)> {
    let invalid = TreeError::Model(ModelError::InvalidLocation);
    let Object::Table(table) = model.object(address.table)? else {
        return Err(invalid);
    };
    let mut table = table;
    let mut at = (address.row, address.column);
    let mut before = 0;
    for &(index, row, column) in path {
        let (paragraph, child) = table
            .document_layout()
            .and_then(|layout| layout.cells.get(&at))
            .and_then(|cell| cell.nested.get(index))
            .ok_or(invalid)?;
        before = *paragraph;
        table = child;
        at = (row, column);
    }
    Ok((table, before))
}

fn spoken(formats: &[TextFormat], at: usize) -> Option<Arc<str>> {
    let run = formats.partition_point(|run| run.bytes.end <= at);
    formats
        .get(run)
        .filter(|run| run.bytes.contains(&at))
        .and_then(|run| run.format.language.as_deref())
        .and_then(language)
}

fn hyperlinks(references: &[TextReference]) -> impl Iterator<Item = &Range<usize>> {
    references
        .iter()
        .filter(|item| matches!(item.kind, ReferenceKind::Hyperlink(_)))
        .map(|item| &item.bytes)
}

/// Targets are ordered by their end byte in the display text.
fn split(
    line: &PrintedLine,
    targets: &[(usize, Node)],
    language: impl Fn(usize) -> Option<Arc<str>>,
    key: impl Fn(usize) -> Key,
) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    for (index, cluster) in line.line.clusters.iter().enumerate() {
        let at = cluster.bytes.start;
        let target = targets.partition_point(|&(end, _)| end <= at);
        let Some(&(_, node)) = targets.get(target).or(targets.last()) else {
            continue;
        };
        let language = language(at);
        if let Some(last) = segments.last_mut()
            && last.node == node
            && last.language == language
        {
            last.clusters.end = index + 1;
        } else {
            segments.push(Segment {
                clusters: index..index + 1,
                node,
                key: key(at),
                language,
            });
        }
    }
    segments
}

impl Lines {
    fn new(parent: Node, at: Option<usize>) -> Self {
        Self {
            parent,
            at,
            scanned: 0,
            paragraph: 0,
            current: None,
            language: None,
        }
    }

    // Lines arrive in text order, so every byte is counted at most once.
    fn node(&mut self, tree: &mut Tree, text: &str, byte: usize) -> Result<Node> {
        if byte < self.scanned {
            self.scanned = 0;
            self.paragraph = 0;
        }
        let gap = text
            .as_bytes()
            .get(self.scanned..byte)
            .ok_or(TreeError::Model(ModelError::InvalidLocation))?;
        self.paragraph += gap.iter().filter(|&&c| c == b'\n').count();
        self.scanned = byte;
        if let Some((paragraph, node)) = self.current
            && paragraph == self.paragraph
        {
            return Ok(node);
        }
        let key = match self.at {
            Some(at) => (at, self.paragraph),
            None => (2 * self.paragraph + 1, 0),
        };
        let node = tree.add(self.parent, Role::Paragraph, key)?;
        self.current = Some((self.paragraph, node));
        self.language = None;
        Ok(node)
    }
}

impl Builder<'_> {
    fn check(&mut self) -> Result<()> {
        if (self.cancelled)() {
            Err(TreeError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn position(&self, id: ObjectId) -> usize {
        self.positions
            .get(&id)
            .copied()
            .unwrap_or(self.positions.len())
    }

    fn page(&mut self, page: &OutputPage) -> Result<()> {
        self.check()?;
        let mut places = vec![Place::Loose; page.lines.len()];
        for flow in &page.flow {
            let place = flow.note.map_or(Place::Body, Place::Note);
            if let Some(range) = places.get_mut(flow.runs.clone()) {
                range.fill(place);
            }
        }
        for balloon in &page.balloons {
            if let Some(range) = places.get_mut(balloon.lines.clone()) {
                range.fill(Place::Comment(balloon.comment, balloon.reply));
            }
        }
        for fragment in page.fragments.iter().filter(|item| !item.repeated) {
            self.cell(fragment.address, &fragment.path)?;
        }
        let mut tags = PageTags::default();
        for (line, &place) in page.lines.iter().zip(&places) {
            self.check()?;
            tags.lines.push(self.line(page, line, place)?);
        }
        for image in &page.images {
            tags.images.push(self.image(image)?);
        }
        let mut previous = None;
        for item in &page.equations {
            // The lines of a divided equation are one formula.
            if let Some((object, node)) = previous
                && object == item.object
                && !item.repeated
            {
                tags.equations.push((node, (0, 0)));
                continue;
            }
            let Object::Equation(value) = self.model.object(item.object)? else {
                return Err(ModelError::InvalidLocation.into());
            };
            let mut alt = String::new();
            equation::linear(value, &mut alt, self.cancelled)?;
            let (parent, key) = match self.model.picture_anchor(item.object)? {
                Some((owner, byte)) => {
                    self.paragraph(owner)?;
                    (self.blocks[&owner].node, (byte, 0))
                }
                None => {
                    let parent = self.holder(self.model.cell_of(item.object))?;
                    (parent, (self.position(item.object), 0))
                }
            };
            let node = self.out.tree.add(parent, Role::Formula, key)?;
            self.out.tree.get_mut(node).alt = Some(alt);
            tags.equations.push((node, (0, 0)));
            previous = Some((item.object, node));
        }
        self.out.pages.push(tags);
        Ok(())
    }

    fn line(&mut self, page: &OutputPage, line: &PrintedLine, place: Place) -> Result<LineTags> {
        if line.repeated {
            return Ok(LineTags::Repeated);
        }
        if let Some(address) = line.cell
            && !self.owns_blocks(address)?
        {
            return self.cell_line(line, address);
        }
        // A picture that stands alone in a cell brings an empty line. Its image has the element.
        if matches!(self.model.object(line.object)?, Object::Drawing(d) if matches!(d.shape, Shape::Picture(_)))
        {
            return Ok(LineTags::Content(Vec::new()));
        }
        if matches!(self.model.object(line.object)?, Object::Drawing(d) if matches!(d.shape, Shape::TextBox(_)))
        {
            let at = self.position(line.object);
            let parent = self.holder(self.model.cell_of(line.object))?;
            let state = self
                .boxes
                .remove(&line.object)
                .unwrap_or_else(|| Lines::new(parent, Some(at)));
            let (tags, state) = self.lines(line, state, Some(EditTarget::Object(line.object)))?;
            self.boxes.insert(line.object, state);
            return Ok(tags);
        }
        match place {
            Place::Comment(comment, reply) => self.comment(line, comment, reply),
            Place::Note(index) => self.note(line, index),
            Place::Loose
                if line.cell.is_none() && line.source.is_none() && line.revision.is_none() =>
            {
                Ok(LineTags::Running {
                    header: line.baseline < page.height / 2,
                })
            }
            Place::Loose | Place::Body => self.body(line),
        }
    }

    fn owns_blocks(&self, cell: CellAddress) -> Result<bool> {
        let Object::Table(table) = self.model.object(cell.table)? else {
            return Err(ModelError::InvalidLocation.into());
        };
        Ok(!table.story(cell.row, cell.column).is_empty())
    }

    /// The element that receives the blocks of this cell or of the body.
    fn holder(&mut self, cell: Option<CellAddress>) -> Result<Node> {
        let Some(cell) = cell else {
            return Ok(Tree::ROOT);
        };
        self.cell(cell, &[])?;
        Ok(self.cells[&(cell, Path::new())].parent)
    }

    fn formats(&mut self, target: EditTarget) -> Result<&[TextFormat]> {
        if self
            .formats
            .as_ref()
            .is_none_or(|(known, _)| *known != target)
        {
            self.formats = Some((target, self.model.layout_formats(target)?));
        }
        Ok(self.formats.as_ref().map_or(&[], |(_, formats)| formats))
    }

    fn paragraph(&mut self, id: ObjectId) -> Result<()> {
        if self.blocks.contains_key(&id) {
            return Ok(());
        }
        let at = self.position(id);
        let cell = self.model.cell_of(id);
        let parent = self.holder(cell)?;
        let (format, flow) = if matches!(self.model.object(id)?, Object::Paragraph(_)) {
            self.model.resolved_paragraph(id)?
        } else {
            Default::default()
        };
        let mut block = Block {
            node: parent,
            parent,
            label: None,
            numbered: flow.numbering.is_some(),
            language: None,
            cursor: 0,
            sequence: 0,
        };
        let list = flow
            .numbering
            .as_ref()
            .filter(|list| !list.levels[usize::from(list.level)].pattern.is_empty());
        if let Some(level) = format.heading_level {
            let level = level.get().min(9) as u8;
            self.lists.remove(&cell);
            block.node = self.out.tree.add(parent, Role::Heading(level), (at, 0))?;
            self.out.headings.insert(id, level);
        } else if let Some(list) = list {
            let item = self.item(cell, parent, at, list)?;
            block.label = Some(self.out.tree.add(item, Role::Label, (0, 0))?);
            block.parent = self.out.tree.add(item, Role::Body, (1, 0))?;
            block.node = self.out.tree.add(block.parent, Role::Paragraph, (at, 0))?;
            let open = self.lists.get_mut(&cell);
            if let Some(level) = open.and_then(|lists| lists.levels.last_mut()) {
                level.body = block.parent;
            }
        } else {
            self.lists.remove(&cell);
            block.node = self.out.tree.add(parent, Role::Paragraph, (at, 0))?;
        }
        self.blocks.insert(id, block);
        Ok(())
    }

    // Only adjacent paragraphs share a list. A deeper level nests in the item above it.
    fn item(
        &mut self,
        cell: Option<CellAddress>,
        holder: Node,
        at: usize,
        list: &Numbering,
    ) -> Result<Node> {
        let open = self.lists.entry(cell).or_default();
        if open.last_item.is_none_or(|last| last + 1 != at) {
            open.levels.clear();
        }
        open.last_item = Some(at);
        while open.levels.last().is_some_and(|top| {
            top.level > list.level || top.level == list.level && top.instance != list.instance
        }) {
            open.levels.pop();
        }
        if open.levels.last().is_none_or(|top| top.level != list.level) {
            let parent = open.levels.last().map_or(holder, |top| top.body);
            let role = Role::List(numbering(&list.levels[usize::from(list.level)]));
            let node = self.out.tree.add(parent, role, (at, 0))?;
            open.levels.push(Level {
                instance: list.instance.clone(),
                level: list.level,
                list: node,
                body: node,
            });
        }
        let parent = open.levels.last().map_or(holder, |top| top.list);
        self.out.tree.add(parent, Role::Item, (at, 0))
    }

    fn body(&mut self, line: &PrintedLine) -> Result<LineTags> {
        let id = line.object;
        self.paragraph(id)?;
        if line.line.clusters.is_empty() {
            return Ok(LineTags::Content(Vec::new()));
        }
        let model = self.model;
        let base = self.base.clone();
        let mut targets = Vec::new();
        let start = line.line.bytes.start;
        let end = line.line.bytes.end;
        let block = &self.blocks[&id];
        let (node, label, numbered) = (block.node, block.label, block.numbered);
        if let Some(source) = &line.source {
            let properties = model.paragraph_properties(id)?;
            for bytes in hyperlinks(&properties.references)
                .filter(|bytes| bytes.end > source.start && bytes.start < source.end)
            {
                let link = match self.out.links.get(&(id, bytes.start)) {
                    Some(&link) => link,
                    None => {
                        let link = self.out.tree.add(node, Role::Link, (bytes.start, 0))?;
                        self.out.links.insert((id, bytes.start), link);
                        link
                    }
                };
                targets.push((start + bytes.start.saturating_sub(source.start), node));
                targets.push((start + (bytes.end.min(source.end) - source.start), link));
            }
            targets.push((end, node));
        } else if numbered && line.revision.is_none() && start == 0 {
            targets.push((end, label.unwrap_or(node)));
        } else if line.revision.is_none()
            && model.paragraph_properties(id)?.references.iter().any(|r| {
                matches!(
                    r.kind,
                    ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_)
                )
            })
        {
            let block = &self.blocks[&id];
            let key = (block.cursor, block.sequence);
            targets.push((end, self.out.tree.add(node, Role::Reference, key)?));
        } else {
            targets.push((end, node));
        }
        let shift = line.source.as_ref().map(|source| source.start);
        let formats = match shift {
            Some(_) => self.formats(EditTarget::Object(id))?.to_vec(),
            None => Vec::new(),
        };
        let spoken = |at: usize| shift.and_then(|source| spoken(&formats, source + (at - start)));
        let block = self
            .blocks
            .get_mut(&id)
            .ok_or(TreeError::Model(ModelError::InvalidLocation))?;
        if shift.is_some() && block.language.is_none() {
            let first = spoken(start).filter(|tag| Some(tag) != base.as_ref());
            block.language = Some(first.clone());
            self.out.tree.get_mut(block.node).language = first;
        }
        let own = block.language.clone().flatten().or(base);
        let (cursor, sequence) = (block.cursor, block.sequence);
        let segments = split(
            line,
            &targets,
            |at| spoken(at).filter(|tag| Some(tag) != own.as_ref()),
            |at| match shift {
                Some(source) => (source + (at - start), sequence),
                None => (cursor, sequence),
            },
        );
        block.sequence += 1;
        if let Some(source) = &line.source {
            block.cursor = source.end;
        }
        Ok(LineTags::Content(segments))
    }

    fn note(&mut self, line: &PrintedLine, index: usize) -> Result<LineTags> {
        let id = line.object;
        self.paragraph(id)?;
        let (label, body) = match self.notes.get(&(id, index)) {
            Some(&nodes) => nodes,
            None => {
                let at = self.position(id);
                let parent = self.blocks[&id].parent;
                let tree = &mut self.out.tree;
                let note = tree.add(parent, Role::Note, (at, NOTES + index))?;
                let label = tree.add(note, Role::Label, (0, 0))?;
                let body = tree.add(note, Role::Paragraph, (1, 0))?;
                self.notes.insert((id, index), (label, body));
                (label, body)
            }
        };
        let reference = self.model.paragraph_properties(id)?.references.get(index);
        let (ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note)) =
            &reference.ok_or(ModelError::InvalidLocation)?.kind
        else {
            return Err(ModelError::InvalidLocation.into());
        };
        let split_at = line.text.len().saturating_sub(note.body.len());
        let targets = [(split_at, label), (line.text.len(), body)];
        Ok(LineTags::Content(split(
            line,
            &targets,
            |_| None,
            |at| (at, 0),
        )))
    }

    fn comment(
        &mut self,
        line: &PrintedLine,
        comment: CommentId,
        reply: Option<usize>,
    ) -> Result<LineTags> {
        let node = match self.comments.get(&(comment, reply)) {
            Some(&node) => node,
            None => {
                let at = self.position(line.object);
                let parent = self
                    .blocks
                    .get(&line.object)
                    .map_or(Tree::ROOT, |b| b.parent);
                let key = (at, COMMENTS + self.comments.len());
                let note = self.out.tree.add(parent, Role::Note, key)?;
                let node = self.out.tree.add(note, Role::Paragraph, (0, 0))?;
                self.comments.insert((comment, reply), node);
                node
            }
        };
        let targets = [(line.text.len(), node)];
        Ok(LineTags::Content(split(
            line,
            &targets,
            |_| None,
            |at| (at, 0),
        )))
    }

    fn table(&mut self, address: CellAddress, path: &[(usize, u32, u32)]) -> Result<Node> {
        // The coordinates of the last step select a cell, not a table.
        let mut key = (address, path.to_vec());
        let (parent, position) = if let Some(last) = key.1.last_mut() {
            let index = last.0;
            (last.1, last.2) = (0, 0);
            let outer = &path[..path.len() - 1];
            self.cell(address, outer)?;
            let (_, before) = resolve(self.model, address, path)?;
            let parent = self.cells[&(address, outer.to_vec())].parent;
            (parent, (2 * before as usize, index))
        } else {
            (key.0.row, key.0.column) = (0, 0);
            let parent = self.holder(self.model.cell_of(address.table))?;
            (parent, (self.position(address.table), 0))
        };
        if let Some(&node) = self.tables.get(&key) {
            return Ok(node);
        }
        let node = self.out.tree.add(parent, Role::Table, position)?;
        self.tables.insert(key, node);
        Ok(node)
    }

    fn row(&mut self, table: Node, index: u32) -> Result<Node> {
        if let Some(&row) = self.rows.get(&(table, index)) {
            return Ok(row);
        }
        let row = self.out.tree.add(table, Role::Row, (index as usize, 0))?;
        self.rows.insert((table, index), row);
        Ok(row)
    }

    fn cell(&mut self, address: CellAddress, path: &[(usize, u32, u32)]) -> Result<()> {
        let key = (address, path.to_vec());
        if self.cells.contains_key(&key) {
            return Ok(());
        }
        let node = self.table(address, path)?;
        let (table, _) = resolve(self.model, address, path)?;
        let (row, column) = path
            .last()
            .map_or((address.row, address.column), |&(_, row, column)| {
                (row, column)
            });
        let spans = table
            .cell(row, column)
            .map_or([1, 1], |cell| [cell.row_span, cell.column_span]);
        // A row wholly covered from above still counts towards the row span.
        for covered in row + 1..row.saturating_add(spans[0]).min(table.rows()) {
            if (0..table.columns()).all(|c| !table.is_anchor(covered, c)) {
                self.row(node, covered)?;
            }
        }
        let header = table
            .document_layout()
            .is_some_and(|layout| row < layout.header_rows);
        let role = if header { Role::Header } else { Role::Cell };
        let parent = self.row(node, row)?;
        let cell = self.out.tree.add(parent, role, (column as usize, 0))?;
        self.out.tree.get_mut(cell).spans = spans;
        self.cells.insert(key, Lines::new(cell, None));
        Ok(())
    }

    fn cell_line(&mut self, line: &PrintedLine, address: CellAddress) -> Result<LineTags> {
        self.cell(address, &line.path)?;
        let key = (address, line.path.clone());
        let state = self
            .cells
            .remove(&key)
            .ok_or(TreeError::Model(ModelError::InvalidLocation))?;
        let target = line.path.is_empty().then_some(EditTarget::Cell(address));
        let (tags, state) = self.lines(line, state, target)?;
        self.cells.insert(key, state);
        Ok(tags)
    }

    fn lines(
        &mut self,
        line: &PrintedLine,
        mut state: Lines,
        target: Option<EditTarget>,
    ) -> Result<(LineTags, Lines)> {
        if line.line.clusters.is_empty() {
            return Ok((LineTags::Content(Vec::new()), state));
        }
        let start = line.line.bytes.start;
        let previous = state.current;
        let node = state.node(&mut self.out.tree, &line.text, start)?;
        // Stored run offsets only apply while the display text is the stored text.
        let formats = match target {
            Some(target) if target.text(self.model)? == line.text.as_ref() => {
                self.formats(target)?.to_vec()
            }
            _ => Vec::new(),
        };
        if state.current != previous {
            state.language = spoken(&formats, start).filter(|tag| Some(tag) != self.base.as_ref());
            self.out.tree.get_mut(node).language = state.language.clone();
        }
        let own = state.language.clone().or_else(|| self.base.clone());
        let segments = split(
            line,
            &[(line.text.len(), node)],
            |at| spoken(&formats, at).filter(|tag| Some(tag) != own.as_ref()),
            |at| (at, 0),
        );
        Ok((LineTags::Content(segments), state))
    }

    fn image(&mut self, image: &PrintedImage) -> Result<(Node, Key)> {
        let id = image.object;
        let Object::Drawing(drawing) = self.model.object(id)? else {
            return Err(ModelError::InvalidLocation.into());
        };
        let (parent, key) = if let Some((owner, byte)) = self.model.picture_anchor(id)? {
            self.paragraph(owner)?;
            let block = &self.blocks[&owner];
            let wrap = self.model.picture_layout(id)?.map_or_else(
                || PictureLayout::for_drawing(drawing).wrap,
                |layout| layout.wrap,
            );
            if wrap == WrapMode::Inline {
                (block.node, (byte, 0))
            } else {
                (block.parent, (self.position(owner), FLOATING))
            }
        } else {
            let parent = self.holder(self.model.cell_of(id))?;
            (parent, (self.position(id), 0))
        };
        let node = self.out.tree.add(parent, Role::Figure, key)?;
        if let Shape::Picture(picture) = &drawing.shape
            && !picture.alt_text.trim().is_empty()
        {
            self.out.tree.get_mut(node).alt = Some(picture.alt_text.clone());
        }
        Ok((node, (0, 0)))
    }
}
