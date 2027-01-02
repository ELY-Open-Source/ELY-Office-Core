use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CellAddress, Comment, CommentReply, CommentTarget, CommentThread, DiagnosticKind, Location,
    Model, ObjectId,
};
use roxmltree::Node;

use super::{COLUMN_REPEAT, COLUMNS, ROW_GROUPS, ROW_REPEAT, ROWS, axis, cells, extent};
use crate::odf::{DRAW, LOEXT, OFFICE, SVG, TABLE, TEXT, text};
use crate::{Error, Result};

pub(super) mod place;
mod write;

pub(in crate::odf) use write::{convert, prepare};

pub(crate) const DC: &str = "http://purl.org/dc/elements/1.1/";
const META: &str = "urn:oasis:names:tc:opendocument:xmlns:meta:1.0";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

fn annotations<'a, 'i>(cell: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    cell.children()
        .filter(|n| n.has_tag_name((OFFICE, "annotation")))
}

// ODF 1.4 §14.1. A cell annotation precedes the value paragraphs and has its own text stream.
fn supported(node: Node<'_, '_>, thread: bool) -> bool {
    if !node.has_tag_name((OFFICE, "annotation"))
        || node.attributes().any(|a| match a.namespace() {
            Some(OFFICE) => !matches!(a.name(), "name" | "display"),
            Some(DRAW | SVG | XML) => false,
            Some(LOEXT) => !thread || !matches!(a.name(), "parent-name" | "resolved"),
            _ => true,
        })
    {
        return false;
    }
    let mut content = false;
    for child in node.children() {
        if !child.is_element() {
            if child.is_text() && child.text().is_some_and(|t| !t.trim().is_empty()) {
                return false;
            }
            continue;
        }
        if matches!(
            (child.tag_name().namespace(), child.tag_name().name()),
            (Some(DC), "creator" | "date") | (Some(META), "creator-initials" | "date-string")
        ) && !child.children().any(|n| n.is_element())
        {
            continue;
        }
        if !child.has_tag_name((TEXT, "p"))
            || !child
                .descendants()
                .skip(1)
                .all(|n| text::plain(n) || n.has_tag_name((TEXT, "span")))
        {
            return false;
        }
        content = true;
    }
    content
}

pub(super) fn plain(node: Node<'_, '_>) -> bool {
    supported(node, false)
}

fn toggle(value: Option<&str>) -> Result<bool> {
    match value {
        Some("true" | "1") => Ok(true),
        None | Some("false" | "0") => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn spend(remaining: &mut usize, bytes: usize) -> Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

fn metadata<'a>(node: Node<'a, '_>, key: &str) -> Result<Option<&'a str>> {
    let mut fields = node.children().filter(|n| n.has_tag_name((DC, key)));
    let Some(field) = fields.next() else {
        return Ok(None);
    };
    if fields.next().is_some() || field.children().filter(Node::is_text).count() > 1 {
        return Err(Error::Unsupported);
    }
    Ok(Some(field.text().unwrap_or_default()))
}

fn entry(node: Node<'_, '_>, cell: CellAddress, remaining: &mut usize) -> Result<Comment> {
    if !supported(node, true) {
        return Err(Error::Unsupported);
    }
    let author = metadata(node, "creator")?.unwrap_or_default();
    let created_unix_ms = metadata(node, "date")?
        .map(|s| crate::timestamp::parse(s.trim()))
        .transpose()?
        .unwrap_or_default();
    spend(remaining, size_of::<Comment>() + author.len())?;
    let mut text = String::new();
    for (index, p) in node
        .children()
        .filter(|n| n.has_tag_name((TEXT, "p")))
        .enumerate()
    {
        if index > 0 {
            spend(remaining, 1)?;
            text.push('\n');
        }
        let line = text::read(p, *remaining)?;
        spend(remaining, line.len())?;
        super::append(&mut text, &line)?;
    }
    Ok(Comment {
        target: CommentTarget::Cell(cell),
        author: author.to_owned(),
        created_unix_ms,
        text,
    })
}

fn record(
    model: &mut Model,
    cell: Node<'_, '_>,
    at: CellAddress,
    parents: &BTreeSet<&str>,
    remaining: &mut usize,
) -> Result<()> {
    let mut items = annotations(cell).peekable();
    let first = items.next().ok_or(Error::InvalidXml)?;
    if first.has_attribute((LOEXT, "parent-name")) {
        return Err(Error::Unsupported);
    }
    let comment = entry(first, at, remaining)?;
    let name = first.attribute((OFFICE, "name"));
    let visible = toggle(first.attribute((OFFICE, "display")))?;
    if items.peek().is_none()
        && !first.has_attribute((LOEXT, "resolved"))
        && name.is_none_or(|n| !parents.contains(n))
    {
        model.record_cell_note(comment, visible)?;
        return Ok(());
    }
    let mut thread = CommentThread {
        resolved: toggle(first.attribute((LOEXT, "resolved")))?,
        replies: Vec::new(),
    };
    let mut names = BTreeMap::new();
    if let Some(name) = name.filter(|s| !s.is_empty()) {
        names.insert(name, None);
    }
    for item in items {
        let parent = item
            .attribute((LOEXT, "parent-name"))
            .ok_or(Error::Unsupported)?;
        let parent = *names.get(parent).ok_or(Error::Unsupported)?;
        if toggle(item.attribute((LOEXT, "resolved")))? && !thread.resolved {
            return Err(Error::Unsupported);
        }
        if let Some(name) = item.attribute((OFFICE, "name"))
            && (name.is_empty() || names.insert(name, Some(thread.replies.len())).is_some())
        {
            return Err(Error::Unsupported);
        }
        let reply = entry(item, at, remaining)?;
        thread.replies.try_reserve(1).map_err(|_| Error::Limit)?;
        thread.replies.push(CommentReply {
            author: reply.author,
            created_unix_ms: reply.created_unix_ms,
            text: reply.text,
            parent,
        });
    }
    if thread.replies.is_empty() && name.is_some_and(|n| parents.contains(n)) {
        return Err(Error::Unsupported);
    }
    model.record_cell_thread(comment, thread)?;
    Ok(())
}

pub(in crate::odf) fn parents<'a>(root: Node<'a, '_>) -> BTreeSet<&'a str> {
    root.descendants()
        .filter_map(|n| {
            if n.has_tag_name((OFFICE, "annotation-end")) {
                n.attribute((OFFICE, "name"))
            } else if n.has_tag_name((OFFICE, "annotation")) {
                n.attributes()
                    .find(|a| a.name() == "parent-name")
                    .map(|a| a.value())
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    id: ObjectId,
    model: &mut Model,
    parents: &BTreeSet<&str>,
    remaining: &mut usize,
) -> Result<()> {
    if !sheet
        .descendants()
        .any(|n| n.has_tag_name((OFFICE, "annotation")))
    {
        return Ok(());
    }
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut column = 0;
        for cell in cells(row) {
            let cols = extent(cell, COLUMN_REPEAT, &mut column, COLUMNS)?;
            if annotations(cell).next().is_none() {
                continue;
            }
            if rows.len() == 1 && cols.len() == 1 && cell.has_tag_name((TABLE, "table-cell")) {
                let at = CellAddress {
                    table: id,
                    row: rows.start,
                    column: cols.start,
                };
                match record(model, cell, at, parents, remaining) {
                    Ok(()) => continue,
                    Err(Error::Unsupported) => {}
                    Err(error) => return Err(error),
                }
            }
            let range = crate::sheet::region(id, rows.clone(), cols);
            model.report(DiagnosticKind::UnsupportedObject, Location::Cells(range))?;
        }
    }
    Ok(())
}
