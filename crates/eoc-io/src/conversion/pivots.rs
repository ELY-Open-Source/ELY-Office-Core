//! A materialized ODS retains data-pilot fields and cells, but has no cached source records.
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, Model, Object, ObjectId,
    PivotTable, Table,
};

use super::cells::same_formula;
use crate::{Error, Result};

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    let Object::Table(sheet) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    Ok(sheet)
}

fn same_cells(left: &Table, right: &Table, area: CellRange, open: bool) -> Result<()> {
    if !area.fits(left) || !area.fits(right) {
        return Err(Error::Unrepresentable);
    }
    let rows = area.first_row..area.first_row + area.row_count;
    let cols = area.first_column..area.first_column + area.column_count;
    let mut written = right.occupied(rows.clone(), cols.clone());
    for (row, col) in left.occupied(rows, cols) {
        if written.next() != Some((row, col)) {
            return Err(Error::Unrepresentable);
        }
        let same = match (left.value(row, col), right.value(row, col)) {
            (CellValue::Number(a), CellValue::Number(b)) => a.to_bits() == b.to_bits(),
            (CellValue::Formula(a), CellValue::Formula(b)) => same_formula(&a, &b, open),
            (a, b) => a == b,
        };
        if !same {
            return Err(Error::Unrepresentable);
        }
    }
    if written.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

// Reopened documents allocate new object IDs. A sheet must match both its ordinal and its title.
fn matched<'a>(
    expected: &'a Model,
    actual: &Model,
    open: bool,
) -> Result<BTreeMap<CellAddress, &'a PivotTable>> {
    if expected.order().len() != actual.order().len() {
        return Err(Error::Unrepresentable);
    }
    let ids: BTreeMap<_, _> = expected
        .order()
        .iter()
        .copied()
        .zip(actual.order().iter().copied())
        .collect();
    let rebind = |id| -> Result<ObjectId> {
        let dest = *ids.get(&id).ok_or(Error::Unrepresentable)?;
        let old = expected.sheet(id).ok_or(Error::Unrepresentable)?;
        let new = actual.sheet(dest).ok_or(Error::Unrepresentable)?;
        if old.name != new.name {
            return Err(Error::Unrepresentable);
        }
        Ok(dest)
    };
    let mut pairs = BTreeMap::new();
    let mut checked = HashSet::new();
    for (&from, &to) in &ids {
        let left = table(expected, from)?;
        let right = table(actual, to)?;
        if left.pivots().len() != right.pivots().len() {
            return Err(Error::Unrepresentable);
        }
        if left.pivots().is_empty() {
            continue;
        }
        rebind(from)?;
        let mut targets: BTreeMap<_, _> = right
            .pivots()
            .iter()
            .map(|p| (p.layout.anchor, p))
            .collect();
        for prior in left.pivots() {
            let mut layout = prior.layout.clone();
            let source = layout.source;
            layout.source.table = rebind(source.table)?;
            layout.anchor.table = to;
            let output = CellRange {
                table: to,
                ..prior.output
            };
            let saved = targets
                .remove(&layout.anchor)
                .ok_or(Error::Unrepresentable)?;
            let same_cache = if open {
                !saved.cache.available() && saved.cache.fields() == prior.cache.fields()
            } else {
                prior.cache.available() && prior.cache == saved.cache
            };
            if layout != saved.layout || output != saved.output || !same_cache {
                return Err(Error::Unrepresentable);
            }
            if checked.insert(source) {
                same_cells(
                    table(expected, source.table)?,
                    table(actual, layout.source.table)?,
                    source,
                    open,
                )?;
            }
            same_cells(left, right, output, open)?;
            pairs.insert(layout.anchor, prior);
        }
    }
    Ok(pairs)
}

pub(super) fn verify(expected: &Model, actual: &Model, open: bool) -> Result<()> {
    matched(expected, actual, open).map(drop)
}

fn check_output(report: &PivotTable, stored: &Table) -> Result<()> {
    if !report.cache.available() {
        return Err(Error::Unrepresentable);
    }
    let view =
        eoc_table::pivot::summarize(&report.layout, &report.cache).map_err(|err| match err {
            eoc_table::pivot::Error::Table(eoc_model::TableError::ResourceLimit) => Error::Limit,
            _ => Error::Unrepresentable,
        })?;
    if view.range != report.output {
        return Err(Error::Unrepresentable);
    }
    let area = report.output;
    for row in 0..area.row_count {
        for column in 0..area.column_count {
            let saved = stored.value(area.first_row + row, area.first_column + column);
            let actual = match saved {
                CellValue::Text(s) => CalculatedValue::Text(s),
                CellValue::Number(n) => CalculatedValue::Number(n),
                CellValue::Boolean(b) => CalculatedValue::Boolean(b),
                CellValue::Error(e) => CalculatedValue::Error(e),
                CellValue::Blank => CalculatedValue::Blank,
                CellValue::Formula(_) => return Err(Error::Unrepresentable),
            };
            if view.cell(row, column) != Some(&actual) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

pub(super) fn restore(expected: &Model, document: &Document) -> Result<()> {
    let snapshot = document.snapshot()?;
    let actual = snapshot.model();
    let pairs = matched(expected, actual, true)?;
    if pairs.is_empty() {
        return Ok(());
    }
    let mut replacements = Vec::new();
    for &id in actual.order() {
        let sheet = table(actual, id)?;
        if sheet.pivots().is_empty() {
            continue;
        }
        let mut reports = sheet.pivots().to_vec();
        for report in &mut reports {
            let original = pairs
                .get(&report.layout.anchor)
                .ok_or(Error::Unrepresentable)?;
            // Never reconstruct historical records from the current source or from formula caches.
            check_output(original, sheet)?;
            report.cache = Arc::clone(&original.cache);
        }
        let mut next = sheet.clone();
        next.set_pivots(reports)?;
        replacements.push((id, next));
    }
    document.edit(snapshot.version(), |tx| {
        for (id, sheet) in replacements {
            tx.replace(id, Object::Table(sheet))?;
        }
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc_model::{ModelError, PivotCache, PivotFunction, PivotLayout, PivotMeasure};
    use eoc_table::{edit, pivot, workbook};

    fn pair(available: bool) -> Result<Document> {
        let doc = workbook::new_workbook()?;
        let first = doc.snapshot()?;
        let source = first.model().order()[0];
        let at = |row| CellAddress {
            table: source,
            row,
            column: 0,
        };
        let mut current = doc.edit(first.version(), |tx| {
            edit::set_value(tx, at(0), CellValue::Text("N".into()))?;
            edit::set_value(tx, at(1), CellValue::Number(7.))?;
            workbook::add_sheet(tx, "A")?;
            workbook::add_sheet(tx, "B")?;
            Ok(())
        })?;
        for name in ["A", "B"] {
            let id = current.model().sheet_by_name(name).unwrap();
            let range = CellRange {
                table: source,
                first_row: 0,
                first_column: 0,
                row_count: 2,
                column_count: 1,
            };
            let mut layout = PivotLayout::new(
                name,
                range,
                CellAddress {
                    table: id,
                    row: 0,
                    column: 0,
                },
            );
            layout.values.push(PivotMeasure {
                field: 0,
                function: PivotFunction::Sum,
                caption: "N".into(),
            });
            current = pivot::create(&doc, &current, layout).unwrap();
            if !available {
                let mut next = table(current.model(), id)?.clone();
                let mut saved = next.pivots().to_vec();
                saved[0].cache = Arc::new(PivotCache::unavailable(vec!["N".into()])?);
                next.set_pivots(saved)?;
                current = doc.edit(current.version(), |tx| tx.replace(id, Object::Table(next)))?;
            }
        }
        Ok(doc)
    }

    #[test]
    fn a_locked_second_report_keeps_both_unavailable_until_the_whole_edit_can_commit() -> Result<()>
    {
        let original = pair(true)?.snapshot()?;
        let reopened = pair(false)?;
        let start = reopened.snapshot()?;
        verify(original.model(), start.model(), true)?;
        let second = start.model().order()[2];
        let protected = reopened.edit(start.version(), |tx| {
            workbook::protect_sheet(tx, second, true)
        })?;
        assert!(matches!(
            restore(original.model(), &reopened),
            Err(Error::Model(ModelError::Restricted { .. }))
        ));
        let unchanged = reopened.snapshot()?;
        assert_eq!(protected.version(), unchanged.version());
        verify(original.model(), unchanged.model(), true)?;
        reopened.undo(protected.version())?;
        restore(original.model(), &reopened)?;
        let restored = reopened.snapshot()?;
        verify(original.model(), restored.model(), false)?;
        assert_eq!(
            verify(original.model(), restored.model(), true),
            Err(Error::Unrepresentable)
        );
        Ok(())
    }

    #[test]
    fn a_different_source_type_cannot_borrow_an_identical_looking_report() -> Result<()> {
        let original = pair(true)?.snapshot()?;
        let reopened = pair(false)?;
        let start = reopened.snapshot()?;
        let at = CellAddress {
            table: start.model().order()[0],
            row: 1,
            column: 0,
        };
        let edited = reopened.edit(start.version(), |tx| {
            edit::set_value(tx, at, CellValue::Text("7".into()))
        })?;
        assert_eq!(
            restore(original.model(), &reopened),
            Err(Error::Unrepresentable)
        );
        assert_eq!(reopened.snapshot()?.version(), edited.version());
        for &id in &edited.model().order()[1..] {
            assert!(!table(edited.model(), id)?.pivots()[0].cache.available());
        }
        Ok(())
    }
}
