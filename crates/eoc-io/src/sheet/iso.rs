use std::collections::BTreeMap;

use eoc_model::{CellAddress, CellValue, DateSystem, EditTarget, Model, ObjectId};
use roxmltree::Node;

use super::{cache, cells, child, children, root, strings, update};
use crate::odf::sheet::dates;
use crate::xml::Edits;
use crate::xml::blocks::{Blocks, List};
use crate::{Error, Result};

// ISO 8601 uses civil dates even when Excel supplies non-Gregorian display labels.
pub(crate) fn date(text: &str, system: DateSystem) -> Result<f64> {
    let text = match text.split_once('T') {
        Some((_, time)) => {
            if time.starts_with("24:") {
                return Err(Error::InvalidXml);
            }
            text.strip_suffix('Z').unwrap_or(text)
        }
        None => text,
    };
    if matches!(text.get(..10), Some("1900-01-00" | "1900-02-29")) {
        return Err(Error::InvalidXml);
    }
    dates::date(text, system)
}

fn checked(mut result: String, serial: f64, target: DateSystem) -> Result<String> {
    // Serial zero has a Gregorian equivalent. The fictitious leap day has none.
    if target == DateSystem::Excel1900 && result.starts_with("1900-01-00") {
        result.replace_range(..10, "1899-12-31");
    }
    if date(&result, target).is_ok_and(|n| n.to_bits() == serial.to_bits()) {
        Ok(result)
    } else {
        Err(Error::Unrepresentable)
    }
}

pub(super) fn write(serial: f64, system: DateSystem) -> Result<String> {
    checked(dates::write("date", serial, system)?, serial, system)
}

fn rebased(text: &str, source: DateSystem, target: DateSystem) -> Result<String> {
    let serial = date(text, source)?;
    let (year, month, day) = target
        .date(serial.floor() as i64)
        .map_err(|_| Error::Unrepresentable)?;
    let suffix = text.get(10..).ok_or(Error::Unrepresentable)?;
    checked(
        format!("{year:04}-{month:02}-{day:02}{suffix}"),
        serial,
        target,
    )
}

fn check_value(cell: Node<'_, '_>, value: Node<'_, '_>) -> Result<()> {
    if value.parent() != Some(cell) || !strings::plain_value(value) {
        return Err(Error::Unrepresentable);
    }
    if let Some(formula) = child(cell, "f")? {
        if !cache::ordinary(cell)? || value.range().start < formula.range().end {
            return Err(Error::Unrepresentable);
        }
    } else if strings::editable_value(cell, &[])? != Some(value) {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

// Only the ISO cells still present after ordinary writes need a new calendar spelling.
pub(super) fn rebase(
    source: String,
    ns: &str,
    from: DateSystem,
    model: &Model,
    table: ObjectId,
) -> Result<String> {
    let target = model.calculation_settings().date_system;
    let values = eoc_table::workbook::cells(model, table)?;
    if !source.contains(r#""d""#) && !source.contains("'d'") {
        return Ok(source);
    }
    let body = Blocks::split(&source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let mut edits = Edits::default();
    let mut changed = BTreeMap::new();
    body.edit(
        sheet,
        &mut edits,
        |_| true,
        |block, edits| {
            let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            let mut next = block.first;
            for row in super::rows_from(data, block.first) {
                let (r, row) = row?;
                next = r + 1;
                for item in cells(row, r) {
                    let (column, cell) = item?;
                    if strings::kind(cell) != "d" {
                        continue;
                    }
                    let Some(value) = child(cell, "v")? else {
                        continue;
                    };
                    let text = strings::value(value)?;
                    if text.is_empty() {
                        continue;
                    }
                    check_value(cell, value)?;
                    model.check_edit_target(EditTarget::Cell(CellAddress {
                        table,
                        row: r,
                        column,
                    }))?;
                    if let CellValue::Number(n) = values.value(r, column)
                        && date(&text, target)?.to_bits() == n.to_bits()
                    {
                        continue;
                    }
                    edits.set_inner(value, rebased(&text, from, target)?)?;
                    changed.insert((r, column), ());
                }
            }
            Ok(next)
        },
    )?;
    if changed.is_empty() {
        return Ok(source);
    }
    if let Some(merged) = child(sheet, "mergeCells")? {
        for entry in children(merged, "mergeCell") {
            update::check_range(
                &changed,
                entry.attribute("ref").ok_or(Error::InvalidXml)?,
                true,
            )?;
        }
    }
    super::filled(&body, sheet, ns, |range, _| {
        update::check_range(&changed, range, false)
    })?;
    edits.apply(&source)
}

#[cfg(test)]
mod tests;
