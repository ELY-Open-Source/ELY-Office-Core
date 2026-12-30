use std::collections::BTreeMap;

use eoc_model::{CalculatedValue, DateSystem, ObjectId, Snapshot};
use roxmltree::Node;

use super::{cells, child, children, root, rows, strings, update, worksheets};
use crate::opc::Opc;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

type Updates<'a> = BTreeMap<(u32, u32), &'a CalculatedValue>;

pub(crate) fn error_code(text: &str) -> bool {
    matches!(
        text,
        "#NULL!" | "#DIV/0!" | "#VALUE!" | "#REF!" | "#NAME?" | "#NUM!" | "#N/A"
    )
}

pub(crate) fn ordinary(cell: Node<'_, '_>) -> Result<bool> {
    let Some(f) = child(cell, "f")? else {
        return Ok(false);
    };
    if child(cell, "is")?.is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(matches!(strings::kind(cell), "n" | "b" | "str" | "e" | "d")
        && !cell.has_attribute("cm")
        && !cell.has_attribute("vm")
        && f.parent() == Some(cell)
        && matches!(f.attribute("t"), None | Some("normal"))
        && f.attributes()
            .all(|a| a.namespace().is_none() && matches!(a.name(), "t" | "ca"))
        && f.children().all(|n| n.is_text())
        && f.text().is_some_and(|text| !text.trim().is_empty()))
}

pub(crate) fn cached(cell: Node<'_, '_>, system: DateSystem) -> Result<Option<CalculatedValue>> {
    if !ordinary(cell)? {
        return Ok(None);
    }
    let Some(value) = child(cell, "v")? else {
        return Ok(None);
    };
    let text = strings::value(value)?;
    let result = match strings::kind(cell) {
        "n" | "d" if text.is_empty() => return Ok(None),
        "n" => CalculatedValue::Number(crate::xml::finite_number(&text)?),
        "d" => CalculatedValue::Number(super::iso::date(&text, system)?),
        "b" => CalculatedValue::Boolean(match text.trim() {
            "0" => false,
            "1" => true,
            _ => return Err(Error::InvalidXml),
        }),
        "str" => CalculatedValue::Text(text),
        "e" if error_code(&text) => CalculatedValue::Error(text),
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[cfg(test)]
fn recalculate_on_load(parts: &Parts) -> Result<bool> {
    Ok(super::settings::read(&Opc::open(parts)?)?.full_calc_on_load)
}

fn apply(out: &mut Parts, path: &str, source: &str, edits: Edits) -> Result<()> {
    let mut updated = edits.apply(source)?;
    if updated == source {
        return Ok(());
    }
    if source.contains("AlternateContent")
        && let Some(merged) = xml::sync(source, &updated)?
    {
        updated = merged;
    }
    out.set(path, updated)
}

fn set_cache(
    edits: &mut Edits,
    cell: Node<'_, '_>,
    result: &CalculatedValue,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<()> {
    if !ordinary(cell)? {
        return Err(Error::Unrepresentable);
    }
    let f = child(cell, "f")?.ok_or(Error::Unrepresentable)?;
    let old = child(cell, "v")?;
    if let Some(value) = old
        && (!strings::plain_value(value) || value.range().start < f.range().end)
    {
        return Err(Error::Unrepresentable);
    }
    if cached(cell, system)?.as_ref() == Some(result) {
        return Ok(());
    }
    let (kind, text, preserve) = match result {
        CalculatedValue::Number(n) if strings::kind(cell) == "d" => {
            ("d", super::iso::write(*n, system)?, false)
        }
        CalculatedValue::Number(n) if n.is_finite() => ("n", n.to_string(), false),
        CalculatedValue::Boolean(b) => ("b", u8::from(*b).to_string(), false),
        CalculatedValue::Text(s) => ("str", strings::encode(s)?, s.trim() != s),
        CalculatedValue::Error(code) if error_code(code) => ("e", strings::encode(code)?, false),
        CalculatedValue::Error(_) | CalculatedValue::Number(_) | CalculatedValue::Blank => {
            return Err(Error::Unrepresentable);
        }
    };
    *remaining = remaining.checked_sub(text.len()).ok_or(Error::Limit)?;
    if strings::kind(cell) != kind {
        if let Some(attr) = xml::unqualified(cell, "t") {
            edits.replace(attr.range_value(), kind.to_owned());
        } else {
            update::insert_attr(edits, cell, format!(r#" t="{kind}""#))?;
        }
    }
    if let Some(value) = old {
        if preserve && value.ancestors().find_map(|n| n.attribute(SPACE)) != Some("preserve") {
            if let Some(space) = value.attribute_node(SPACE) {
                edits.replace(space.range_value(), "preserve".into());
            } else {
                update::insert_attr(edits, value, r#" xml:space="preserve""#.into())?;
            }
        }
        edits.set_inner(value, text)?;
    } else {
        let ns = cell.tag_name().namespace().ok_or(Error::InvalidXml)?;
        let space = if preserve {
            r#" xml:space="preserve""#
        } else {
            ""
        };
        let at = f.range().end;
        edits.replace(at..at, format!(r#"<v xmlns="{ns}"{space}>{text}</v>"#));
    }
    Ok(())
}

fn set_sheet(
    out: &mut Parts,
    path: &str,
    source: &str,
    ns: &str,
    updates: &Updates<'_>,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<()> {
    let doc = xml::parse(source)?;
    let sheet = root(&doc, ns, "worksheet")?;
    if let Some(merged) = child(sheet, "mergeCells")? {
        for entry in children(merged, "mergeCell") {
            update::check_range(
                updates,
                entry.attribute("ref").ok_or(Error::InvalidXml)?,
                true,
            )?;
        }
    }
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    let mut matched = 0;
    for row in rows(data) {
        let (r, row) = row?;
        for item in cells(row, r) {
            let (c, cell) = item?;
            if let Some(range) = child(cell, "f")?.and_then(|f| f.attribute("ref")) {
                update::check_range(updates, range, false)?;
            }
            if let Some(value) = updates.get(&(r, c)) {
                set_cache(&mut edits, cell, value, remaining, system)?;
                matched += 1;
            }
        }
    }
    if matched != updates.len() {
        return Err(Error::Unrepresentable);
    }
    apply(out, path, source, edits)
}

// Scalar cache values cannot encode spill ownership or the clearing of previous members.
pub(crate) fn require_scalar(snapshot: &Snapshot) -> Result<()> {
    if snapshot
        .spills()
        .any(|(_, area)| area.row_count != 1 || area.column_count != 1)
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(crate) fn write(
    parts: &mut Parts,
    before: &eoc_model::Model,
    snapshot: &Snapshot,
    order: &[ObjectId],
) -> Result<()> {
    require_scalar(snapshot)?;
    let mut updates = BTreeMap::<ObjectId, Updates<'_>>::new();
    let mut recalculate = if snapshot.pending_formulas().next().is_some()
        || !eoc_table::calculation::stale_caches(before, snapshot)?.is_empty()
    {
        Some(true)
    } else {
        snapshot.recalculate_on_load()
    };
    for (at, _) in snapshot.calculated_cells() {
        let Some(value) = snapshot.confirmed_result(at) else {
            recalculate = Some(true);
            continue;
        };
        updates
            .entry(at.table)
            .or_default()
            .insert((at.row, at.column), value);
    }
    if updates.is_empty() && recalculate.is_none() {
        return Ok(());
    }
    let book = Opc::open(parts)?;
    let (_, paths) = worksheets(&book)?;
    if paths.len() != order.len() {
        return Err(Error::Unrepresentable);
    }
    let mut out = parts.clone();
    if let Some(enabled) = recalculate {
        let mut settings = super::settings::read(&book)?;
        settings.full_calc_on_load = enabled;
        super::settings::write(&mut out, settings)?;
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    for (path, id) in paths.iter().zip(order) {
        if let Some(changes) = updates.remove(id) {
            set_sheet(
                &mut out,
                path,
                book.xml(path)?,
                book.class.sheet(),
                &changes,
                &mut remaining,
                snapshot.model().calculation_settings().date_system,
            )?;
        }
    }
    if !updates.is_empty() {
        return Err(Error::Unrepresentable);
    }
    out.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    *parts = out;
    Ok(())
}

#[cfg(test)]
mod tests;
