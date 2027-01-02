//! Rows that come and go in a table of the file, while the rest of its markup stays.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellLayout, Table};
use roxmltree::Node;

use super::{grid, one};
use crate::word::{prefix, whitespace};
use crate::xml::{self, Edits};
use crate::{Error, Result};

/// The row that each row of the old table is in the new one, or none when it is deleted.
pub(super) type Plan = Vec<Option<u32>>;

/// The cells that start in a row.
fn own(table: &Table, row: u32) -> Vec<(u32, u32)> {
    let cells = table.row_cells(row).into_iter();
    cells.filter(|cell| cell.0 == row).collect()
}

/// Columns with their width in the grid, and whether the cell started in an earlier row.
fn columns(table: &Table, row: u32) -> Vec<(u32, u32, bool)> {
    let cells = table.row_cells(row).into_iter();
    cells
        .map(|(at, column)| {
            let span = table.cell(at, column).map_or(1, |cell| cell.column_span);
            (column, span, at != row)
        })
        .collect()
}

/// Whether two rows have the same height, gaps and place in the repeated header.
fn same_row(a: (&Table, u32), b: (&Table, u32)) -> bool {
    let settings = |(table, row): (&Table, u32)| {
        let layout = table.document_layout();
        let rows = layout.and_then(|layout| layout.rows.get(&row)).copied();
        let header = layout.is_some_and(|layout| row < layout.header_rows);
        (rows.unwrap_or_default(), header)
    };
    settings(a) == settings(b)
}

/// Finds the rows of the old table in the new one by the blocks they hold. Nothing when more than
/// whole rows changed.
pub(super) fn plan(before: &Table, after: &Table) -> Option<Plan> {
    let mut owners = BTreeMap::new();
    for ((row, _), story) in before.stories() {
        owners.extend(story.iter().map(|&id| (id, row)));
    }
    if before.columns() != after.columns() || (0..before.rows()).any(|r| own(before, r).is_empty())
    {
        return None;
    }
    let mut plan = vec![None; before.rows() as usize];
    let mut next = 0;
    for row in 0..after.rows() {
        let cells = own(after, row);
        let blocks = cells
            .iter()
            .flat_map(|&(row, column)| after.story(row, column));
        let sources: BTreeSet<u32> = blocks.filter_map(|id| owners.get(id).copied()).collect();
        if cells.is_empty() || sources.len() > 1 {
            return None;
        }
        let Some(&source) = sources.first() else {
            continue;
        };
        if source < next
            || columns(before, source) != columns(after, row)
            || !same_row((before, source), (after, row))
        {
            return None;
        }
        next = source + 1;
        plan[source as usize] = Some(row);
    }
    plan.iter().any(Option::is_some).then_some(plan)
}

/// Whether nothing outside of these rows depends on what is in them.
fn closed(rows: &[Node<'_, '_>], w: &str) -> bool {
    let mut open = BTreeSet::new();
    let mut fields = 0usize;
    for node in rows.iter().flat_map(Node::descendants) {
        if node.tag_name().namespace() != Some(w) {
            continue;
        }
        let name = node.tag_name().name();
        let id = node.attribute((w, "id")).unwrap_or_default();
        let fine = match name {
            "commentReference" | "ins" | "del" | "moveFrom" | "moveTo" => false,
            "fldChar" => match node.attribute((w, "fldCharType")) {
                Some("begin") => {
                    fields += 1;
                    true
                }
                Some("end") => {
                    let inside = fields > 0;
                    fields = fields.saturating_sub(1);
                    inside
                }
                _ => fields > 0,
            },
            _ => match (name.strip_suffix("Start"), name.strip_suffix("End")) {
                (Some(key), _) => open.insert((key, id)),
                (_, Some(key)) => open.remove(&(key, id)),
                _ => true,
            },
        };
        if !fine {
            return false;
        }
    }
    open.is_empty() && fields == 0
}

fn named(node: Node<'_, '_>, w: &str, names: &[&str]) -> bool {
    node.tag_name().namespace() == Some(w) && names.contains(&node.tag_name().name())
}

/// Whether the element can lend its markup to another one beside it.
fn lends(node: Node<'_, '_>, w: &str, known: &[&str]) -> bool {
    let parent = node.parent_element();
    let bound = |name: Option<&str>| parent.and_then(|n| n.lookup_namespace_uri(name));
    node.namespaces()
        .all(|ns| bound(ns.name()) == Some(ns.uri()))
        && node.children().all(|n| whitespace(n) || named(n, w, known))
}

/// The properties of a row or a cell for a new one, without what only belongs to the old one.
fn properties(node: Option<Node<'_, '_>>, w: &str, merged: Option<&str>) -> Result<String> {
    let Some(node) = node else {
        return match merged {
            Some(_) => Err(Error::Unrepresentable),
            None => Ok(String::new()),
        };
    };
    let mut edits = Edits::default();
    let mut merged = merged;
    for child in xml::children(node).filter(Node::is_element) {
        if named(child, w, &["vMerge"]) {
            edits.replace(child.range(), merged.take().unwrap_or_default().to_owned());
        } else if named(child, w, &["cnfStyle"]) {
            edits.replace(child.range(), String::new());
        } else if child.tag_name().name().ends_with("Change")
            || named(
                child,
                w,
                &["ins", "del", "cellIns", "cellDel", "cellMerge", "hMerge"],
            )
        {
            return Err(Error::Unrepresentable);
        }
    }
    if merged.is_some() {
        return Err(Error::Unrepresentable);
    }
    edits.apply_node(node)
}

/// The markup of a table without the recorded places of its cells in the table style. They are
/// counted again from the rows that are there.
pub(super) fn without_places(mut xml: &str, name: &str) -> String {
    let (open, close) = (format!("<{name}cnfStyle"), format!("</{name}cnfStyle>"));
    let mut result = String::with_capacity(xml.len());
    while let Some(at) = xml.find(&open) {
        result.push_str(&xml[..at]);
        let end = xml[at..].find('>').map_or(xml.len(), |end| at + end + 1);
        let empty = xml[..end].ends_with("/>");
        xml = &xml[end..];
        if !empty {
            xml = xml.find(&close).map_or(xml, |at| &xml[at + close.len()..]);
        }
    }
    result.push_str(xml);
    result
}

/// A new row with the markup of this one.
fn row(
    template: Node<'_, '_>,
    (after, index): (&Table, u32),
    (w, lead): (&'static str, u32),
    blocks: &mut dyn FnMut((u32, u32)) -> Result<String>,
) -> Result<String> {
    let parts = [
        "tblPrEx",
        "trPr",
        "tc",
        "bookmarkStart",
        "bookmarkEnd",
        "proofErr",
    ];
    if !lends(template, w, &parts) {
        return Err(Error::Unrepresentable);
    }
    let name = prefix(template, w)?;
    let mut xml = format!("<{name}tr>");
    if let Some(exceptions) = one(template, w, "tblPrEx")? {
        xml.push_str(&properties(Some(exceptions), w, None)?);
    }
    xml.push_str(&properties(one(template, w, "trPr")?, w, None)?);
    let cells = grid::extents(template, w, lead)?;
    let places = after.row_cells(index);
    if cells.len() != places.len() {
        return Err(Error::Unrepresentable);
    }
    for ((cell, extent), at) in cells.into_iter().zip(places) {
        let known = after.cell(at.0, at.1).map_or(1, |cell| cell.row_span);
        let covered = at.0 != index;
        if extent.start != at.1
            || !covered && known > 1
            || cell.namespaces().count() != template.namespaces().count()
        {
            return Err(Error::Unrepresentable);
        }
        let merge = covered.then(|| format!("<{name}vMerge/>"));
        let settings = properties(one(cell, w, "tcPr")?, w, merge.as_deref())?;
        let content = if covered {
            format!("<{name}p/>")
        } else {
            blocks(at)?
        };
        xml.push_str(&format!("<{name}tc>{settings}{content}</{name}tc>"));
    }
    xml.push_str(&format!("</{name}tr>"));
    Ok(xml)
}

/// Whether a new row looks like another one of the same table.
fn alike(table: &Table, a: u32, b: u32) -> bool {
    let look = |row: u32| -> Vec<CellLayout> {
        let cells = table.row_cells(row).into_iter();
        let layout = table.document_layout();
        cells
            .map(|at| {
                let cell = layout.and_then(|layout| layout.cells.get(&at));
                let mut cell = cell.cloned().unwrap_or_default();
                cell.story = Vec::new();
                cell
            })
            .collect()
    };
    let grid = |row: u32| -> Vec<(u32, u32)> {
        let cells = columns(table, row).into_iter();
        cells.map(|(column, span, _)| (column, span)).collect()
    };
    same_row((table, a), (table, b)) && grid(a) == grid(b) && look(a) == look(b)
}

/// Takes out the deleted rows and adds the new ones, each like the nearest row with the same look.
pub(super) fn change(
    node: Node<'_, '_>,
    after: &Table,
    plan: &Plan,
    (w, lead): (&'static str, u32),
    blocks: &mut dyn FnMut((u32, u32)) -> Result<String>,
    edits: &mut Edits,
) -> Result<()> {
    let rows: Vec<_> = super::rows(node, w).collect();
    if rows.len() != plan.len() {
        return Err(Error::Unrepresentable);
    }
    let mut gone = Vec::new();
    let mut kept = BTreeMap::new();
    for (&row, &to) in rows.iter().zip(plan) {
        match to {
            Some(to) => _ = kept.insert(to, row),
            None => gone.push(row),
        }
    }
    let direct = |row: &Node<'_, '_>| row.parent_element() == Some(node);
    if !gone.iter().all(direct) || !closed(&gone, w) {
        return Err(Error::Unrepresentable);
    }
    for row in gone {
        edits.replace(row.range(), String::new());
    }
    for index in (0..after.rows()).filter(|row| !kept.contains_key(row)) {
        let above = kept.range(..index).next_back().map(|(_, row)| *row);
        let (holder, at) = match above {
            Some(above) => (above, above.range().end),
            None => (rows[0], rows[0].range().start),
        };
        let mut others: Vec<_> = kept.iter().filter(|(_, row)| direct(row)).collect();
        others.sort_by_key(|(row, _)| (row.abs_diff(index), **row > index));
        let template = others
            .into_iter()
            .find(|(row, _)| alike(after, index, **row));
        let Some((_, &template)) = template.filter(|_| direct(&holder)) else {
            return Err(Error::Unrepresentable);
        };
        let text = self::row(template, (after, index), (w, lead), blocks)?;
        edits.replace(at..at, text);
    }
    Ok(())
}
