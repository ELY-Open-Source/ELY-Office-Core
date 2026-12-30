use std::cell::OnceCell;
use std::collections::BTreeSet;

use eoc_model::{DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use super::{
    COLUMN_REPEAT, COLUMNS, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, TEXT, axis, can_split, cells,
    editable_content, extent, merges, protected, spans, text, typed,
};
use crate::odf::{CONTENT, DRAW, XLINK};
use crate::sheet::{area, formula, region};
use crate::{Error, Result};

fn broken_link<'a>(node: Node<'a, '_>, targets: &OnceCell<BTreeSet<&'a str>>) -> bool {
    if !node.has_tag_name((TEXT, "a")) && !node.has_tag_name((DRAW, "a")) {
        return false;
    }
    let Some(href) = node
        .attribute((XLINK, "href"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return true;
    };
    let Some(fragment) = href.strip_prefix('#') else {
        return false;
    };
    let targets = targets.get_or_init(|| {
        let root = node.document().root_element();
        let mut targets = text::internal_targets(root);
        for n in root.descendants() {
            if n.tag_name().namespace() == Some(TABLE)
                && matches!(
                    n.tag_name().name(),
                    "table" | "named-range" | "named-expression" | "database-range"
                )
                && let Some(name) = n.attribute((TABLE, "name"))
            {
                targets.insert(name);
            }
        }
        targets
    });
    let (sheet, reference) = fragment.rsplit_once('.').unwrap_or(("", fragment));
    if (sheet.is_empty() || targets.contains(sheet.trim_start_matches('$').trim_matches('\'')))
        && area(&reference.replace('$', "")).is_ok()
    {
        return false;
    }
    text::broken_link(node, targets)
}

pub(super) fn expression<'a>(node: Node<'a, '_>, value: &'a str) -> Option<&'a str> {
    let (prefix, body) = value.split_once(":=")?;
    (node.lookup_namespace_uri(Some(prefix))
        == Some("urn:oasis:names:tc:opendocument:xmlns:of:1.2"))
    .then_some(body)
}

pub(super) fn report(
    model: &mut Model,
    id: ObjectId,
    sheet: Node<'_, '_>,
    complete: bool,
) -> Result<()> {
    if super::protection(sheet)? == eoc_model::SheetProtection::Source {
        model.report(DiagnosticKind::ProtectedRegion, Location::Object(id))?;
    }
    let targets = OnceCell::new();
    let mut next_row = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next_row, ROWS)?;
        if rows.len() > 1 && !can_split(row) {
            let span = region(id, rows.clone(), 0..COLUMNS);
            model.report(DiagnosticKind::UnsupportedObject, Location::Cells(span))?;
        }
        let mut next_col = 0;
        for node in cells(row) {
            let cols = extent(node, COLUMN_REPEAT, &mut next_col, COLUMNS)?;
            let cell = region(id, rows.clone(), cols.clone());
            if protected(node)? {
                model.report(DiagnosticKind::ProtectedRegion, Location::Cells(cell))?;
            }
            if node.descendants().any(|n| broken_link(n, &targets)) {
                model.report(DiagnosticKind::BrokenLink, Location::Cells(cell))?;
            }
            if complete && node.has_tag_name((TABLE, "covered-table-cell")) {
                continue;
            }
            if node.has_attribute((TABLE, "formula"))
                && let eoc_model::Object::Table(table) = model.object(id)?
                && super::scenario::member(table, rows.start, cols.start)
            {
                continue;
            }
            if node.has_attribute((TABLE, super::matrix::HEIGHT))
                && let eoc_model::Object::Table(table) = model.object(id)?
                && table
                    .formula_region(rows.start, cols.start)
                    .is_some_and(|r| r.anchor() == (rows.start, cols.start))
            {
                let value = node
                    .attribute((TABLE, "formula"))
                    .ok_or(Error::InvalidXml)?;
                formula::report(
                    model,
                    CONTENT,
                    node,
                    cell,
                    expression(node, value),
                    true,
                    true,
                )?;
                continue;
            }
            let mut covered = false;
            spans(node, &rows, &cols, |vertical, horizontal| {
                if complete && merges::ordinary(node) {
                    return Ok(());
                }
                let span = region(id, vertical, horizontal);
                model.report(DiagnosticKind::UnsupportedObject, Location::Cells(span))?;
                covered = true;
                Ok(())
            })?;
            if let Some(value) = node.attribute((TABLE, "formula")) {
                let editable = !covered
                    && rows.len() == 1
                    && cols.len() == 1
                    && super::cache::eligible(node, complete)?
                    && typed::formula(node).is_some();
                formula::report(
                    model,
                    CONTENT,
                    node,
                    cell,
                    expression(node, value),
                    true,
                    editable,
                )?;
                if editable {
                    model.record_formula_cache(
                        cell,
                        super::cache::cached_in_sheet(
                            node,
                            complete,
                            model.calculation_settings().date_system,
                        )?,
                    )?;
                    continue;
                }
            }
            let unsupported = !typed::scalar(node)
                || match editable_content(node) {
                    Ok(p) => p.is_some_and(|n| !text::editable(n)),
                    Err(Error::Unrepresentable) => true,
                    Err(error) => return Err(error),
                };
            if !covered && (unsupported || (cols.len() > 1 && !can_split(node))) {
                model.report(DiagnosticKind::UnsupportedObject, Location::Cells(cell))?;
            }
        }
    }
    Ok(())
}
