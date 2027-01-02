//! Cells that hold more than plain text. Their blocks are read and written like those of the body.
use eoc_model::{CellAddress, DiagnosticKind, Model, ObjectId, Place};

use super::*;
use crate::Parts;
use crate::odf::{CONTENT, DRAW, DocumentApp, word};
use crate::xml::{self, Edits};

/// The blocks of the body or of one cell that are still to be read.
pub(in crate::odf::word) struct Frame<'a, 'i> {
    nodes: std::vec::IntoIter<Node<'a, 'i>>,
    cell: Option<CellAddress>,
    /// Number of body blocks before the first of this frame.
    start: Option<usize>,
}

impl<'a, 'i> Frame<'a, 'i> {
    pub(in crate::odf::word) fn body(body: Node<'a, 'i>) -> Self {
        Self {
            nodes: word::blocks(body).collect::<Vec<_>>().into_iter(),
            cell: None,
            start: None,
        }
    }

    pub(in crate::odf::word) fn next(&mut self, model: &Model) -> Option<Node<'a, 'i>> {
        self.start.get_or_insert(model.order().len());
        self.nodes.next()
    }

    pub(in crate::odf::word) fn is_cell(&self) -> bool {
        self.cell.is_some()
    }

    /// Takes the blocks read since the start of this cell out of the body and into it.
    pub(in crate::odf::word) fn close(self, model: &mut Model) -> Result<()> {
        let (Some(cell), Some(start)) = (self.cell, self.start) else {
            return Ok(());
        };
        let story = cell.into();
        let last = model.order().last().copied();
        if last.is_none_or(|id| {
            model.order().len() == start || matches!(model.object(id), Ok(Object::Table(_)))
        }) {
            model.insert(Object::Paragraph(String::new()))?;
        }
        let ids: Vec<_> = model.order().iter().skip(start).copied().collect();
        for (index, id) in ids.into_iter().enumerate() {
            // A picture moves together with the paragraph that it is anchored to.
            if model.cell_of(id).is_none() {
                model.move_block(id, Place::Story { story, index })?;
            }
            // The writer copies such a table as it is, so nothing in it may change.
            let kind = DiagnosticKind::UnsupportedObject;
            model.report(kind, eoc_model::Location::Object(id))?;
        }
        Ok(())
    }
}

/// Reads a table without its content. The frames of its cells follow, the first one last.
pub(in crate::odf::word) fn open<'a, 'i>(
    node: Node<'a, 'i>,
    styles: Option<Node<'_, '_>>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<(ObjectId, Vec<Frame<'a, 'i>>)> {
    let catalog = styles::Catalog::new(node.document().root_element(), styles)?.tolerant();
    let mut budget = (*remaining).min(MAX_EXPANDED_BYTES);
    let available = budget;
    charge(&mut budget, size_of::<Object>(), 1)?;
    let depth = node
        .ancestors()
        .filter(|n| n.has_tag_name((TABLE, "table")));
    if depth.count() > LEVELS {
        return Err(Error::Limit);
    }
    // A table inside a drawing belongs to the drawing.
    if node
        .ancestors()
        .any(|n| n.tag_name().namespace() == Some(DRAW))
    {
        return Err(Error::Unsupported);
    }
    let (grid, places) = read::frame(node, &catalog, &mut budget)?;
    let table = model.insert(Object::Table(grid))?;
    *remaining -= available - budget;
    let frames = places.into_iter().rev().map(|((row, column), cell)| Frame {
        nodes: word::blocks(cell).collect::<Vec<_>>().into_iter(),
        cell: Some(CellAddress { table, row, column }),
        start: None,
    });
    Ok((table, frames.collect()))
}

/// Stands in the body for the markup of a table before, between or after the blocks of its cells.
/// It has no spaces, because the writer makes elements of them.
pub(crate) fn token(index: usize) -> String {
    format!("\u{F8FF}table{index}\u{F8FF}")
}

fn content(p: Node<'_, '_>) -> String {
    let parts = p.descendants().filter(Node::is_text);
    parts.filter_map(|n| n.text()).collect()
}

fn page_style(root: Node<'_, '_>, p: Node<'_, '_>) -> Option<String> {
    let name = p.attribute((TEXT, "style-name"))?;
    root.children()
        .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
        .flat_map(|n| n.children())
        .filter(|n| n.attribute((STYLE, "name")) == Some(name))
        .find_map(|n| n.attribute((STYLE, "master-page-name")))
        .map(str::to_owned)
}

/// Puts the markup of these tables in place of the tokens, which are numbered in this order.
pub(crate) fn assemble(parts: &mut Parts, tables: &[(&Table, Vec<usize>)]) -> Result<()> {
    let source = parts.text(CONTENT)?;
    let tree = xml::parse(source)?;
    let root = tree.root_element();
    let mut writer = Writer::new(root)?;
    let mut markup = std::collections::BTreeMap::new();
    let units: Vec<_> = word::units(crate::odf::body(root, DocumentApp::Doc)?).collect();
    // The first token has the page style when the document begins with its table.
    let lead = units.first().filter(|p| content(**p) == token(0));
    let mut master = lead.and_then(|p| page_style(root, *p));
    for (table, places) in tables {
        let first = places.first() == Some(&0);
        let pieces = writer.pieces(table, master.take_if(|_| first))?;
        if pieces.len() != places.len() {
            return Err(Error::Unrepresentable);
        }
        markup.extend(places.iter().map(|&at| token(at)).zip(pieces));
    }
    let mut edits = Edits::default();
    for p in units {
        if let Some(piece) = markup.remove(&content(p)) {
            edits.replace(p.range(), piece);
        }
    }
    if !markup.is_empty() {
        return Err(Error::Unrepresentable);
    }
    writer.finish(root, &mut edits)?;
    let content = edits.apply(source)?;
    parts.set(CONTENT, content)
}
