//! A plain formula of a file calculates in the old way and picks single values from ranges. The model holds it with the @
//! that Excel shows there, and the writers get it back without.
use std::borrow::Cow;
use std::collections::BTreeSet;

use eoc_model::{
    CellAddress, CellKind, CellValue, FormulaKind, Model, Object, ObjectId, Table, TableTotal,
};
use eoc_table::formula;

use crate::{Error, Result};

pub(crate) type Position = (u32, u32);

/// A formula in another form, or nothing where both forms are the same.
type Change<'a> = &'a dyn Fn(&str, Position) -> Result<Option<String>>;

fn single(table: &Table, (row, column): Position) -> bool {
    table
        .formula_region(row, column)
        .is_none_or(|group| matches!(group.kind, FormulaKind::Shared { .. }))
}

fn changed(table: &Table, skip: &BTreeSet<Position>, change: Change<'_>) -> Result<Option<Table>> {
    let mut cells = Vec::new();
    for at in table.indexed_cells(CellKind::Formula) {
        if skip.contains(&at) || !single(table, at) {
            continue;
        }
        let source = table.formula(at.0, at.1).ok_or(Error::InvalidXml)?;
        if let Some(text) = change(source, at)? {
            cells.push((at, text));
        }
    }
    let mut tables = table.structured_tables().to_vec();
    for item in &mut tables {
        let (first, total) = (item.data_rows().start, item.rows.end - 1);
        for (column, place) in item.columns.iter_mut().zip(item.first_column..) {
            if let Some(source) = column.calculated.as_mut().filter(|_| !column.array)
                && let Some(text) = change(source, (first, place))?
            {
                *source = text;
            }
            if let TableTotal::Formula(source) = &mut column.total
                && !column.total_array
                && let Some(text) = change(source, (total, place))?
            {
                *source = text;
            }
        }
    }
    if cells.is_empty() && tables == table.structured_tables() {
        return Ok(None);
    }
    let mut next = table.clone();
    let groups = table.formula_regions().to_vec();
    next.set_formula_regions(Vec::new())?;
    for ((row, column), text) in cells {
        let cell = table.cell(row, column).cloned().ok_or(Error::InvalidXml)?;
        next.set_typed(row, column, cell, CellValue::Formula(text))?;
    }
    next.set_formula_regions(groups)?;
    next.set_structured_tables(tables)?;
    Ok(Some(next))
}

fn place(table: ObjectId, (row, column): Position) -> CellAddress {
    CellAddress { table, row, column }
}

/// Gives the plain formulas of the sheets their signs. The cells beside each sheet hold arrays in the file.
pub(crate) fn read(model: &mut Model, sheets: &[(ObjectId, BTreeSet<Position>)]) -> Result<()> {
    let mut next = Vec::new();
    for (id, arrays) in sheets {
        let Object::Table(table) = model.object(*id)? else {
            return Err(Error::InvalidPackage);
        };
        let signed = changed(table, arrays, &|source, at| {
            // What EOC cannot read stays as it is and is reported elsewhere.
            let parsed = formula::parse(source).ok();
            let signed = parsed.and_then(|formula| formula.signed(model, place(*id, at)));
            Ok(signed.filter(|text| formula::parse(text).is_ok()))
        })?;
        next.extend(signed.map(|table| (*id, table)));
    }
    for (id, table) in next {
        model.restate_formulas(id, table)?;
    }
    Ok(())
}

/// The sheet as its file holds it: without the signs that a reader sets itself.
pub(crate) fn lowered<'a>(model: &Model, id: ObjectId, table: &'a Table) -> Result<Cow<'a, Table>> {
    let lowered = changed(table, &BTreeSet::new(), &|source, at| {
        if !source.contains('@') {
            return Ok(None);
        }
        let at = place(id, at);
        let parsed = formula::parse(source).map_err(|_| Error::Unrepresentable)?;
        if parsed.stores_array(model, at) {
            return Ok(None);
        }
        formula::unsigned(source, model, at).map_err(|_| Error::Unrepresentable)
    })?;
    Ok(lowered.map_or(Cow::Borrowed(table), Cow::Owned))
}
