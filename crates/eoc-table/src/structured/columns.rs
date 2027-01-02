//! What an edit of data cells does to the formula of their table columns, as Excel has it.
use super::{LIMIT, Result, error, fill, metadata, on_set, parse, writable};
use crate::formula::{self, Formula, Target};
use crate::workbook::is_protected;
use eoc_model::{
    CellAddress, CellKind, CellRange, EditTarget, Model, ModelError, ObjectId, StructuredTable,
    Table,
};
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// Typed, or given to a range at once.
    Entered,
    /// Copied here.
    Pasted,
    /// Cut and put down here. A table that came along stays as it was.
    Moved,
    /// Continued from cells beside it.
    Filled,
}

fn overlap(a: Range<u32>, first: u32, count: u32) -> Range<u32> {
    a.start.max(first)..a.end.min(first + count)
}

/// The same formula, whether or not it names the table that it stands in.
fn alike(t: &StructuredTable, a: &str, b: &str) -> bool {
    let plain = |source: &str| {
        let parsed = formula::parse(source).ok()?;
        let mut out = String::with_capacity(source.len());
        let mut copied = 0;
        for reference in parsed.references() {
            let Target::Structured(part) = &reference.target else {
                continue;
            };
            let own = |name: &str| name.to_lowercase() == t.name.to_lowercase();
            if !part.table.as_deref().is_none_or(own) {
                continue;
            }
            let ends = [&part.first_column, &part.last_column];
            let ends = ends.map(|name| name.as_ref().map(|name| name.to_lowercase()));
            out.push_str(&source[copied..reference.bytes.start]);
            out.push_str(&format!("{:?}{ends:?}", part.items));
            copied = reference.bytes.end;
        }
        out.push_str(&source[copied..]);
        Some(out)
    };
    a == b || a.contains('[') && b.contains('[') && plain(a).is_some_and(|a| Some(a) == plain(b))
}

/// Whether every given cell holds the formula as it reads `start` rows below its own place.
fn holds(
    grid: &Table,
    t: &StructuredTable,
    column: u32,
    rows: impl Iterator<Item = u32>,
    (formula, start): (&Formula, u32),
) -> Result<bool> {
    for row in rows {
        let Some(actual) = grid.formula(row, column) else {
            return Ok(false);
        };
        let distance = i64::from(row) - i64::from(start);
        if !formula.fits(distance) {
            return Ok(false);
        }
        let expected = formula
            .shifted(distance, 0)
            .map_err(|_| ModelError::InvalidFormula)?;
        if !alike(t, &expected, actual) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether the cells outside `rows` are all blank or all hold the formula of the column.
fn gives_way(grid: &Table, t: &StructuredTable, i: usize, rows: &Range<u32>) -> Result<bool> {
    let data = t.data_rows();
    let column = t.first_column + i as u32;
    let others = || {
        let cells = grid.occupied(data.clone(), column..column + 1);
        cells.map(|(row, _)| row).filter(|row| !rows.contains(row))
    };
    let count = others().count();
    if count == 0 {
        return Ok(true);
    }
    let own = t.columns[i].calculated.as_deref();
    let Some(own) = own.and_then(|source| parse(source).ok()) else {
        return Ok(false);
    };
    Ok(count == data.len() - rows.len() && holds(grid, t, column, others(), (&own, data.start))?)
}

enum Outcome {
    Kept,
    None,
    /// The formula in this row is the one of the whole column.
    From(u32),
}

fn outcome(
    grid: &Table,
    t: &StructuredTable,
    i: usize,
    rows: &Range<u32>,
    how: Written,
) -> Result<Outcome> {
    let whole = *rows == t.data_rows();
    let column = t.first_column + i as u32;
    if !whole && (how == Written::Filled || how == Written::Entered && rows.len() > 1) {
        return Ok(Outcome::Kept);
    }
    let first = grid.formula(rows.start, column).map(parse).transpose()?;
    let uniform = match &first {
        // Excel gives a range that fills the column the formula of its first cell.
        Some(_) if whole && how == Written::Entered => true,
        Some(first) => holds(grid, t, column, rows.clone(), (first, rows.start))?,
        None => false,
    };
    let Some(first) = first.filter(|_| uniform) else {
        return Ok(if whole && how != Written::Filled {
            Outcome::None
        } else {
            Outcome::Kept
        });
    };
    let reaches = |row: u32| first.fits(i64::from(row) - i64::from(rows.start));
    let data = t.data_rows();
    let spreads =
        whole || reaches(data.start) && reaches(data.end - 1) && gives_way(grid, t, i, rows)?;
    Ok(if spreads {
        Outcome::From(rows.start)
    } else {
        Outcome::Kept
    })
}

fn within(t: &StructuredTable, area: CellRange) -> bool {
    let (rows, columns) = (t.rows.clone(), t.column_range());
    overlap(rows.clone(), area.first_row, area.row_count) == rows
        && overlap(columns.clone(), area.first_column, area.column_count) == columns
}

/// Cells were cut and put down in `area`. Below a table they join it, as pasted ones do.
pub(crate) fn land(model: &Model, area: CellRange, grid: &mut Table) -> Result<()> {
    for pos in 0..grid.structured_tables().len() {
        loop {
            let t = &grid.structured_tables()[pos];
            let row = t.rows.end;
            let columns = overlap(t.column_range(), area.first_column, area.column_count);
            let below = (area.first_row..area.first_row + area.row_count).contains(&row);
            if t.totals || !below || within(t, area) {
                break;
            }
            let Some(column) = columns
                .into_iter()
                .find(|&column| grid.cell_kind(row, column) != CellKind::Blank)
            else {
                break;
            };
            let at = CellAddress {
                table: area.table,
                row,
                column,
            };
            on_set(model, at, grid)?;
            if grid.structured_tables()[pos].rows.end == row {
                break;
            }
        }
    }
    settle(model, area, Written::Moved, grid)
}

/// A column of a new table takes the formula that more than half of its cells hold.
pub(super) fn adopt(
    model: &Model,
    sheet: ObjectId,
    grid: &Table,
    t: &mut StructuredTable,
) -> Result<()> {
    let data = t.data_rows();
    for column in t.column_range() {
        let formulas = || {
            let cells = grid.occupied(data.clone(), column..column + 1);
            cells.filter_map(|(row, _)| Some((row, grid.formula(row, column)?)))
        };
        if formulas().count() * 2 <= data.len() {
            continue;
        }
        let mut found = HashMap::new();
        for (row, source) in formulas() {
            let distance = i64::from(data.start) - i64::from(row);
            if let Ok(formula) = parse(source)
                && formula.fits(distance)
            {
                let template = formula
                    .shifted(distance, 0)
                    .map_err(|_| ModelError::InvalidFormula)?;
                found.entry(template).or_insert((row, 0)).1 += 1;
            }
        }
        let common = found
            .into_iter()
            .find(|(_, (_, count))| count * 2 > data.len());
        if let Some((template, (row, _))) = common {
            let at = CellAddress {
                table: sheet,
                row,
                column,
            };
            let own = &mut t.columns[(column - t.first_column) as usize];
            own.array = parse(&template)?.stores_array(model, at);
            own.calculated = Some(template);
        }
    }
    Ok(())
}

/// Gives a formula that was put into `area` to the whole column where Excel does so, and takes the
/// formula of a column away when other contents replace all of it.
pub(crate) fn settle(model: &Model, area: CellRange, how: Written, grid: &mut Table) -> Result<()> {
    for pos in 0..grid.structured_tables().len() {
        let t = &grid.structured_tables()[pos];
        let rows = overlap(t.data_rows(), area.first_row, area.row_count);
        let columns = overlap(t.column_range(), area.first_column, area.column_count);
        let came = how == Written::Moved && within(t, area);
        if rows.is_empty() || columns.is_empty() || came {
            continue;
        }
        let mut t = t.clone();
        let mut changed = false;
        let mut remaining = LIMIT;
        for column in columns {
            let i = (column - t.first_column) as usize;
            match outcome(grid, &t, i, &rows, how)? {
                Outcome::Kept => continue,
                Outcome::None if t.columns[i].calculated.is_none() => continue,
                Outcome::None => {
                    t.columns[i].calculated = None;
                    t.columns[i].array = false;
                }
                Outcome::From(row) => {
                    let at = CellAddress {
                        table: area.table,
                        row,
                        column,
                    };
                    spread(model, at, grid, &mut t, &mut remaining)?;
                }
            }
            changed = true;
        }
        if changed {
            let mut tables = grid.structured_tables().to_vec();
            tables[pos] = t;
            metadata(grid, tables)?;
        }
    }
    Ok(())
}

fn spread(
    model: &Model,
    at: CellAddress,
    grid: &mut Table,
    t: &mut StructuredTable,
    remaining: &mut usize,
) -> Result<()> {
    let data = t.data_rows();
    let source = grid.formula(at.row, at.column);
    let source = parse(source.ok_or(ModelError::InvalidCell(at))?)?;
    if is_protected(model, at.table) {
        for row in data.clone() {
            model.check_edit_target(EditTarget::Cell(CellAddress { row, ..at }))?;
        }
    } else {
        writable(model, at.table)?;
    }
    let i = (at.column - t.first_column) as usize;
    let template = source
        .shifted(i64::from(data.start) - i64::from(at.row), 0)
        .map_err(|_| ModelError::InvalidFormula)?;
    let array = source.stores_array(model, at);
    // All at once, as each single write would copy the list of these regions.
    let mut regions = grid.formula_regions().to_vec();
    regions.retain(|old| {
        let row = old.rows.start;
        let own = data.contains(&row) && old.columns.contains(&at.column);
        let distance = i64::from(row) - i64::from(at.row);
        !own || source.shifted(distance, 0).ok().as_deref() == grid.formula(row, at.column)
    });
    if regions.len() != grid.formula_regions().len() {
        grid.set_formula_regions(regions).map_err(error)?;
    }
    // The mark is for the file. Here the column calculates its cells, which are no arrays of their own.
    t.columns[i].calculated = Some(template);
    t.columns[i].array = false;
    fill(grid, t, i, data, remaining, true)?;
    t.columns[i].array = array;
    Ok(())
}
