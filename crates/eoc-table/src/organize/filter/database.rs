use super::{AutoFilter, CellRange, Model, ModelError, ObjectId, Result, Table, table};
use crate::formula::{self, Endpoint, ExpressionKind, Target};
use eoc_model::{DefinedName, Transaction};
use std::ops::Range;

pub const FILTER_DATABASE: &str = "_xlnm._FilterDatabase";

fn ordinary(id: ObjectId, sheet: &Table) -> Option<CellRange> {
    let AutoFilter { rows, columns, .. } = sheet.filters().iter().find(|f| f.table_id.is_none())?;
    Some(CellRange {
        table: id,
        first_row: rows.start,
        row_count: rows.end - rows.start,
        first_column: columns.start,
        column_count: columns.end - columns.start,
    })
}

fn local(model: &Model, id: ObjectId) -> Option<&DefinedName> {
    if !model.defined_name_hidden(Some(id), FILTER_DATABASE) {
        return None;
    }
    model.defined_name(Some(id), FILTER_DATABASE)
}

fn binding(model: &Model, name: &DefinedName, area: CellRange) -> Result<Range<usize>> {
    let parsed = formula::parse(&name.formula).map_err(|_| ModelError::ReadOnly)?;
    let [reference] = parsed.references() else {
        return Err(ModelError::ReadOnly);
    };
    let Target::Cells { first, last } = reference.target else {
        return Err(ModelError::ReadOnly);
    };
    let last = last.unwrap_or(first);
    if !matches!(
        parsed.nodes()[parsed.root()].kind,
        ExpressionKind::Reference(_)
    ) || reference.workbook.is_some()
        || reference.end_sheet.is_some()
        || reference
            .sheet
            .as_deref()
            .and_then(|s| model.sheet_by_name(s))
            != Some(area.table)
        || !first.absolute_column
        || !first.absolute_row
        || !last.absolute_column
        || !last.absolute_row
        || first.row != Some(area.first_row)
        || first.column != Some(area.first_column)
        || last.row != Some(area.first_row + area.row_count - 1)
        || last.column != Some(area.first_column + area.column_count - 1)
    {
        return Err(ModelError::ReadOnly);
    }
    Ok(reference.target_bytes())
}

/// Only the local, hidden, sheet-qualified built-in can own the ordinary worksheet filter.
pub fn filter_database(model: &Model, id: ObjectId) -> Result<Option<CellRange>> {
    let Some(name) = local(model, id) else {
        return Ok(None);
    };
    let Some(bounds) = ordinary(id, table(model, id)?) else {
        return Ok(None);
    };
    binding(model, name, bounds)?;
    Ok(Some(bounds))
}

pub(crate) fn is_database(model: &Model, name: &DefinedName) -> bool {
    name.name.eq_ignore_ascii_case(FILTER_DATABASE)
        && name
            .sheet
            .is_some_and(|id| matches!(filter_database(model, id), Ok(Some(_))))
}

fn absolute(area: CellRange) -> String {
    let mut text = String::new();
    let point = |r, c, out: &mut String| {
        Endpoint {
            row: Some(r),
            column: Some(c),
            absolute_row: true,
            absolute_column: true,
        }
        .write(out)
    };
    point(area.first_row, area.first_column, &mut text);
    text.push(':');
    point(
        area.first_row + area.row_count - 1,
        area.first_column + area.column_count - 1,
        &mut text,
    );
    text
}

// Rewrite the reference token in the same transaction as the filter. Unrelated names keep their normal path.
pub(crate) fn sync_database(tx: &mut Transaction<'_>, id: ObjectId, next: &Table) -> Result<()> {
    let model = tx.model();
    let Some(name) = local(model, id) else {
        return Ok(());
    };
    let before = ordinary(id, table(model, id)?);
    let after = ordinary(id, next);
    if before == after {
        return Ok(());
    }
    let old = before.or(after).ok_or(ModelError::InvalidLocation)?;
    let span = binding(model, name, old)?;
    if let Some(area) = after {
        if area != old {
            let mut changed = name.clone();
            changed.formula.replace_range(span, &absolute(area));
            tx.set_defined_name(changed)?;
        }
    } else {
        tx.remove_defined_name(Some(id), FILTER_DATABASE)?;
    }
    Ok(())
}
