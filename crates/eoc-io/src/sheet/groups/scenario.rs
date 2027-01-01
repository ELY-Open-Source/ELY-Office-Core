use super::{Error, FormulaRegion, Node, Position, Result, Table, attr};
use crate::sheet::{address, constraints::boolean};

/// Attributes of a data table formula, kept after its block of rows is released.
pub(super) struct Inputs {
    two: Option<String>,
    row: Option<String>,
    deleted: [Option<String>; 2],
    cells: [Option<String>; 2],
    body: Option<String>,
}

impl Inputs {
    pub(super) fn read(f: Node<'_, '_>) -> Self {
        let text = |key| attr(f, key).map(str::to_owned);
        Self {
            two: text("dt2D"),
            row: text("dtr"),
            deleted: ["del1", "del2"].map(text),
            cells: ["r1", "r2"].map(text),
            body: f.text().map(str::to_owned),
        }
    }
}

fn set(value: &Option<String>) -> Result<bool> {
    Ok(boolean(value.as_deref())? == Some(true))
}

fn input(text: &str) -> Result<Position> {
    let token = text.strip_prefix('$').unwrap_or(text);
    let letters = token.bytes().take_while(u8::is_ascii_uppercase).count();
    let (column, row) = token.split_at(letters);
    let row = row.strip_prefix('$').unwrap_or(row);
    if !(1..=3).contains(&letters) || !(1..=7).contains(&row.len()) || row.starts_with('0') {
        return Err(Error::InvalidXml);
    }
    address(&format!("{column}{row}"))
}

fn available(table: &Table, area: &FormulaRegion, (r, c): Position) -> bool {
    let (row, column) = area.anchor();
    !((row - 1..area.rows.end).contains(&r) && (column - 1..area.columns.end).contains(&c))
        && table.is_anchor(r, c)
        && table
            .cell(r, c)
            .is_none_or(|cell| cell.row_span == 1 && cell.column_span == 1)
}

// ECMA-376 §18.3.1.40 and MS-XLS §2.4.319. In a two-input table r1 is the row input.
pub(super) fn source(
    table: &Table,
    area: &FormulaRegion,
    inputs: &Inputs,
) -> Result<Option<String>> {
    let (r, c) = area.anchor();
    let two = set(&inputs.two)?;
    let row = set(&inputs.row)?;
    if set(&inputs.deleted[0])? || set(&inputs.deleted[1])? {
        return Ok(None);
    }
    if r == 0 || c == 0 || !two && inputs.cells[1].is_some() {
        return Err(Error::InvalidXml);
    }
    let r1 = inputs.cells[0].as_deref().ok_or(Error::InvalidXml)?;
    let first = input(r1)?;
    if !available(table, area, first) {
        return Ok(None);
    }
    let source = if two {
        let r2 = inputs.cells[1].as_deref().ok_or(Error::InvalidXml)?;
        let second = input(r2)?;
        if first == second
            || !available(table, area, second)
            || table.formula(r - 1, c - 1).is_none()
        {
            return Ok(None);
        }
        format!("=TABLE({r1},{r2})")
    } else if row {
        if area
            .rows
            .clone()
            .any(|row| table.formula(row, c - 1).is_none())
        {
            return Ok(None);
        }
        format!("=TABLE({r1},)")
    } else {
        if area
            .columns
            .clone()
            .any(|column| table.formula(r - 1, column).is_none())
        {
            return Ok(None);
        }
        format!("=TABLE(,{r1})")
    };
    if let Some(body) = inputs.body.as_deref().map(str::trim)
        && !body.is_empty()
        && !source[1..].eq_ignore_ascii_case(body)
    {
        return Ok(None);
    }
    Ok(Some(source))
}
