use eoc_model::{CommentId, Object};
use roxmltree::Node;

use super::super::merges;
use super::place::Placements;
use super::*;
use crate::odf::{CONTENT, INDEX, body, preserve_extension, units, verify};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, MAX_EXPANDED_BYTES, Parts};

#[derive(Default)]
pub(in crate::odf) struct Plan {
    pub(in crate::odf) source: Option<Parts>,
    pending: Placements,
}

impl Plan {
    pub(in crate::odf) fn finish(&self, model: &Model, out: &mut Parts) -> Result<()> {
        self.pending.finish(model, out)
    }
}

fn fresh(comment: &Comment, visible: bool) -> Result<String> {
    let mut result = format!(
        r#"<office:annotation xmlns:office="{OFFICE}" xmlns:dc="{DC}" office:display="{visible}">"#
    );
    if !comment.author.is_empty() {
        result.push_str(&format!(
            "<dc:creator>{}</dc:creator>",
            escape(&comment.author)?
        ));
    }
    if comment.created_unix_ms != 0 {
        let date = crate::timestamp::format(comment.created_unix_ms)?;
        result.push_str(&format!("<dc:date>{date}</dc:date>"));
    }
    result.push_str(&text::paragraph(&comment.text)?);
    result.push_str("</office:annotation>");
    Ok(result)
}

fn visibility(node: Node<'_, '_>, visible: bool, edits: &mut Edits) -> Result<()> {
    if let Some(attr) = node.attribute_node((OFFICE, "display")) {
        edits.replace(attr.range_value(), visible.to_string());
        return Ok(());
    }
    let mut attrs = String::new();
    let name = if let Some(prefix) = node.lookup_prefix(OFFICE) {
        prefix.to_owned()
    } else {
        let mut name = "eocan".to_owned();
        while node.lookup_namespace_uri(Some(&name)).is_some() {
            name.push('n');
        }
        attrs.push_str(&format!(r#" xmlns:{name}="{OFFICE}""#));
        name
    };
    attrs.push_str(&format!(r#" {name}:display="{visible}""#));
    let source = &node.document().input_text()[node.range()];
    let at = node.range().start
        + source
            .find([' ', '\n', '\r', '\t', '>'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(at..at, attrs);
    Ok(())
}

fn replace_text(node: Node<'_, '_>, value: &str, edits: &mut Edits) -> Result<()> {
    let mut paragraphs = node.children().filter(|n| n.has_tag_name((TEXT, "p")));
    let first = paragraphs.next().ok_or(Error::Unrepresentable)?;
    let rest = paragraphs.collect::<Vec<_>>();
    if rest.is_empty() {
        return text::set(first, value, edits);
    }
    if rest.len() + 1 == value.split('\n').count() {
        for (p, line) in std::iter::once(first).chain(rest).zip(value.split('\n')) {
            if text::read(p, MAX_EXPANDED_BYTES)? != line {
                text::set(p, line, edits)?;
            }
        }
        return Ok(());
    }
    if rest
        .iter()
        .any(|p| p.attributes().len() != 0 || !p.children().all(text::plain))
    {
        return Err(Error::Unrepresentable);
    }
    text::set(first, value, edits)?;
    for p in rest {
        edits.replace(p.range(), String::new());
    }
    Ok(())
}

fn edited(node: Node<'_, '_>, old: &Comment, new: &Comment, visible: bool) -> Result<String> {
    if !plain(node) || old.author != new.author || old.created_unix_ms != new.created_unix_ms {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    if toggle(node.attribute((OFFICE, "display")))? != visible {
        visibility(node, visible, &mut edits)?;
    }
    if old.text != new.text {
        replace_text(node, &new.text, &mut edits)?;
    }
    edits.apply_node(node)
}

fn verify_removal(parts: &Parts, root: Node<'_, '_>, removed: &BTreeSet<&str>) -> Result<()> {
    if removed.is_empty() {
        return Ok(());
    }
    verify::verify_targets(root, removed, true)?;
    if root.descendants().any(|n| {
        n.attribute((LOEXT, "parent-name"))
            .is_some_and(|name| removed.contains(name))
    }) {
        return Err(Error::Unrepresentable);
    }
    for name in parts.names().filter(|name| {
        !matches!(*name, INDEX | CONTENT) && (name.ends_with(".xml") || name.ends_with(".rdf"))
    }) {
        let source = parts.text(name)?;
        if source.contains("content.xml#") || source.contains("&#") {
            verify::verify_targets(parse(source)?.root_element(), removed, false)?;
        }
    }
    Ok(())
}

fn anchors<'a>(node: Node<'a, '_>) -> impl Iterator<Item = &'a str> {
    node.descendants()
        .flat_map(|n| n.attributes())
        .filter_map(|a| {
            matches!(
                (a.namespace(), a.name()),
                (Some(XML | DRAW), "id") | (Some(OFFICE | DRAW), "name")
            )
            .then_some(a.value())
        })
}

fn collect<'a, 'i>(
    root: Node<'a, 'i>,
    before: &Model,
) -> Result<BTreeMap<CommentId, Node<'a, 'i>>> {
    let mut found = BTreeMap::new();
    let spreadsheet = body(root, DocumentApp::Table)?;
    for (sheet, &table) in units(spreadsheet, DocumentApp::Table).zip(before.order()) {
        let mut next = 0;
        for row in axis(sheet, "table-row", ROW_GROUPS) {
            let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
            let mut column = 0;
            for cell in cells(row) {
                let cols = extent(cell, COLUMN_REPEAT, &mut column, COLUMNS)?;
                let Some(node) = annotations(cell).next() else {
                    continue;
                };
                let at = CellAddress {
                    table,
                    row: rows.start,
                    column: cols.start,
                };
                if let Some(key) = before.cell_comment(at)
                    && before.cell_note_visible(key)?.is_some()
                    && (rows.len() != 1
                        || cols.len() != 1
                        || !plain(node)
                        || annotations(cell).count() != 1
                        || found.insert(key, node).is_some())
                {
                    return Err(Error::Unrepresentable);
                }
            }
        }
    }
    Ok(found)
}

fn rebuilt(before: &Model, after: &Model) -> Result<BTreeSet<ObjectId>> {
    if before.order() != after.order() || crate::sheet::metadata_changed(before, after) {
        return Ok(before.order().iter().copied().collect());
    }
    let mut changed = BTreeSet::new();
    for &id in before.order() {
        let (Object::Table(old), Object::Table(new)) = (before.object(id)?, after.object(id)?)
        else {
            return Err(Error::Unrepresentable);
        };
        if !merges::same(old, new) {
            changed.insert(id);
        }
    }
    Ok(changed)
}

fn additions(
    pending: &mut Placements,
    before: Option<&Model>,
    after: &Model,
    originals: &BTreeMap<CommentId, Node<'_, '_>>,
) -> Result<()> {
    for (id, comment) in after.comments() {
        if before.is_some_and(|old| old.comment(id).is_ok()) {
            continue;
        }
        let CommentTarget::Cell(at) = comment.target else {
            return Err(Error::Unrepresentable);
        };
        let visible = after.cell_note_visible(id)?.ok_or(Error::Unrepresentable)?;
        if let Some(old) = before
            && let Some(table) = after.copy_source(at.table)
            && let Some(key) = old.cell_comment(CellAddress { table, ..at })
            && let Some(&node) = originals.get(&key)
        {
            if anchors(node).next().is_some() {
                return Err(Error::Unrepresentable);
            }
            let raw = edited(node, old.comment(key)?, comment, visible)?;
            pending.insert(at, raw, Some(node))?;
        } else {
            pending.insert(at, fresh(comment, visible)?, None)?;
        }
    }
    Ok(())
}

pub(in crate::odf) fn prepare(parts: &Parts, before: &Model, after: &Model) -> Result<Plan> {
    let mut plan = Plan::default();
    if before.comments().next().is_none() {
        additions(&mut plan.pending, None, after, &BTreeMap::new())?;
        return Ok(plan);
    }
    let original = parts.text(CONTENT)?;
    let tree = parse(original)?;
    let root = tree.root_element();
    let originals = collect(root, before)?;
    let rebuild = rebuilt(before, after)?;
    let mut removed = BTreeSet::new();
    let mut edits = Edits::default();
    let mut changed = false;
    for (key, old) in before.comments() {
        let previous = before.cell_note_visible(key)?;
        let current = after.comment(key).ok();
        if previous.is_none() {
            if current != Some(old)
                || before.comment_thread(key)? != after.comment_thread(key)?
                || after.cell_note_visible(key)?.is_some()
            {
                return Err(Error::Unrepresentable);
            }
            continue;
        }
        let &node = originals.get(&key).ok_or(Error::Unrepresentable)?;
        let Some(new) = current else {
            removed.extend(anchors(node));
            edits.replace(node.range(), String::new());
            changed = true;
            continue;
        };
        let CommentTarget::Cell(at) = new.target else {
            return Err(Error::Unrepresentable);
        };
        let visible = after
            .cell_note_visible(key)?
            .ok_or(Error::Unrepresentable)?;
        let detach = old.target != new.target || rebuild.contains(&at.table);
        if !detach && old == new && previous == Some(visible) {
            continue;
        }
        let xml = edited(node, old, new, visible)?;
        if detach {
            plan.pending.insert(at, xml, Some(node))?;
            edits.replace(node.range(), String::new());
        } else {
            edits.replace(node.range(), xml);
        }
        changed = true;
    }
    additions(&mut plan.pending, Some(before), after, &originals)?;
    if changed {
        verify_removal(parts, root, &removed)?;
        let mut source = parts.clone();
        source.set(CONTENT, preserve_extension(root, edits.apply(original)?)?)?;
        plan.source = Some(source);
    }
    Ok(plan)
}

pub(in crate::odf) fn convert(model: &Model, out: &mut Parts) -> Result<()> {
    let mut pending = Placements::default();
    additions(&mut pending, None, model, &BTreeMap::new())?;
    pending.finish(model, out)
}
