use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CalculatedValue, CellAddress, CellKind, DateSystem, Object, ObjectId, Snapshot};
use roxmltree::Node;

use super::{
    COLUMN_REPEAT, COLUMNS, OFFICE, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, TEXT, append,
    append_attribute, axis, cells, constraints::expression, dates, extent, positive, protected,
    spans, text,
};
use crate::odf::{self, CONTENT};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) type Updates<'a> = BTreeMap<u32, BTreeMap<u32, Option<&'a CalculatedValue>>>;

pub(crate) fn eligible(cell: Node<'_, '_>, complete: bool) -> Result<bool> {
    if !cell.has_tag_name((TABLE, "table-cell"))
        || cell
            .attribute((TABLE, "formula"))
            .and_then(|value| expression(cell, value))
            .is_none_or(|value| value.trim().is_empty())
        || protected(cell)?
        || positive(cell, COLUMN_REPEAT)? != 1
    {
        return Ok(false);
    }
    if let Some(row) = cell.parent_element()
        && row.has_tag_name((TABLE, "table-row"))
        && positive(row, ROW_REPEAT)? != 1
    {
        return Ok(false);
    }
    let key = match cell.attribute((OFFICE, "value-type")) {
        None => None,
        Some("float") => Some("value"),
        Some("date") => {
            let raw = cell
                .attribute((OFFICE, "date-value"))
                .ok_or(Error::InvalidXml)?;
            match dates::value("date", raw, DateSystem::ODF) {
                Ok(_) => Some("date-value"),
                Err(Error::Unsupported) => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Some("boolean") => Some("boolean-value"),
        Some("string") => Some("string-value"),
        Some("error") if super::typed::errors(cell) => Some("error"),
        _ => return Ok(false),
    };
    if cell.attributes().any(|a| match a.namespace() {
        Some(OFFICE) => a.name() != "value-type" && Some(a.name()) != key,
        Some(TABLE) => match a.name() {
            "number-rows-spanned" | "number-columns-spanned" => !complete,
            "number-matrix-rows-spanned" | "number-matrix-columns-spanned" => true,
            _ => false,
        },
        _ => matches!(a.name(), "formula" | "value-type"),
    }) {
        return Ok(false);
    }
    Ok(plain_content(cell))
}

pub(super) fn plain_content(cell: Node<'_, '_>) -> bool {
    let mut paragraph = false;
    for child in cell.children() {
        if super::notes::plain(child) {
            continue;
        }
        if child.is_element() {
            if paragraph || !child.has_tag_name((TEXT, "p")) || !child.children().all(text::plain) {
                return false;
            }
            paragraph = true;
        } else if child.is_text() && child.text().is_some_and(|s| !s.trim_ascii().is_empty()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
fn cached(cell: Node<'_, '_>) -> Result<Option<CalculatedValue>> {
    cached_in_sheet(cell, false, dates::epoch(cell.document().root_element())?)
}

pub(super) fn cached_in_sheet(
    cell: Node<'_, '_>,
    complete: bool,
    system: DateSystem,
) -> Result<Option<CalculatedValue>> {
    if !eligible(cell, complete)? {
        return Ok(None);
    }
    stored(cell, system)
}

pub(super) fn stored(cell: Node<'_, '_>, system: DateSystem) -> Result<Option<CalculatedValue>> {
    let value = match cell.attribute((OFFICE, "value-type")) {
        Some("float") => {
            let value = cell.attribute((OFFICE, "value")).ok_or(Error::InvalidXml)?;
            CalculatedValue::Number(crate::xml::finite_number(value)?)
        }
        Some("time") => {
            let raw = cell
                .attribute((OFFICE, "time-value"))
                .ok_or(Error::InvalidXml)?;
            CalculatedValue::Number(dates::value("time", raw, system)?)
        }
        Some("date") => {
            let raw = cell
                .attribute((OFFICE, "date-value"))
                .ok_or(Error::InvalidXml)?;
            CalculatedValue::Number(dates::value("date", raw, system)?)
        }
        Some("boolean") => {
            let raw = cell
                .attribute((OFFICE, "boolean-value"))
                .ok_or(Error::InvalidXml)?;
            CalculatedValue::Boolean(match raw.trim() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err(Error::InvalidXml),
            })
        }
        Some("string") => {
            CalculatedValue::Text(if let Some(s) = cell.attribute((OFFICE, "string-value")) {
                s.to_owned()
            } else if let Some(p) = cell.children().find(|n| n.has_tag_name((TEXT, "p"))) {
                text::read(p, MAX_EXPANDED_BYTES)?
            } else {
                String::new()
            })
        }
        Some("error") if super::typed::errors(cell) => CalculatedValue::Error(
            cell.attribute((OFFICE, "error"))
                .filter(|s| !s.is_empty())
                .ok_or(Error::InvalidXml)?
                .to_owned(),
        ),
        Some("void") => CalculatedValue::Blank,
        _ => return Ok(None),
    };
    Ok(Some(value))
}

fn prefix(cell: Node<'_, '_>, attrs: &mut String) -> String {
    if let Some(name) = cell.lookup_prefix(OFFICE) {
        return name.to_owned();
    }
    let mut name = "office".to_owned();
    let mut n = 0;
    while cell.lookup_namespace_uri(Some(&name)).is_some() {
        n += 1;
        name = format!("office{n}");
    }
    attrs.push_str(&format!(r#"xmlns:{name}="{OFFICE}" "#));
    name
}

fn set_attributes(
    cell: Node<'_, '_>,
    kind: &str,
    key: &str,
    encoded: String,
    edits: &mut Edits,
) -> Result<()> {
    let old_type = cell.attribute_node((OFFICE, "value-type"));
    let old_value = cell
        .attributes()
        .find(|a| a.namespace() == Some(OFFICE) && a.name() != "value-type");
    let mut extra = String::new();
    if old_type.is_none() || old_value.is_none() {
        let ns = prefix(cell, &mut extra);
        if old_type.is_none() {
            extra.push_str(&format!(r#"{ns}:value-type="{kind}" "#));
        }
        if old_value.is_none() {
            append(&mut extra, &format!(r#"{ns}:{key}=""#))?;
            append(&mut extra, &encoded)?;
            append(&mut extra, r#"" "#)?;
        }
        let at = cell
            .attribute_node((TABLE, "formula"))
            .ok_or(Error::Unrepresentable)?
            .range()
            .start;
        edits.replace(at..at, extra);
    }
    if let Some(attr) = old_type
        && attr.value() != kind
    {
        edits.replace(attr.range_value(), kind.into());
    }
    if let Some(attr) = old_value {
        if attr.name() != key {
            let range = attr.range();
            let raw = &cell.document().input_text()[range.clone()];
            let start = range.start + raw.find(':').ok_or(Error::InvalidXml)? + 1;
            edits.replace(start..start + attr.name().len(), key.into());
        }
        edits.replace(attr.range_value(), encoded);
    }
    Ok(())
}

fn update(
    cell: Node<'_, '_>,
    result: Option<&CalculatedValue>,
    edits: &mut Edits,
    remaining: &mut usize,
    complete: bool,
    system: DateSystem,
) -> Result<()> {
    if !eligible(cell, complete)? {
        return Err(Error::Unrepresentable);
    }
    if result.is_some() && stored(cell, system)?.as_ref() == result {
        return Ok(());
    }
    let Some(result) = result else {
        // The formula is retained without a stored result until its inputs have been recalculated.
        for attr in cell.attributes().filter(|a| a.namespace() == Some(OFFICE)) {
            edits.replace(attr.range(), String::new());
        }
        if let Some(p) = cell.children().find(|n| n.has_tag_name((TEXT, "p")))
            && p.has_children()
        {
            edits.set_inner(p, String::new())?;
        }
        return Ok(());
    };
    let number;
    let (kind, key, raw, display) = match result {
        CalculatedValue::Number(n) if cell.attribute((OFFICE, "value-type")) == Some("date") => {
            number = dates::write("date", *n, system)?;
            ("date", "date-value", number.as_str(), number.as_str())
        }
        CalculatedValue::Number(n) if n.is_finite() => {
            number = n.to_string();
            ("float", "value", number.as_str(), number.as_str())
        }
        CalculatedValue::Boolean(true) => ("boolean", "boolean-value", "true", "TRUE"),
        CalculatedValue::Boolean(false) => ("boolean", "boolean-value", "false", "FALSE"),
        CalculatedValue::Text(s) => ("string", "string-value", s.as_str(), s.as_str()),
        CalculatedValue::Error(code) if super::typed::errors(cell) && !code.is_empty() => {
            ("error", "error", code.as_str(), code.as_str())
        }
        CalculatedValue::Error(_) | CalculatedValue::Number(_) | CalculatedValue::Blank => {
            return Err(Error::Unrepresentable);
        }
    };
    if raw.len() > *remaining {
        return Err(Error::Limit);
    }
    let mut encoded = String::new();
    append_attribute(&mut encoded, raw)?;
    *remaining = remaining.checked_sub(encoded.len()).ok_or(Error::Limit)?;
    set_attributes(cell, kind, key, encoded, edits)?;
    if let Some(p) = cell.children().find(|n| n.has_tag_name((TEXT, "p"))) {
        let value = text::content(display, p.lookup_namespace_uri(Some("text")) != Some(TEXT))?;
        *remaining = remaining.checked_sub(value.len()).ok_or(Error::Limit)?;
        edits.set_inner(p, value)
    } else {
        let value = text::paragraph(display)?;
        *remaining = remaining.checked_sub(value.len()).ok_or(Error::Limit)?;
        edits.append(cell, value)
    }
}

fn write_sheet(
    sheet: Node<'_, '_>,
    updates: &Updates<'_>,
    edits: &mut Edits,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<()> {
    if protected(sheet)? {
        return Err(Error::Unrepresentable);
    }
    let complete = super::merges::complete(sheet)?;
    let mut matched = 0;
    let mut next_row = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next_row, ROWS)?;
        let mut next_col = 0;
        for cell in cells(row) {
            let cols = extent(cell, COLUMN_REPEAT, &mut next_col, COLUMNS)?;
            spans(cell, &rows, &cols, |vertical, horizontal| {
                if complete && super::merges::ordinary(cell) {
                    return Ok(());
                }
                if updates
                    .range(vertical)
                    .any(|(_, row)| row.range(horizontal.clone()).next().is_some())
                {
                    return Err(Error::Unrepresentable);
                }
                Ok(())
            })?;
            if let Some(result) = updates
                .get(&rows.start)
                .and_then(|row| row.get(&cols.start))
            {
                update(cell, *result, edits, remaining, complete, system)?;
                matched += 1;
            }
        }
    }
    if matched != updates.values().map(BTreeMap::len).sum::<usize>() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(crate) fn write(
    parts: &mut Parts,
    before: &eoc_model::Model,
    snapshot: &Snapshot,
) -> Result<()> {
    if snapshot.recalculate_on_load().is_some() {
        return Err(Error::Unrepresentable);
    }
    write_values(parts, before, snapshot)
}

pub(crate) fn write_values(
    parts: &mut Parts,
    before: &eoc_model::Model,
    snapshot: &Snapshot,
) -> Result<()> {
    let mut updates = BTreeMap::<ObjectId, Updates<'_>>::new();
    // The cell writer leaves an unchanged formula alone, with the result of what stood there before.
    let replaced: BTreeSet<_> = snapshot
        .model()
        .replaced_formula_caches(before)
        .into_iter()
        .collect();
    let placed = snapshot.model().placed_formula_caches(before);
    let placed: BTreeSet<_> = placed.into_keys().collect();
    for at in snapshot
        .pending_formulas()
        .chain(eoc_table::calculation::stale_caches(before, snapshot)?)
        .chain(replaced.iter().copied())
    {
        // Members of an array that moved are written anew and have no result to lose.
        if placed.contains(&at)
            && !replaced.contains(&at)
            && matches!(snapshot.model().object(at.table)?, Object::Table(table)
                if table.formula(at.row, at.column).is_none())
        {
            continue;
        }
        if snapshot.model().formula_cache(at).is_some()
            || replaced.contains(&at)
            || matches!(snapshot.model().object(at.table)?, eoc_model::Object::Table(table)
                if table.formula_region(at.row,at.column).is_some()
                    || table.cell(at.row,at.column).is_some_and(|cell| !cell.text.is_empty()))
        {
            updates
                .entry(at.table)
                .or_default()
                .entry(at.row)
                .or_default()
                .insert(at.column, None);
        }
    }
    for (at, _) in snapshot.calculated_cells() {
        let value = snapshot.confirmed_result(at);
        if value.is_none()
            && matches!(snapshot.model().object(at.table)?, eoc_model::Object::Table(table)
                if table.formula(at.row, at.column).is_none())
        {
            continue;
        }
        updates
            .entry(at.table)
            .or_default()
            .entry(at.row)
            .or_default()
            .insert(at.column, value);
    }
    // A confirmed result that equals the stored one is not listed as calculated, but a cell that was
    // written anew has lost it.
    let model = snapshot.model();
    let mut rewritten = placed;
    for &id in model.order() {
        let (Ok(Object::Table(new)), Ok(Object::Table(old))) =
            (model.object(id), before.object(id))
        else {
            continue;
        };
        let cells = new.indexed_cells(CellKind::Formula);
        let changed = cells.filter(|&(row, column)| old.cell(row, column) != new.cell(row, column));
        rewritten.extend(changed.map(|(row, column)| CellAddress {
            table: id,
            row,
            column,
        }));
    }
    for at in rewritten {
        if let Some(value) = snapshot.confirmed_result(at) {
            updates
                .entry(at.table)
                .or_default()
                .entry(at.row)
                .or_default()
                .insert(at.column, Some(value));
        }
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut matrices = super::matrix::plans(before, snapshot, &mut updates, &mut remaining)
        .inspect_err(|code| eprintln!("stage=ods_matrix_plan code={code:?}"))?;
    if updates.is_empty() && matrices.is_empty() {
        return Ok(());
    }
    let source = parts.text(CONTENT)?;
    let doc = xml::parse(source)?;
    let body = odf::body(doc.root_element(), DocumentApp::Table)?;
    let system = dates::epoch(doc.root_element())?;
    let mut edits = Edits::default();
    {
        let mut sheets = odf::units(body, DocumentApp::Table);
        for id in snapshot.model().order() {
            let sheet = sheets.next().ok_or(Error::Unrepresentable)?;
            if let Some(changes) = matrices.remove(id) {
                super::matrix::write_sheet(sheet, &changes, &mut edits, &mut remaining, system)
                    .inspect_err(|code| eprintln!("stage=ods_matrix_output code={code:?}"))?;
            }
            if let Some(changes) = updates.remove(id) {
                write_sheet(sheet, &changes, &mut edits, &mut remaining, system)
                    .inspect_err(|code| eprintln!("stage=ods_scalar_cache code={code:?}"))?;
            }
        }
        if sheets.next().is_some() || !updates.is_empty() || !matrices.is_empty() {
            return Err(Error::Unrepresentable);
        }
    }
    let content = edits
        .apply(source)
        .inspect_err(|code| eprintln!("stage=ods_cache_edits code={code:?}"))?;
    if content == source {
        return Ok(());
    }
    parts
        .entries()
        .filter(|entry| entry.name != CONTENT)
        .try_fold(MAX_EXPANDED_BYTES - content.len(), |left, part| {
            left.checked_sub(part.size).ok_or(Error::Limit)
        })?;
    xml::parse(&content)?;
    parts.set(CONTENT, content)
}

#[cfg(test)]
mod tests;
