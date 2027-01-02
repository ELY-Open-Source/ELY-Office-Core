use std::collections::BTreeMap;

use eoc_model::{
    CalculatedValue, CellAddress, CellKind, DateSystem, FormulaKind, FormulaRegion, Model, Object,
    ObjectId, Snapshot, Table,
};
use roxmltree::Node;

use super::{HEIGHT, WIDTH, fits, kind, present, role, safe, safe_content};
use crate::odf::sheet::{
    COLUMN_REPEAT, COLUMNS, OFFICE, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, TEXT, append, axis, cache,
    cells, dates, extend_sheet, extent, more_cells, positive, spans, split, text, typed,
};
use crate::xml::Edits;
use crate::{Error, Result};

type Coord = (u32, u32);
type Row<'a> = BTreeMap<u32, Change<'a>>;
type Changes<'a> = BTreeMap<u32, Row<'a>>;

#[derive(Clone, Copy)]
enum Shape {
    Member,
    Matrix(u32, u32),
    Ordinary,
    Trial(Coord),
}

#[derive(Clone, Copy)]
enum Value<'a> {
    Keep,
    Clear,
    Result(&'a CalculatedValue),
}

#[derive(Clone, Copy)]
pub(in crate::odf::sheet) struct Change<'a> {
    shape: Shape,
    value: Value<'a>,
    owned: bool,
}

fn matrix_kind(table: &Table, (r, c): Coord) -> Result<FormulaKind> {
    kind(table.formula(r, c).ok_or(Error::Unrepresentable)?)
}

fn previous<'a>(model: &Model, before: &'a Model, id: ObjectId) -> Option<&'a Table> {
    let old = model.copy_source(id).unwrap_or(id);
    match before.object(old).ok()? {
        Object::Table(table) => Some(table),
        _ => None,
    }
}

fn target(
    model: &Model,
    old: Option<&Table>,
    table: &Table,
    id: ObjectId,
    snapshot: &Snapshot,
    scalar: &cache::Updates<'_>,
    spills: &[CellAddress],
) -> Result<BTreeMap<Coord, FormulaRegion>> {
    let mut areas = BTreeMap::new();
    for area in table.formula_regions() {
        let at = area.anchor();
        if area.kind == FormulaKind::DataTable {
            areas.insert(at, area.clone());
            continue;
        }
        let source = table.formula(at.0, at.1).ok_or(Error::Unrepresentable)?;
        if !fits(source, &area.kind)? {
            return Err(Error::Unrepresentable);
        }
        let mut next = area.clone();
        let address = CellAddress {
            table: id,
            row: at.0,
            column: at.1,
        };
        if area.kind == FormulaKind::Dynamic
            && snapshot.confirmed_result(address).is_some()
            && snapshot.spill(address).is_none()
        {
            next.rows = at.0..at.0 + 1;
            next.columns = at.1..at.1 + 1;
        }
        areas.insert(at, next);
    }
    for &address in spills {
        let at = (address.row, address.column);
        let span = snapshot.spill(address).ok_or(Error::Unrepresentable)?;
        if !span.fits(table) || span.table != id || (span.first_row, span.first_column) != at {
            return Err(Error::Unrepresentable);
        }
        if areas
            .get(&at)
            .is_some_and(|r| r.fixed() && r.range(id) != span)
        {
            return Err(Error::Unrepresentable);
        }
        if areas
            .get(&at)
            .is_some_and(|area| area.kind == FormulaKind::DataTable)
        {
            continue;
        }
        if span.row_count == 1
            && span.column_count == 1
            && !areas.contains_key(&at)
            && matrix_kind(table, at)? != FormulaKind::Dynamic
        {
            continue;
        }
        areas.insert(
            at,
            FormulaRegion {
                rows: at.0..at.0 + span.row_count,
                columns: at.1..at.1 + span.column_count,
                kind: matrix_kind(table, at)?,
            },
        );
    }
    // A plain formula picks single values from ranges. Only a matrix calculates with all of them.
    for at in table.indexed_cells(CellKind::Formula) {
        let source = table.formula(at.0, at.1).ok_or(Error::Unrepresentable)?;
        if areas.contains_key(&at) || old.and_then(|old| old.formula(at.0, at.1)) == Some(source) {
            continue;
        }
        let address = CellAddress {
            table: id,
            row: at.0,
            column: at.1,
        };
        let parsed = eoc_table::formula::parse(source).map_err(|_| Error::Unrepresentable)?;
        if parsed.stores_array(model, address) && !super::super::scenario::member(table, at.0, at.1)
        {
            areas.insert(
                at,
                FormulaRegion {
                    rows: at.0..at.0 + 1,
                    columns: at.1..at.1 + 1,
                    kind: role(source, true)?,
                },
            );
        }
    }
    // A blocked dynamic formula has no spill, but its owner must remain identifiable.
    for (&r, values) in scalar {
        for (&c, v) in values {
            if v.is_some()
                && !areas.contains_key(&(r, c))
                && let Some(formula) = table.formula(r, c)
                && kind(formula) == Ok(FormulaKind::Dynamic)
            {
                areas.insert(
                    (r, c),
                    FormulaRegion {
                        rows: r..r + 1,
                        columns: c..c + 1,
                        kind: FormulaKind::Dynamic,
                    },
                );
            }
        }
    }
    Ok(areas)
}

fn put<'a>(
    changes: &mut Changes<'a>,
    at: Coord,
    change: Change<'a>,
    remaining: &mut usize,
) -> Result<()> {
    if changes
        .entry(at.0)
        .or_default()
        .insert(at.1, change)
        .is_none()
    {
        *remaining = remaining
            .checked_sub(size_of::<Change>() + size_of::<Coord>())
            .ok_or(Error::Limit)?;
    }
    Ok(())
}

fn take<'a>(updates: &mut cache::Updates<'a>, (row, col): Coord) -> Option<Value<'a>> {
    let columns = updates.get_mut(&row)?;
    let result = columns.remove(&col)?.map_or(Value::Clear, Value::Result);
    if columns.is_empty() {
        updates.remove(&row);
    }
    Some(result)
}

fn dirty(updates: &cache::Updates<'_>, area: &FormulaRegion) -> bool {
    updates
        .range(area.rows.clone())
        .any(|(_, row)| row.range(area.columns.clone()).next().is_some())
}

fn trials<'a>(
    area: &FormulaRegion,
    anchor: CellAddress,
    snapshot: &'a Snapshot,
    updates: &mut cache::Updates<'a>,
    changes: &mut Changes<'a>,
    remaining: &mut usize,
) -> Result<()> {
    let confirmed = snapshot.confirmed_result(anchor).is_some();
    if confirmed && snapshot.spill(anchor) != Some(area.range(anchor.table)) {
        return Err(Error::Unrepresentable);
    }
    for row in area.rows.clone() {
        for column in area.columns.clone() {
            let at = (row, column);
            take(updates, at);
            let value = if confirmed {
                let addr = CellAddress {
                    row,
                    column,
                    ..anchor
                };
                Value::Result(
                    snapshot
                        .confirmed_result(addr)
                        .ok_or(Error::Unrepresentable)?,
                )
            } else {
                Value::Clear
            };
            put(
                changes,
                at,
                Change {
                    shape: Shape::Trial(at),
                    value,
                    owned: true,
                },
                remaining,
            )?;
        }
    }
    Ok(())
}

pub(in crate::odf::sheet) fn plans<'a>(
    before: &Model,
    snapshot: &'a Snapshot,
    updates: &mut BTreeMap<ObjectId, cache::Updates<'a>>,
    remaining: &mut usize,
) -> Result<BTreeMap<ObjectId, Changes<'a>>> {
    let model = snapshot.model();
    let mut spills = BTreeMap::<ObjectId, Vec<CellAddress>>::new();
    for (at, _) in snapshot.spills() {
        if snapshot.confirmed_result(at).is_some() {
            spills.entry(at.table).or_default().push(at);
        }
    }
    let mut result = BTreeMap::new();
    for &id in model.order() {
        let Object::Table(table) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let old = previous(model, before, id);
        let mut scalar = updates.remove(&id).unwrap_or_default();
        let fresh = spills.remove(&id).unwrap_or_default();
        let targets = target(model, old, table, id, snapshot, &scalar, &fresh)?;
        let mut changes = Changes::new();
        if let Some(old) = old {
            for area in old.formula_regions() {
                if area.kind == FormulaKind::DataTable {
                    continue;
                }
                let at = area.anchor();
                let new = targets.get(&at);
                if new.is_some()
                    && (old.formula(at.0, at.1) != table.formula(at.0, at.1)
                        || scalar.range(area.rows.clone()).any(|(_, row)| {
                            row.range(area.columns.clone())
                                .any(|(_, value)| value.is_none())
                        }))
                    && snapshot
                        .confirmed_result(CellAddress {
                            table: id,
                            row: at.0,
                            column: at.1,
                        })
                        .is_none()
                {
                    scalar.entry(at.0).or_default().insert(at.1, None);
                }
                let expire = scalar
                    .get(&at.0)
                    .and_then(|r| r.get(&at.1))
                    .is_some_and(Option::is_none);
                if new == Some(area) && !expire {
                    continue;
                }
                if new.is_none() && table.formula(at.0, at.1).is_some() {
                    let value = take(&mut scalar, at).unwrap_or(Value::Keep);
                    put(
                        &mut changes,
                        at,
                        Change {
                            shape: Shape::Ordinary,
                            value,
                            owned: true,
                        },
                        remaining,
                    )?;
                }
                for (cell, _) in old.cells_in(area.rows.clone(), area.columns.clone()) {
                    if cell == at
                        || !expire && new.is_some_and(|r| r.contains(cell.0, cell.1))
                        || table.cell_kind(cell.0, cell.1) != CellKind::Blank
                    {
                        continue;
                    }
                    // Expired former members belong to this matrix even when its anchor is current.
                    if scalar
                        .get(&cell.0)
                        .and_then(|r| r.get(&cell.1))
                        .is_some_and(Option::is_none)
                    {
                        take(&mut scalar, cell);
                    }
                    put(
                        &mut changes,
                        cell,
                        Change {
                            shape: Shape::Member,
                            value: Value::Clear,
                            owned: true,
                        },
                        remaining,
                    )?;
                }
            }
        }
        for (at, area) in targets {
            let prior = old.and_then(|t| t.formula_region(at.0, at.1));
            if prior == Some(&area) && !dirty(&scalar, &area) {
                continue;
            }
            let anchor = CellAddress {
                table: id,
                row: at.0,
                column: at.1,
            };
            if area.kind == FormulaKind::DataTable {
                if dirty(&scalar, &area) {
                    trials(
                        &area,
                        anchor,
                        snapshot,
                        &mut scalar,
                        &mut changes,
                        remaining,
                    )?;
                }
                continue;
            }
            let result = snapshot.confirmed_result(anchor);
            let value =
                take(&mut scalar, at).unwrap_or_else(|| result.map_or(Value::Keep, Value::Result));
            let span = area.range(id);
            put(
                &mut changes,
                at,
                Change {
                    shape: Shape::Matrix(span.row_count, span.column_count),
                    value,
                    owned: prior.is_some(),
                },
                remaining,
            )?;
            if result.is_none() || matches!(value, Value::Clear) {
                continue;
            }
            if span.row_count > 1 || span.column_count > 1 {
                if snapshot.spill(anchor) != Some(span) {
                    return Err(Error::Unrepresentable);
                }
                let count = area
                    .rows
                    .len()
                    .checked_mul(area.columns.len())
                    .ok_or(Error::Limit)?;
                if count > *remaining / size_of::<Change>() {
                    return Err(Error::Limit);
                }
            }
            for r in area.rows.clone() {
                for c in area.columns.clone() {
                    if (r, c) == at {
                        continue;
                    }
                    if table.cell_kind(r, c) != CellKind::Blank
                        || !table.is_anchor(r, c)
                        || table
                            .cell(r, c)
                            .is_some_and(|v| v.row_span != 1 || v.column_span != 1)
                        || table.structured_at(r, c).is_some()
                    {
                        return Err(Error::Unrepresentable);
                    }
                    let address = CellAddress {
                        table: id,
                        row: r,
                        column: c,
                    };
                    let value = snapshot
                        .confirmed_result(address)
                        .ok_or(Error::Unrepresentable)?;
                    take(&mut scalar, (r, c));
                    let owned = old.is_some_and(|tab| tab.formula_region(r, c).is_some());
                    put(
                        &mut changes,
                        (r, c),
                        Change {
                            shape: Shape::Member,
                            value: Value::Result(value),
                            owned,
                        },
                        remaining,
                    )?;
                }
            }
        }
        if !changes.is_empty() {
            result.insert(id, changes);
        }
        if !scalar.is_empty() {
            updates.insert(id, scalar);
        }
    }
    if !spills.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}

pub(in crate::odf::sheet) fn remove_spans(node: Node<'_, '_>, edits: &mut Edits) {
    for key in [HEIGHT, WIDTH] {
        if let Some(attr) = node.attribute_node((TABLE, key)) {
            edits.replace(attr.range(), String::new());
        }
    }
}

fn set_spans(
    cell: Node<'_, '_>,
    height: u32,
    width: u32,
    attrs: &mut String,
    edits: &mut Edits,
) -> Result<()> {
    let formula = cell
        .attribute_node((TABLE, "formula"))
        .ok_or(Error::Unrepresentable)?;
    let (prefix, _) = cell.document().input_text()[formula.range()]
        .split_once(':')
        .ok_or(Error::InvalidXml)?;
    for (key, value) in [(HEIGHT, height), (WIDTH, width)] {
        if let Some(old) = cell.attribute_node((TABLE, key)) {
            if positive(cell, key)? != value {
                edits.replace(old.range_value(), value.to_string());
            }
        } else {
            append(attrs, &format!(r#" {prefix}:{key}="{value}""#))?;
        }
    }
    Ok(())
}

fn set(
    cell: Node<'_, '_>,
    change: Change<'_>,
    edits: &mut Edits,
    system: DateSystem,
) -> Result<()> {
    let anchor = !matches!(change.shape, Shape::Member);
    let fitting = match change.shape {
        // A merged cell can be a matrix of one cell, and can have been one.
        Shape::Matrix(1, 1) | Shape::Ordinary => safe_content(cell, anchor)?,
        _ => safe(cell, anchor)?,
    };
    if !fitting {
        return Err(Error::Unrepresentable);
    }
    if let Shape::Trial(at) = change.shape {
        if !super::super::scenario::recognized(cell, at) {
            return Err(Error::Unrepresentable);
        }
    } else if anchor && typed::formula(cell).is_none() {
        return Err(Error::Unrepresentable);
    }
    let mut attrs = String::new();
    match change.shape {
        Shape::Member => {
            if !change.owned
                && !matches!(cell.attribute((OFFICE, "value-type")), None | Some("void"))
            {
                return Err(Error::Unrepresentable);
            }
        }
        Shape::Matrix(h, w) => set_spans(cell, h, w, &mut attrs, edits)?,
        Shape::Ordinary => remove_spans(cell, edits),
        Shape::Trial(_) => {}
    }
    if !matches!(change.value, Value::Keep) {
        let result = match change.value {
            Value::Result(value) => Some(value),
            _ => None,
        };
        if cache::stored(cell, system)?.as_ref() != result {
            for attr in cell
                .attributes()
                .filter(|attr| attr.namespace() == Some(OFFICE))
            {
                edits.replace(attr.range(), String::new());
            }
            let mut display = std::borrow::Cow::Borrowed("");
            if let Some(v) = result {
                let value = typed::Value::result(v);
                append(
                    &mut attrs,
                    &value.attributes(Some((cell, system)), typed::errors(cell))?,
                )?;
                display = match (v, cell.attribute((OFFICE, "value-type"))) {
                    (CalculatedValue::Number(n), Some(kind @ ("date" | "time"))) => {
                        dates::write(kind, *n, system)?.into()
                    }
                    _ => value.display(),
                };
            }
            if let Some(p) = cell.children().find(|n| n.has_tag_name((TEXT, "p"))) {
                edits.set_inner(
                    p,
                    text::content(&display, p.lookup_namespace_uri(Some("text")) != Some(TEXT))?,
                )?;
            } else if !display.is_empty() {
                edits.append(cell, text::paragraph(&display)?)?;
            }
        }
    }
    if !attrs.is_empty() {
        let range = cell.range();
        let at = range.start
            + cell.document().input_text()[range]
                .find([' ', '\n', '\r', '\t', '>', '/'])
                .ok_or(Error::InvalidXml)?;
        edits.replace(at..at, attrs);
    }
    Ok(())
}

fn more(first: u32, row: &Row<'_>, errors: bool) -> Result<String> {
    let mut missing = BTreeMap::new();
    for (&c, change) in row.range(first..) {
        match (change.shape, change.value) {
            (Shape::Member, Value::Result(v)) => {
                missing.insert(c, Some(typed::Value::result(v)));
            }
            (Shape::Member, Value::Clear) => {}
            _ => return Err(Error::Unrepresentable),
        }
    }
    more_cells(first, &missing, errors)
}

pub(in crate::odf::sheet) fn write_sheet(
    sheet: Node<'_, '_>,
    changes: &Changes<'_>,
    edits: &mut Edits,
    remaining: &mut usize,
    system: DateSystem,
) -> Result<()> {
    for change in changes.values().flat_map(|row| row.values()) {
        if let Value::Result(CalculatedValue::Text(s) | CalculatedValue::Error(s)) = change.value {
            *remaining = remaining.checked_sub(s.len()).ok_or(Error::Limit)?;
        }
    }
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut col = 0;
        for cell in cells(row) {
            let cols = extent(cell, COLUMN_REPEAT, &mut col, COLUMNS)?;
            if changes
                .get(&rows.start)
                .and_then(|r| r.get(&cols.start))
                .is_some_and(|change| match change.shape {
                    Shape::Matrix(1, 1) | Shape::Ordinary => true,
                    Shape::Matrix(..) => present(cell),
                    _ => false,
                })
            {
                continue;
            }
            spans(cell, &rows, &cols, |rr, cc| {
                if changes
                    .range(rr)
                    .any(|(_, r)| r.range(cc.clone()).next().is_some())
                {
                    return Err(Error::Unrepresentable);
                }
                Ok(())
            })?;
        }
        split(row, ROW_REPEAT, rows, changes, edits, |updates, local| {
            let mut next = 0;
            for cell in cells(row) {
                let cols = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
                let column = cols.start;
                split(cell, COLUMN_REPEAT, cols, updates, local, |v, patch| {
                    set(cell, *v, patch, system)
                })
                .inspect_err(|code| {
                    eprintln!("stage=ods_matrix_cell column={column} code={code:?}")
                })?;
            }
            let tail = more(next, updates, typed::errors(sheet))?;
            if !tail.is_empty() {
                local.append(row, tail)?;
            }
            Ok(())
        })?;
    }
    extend_sheet(sheet, changes, next, edits, |row| {
        more(0, row, typed::errors(sheet))
    })
}
