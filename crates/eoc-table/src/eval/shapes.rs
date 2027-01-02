//! Functions that join, cut, fold and split arrays. Limits and conversions follow Excel's own answers.
use super::{
    CellRange, Engine, EvalError, Grid, Operand, Result, Shape, Value,
    lookup::{Checked, finish, optional_bool, optional_number, rectangle, slice, store},
    scalar::{error, numeric, text},
    signature::Signature,
};
use crate::formula::Parameter::*;
use eoc_model::{WORKSHEET_COLUMNS, WORKSHEET_ROWS, halves};

type Args = std::vec::IntoIter<Operand>;

pub(super) const SIGNATURES: &[Signature] = &[
    Signature::new("CHOOSECOLS", &[Range, Columns], 2)
        .repeating(1, 254)
        .array(),
    Signature::new("CHOOSEROWS", &[Range, Rows], 2)
        .repeating(1, 254)
        .array(),
    Signature::new("DROP", &[Range, Rows, Columns], 2)
        .lifting(0b110)
        .array(),
    Signature::new("EXPAND", &[Range, Rows, Columns, Filler], 2)
        .lifting(0b110)
        .array(),
    Signature::new("HSTACK", &[Range], 1)
        .repeating(1, 255)
        .array(),
    Signature::new(
        "TEXTSPLIT",
        &[
            Text,
            ColumnDelimiter,
            RowDelimiter,
            IgnoreEmpty,
            TextCase,
            Filler,
        ],
        2,
    )
    .lifting(0b1)
    .array(),
    Signature::new("TOCOL", &[Range, IgnoredValues, ByColumn], 1)
        .lifting(0b110)
        .array(),
    Signature::new("TOROW", &[Range, IgnoredValues, ByColumn], 1)
        .lifting(0b110)
        .array(),
    Signature::new("TRIMRANGE", &[Range, TrimmedRows, TrimmedColumns], 1)
        .lifting(0b110)
        .array(),
    Signature::new("VSTACK", &[Range], 1)
        .repeating(1, 255)
        .array(),
    Signature::new("WRAPCOLS", &[Range, Count, Filler], 2)
        .lifting(0b110)
        .array(),
    Signature::new("WRAPROWS", &[Range, Count, Filler], 2)
        .lifting(0b110)
        .array(),
    // The stored forms of A1.:.B9, A1.:B9 and A1:.B9.
    Signature::new("_TRO_ALL", &[Range], 1).array(),
    Signature::new("_TRO_LEADING", &[Range], 1).array(),
    Signature::new("_TRO_TRAILING", &[Range], 1).array(),
];

fn invalid() -> Value {
    error("#VALUE!")
}

fn grid_of(engine: &mut Engine<'_>, source: Option<Operand>) -> Checked<Grid> {
    let source = source.ok_or_else(invalid)?;
    rectangle(&source)?;
    Ok(engine.materialize(source)?)
}

/// VSTACK and HSTACK. Several areas are joined one after another.
fn stack(engine: &mut Engine<'_>, args: Args, across: bool) -> Checked<Operand> {
    let mut parts = Vec::new();
    for arg in args {
        match arg {
            Operand::Missing => return Err(invalid().into()),
            Operand::Scalar(failure @ Value::Error(_)) => return Err(failure.into()),
            Operand::Areas(areas) => {
                for area in areas {
                    parts.push(engine.materialize(Operand::area(area))?);
                }
            }
            other => parts.push(engine.materialize(other)?),
        }
    }
    let total = |along: fn(Shape) -> u32| {
        let sum = parts
            .iter()
            .map(|part| u64::from(along(part.shape)))
            .sum::<u64>();
        u32::try_from(sum).map_err(|_| EvalError::Limit)
    };
    let widest = |along: fn(Shape) -> u32| parts.iter().map(|part| along(part.shape)).max();
    let shape = if across {
        Shape {
            rows: widest(|shape| shape.rows).unwrap_or(0),
            columns: total(|shape| shape.columns)?,
        }
    } else {
        Shape {
            rows: total(|shape| shape.rows)?,
            columns: widest(|shape| shape.columns).unwrap_or(0),
        }
    };
    let mut out = engine.grid(shape)?;
    let absent = error("#N/A");
    let fill = |engine: &mut Engine<'_>, out: &mut Grid, part: &Grid, row: u32, columns: u32| {
        for column in 0..columns {
            let inside = row < part.shape.rows && column < part.shape.columns;
            let value = inside.then(|| part.get(row, column)).flatten();
            store(engine, out, value.unwrap_or(&absent).clone())?;
        }
        Checked::Ok(())
    };
    if across {
        for row in 0..shape.rows {
            for part in &parts {
                fill(engine, &mut out, part, row, part.shape.columns)?;
            }
        }
    } else {
        for part in &parts {
            for row in 0..part.shape.rows {
                fill(engine, &mut out, part, row, shape.columns)?;
            }
        }
    }
    Ok(out.result())
}

/// A single row or column of values.
fn line(engine: &mut Engine<'_>, values: Vec<Value>, across: bool) -> Checked<Operand> {
    let count = u32::try_from(values.len()).map_err(|_| EvalError::Limit)?;
    if count == 0 {
        return Err(error("#CALC!").into());
    }
    let (rows, columns) = if across { (1, count) } else { (count, 1) };
    let mut out = engine.grid(Shape { rows, columns })?;
    out.values.extend(values);
    Ok(out.result())
}

/// TOCOL and TOROW.
fn unfold(engine: &mut Engine<'_>, mut args: Args, across: bool) -> Checked<Operand> {
    let sources = match args.next() {
        Some(Operand::Areas(areas)) => areas.into_iter().map(Operand::area).collect(),
        source => vec![source.ok_or_else(invalid)?],
    };
    for source in &sources {
        rectangle(source)?;
    }
    let ignored = optional_number(engine, args.next(), 0)?;
    let by_column = optional_bool(engine, args.next(), false)?;
    if !(0..=3).contains(&ignored) {
        return Err(invalid().into());
    }
    let mut kept = Vec::new();
    for source in sources {
        let source = engine.materialize(source)?;
        let (rows, columns) = (source.shape.rows, source.shape.columns);
        let (outer, inner) = if by_column {
            (columns, rows)
        } else {
            (rows, columns)
        };
        for major in 0..outer {
            for minor in 0..inner {
                engine.steps(1)?;
                let (row, column) = if by_column {
                    (minor, major)
                } else {
                    (major, minor)
                };
                let value = source.get(row, column).ok_or(EvalError::Limit)?;
                let skipped = match value {
                    Value::Blank => ignored & 1 != 0,
                    Value::Error(_) => ignored & 2 != 0,
                    _ => false,
                };
                if !skipped {
                    engine.charge(size_of::<Value>())?;
                    kept.push(value.clone());
                }
            }
        }
    }
    line(engine, kept, across)
}

/// WRAPROWS and WRAPCOLS.
fn wrap(engine: &mut Engine<'_>, mut args: Args, columns: bool) -> Checked<Operand> {
    let source = args.next().ok_or_else(invalid)?;
    let single = matches!(source, Operand::Areas(_));
    let source = grid_of(engine, Some(source))?;
    let empty = single && source.shape.single() && source.values[0] == Value::Blank;
    let count = optional_number(engine, args.next(), 0)?;
    if source.shape.rows > 1 && source.shape.columns > 1 || empty {
        return Err(invalid().into());
    }
    let most = if columns {
        WORKSHEET_ROWS
    } else {
        WORKSHEET_COLUMNS
    };
    if count < 1 || count > i64::from(most) {
        return Err(error("#NUM!").into());
    }
    let filler = match args.next() {
        None | Some(Operand::Missing) => error("#N/A"),
        Some(filler) => engine.scalar(filler)?,
    };
    let size = source.values.len();
    let length = (count as usize).min(size);
    let lines = size.div_ceil(length);
    let (rows, width) = if columns {
        (length, lines)
    } else {
        (lines, length)
    };
    let mut out = engine.grid(Shape {
        rows: rows as u32,
        columns: width as u32,
    })?;
    for row in 0..rows {
        for column in 0..width {
            let index = if columns {
                column * length + row
            } else {
                row * length + column
            };
            let value = source.values.get(index).unwrap_or(&filler).clone();
            store(engine, &mut out, value)?;
        }
    }
    Ok(out.result())
}

fn drop(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = args.next().ok_or_else(invalid)?;
    match source {
        Operand::Missing => return Err(invalid().into()),
        Operand::Scalar(failure @ Value::Error(_)) => return Err(failure.into()),
        _ => {}
    }
    let rows = optional_number(engine, args.next(), 0)?;
    let columns = optional_number(engine, args.next(), 0)?;
    let shape = rectangle(&source)?;
    let keep = |count: i64, size: u32| {
        let left = u64::from(size).saturating_sub(count.unsigned_abs()) as u32;
        let start = if count > 0 { size - left } else { 0 };
        if left == 0 {
            Err(error("#CALC!"))
        } else {
            Ok((start, left))
        }
    };
    let (row, rows) = keep(rows, shape.rows)?;
    let (column, columns) = keep(columns, shape.columns)?;
    slice(engine, &source, row, column, Shape { rows, columns })
}

/// CHOOSECOLS and CHOOSEROWS.
fn choose(engine: &mut Engine<'_>, mut args: Args, by_column: bool) -> Checked<Operand> {
    let source = args.next().ok_or_else(invalid)?;
    let joined = matches!(&source, Operand::Areas(areas) if areas.len() != 1);
    if !joined {
        rectangle(&source)?;
    }
    // Every index is converted before one is checked.
    let (mut indexes, mut refused) = (Vec::new(), false);
    for arg in args {
        if matches!(arg, Operand::Missing) {
            return Err(invalid().into());
        }
        let grid = engine.materialize(arg)?;
        refused |= grid.shape.rows > 1 && grid.shape.columns > 1;
        for value in grid.values {
            engine.steps(1)?;
            indexes.push(numeric(&value, engine.culture)?.trunc());
        }
    }
    if joined {
        return Err(error("#REF!").into());
    }
    let source = grid_of(engine, Some(source))?;
    let size = if by_column {
        source.shape.columns
    } else {
        source.shape.rows
    };
    refused |= indexes
        .iter()
        .any(|index| *index == 0.0 || index.abs() > f64::from(size));
    if refused {
        return Err(invalid().into());
    }
    let chosen: Vec<u32> = indexes
        .into_iter()
        .map(|index| {
            if index > 0.0 {
                index as u32 - 1
            } else {
                size - index.abs() as u32
            }
        })
        .collect();
    let count = u32::try_from(chosen.len()).map_err(|_| EvalError::Limit)?;
    let shape = if by_column {
        Shape {
            rows: source.shape.rows,
            columns: count,
        }
    } else {
        Shape {
            rows: count,
            columns: source.shape.columns,
        }
    };
    let mut out = engine.grid(shape)?;
    for row in 0..shape.rows {
        for column in 0..shape.columns {
            let (r, c) = if by_column {
                (row, chosen[column as usize])
            } else {
                (chosen[row as usize], column)
            };
            let value = source.get(r, c).ok_or(EvalError::Limit)?.clone();
            store(engine, &mut out, value)?;
        }
    }
    Ok(out.result())
}

/// The value that fills an array up. Left empty it is zero, and without the argument #N/A.
fn filler(engine: &mut Engine<'_>, input: Option<Operand>) -> Checked<Value> {
    Ok(match input {
        None => error("#N/A"),
        Some(Operand::Missing) => Value::Number(0.0),
        Some(input) => engine.scalar(input)?,
    })
}

fn expand(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = match args.next() {
        Some(Operand::Missing) => Grid::one(Value::Number(0.0)),
        source => grid_of(engine, source)?,
    };
    let rows = optional_number(engine, args.next(), i64::from(source.shape.rows))?;
    let columns = optional_number(engine, args.next(), i64::from(source.shape.columns))?;
    if !(i64::from(source.shape.rows)..=i64::from(WORKSHEET_ROWS)).contains(&rows)
        || !(i64::from(source.shape.columns)..=i64::from(WORKSHEET_COLUMNS)).contains(&columns)
    {
        return Err(invalid().into());
    }
    let input = args.next();
    if input.as_ref().is_some_and(|input| !input.shape().single()) {
        return Err(invalid().into());
    }
    let filler = filler(engine, input)?;
    let mut out = engine.grid(Shape {
        rows: rows as u32,
        columns: columns as u32,
    })?;
    for row in 0..out.shape.rows {
        for column in 0..out.shape.columns {
            let inside = row < source.shape.rows && column < source.shape.columns;
            let value = inside.then(|| source.get(row, column)).flatten();
            store(engine, &mut out, value.unwrap_or(&filler).clone())?;
        }
    }
    Ok(out.result())
}

/// Which empty ends TRIMRANGE removes: 1 for leading and 2 for trailing ones.
fn ends(engine: &mut Engine<'_>, input: Option<Operand>) -> Checked<u8> {
    let Some(input) = input.filter(|input| !matches!(input, Operand::Missing)) else {
        return Ok(3);
    };
    let value = numeric(&engine.scalar(input)?, engine.culture)?;
    match value {
        0.0 => Ok(0),
        1.0 => Ok(1),
        2.0 => Ok(2),
        3.0 => Ok(3),
        _ => Err(invalid().into()),
    }
}

fn trim_range(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = args.next().ok_or_else(invalid)?;
    if !matches!(source, Operand::Areas(_)) {
        rectangle(&source)?;
    }
    let rows = ends(engine, args.next())?;
    let columns = ends(engine, args.next())?;
    trim(engine, vec![source].into_iter(), rows, columns)
}

/// Cuts the empty lines at the given ends of both axes.
fn trim(engine: &mut Engine<'_>, mut args: Args, rows: u8, columns: u8) -> Checked<Operand> {
    let source = args.next().ok_or_else(invalid)?;
    rectangle(&source)?;
    let Operand::Areas(areas) = &source else {
        return Ok(source);
    };
    let area = areas[0];
    let mut used: Option<[u32; 4]> = None;
    for cell in engine.populated(area)? {
        engine.steps(1)?;
        if engine.value(cell)? == Value::Blank {
            continue;
        }
        let (row, column) = (cell.row, cell.column);
        let [top, bottom, left, right] = used.unwrap_or([row, row, column, column]);
        used = Some([
            top.min(row),
            bottom.max(row),
            left.min(column),
            right.max(column),
        ]);
    }
    let Some([top, bottom, left, right]) = used else {
        // Without any value, only one column of several rows is left as it is.
        let column = area.column_count == 1 && area.row_count > 1;
        return if rows == 0 && (columns == 0 || column) {
            Ok(source)
        } else {
            Err(error("#REF!").into())
        };
    };
    let cut = |ends: u8, first: u32, count: u32, from: u32, to: u32| {
        let start = if ends & 1 != 0 { from } else { first };
        let end = if ends & 2 != 0 { to + 1 } else { first + count };
        (start, end - start)
    };
    let (first_row, row_count) = cut(rows, area.first_row, area.row_count, top, bottom);
    let (first_column, column_count) =
        cut(columns, area.first_column, area.column_count, left, right);
    Ok(Operand::area(CellRange {
        first_row,
        row_count,
        first_column,
        column_count,
        ..area
    }))
}

/// The delimiters of one argument. An empty one is refused, and no argument means none.
fn delimiters(
    engine: &mut Engine<'_>,
    input: Option<Operand>,
) -> Checked<std::result::Result<Vec<Vec<u32>>, Value>> {
    let Some(input) = input.filter(|input| !matches!(input, Operand::Missing)) else {
        return Ok(Ok(Vec::new()));
    };
    let mut found = Vec::new();
    for value in engine.materialize(input)?.values {
        let mark = text(&value, engine.culture)?;
        if mark.is_empty() {
            return Ok(Err(invalid()));
        }
        engine.charge(mark.len())?;
        found.push(halves::letters(&mark, engine.culture.characters));
    }
    Ok(Ok(found))
}

/// The length of a delimiter at the start of a text.
fn mark(source: &[u32], mark: &[u32], fold: bool) -> Option<usize> {
    let same = |(&a, &b): (&u32, &u32)| {
        a == b
            || fold
                && char::from_u32(a)
                    .zip(char::from_u32(b))
                    .is_some_and(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
    };
    let fits = source.len() >= mark.len() && source.iter().zip(mark).all(same);
    fits.then_some(mark.len())
}

fn split(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = match args.next().ok_or_else(invalid)? {
        Operand::Missing => String::new(),
        source => text(&engine.scalar(source)?, engine.culture)?,
    };
    let columns = delimiters(engine, args.next())?;
    let rows = delimiters(engine, args.next())?;
    let ignore = optional_bool(engine, args.next(), false)?;
    let fold = match optional_number(engine, args.next(), 0)? {
        0 => false,
        1 => true,
        _ => return Err(invalid().into()),
    };
    let input = args.next();
    if input.as_ref().is_some_and(|input| !input.shape().single()) {
        return Err(invalid().into());
    }
    let filler = filler(engine, input)?;
    let (columns, rows) = (columns?, rows?);
    if source.is_empty() || columns.is_empty() && rows.is_empty() {
        return Err(invalid().into());
    }
    let source = halves::letters(&source, engine.culture.characters);
    let mut table = vec![Vec::new()];
    let (mut start, mut at) = (0, 0);
    while at <= source.len() {
        engine.steps(1 + columns.len() + rows.len())?;
        // The longest delimiter wins, and one between columns before one between rows.
        let longest = |marks: &[Vec<u32>]| {
            marks
                .iter()
                .filter_map(|delimiter| mark(&source[at..], delimiter, fold))
                .max()
        };
        let (column, row) = (longest(&columns), longest(&rows));
        let found = column.max(row);
        let end = at == source.len();
        if found.is_none() && !end {
            at += 1;
            continue;
        }
        let part = &source[start..at];
        if !(ignore && part.is_empty()) {
            engine.charge(part.len() + size_of::<Value>())?;
            if let Some(last) = table.last_mut() {
                last.push(halves::from_letters(part));
            }
        }
        if end {
            break;
        }
        if column < row {
            table.push(Vec::new());
        }
        at += found.unwrap_or(1);
        start = at;
    }
    if ignore {
        table.retain(|row| !row.is_empty());
    }
    let width = table.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return Err(error("#CALC!").into());
    }
    let mut out = engine.grid(Shape {
        rows: table.len() as u32,
        columns: width as u32,
    })?;
    for row in table {
        let missing = width - row.len();
        for part in row {
            out.values.push(Value::Text(part));
        }
        for _ in 0..missing {
            store(engine, &mut out, filler.clone())?;
        }
    }
    Ok(out.result())
}

pub(super) fn evaluate(
    engine: &mut Engine<'_>,
    name: &str,
    args: Vec<Operand>,
    _: u64,
) -> Result<Operand> {
    let args = args.into_iter();
    finish(match name {
        "CHOOSECOLS" | "CHOOSEROWS" => choose(engine, args, name == "CHOOSECOLS"),
        "DROP" => drop(engine, args),
        "EXPAND" => expand(engine, args),
        "HSTACK" | "VSTACK" => stack(engine, args, name == "HSTACK"),
        "TEXTSPLIT" => split(engine, args),
        "TOCOL" | "TOROW" => unfold(engine, args, name == "TOROW"),
        "TRIMRANGE" => trim_range(engine, args),
        "_TRO_ALL" => trim(engine, args, 3, 3),
        "_TRO_LEADING" => trim(engine, args, 1, 1),
        "_TRO_TRAILING" => trim(engine, args, 2, 2),
        "WRAPCOLS" | "WRAPROWS" => wrap(engine, args, name == "WRAPCOLS"),
        _ => return Err(EvalError::Unsupported(name.into())),
    })
}
