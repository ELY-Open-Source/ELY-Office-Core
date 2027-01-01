//! Finds content markup that the ODT readers leave out of the model.

use std::sync::Arc;

use eoc_model::{
    EMU_PER_PT, EMU_PER_TWIP, Model, ObjectId, ReferenceKind, RunningPages, UnreadContent,
    UnreadKind, UnreadPlace,
};
use roxmltree::Node;

use super::{blocks, flow, is_index, is_paragraph};
use crate::Result;
use crate::odf::{DRAW, OFFICE, SVG, TABLE, TEXT};

fn side(node: Node<'_, '_>, name: &str) -> i64 {
    let value = node
        .attribute((SVG, name))
        .and_then(|s| flow::twips(s).ok());
    value.filter(|v| (0..100_000).contains(v)).unwrap_or(0) * EMU_PER_TWIP
}

fn line_height(model: &Model) -> i64 {
    let size = model.default_format().font_size_hundredths_pt;
    size.map_or(1200, |v| i64::from(v.get())) * EMU_PER_PT / 100 * 6 / 5
}

fn shape(node: Node<'_, '_>) -> UnreadKind {
    let child = |name| node.children().any(|n| n.has_tag_name((DRAW, name)));
    if node.descendants().any(|n| is_paragraph(n) && has_text(n)) {
        UnreadKind::TextBox
    } else if child("object") || child("object-ole") || child("plugin") || child("applet") {
        UnreadKind::Embedded
    } else {
        UnreadKind::Drawing
    }
}

fn has_text(node: Node<'_, '_>) -> bool {
    node.descendants()
        .any(|n| n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty()))
}

fn item(
    node: Node<'_, '_>,
    part: &Arc<str>,
    kind: UnreadKind,
    place: UnreadPlace,
) -> UnreadContent {
    UnreadContent {
        kind,
        place,
        part: Arc::clone(part),
        bytes: node.range(),
        size: ["width", "height"].map(|name| side(node, name)),
        flows: node.attribute((TEXT, "anchor-type")) == Some("as-char"),
    }
}

/// Outermost content of a paragraph that its text leaves out. `known` frames are in the model.
fn scan<'a, 'i>(
    p: Node<'a, 'i>,
    known: &[Node<'a, 'i>],
    notes: bool,
) -> Vec<(Node<'a, 'i>, UnreadKind)> {
    let mut found = Vec::new();
    let mut skip = 0;
    for node in p.descendants().skip(1).filter(Node::is_element) {
        if node.range().start < skip {
            continue;
        }
        let name = node.tag_name().name();
        let kind = match node.tag_name().namespace() {
            Some(TEXT) => match name {
                "note" if notes => None,
                "note" => Some(UnreadKind::Note),
                "ruby-text" if has_text(node) => Some(UnreadKind::Text),
                _ => continue,
            },
            _ if known.contains(&node) => None,
            Some(OFFICE) if matches!(name, "annotation" | "annotation-end" | "event-listeners") => {
                None
            }
            // A linked frame holds the object that is missing.
            Some(DRAW) if name == "a" => continue,
            Some(DRAW) => Some(shape(node)),
            _ if name == "scene" => Some(UnreadKind::Drawing),
            _ if has_text(node) => Some(UnreadKind::Text),
            _ => continue,
        };
        skip = node.range().end;
        found.extend(kind.map(|kind| (node, kind)));
    }
    found
}

pub(super) fn paragraph<'a, 'i>(
    model: &mut Model,
    part: &Arc<str>,
    p: Node<'a, 'i>,
    id: ObjectId,
    known: &[Node<'a, 'i>],
) -> Result<()> {
    let notes = model.paragraph_properties(id)?.references.iter().any(|r| {
        matches!(
            r.kind,
            ReferenceKind::Footnote(_) | ReferenceKind::Endnote(_)
        )
    });
    for (node, kind) in scan(p, known, notes) {
        model.record_unread(item(node, part, kind, UnreadPlace::Inside(id)))?;
    }
    Ok(())
}

pub(super) fn table(model: &mut Model, part: &Arc<str>, node: Node<'_, '_>) -> Result<()> {
    let line = line_height(model);
    let height = node
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-row")))
        .map(|row| {
            let lines = row
                .children()
                .map(|cell| cell.descendants().filter(|n| is_paragraph(*n)).count())
                .max();
            line * lines.unwrap_or(1).max(1) as i64
        })
        .sum();
    let place = UnreadPlace::After(model.block_before(model.order().len()));
    model.record_unread(UnreadContent {
        size: [0, height],
        flows: true,
        ..item(node, part, UnreadKind::Table, place)
    })?;
    Ok(())
}

/// A body child that is neither a paragraph, a table nor a container of them.
pub(super) fn block(model: &mut Model, part: &Arc<str>, node: Node<'_, '_>) -> Result<()> {
    let name = node.tag_name().name();
    let kind = match node.tag_name().namespace() {
        Some(DRAW) => shape(node),
        Some(TEXT)
            if is_index(node)
                || matches!(
                    name,
                    "section"
                        | "list"
                        | "list-item"
                        | "list-header"
                        | "numbered-paragraph"
                        | "index-body"
                        | "index-title"
                        | "tracked-changes"
                )
                || name.ends_with("-source")
                || name.ends_with("-decls") =>
        {
            return Ok(());
        }
        Some(OFFICE) => return Ok(()),
        _ if node.descendants().skip(1).any(is_paragraph) => UnreadKind::Block,
        _ => return Ok(()),
    };
    let place = UnreadPlace::After(model.block_before(model.order().len()));
    let mut value = item(node, part, kind, place);
    if kind == UnreadKind::Block {
        value.size[1] = line_height(model);
        value.flows = true;
    }
    model.record_unread(value)?;
    Ok(())
}

pub(super) fn running(
    model: &mut Model,
    part: &Arc<str>,
    holder: Node<'_, '_>,
    section: ObjectId,
    (footer, pages): (bool, RunningPages),
) -> Result<()> {
    let place = UnreadPlace::Running {
        section,
        footer,
        pages,
    };
    for p in holder.descendants().filter(|n| is_paragraph(*n)) {
        for (node, kind) in scan(p, &[], false) {
            model.record_unread(item(node, part, kind, place))?;
        }
    }
    for node in blocks(holder).filter(|n| n.tag_name().namespace() == Some(DRAW)) {
        model.record_unread(item(node, part, shape(node), place))?;
    }
    Ok(())
}
