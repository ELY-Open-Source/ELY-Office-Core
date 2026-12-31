//! Logical elements of a slide. `spTree` order is both the paint order and the reading order.
use super::*;
use crate::show::{
    scene::{Row, Scene},
    structured::Grid,
};
use crate::structure::{Role, Tree};
use eoc_model::{Numbering, Object, ObjectId, PlaceholderKind, SlideRect, Table};
use std::sync::Arc;

/// Paragraphs of one text body, created as their first line is painted.
pub(super) struct Body {
    pub(super) parent: Node,
    pub(super) heading: Option<u8>,
    paragraphs: BTreeMap<usize, (Node, Option<Node>)>,
    /// Level, list and body of the open items.
    levels: Vec<(u8, Node, Node)>,
}

impl Body {
    pub(super) fn new(parent: Node, heading: Option<u8>) -> Self {
        Self {
            parent,
            heading,
            paragraphs: BTreeMap::new(),
            levels: Vec::new(),
        }
    }
}

pub(super) fn heading(kind: Option<PlaceholderKind>) -> Option<u8> {
    match kind? {
        PlaceholderKind::Title | PlaceholderKind::CenterTitle => Some(1),
        PlaceholderKind::Subtitle => Some(2),
        _ => None,
    }
}

pub(super) fn placeholder(source: &Output<'_>, id: ObjectId) -> Result<Option<PlaceholderKind>> {
    let design = source.snapshot.model().box_design(id)?;
    Ok(design
        .and_then(|design| design.placeholder)
        .map(|key| key.kind))
}

/// The visible title text, so a hidden or replaced title never reaches the outline.
pub(super) fn title(source: &Output<'_>, scene: &Scene) -> Result<Option<String>> {
    for item in &scene.items {
        let Ink::Text { lines } = &item.ink else {
            continue;
        };
        if heading(placeholder(source, item.id)?) != Some(1) {
            continue;
        }
        let mut text = String::new();
        for row in lines.iter().filter(|row| !row.label) {
            text.push(' ');
            text.push_str(&row.data.text[row.data.line.bytes.clone()]);
        }
        let text = navigation::plain(&text);
        if !text.is_empty() {
            return Ok(Some(text));
        }
    }
    Ok(None)
}

/// Page position of a rectangle on the slide, clipped to the slide.
pub(super) fn placed(position: Placement, slide: SlideSize, rect: SlideRect) -> [i64; 4] {
    let axis = |start: i64, span: u64, full: u64, origin: i64, extent: u64| {
        let edge = |value: i64| {
            let value = value.clamp(0, full as i64) as f64;
            origin + (value * extent as f64 / full as f64).round() as i64
        };
        let first = edge(start);
        (first, edge(start.saturating_add_unsigned(span)) - first)
    };
    let target = position.bounds;
    let (x, width) = axis(
        rect.left_emu,
        rect.width_emu,
        slide.width_emu,
        target.left_emu,
        target.width_emu,
    );
    let (y, height) = axis(
        rect.top_emu,
        rect.height_emu,
        slide.height_emu,
        target.top_emu,
        target.height_emu,
    );
    [x, y, width, height]
}

impl Painter<'_, '_> {
    pub(super) fn next_key(&mut self) -> Key {
        self.sequence += 1;
        (self.sequence, 0)
    }

    pub(super) fn section(&mut self, slide: SlideId) -> Result<Node> {
        if let Some(&node) = self.sections.get(&slide) {
            return Ok(node);
        }
        let key = self.next_key();
        let node = self.tags.tree.add(Tree::ROOT, Role::Section, key)?;
        self.sections.insert(slide, node);
        Ok(node)
    }

    fn item(&mut self, body: &mut Body, list: &Numbering, at: usize) -> Result<(Node, Node)> {
        while body
            .levels
            .last()
            .is_some_and(|&(level, ..)| level > list.level)
        {
            body.levels.pop();
        }
        let tree = &mut self.tags.tree;
        if body
            .levels
            .last()
            .is_none_or(|&(level, ..)| level != list.level)
        {
            let parent = body
                .levels
                .last()
                .map_or(body.parent, |&(_, _, inner)| inner);
            let style = crate::structure::numbering(&list.levels[usize::from(list.level)]);
            let node = tree.add(parent, Role::List(style), (at, 0))?;
            body.levels.push((list.level, node, node));
        }
        let level = body.levels.last_mut().ok_or(PdfError::InvalidStructure)?;
        let item = tree.add(level.1, Role::Item, (at, 0))?;
        let label = tree.add(item, Role::Label, (0, 0))?;
        level.2 = tree.add(item, Role::Body, (1, 0))?;
        Ok((level.2, label))
    }

    pub(super) fn row_node(&mut self, body: &mut Body, row: &Row) -> Result<Node> {
        let index = if body.heading.is_some() {
            0
        } else {
            row.paragraph
        };
        if let Some(&(node, label)) = body.paragraphs.get(&index) {
            return Ok(label.filter(|_| row.label).unwrap_or(node));
        }
        let at = self.next_key().0;
        let list = row.numbering.as_ref().filter(|_| body.heading.is_none());
        let (parent, label) = match list {
            Some(list) => {
                let (inner, label) = self.item(body, list, at)?;
                (inner, Some(label))
            }
            None => {
                body.levels.clear();
                (body.parent, None)
            }
        };
        let role = body.heading.map_or(Role::Paragraph, Role::Heading);
        let node = self.tags.tree.add(parent, role, (at, 0))?;
        if !row.label {
            let own = spoken(&row.formats, row.data.line.bytes.start);
            self.tags.tree.get_mut(node).language =
                own.filter(|tag| Some(tag) != self.base.as_ref());
        }
        body.paragraphs.insert(index, (node, label));
        Ok(label.filter(|_| row.label).unwrap_or(node))
    }

    /// Notes and comments. One source text continues over sheets under the same slide.
    pub(super) fn annotation(
        &mut self,
        page: &mut Page,
        slide: SlideId,
        line: &Line,
    ) -> Result<()> {
        let paragraph = line.text.as_bytes()[..line.line.bytes.start]
            .iter()
            .filter(|&&c| c == b'\n')
            .count();
        let current = self
            .annotations
            .get(&slide)
            .filter(|(text, known, _)| Arc::ptr_eq(text, &line.text) && *known == paragraph);
        let node = match current {
            Some(&(_, _, node)) => node,
            None => {
                let parent = self.section(slide)?;
                let key = self.next_key();
                let node = self.tags.tree.add(parent, Role::Paragraph, key)?;
                self.annotations
                    .insert(slide, (line.text.clone(), paragraph, node));
                node
            }
        };
        self.line(page, line, &[], Some(node))
    }

    pub(super) fn cells(
        &mut self,
        parent: Node,
        source: &Output<'_>,
        id: ObjectId,
        grid: &Grid,
    ) -> Result<BTreeMap<(u32, u32), Node>> {
        let Object::Table(table) = source.snapshot.model().object(id)? else {
            return Err(PdfError::Unsupported(id));
        };
        let table: &Table = table;
        let key = self.next_key();
        let root = self.tags.tree.add(parent, Role::Table, key)?;
        let headers = table
            .document_layout()
            .map_or(0, |layout| layout.header_rows);
        let hidden = |row: u32, column: u32| {
            table
                .grid()
                .is_some_and(|g| g.rows.is_hidden(row) || g.columns.is_hidden(column))
        };
        let mut nodes = BTreeMap::new();
        for row in 0..table.rows() {
            self.out.check()?;
            if table.grid().is_some_and(|g| g.rows.is_hidden(row)) {
                continue;
            }
            let line = self.tags.tree.add(root, Role::Row, (row as usize, 0))?;
            for column in 0..table.columns() {
                if hidden(row, column) || !table.is_anchor(row, column) {
                    continue;
                }
                let role = if row < headers {
                    Role::Header
                } else {
                    Role::Cell
                };
                let cell = self.tags.tree.add(line, role, (column as usize, 0))?;
                if let Some(source) = table.cell(row, column) {
                    self.tags.tree.get_mut(cell).spans = [source.row_span, source.column_span];
                }
                nodes.insert((row, column), cell);
            }
        }
        // A label outside the visible anchors would lose its place in the table.
        if grid
            .labels
            .iter()
            .any(|label| !nodes.contains_key(&label.cell))
        {
            return Err(PdfError::InvalidStructure);
        }
        Ok(nodes)
    }
}
