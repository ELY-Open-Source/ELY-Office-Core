use std::collections::{BTreeSet, HashSet};

use eoc_model::{CellRange, CellValue, PivotCache, PivotField, PivotLayout, PivotMeasure, Table};
use roxmltree::Node;

use super::groups::Members;
use super::{
    Book, FIELD, FUNCTIONS, GROUPS, LEVEL, TABLE, attr, flag, groups, known, one, sheet, spend,
};
use crate::{Error, Result};

const SUBTOTALS: &str = "data-pilot-subtotals";
const MEMBERS: &str = "data-pilot-members";

fn subtotal(level: Node<'_, '_>) -> Result<bool> {
    let Some(list) = one(level, SUBTOTALS)? else {
        return Ok(false);
    };
    known(list, &[], &["data-pilot-subtotal"])?;
    let Some(entry) = one(list, "data-pilot-subtotal")? else {
        return Ok(false);
    };
    known(entry, &["function"], &[])?;
    if attr(entry, "function")? != "auto" {
        return Err(Error::Unsupported);
    }
    Ok(true)
}

fn members(
    list: Node<'_, '_>,
    items: &Members,
    field: &mut PivotField,
    budget: &mut usize,
) -> Result<()> {
    known(list, &[], &["data-pilot-member"])?;
    let mut seen = BTreeSet::new();
    let mut include = Vec::new();
    for member in list.children().filter(Node::is_element) {
        known(member, &["name", "display", "show-details"], &[])?;
        if !flag(member, "show-details", true)? {
            return Err(Error::Unsupported);
        }
        let item = items.get(attr(member, "name")?)?;
        if !seen.insert(item.clone()) {
            return Err(Error::InvalidXml);
        }
        if flag(member, "display", true)? {
            spend(budget, size_of_val(&item))?;
            include.push(item);
        }
    }
    for value in items.iter().filter(|v| !seen.contains(*v)) {
        spend(budget, size_of_val(value))?;
        include.push(value.clone());
    }
    if !seen.is_empty() {
        field.include = Some(include);
    }
    Ok(())
}

fn dimension(
    book: &Book<'_>,
    node: Node<'_, '_>,
    layout: &PivotLayout,
    id: u32,
    budget: &mut usize,
) -> Result<PivotField> {
    let mut field = PivotField::new(id);
    let group = one(node, GROUPS)?;
    let selected = node.attribute((TABLE, "selected-page"));
    let mut list = None;
    if let Some(level) = one(node, LEVEL)? {
        known(
            level,
            &["show-empty"],
            &[SUBTOTALS, MEMBERS, "data-pilot-layout-info"],
        )?;
        if flag(level, "show-empty", false)? {
            return Err(Error::Unsupported);
        }
        if let Some(info) = one(level, "data-pilot-layout-info")? {
            known(info, &["add-empty-lines", "layout-mode"], &[])?;
            if flag(info, "add-empty-lines", false)?
                || attr(info, "layout-mode")? != "tabular-layout"
            {
                return Err(Error::Unsupported);
            }
        }
        field.subtotal = subtotal(level)?;
        list = one(level, MEMBERS)?;
    }
    if group.is_some() || selected.is_some() || list.is_some() {
        let source = layout.source;
        let table = sheet(book.model, source.table)?;
        let values = Members::collect(table, source, id, budget)?;
        match (group, selected, list) {
            (Some(groups), None, None) => groups::read(book, groups, &mut field, &values, budget)?,
            (None, Some(name), None) => field.include = Some(vec![values.get(name)?]),
            (None, None, Some(list)) => members(list, &values, &mut field, budget)?,
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(field)
}

// ODF has no per-measure caption attribute. Accept labels only from a complete matching header row.
fn captions(
    output: CellRange,
    cache: &PivotCache,
    spec: &PivotLayout,
    table: &Table,
    budget: &mut usize,
) -> Result<Option<Vec<String>>> {
    let width = spec.values.len() as u32;
    let (rows, first) = spec.plain_headings();
    let row = spec.filter_rows() + rows - 1;
    if row >= output.row_count || first + width > output.column_count {
        return Ok(None);
    }
    let text = |r, c| label(table, output, r, c);
    for (i, field) in spec.rows.iter().enumerate() {
        if text(row, i as u32).as_deref() != Some(&cache.fields()[field.field as usize]) {
            return Ok(None);
        }
    }
    let mut captions = Vec::new();
    let mut names = HashSet::new();
    for col in first..first + width {
        let Some(s) = text(row, col) else {
            return Ok(None);
        };
        spend(budget, s.len())?;
        if !names.insert(s.to_lowercase()) {
            return Ok(None);
        }
        captions.push(s);
    }
    let count = if spec.columns.is_empty() {
        1
    } else {
        (output.column_count - first) / width
    };
    for block in 1..count {
        for (i, expected) in captions.iter().enumerate() {
            if text(row, first + width * block + i as u32).as_ref() != Some(expected) {
                return Ok(None);
            }
        }
    }
    Ok(Some(captions))
}

fn label(table: &Table, output: CellRange, row: u32, column: u32) -> Option<String> {
    match table.value(output.first_row + row, output.first_column + column) {
        CellValue::Text(s) if !s.trim().is_empty() => Some(s),
        _ => None,
    }
}

/// Finds out from the cells whether a report has the rows that Excel needs, and how it names its values.
fn headings(
    book: &Book<'_>,
    output: CellRange,
    cache: &PivotCache,
    spec: &mut PivotLayout,
    budget: &mut usize,
) -> Result<()> {
    let table = sheet(book.model, output.table)?;
    let pages = spec.pages.len() as u32;
    let filled = |column| {
        let (row, column) = (output.first_row + pages, output.first_column + column);
        table.value(row, column) != CellValue::Blank
    };
    let close = pages > 0 && pages < output.row_count && (0..output.column_count).any(filled);
    spec.tight = close;
    if spec.values.is_empty() {
        return Ok(());
    }
    let mut found = captions(output, cache, spec, table, budget)?;
    if found.is_none() && pages == 0 {
        spec.tight = true;
        found = captions(output, cache, spec, table, budget)?;
        spec.tight = found.is_some();
    }
    let Some(captions) = found else {
        return Ok(());
    };
    let width = spec.values.len() as u32;
    let (rows, first) = spec.plain_headings();
    let row = spec.filter_rows() + rows - 1;
    for (value, name) in spec.values.iter_mut().zip(captions) {
        value.caption = name;
    }
    if spec.column_grand_totals && !spec.rows.is_empty() && output.row_count > row + 1 {
        spec.grand_total_caption = label(table, output, output.row_count - 1, 0);
    } else if spec.row_grand_totals && !spec.columns.is_empty() {
        let count = (output.column_count - first) / width;
        let above = row - spec.columns.len() as u32;
        spec.grand_total_caption = label(table, output, above, first + width * (count - 1));
    }
    Ok(())
}

pub(super) fn read(
    book: &Book<'_>,
    node: Node<'_, '_>,
    output: CellRange,
    cache: &PivotCache,
    layout: &mut PivotLayout,
    budget: &mut usize,
) -> Result<()> {
    let mut data_axis = false;
    for item in node.children().filter(|n| n.has_tag_name((TABLE, FIELD))) {
        known(
            item,
            &[
                "source-field-name",
                "orientation",
                "selected-page",
                "function",
                "is-data-layout-field",
                "used-hierarchy",
            ],
            &[LEVEL, GROUPS],
        )?;
        if item
            .attribute((TABLE, "used-hierarchy"))
            .is_some_and(|s| s != "0")
        {
            return Err(Error::Unsupported);
        }
        let orientation = attr(item, "orientation")?;
        let name = attr(item, "source-field-name")?;
        if flag(item, "is-data-layout-field", false)? {
            if data_axis || orientation != "column" || item.children().any(|n| n.is_element()) {
                return Err(Error::Unsupported);
            }
            data_axis = true;
            continue;
        }
        if (orientation == "page") != item.has_attribute((TABLE, "selected-page")) {
            return Err(Error::Unsupported);
        }
        let groups = one(item, GROUPS)?;
        let source = groups
            .map(|n| attr(n, "source-field-name"))
            .transpose()?
            .unwrap_or(name);
        let id = cache.position(source).ok_or(Error::Unsupported)?;
        if orientation == "data" {
            known(
                item,
                &[
                    "source-field-name",
                    "orientation",
                    "function",
                    "is-data-layout-field",
                    "used-hierarchy",
                ],
                &[],
            )?;
            let key = item.attribute((TABLE, "function")).unwrap_or("auto");
            let function = FUNCTIONS
                .iter()
                .find(|(_, name)| *name == key)
                .ok_or(Error::Unsupported)?
                .0;
            layout.values.push(PivotMeasure::new(id, function, source));
            continue;
        }
        if item.has_attribute((TABLE, "function")) || name != source {
            return Err(Error::Unsupported);
        }
        let field = dimension(book, item, layout, id, budget)?;
        match orientation {
            "row" => layout.rows.push(field),
            "column" if !data_axis => layout.columns.push(field),
            "page" => layout.pages.push(field),
            _ => return Err(Error::Unsupported),
        }
    }
    if (layout.values.len() > 1 && !data_axis)
        || layout
            .pages
            .iter()
            .any(|page| !layout.values.iter().any(|v| v.field == page.field))
    {
        return Err(Error::Unsupported);
    }
    headings(book, output, cache, layout, budget)
}
