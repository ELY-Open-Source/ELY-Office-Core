//! Functions that cut, join and reshape arrays.
use super::*;
use crate::eval::signature::Signature;
use crate::formula::Parameter::{
    Anchoring, ByColumn, Column, Columns, LookupRange, LookupValue, MatchType, Padding, Range,
    Reference, ReferenceStyle, ReturnRange, Row, Rows, SheetName, Size, Skipped, Table,
};

pub(in crate::eval) const SIGNATURES: &[Signature] = &[
    Signature::new(
        "ADDRESS",
        &[Row, Column, Anchoring, ReferenceStyle, SheetName],
        2,
    ),
    Signature::new("AREAS", &[Reference], 1),
    Signature::new("CHOOSECOLS", &[Range, Column], 2).repeating(1, 255),
    Signature::new("CHOOSEROWS", &[Range, Row], 2).repeating(1, 255),
    Signature::new("DROP", &[Range, Rows, Columns], 2).lifting(0b110),
    Signature::new("EXPAND", &[Range, Rows, Columns, Padding], 2).lifting(0b110),
    Signature::new("HLOOKUP", &[LookupValue, Table, Row, MatchType], 3),
    Signature::new("HSTACK", &[Range], 1).repeating(1, 255),
    Signature::new("LOOKUP", &[LookupValue, LookupRange, ReturnRange], 2),
    Signature::new("TOCOL", &[Range, Skipped, ByColumn], 1).lifting(0b110),
    Signature::new("TOROW", &[Range, Skipped, ByColumn], 1).lifting(0b110),
    Signature::new("TRIMRANGE", &[Range, Rows, Columns], 1).lifting(0b110),
    Signature::new("VSTACK", &[Range], 1).repeating(1, 255),
    Signature::new("WRAPCOLS", &[Range, Size, Padding], 2).lifting(0b110),
    Signature::new("WRAPROWS", &[Range, Size, Padding], 2).lifting(0b110),
];

pub(in crate::eval) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    let args = args.into_iter();
    finish(match name {
        "ADDRESS" => address(engine, args),
        "AREAS" => areas(args),
        "CHOOSECOLS" | "CHOOSEROWS" => choose(engine, args, name == "CHOOSECOLS"),
        "DROP" => drop_lines(engine, args),
        "EXPAND" => expand(engine, args),
        "HLOOKUP" => search::find(engine, name, args),
        "LOOKUP" => search::lookup(engine, args),
        "HSTACK" | "VSTACK" => stack(engine, args, name == "HSTACK"),
        "TOCOL" | "TOROW" => line(engine, args, name == "TOCOL"),
        "TRIMRANGE" => trim(engine, args),
        "WRAPCOLS" | "WRAPROWS" => wrap(engine, args, name == "WRAPCOLS"),
        _ => Err(EvalError::Unsupported(name.into()).into()),
    })
}

fn areas(mut args: Args) -> Checked<Operand> {
    match next(&mut args)? {
        Operand::Areas(areas) => Ok(Operand::Scalar(Value::Number(areas.len() as f64))),
        Operand::Scalar(error @ Value::Error(_)) => Err(error.into()),
        _ => Err(invalid().into()),
    }
}

/// Excel quotes a sheet name that could be read as something else.
fn titled(name: &str) -> String {
    let simple = |text: &str| {
        text.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
    };
    let (book, sheet) = name
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
        .unwrap_or(("", name));
    let plain = simple(book)
        && simple(sheet)
        && sheet.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && crate::formula::valid_name(sheet);
    if plain || name.is_empty() {
        name.to_owned()
    } else {
        crate::formula::quote_sheet(name)
    }
}

fn address(engine: &mut Engine<'_>, args: Args) -> Checked<Operand> {
    let culture = engine.culture;
    let mut inputs: Vec<_> = args.collect();
    if matches!(inputs.get(4), Some(Operand::Missing)) {
        inputs.pop();
    }
    for (index, input) in inputs.iter_mut().enumerate() {
        if matches!(input, Operand::Missing) {
            *input = Operand::Scalar(match index {
                2 => Value::Number(1.0),
                3 => Value::Boolean(true),
                _ => invalid(),
            });
        }
    }
    Ok(engine.map_scalars(inputs, |values| {
        let result = || -> scalar::Scalar<Value> {
            if let Some(error) = values.iter().find(|v| matches!(v, Value::Error(_))) {
                return Err(error.clone());
            }
            let row = integer(&values[0], culture)?;
            let column = integer(&values[1], culture)?;
            let anchoring = values
                .get(2)
                .map_or(Ok(1), |value| integer(value, culture))?;
            let a1 = values.get(3).map_or(Ok(true), scalar::logical)?;
            let (fixed_row, fixed_column) = (anchoring <= 2, matches!(anchoring, 1 | 3));
            // A relative part in R1C1 style is a distance, which may be zero or negative.
            let reaches = |index: i64, fixed: bool, most: u32| {
                let most = i64::from(most);
                if a1 || fixed {
                    (1..=most).contains(&index)
                } else {
                    index.abs() < most
                }
            };
            if !reaches(row, fixed_row, eoc_model::WORKSHEET_ROWS)
                || !reaches(column, fixed_column, eoc_model::WORKSHEET_COLUMNS)
                || !(1..=4).contains(&anchoring)
            {
                return Err(invalid());
            }
            let place = if a1 {
                let mut place = String::new();
                crate::formula::Endpoint {
                    row: Some(row as u32 - 1),
                    column: Some(column as u32 - 1),
                    absolute_row: fixed_row,
                    absolute_column: fixed_column,
                }
                .write(&mut place);
                place
            } else {
                let part = |letter: char, index: i64, fixed: bool| {
                    if fixed {
                        format!("{letter}{index}")
                    } else if index == 0 {
                        letter.to_string()
                    } else {
                        format!("{letter}[{index}]")
                    }
                };
                part('R', row, fixed_row) + &part('C', column, fixed_column)
            };
            Ok(Value::Text(match values.get(4) {
                None => place,
                Some(name) => {
                    let name = scalar::text(name, culture)?;
                    format!("{}!{place}", titled(&name))
                }
            }))
        };
        result().unwrap_or_else(|e| e)
    })?)
}

/// The numbers of every further argument in the order of their cells.
fn indices(engine: &mut Engine<'_>, args: Args, size: u32) -> Checked<Vec<u32>> {
    let mut found = Vec::new();
    for arg in args {
        let grid = engine.materialize(arg)?;
        if grid.shape.rows > 1 && grid.shape.columns > 1 {
            return Err(invalid().into());
        }
        engine.charge(grid.values.len() * size_of::<u32>())?;
        for value in &grid.values {
            let index = integer(value, engine.culture)?;
            if index == 0 || index.unsigned_abs() > u64::from(size) {
                return Err(invalid().into());
            }
            found.push(if index < 0 {
                (i64::from(size) + index) as u32
            } else {
                index as u32 - 1
            });
        }
    }
    Ok(found)
}

fn choose(engine: &mut Engine<'_>, mut args: Args, columns: bool) -> Checked<Operand> {
    let source = next(&mut args)?;
    if matches!(&source, Operand::Areas(areas) if areas.len() != 1) {
        return Err(scalar::error("#REF!").into());
    }
    let shape = rectangle(&source)?;
    for arg in args.as_slice() {
        if let Operand::Scalar(error @ Value::Error(_)) = arg {
            return Err(error.clone().into());
        }
    }
    let size = if columns { shape.columns } else { shape.rows };
    let picked = indices(engine, args, size)?;
    let count = u32::try_from(picked.len()).map_err(|_| EvalError::Limit)?;
    let output = if columns {
        Shape {
            rows: shape.rows,
            columns: count,
        }
    } else {
        Shape {
            rows: count,
            columns: shape.columns,
        }
    };
    let mut out = engine.grid(output)?;
    for (r, c) in coordinates(output) {
        let (row, column) = if columns {
            (r, picked[c as usize])
        } else {
            (picked[r as usize], c)
        };
        let value = engine.selected(&source, row, column)?;
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

/// What is left of an axis after dropping lines from its start or, for a negative count, its end.
fn rest(count: i64, size: u32) -> Checked<(u32, u32)> {
    let dropped = count.unsigned_abs().min(u64::from(size)) as u32;
    if dropped == size {
        return Err(scalar::error("#CALC!").into());
    }
    Ok((if count > 0 { dropped } else { 0 }, size - dropped))
}

fn drop_lines(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = next(&mut args)?;
    if let Operand::Scalar(error @ Value::Error(_)) = source {
        return Err(error.into());
    }
    let rows = optional_number(engine, args.next(), 0)?;
    let columns = optional_number(engine, args.next(), 0)?;
    let shape = rectangle(&source)?;
    let (row, rows) = rest(rows, shape.rows)?;
    let (column, columns) = rest(columns, shape.columns)?;
    slice(engine, &source, row, column, Shape { rows, columns })
}

fn padding(engine: &mut Engine<'_>, arg: Option<Operand>) -> Checked<Value> {
    Ok(match arg {
        None | Some(Operand::Missing) => unavailable(),
        Some(arg) if arg.shape().single() => engine.scalar(arg)?,
        Some(_) => return Err(invalid().into()),
    })
}

fn expand(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = next(&mut args)?;
    let omitted = matches!(source, Operand::Missing);
    let shape = if omitted {
        Shape::ONE
    } else {
        rectangle(&source)?
    };
    let rows = optional_number(engine, args.next(), i64::from(shape.rows))?;
    let columns = optional_number(engine, args.next(), i64::from(shape.columns))?;
    let fill = match args.next() {
        Some(Operand::Missing) => Value::Blank,
        fill => padding(engine, fill)?,
    };
    if rows < i64::from(shape.rows) || columns < i64::from(shape.columns) {
        return Err(invalid().into());
    }
    // Excel finds no room for what it makes out of an omitted array.
    if omitted && (rows, columns) != (1, 1) {
        return Err(scalar::error("#SPILL!").into());
    }
    let output = Shape {
        rows: u32::try_from(rows).map_err(|_| EvalError::Limit)?,
        columns: u32::try_from(columns).map_err(|_| EvalError::Limit)?,
    };
    let mut out = engine.grid(output)?;
    for (r, c) in coordinates(output) {
        let value = if r < shape.rows && c < shape.columns {
            engine.selected(&source, r, c)?
        } else {
            fill.clone()
        };
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

fn stack(engine: &mut Engine<'_>, args: Args, beside: bool) -> Checked<Operand> {
    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        match arg {
            Operand::Missing => return Err(invalid().into()),
            Operand::Scalar(error @ Value::Error(_)) => return Err(error.into()),
            Operand::Areas(areas) => parts.extend(areas.into_iter().map(Operand::area)),
            other => parts.push(other),
        }
    }
    let mut output = Shape {
        rows: 0,
        columns: 0,
    };
    let mut shapes = Vec::with_capacity(parts.len());
    for part in &parts {
        let shape = part.shape();
        if beside {
            output.rows = output.rows.max(shape.rows);
            output.columns = output
                .columns
                .checked_add(shape.columns)
                .ok_or(EvalError::Limit)?;
        } else {
            output.columns = output.columns.max(shape.columns);
            output.rows = output
                .rows
                .checked_add(shape.rows)
                .ok_or(EvalError::Limit)?;
        }
        shapes.push(shape);
    }
    let mut out = engine.grid(output)?;
    for (r, c) in coordinates(output) {
        let mut along = if beside { c } else { r };
        let mut at = 0;
        while along
            >= if beside {
                shapes[at].columns
            } else {
                shapes[at].rows
            }
        {
            along -= if beside {
                shapes[at].columns
            } else {
                shapes[at].rows
            };
            at += 1;
        }
        let (row, column) = if beside { (r, along) } else { (along, c) };
        let value = if row < shapes[at].rows && column < shapes[at].columns {
            engine.selected(&parts[at], row, column)?
        } else {
            unavailable()
        };
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

/// Lines that keep only some of their cells: 1 leaves out blanks, 2 errors, 3 both.
fn line(engine: &mut Engine<'_>, mut args: Args, column: bool) -> Checked<Operand> {
    let source = match next(&mut args)? {
        Operand::Missing => return Err(invalid().into()),
        Operand::Scalar(error @ Value::Error(_)) => return Err(error.into()),
        other => other,
    };
    let skipped = optional_number(engine, args.next(), 0)?;
    let by_column = optional_bool(engine, args.next(), false)?;
    if !(0..=3).contains(&skipped) {
        return Err(invalid().into());
    }
    let parts = match source {
        Operand::Areas(areas) => areas.into_iter().map(Operand::area).collect(),
        other => vec![other],
    };
    let mut kept = Vec::new();
    for part in parts {
        let grid = engine.materialize(part)?;
        let order: Vec<_> = if by_column {
            (0..grid.shape.columns)
                .flat_map(|c| (0..grid.shape.rows).map(move |r| (r, c)))
                .collect()
        } else {
            coordinates(grid.shape).collect()
        };
        for (r, c) in order {
            let value = value_at(&grid, r, c)?;
            if skipped & 1 != 0 && *value == Value::Blank
                || skipped & 2 != 0 && matches!(value, Value::Error(_))
            {
                continue;
            }
            kept.push(value.clone());
        }
    }
    if kept.is_empty() {
        return Err(scalar::error("#CALC!").into());
    }
    let count = u32::try_from(kept.len()).map_err(|_| EvalError::Limit)?;
    let shape = if column {
        Shape {
            rows: count,
            columns: 1,
        }
    } else {
        Shape {
            rows: 1,
            columns: count,
        }
    };
    let mut out = engine.grid(shape)?;
    for value in kept {
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

fn wrap(engine: &mut Engine<'_>, mut args: Args, columns: bool) -> Checked<Operand> {
    let source = next(&mut args)?;
    let shape = rectangle(&source)?;
    let size = integer(&engine.scalar(next(&mut args)?)?, engine.culture)?;
    let fill = padding(engine, args.next())?;
    // One empty cell is nothing to wrap.
    if shape.rows != 1 && shape.columns != 1
        || shape.single() && engine.selected(&source, 0, 0)? == Value::Blank
    {
        return Err(invalid().into());
    }
    if size < 1 {
        return Err(scalar::error("#NUM!").into());
    }
    let count = shape.rows.max(shape.columns);
    let size = size.min(i64::from(count)) as u32;
    let lines = count.div_ceil(size);
    let output = if columns {
        Shape {
            rows: size,
            columns: lines,
        }
    } else {
        Shape {
            rows: lines,
            columns: size,
        }
    };
    let mut out = engine.grid(output)?;
    for (r, c) in coordinates(output) {
        let index = if columns { c * size + r } else { r * size + c };
        let value = if index >= count {
            fill.clone()
        } else if shape.rows == 1 {
            engine.selected(&source, 0, index)?
        } else {
            engine.selected(&source, index, 0)?
        };
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

/// Cut empty lines from the start (1), the end (2) or both ends (3) of each axis.
fn trim(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = next(&mut args)?;
    let rows = optional_number(engine, args.next(), 3)?;
    let columns = optional_number(engine, args.next(), 3)?;
    if !(0..=3).contains(&rows) || !(0..=3).contains(&columns) {
        return Err(invalid().into());
    }
    let Operand::Areas(areas) = &source else {
        return match source {
            Operand::Scalar(Value::Error(_)) | Operand::Array(_) | Operand::Scalar(_) => Ok(source),
            _ => Err(invalid().into()),
        };
    };
    let [area] = areas.as_slice() else {
        return Err(invalid().into());
    };
    let area = *area;
    let mut used: Option<[u32; 4]> = None;
    for cell in engine.populated(area)? {
        if engine.value(cell)? == Value::Blank {
            continue;
        }
        let bounds = used.get_or_insert([cell.row, cell.row, cell.column, cell.column]);
        bounds[0] = bounds[0].min(cell.row);
        bounds[1] = bounds[1].max(cell.row);
        bounds[2] = bounds[2].min(cell.column);
        bounds[3] = bounds[3].max(cell.column);
    }
    let Some([top, bottom, left, right]) = used else {
        return if rows == 0 {
            Ok(source)
        } else {
            Err(scalar::error("#REF!").into())
        };
    };
    let cut = |mode: i64, first: u32, count: u32, from: u32, to: u32| {
        let start = if mode & 1 != 0 { from } else { first };
        let end = if mode & 2 != 0 { to + 1 } else { first + count };
        (start, end - start)
    };
    let (first_row, row_count) = cut(rows, area.first_row, area.row_count, top, bottom);
    let (first_column, column_count) =
        cut(columns, area.first_column, area.column_count, left, right);
    Ok(Operand::area(CellRange {
        table: area.table,
        first_row,
        first_column,
        row_count,
        column_count,
    }))
}
