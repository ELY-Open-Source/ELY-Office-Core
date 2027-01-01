use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use super::*;

fn length(shape: Shape, columns: bool) -> u32 {
    if columns { shape.columns } else { shape.rows }
}

fn orient(columns: bool, major: u32, minor: u32) -> Shape {
    if columns {
        Shape {
            rows: minor,
            columns: major,
        }
    } else {
        Shape {
            rows: major,
            columns: minor,
        }
    }
}

fn axes(columns: bool, row: u32, col: u32) -> (u32, u32) {
    if columns { (col, row) } else { (row, col) }
}

fn direction(source: Shape, mask: Shape) -> Checked<bool> {
    if mask.columns == 1 && mask.rows == source.rows {
        Ok(false)
    } else if mask.rows == 1 && mask.columns == source.columns {
        Ok(true)
    } else {
        Err(invalid().into())
    }
}

pub(super) fn filter(engine: &mut Engine<'_>, mut args: Args) -> Checked<Option<Operand>> {
    let source = next(&mut args)?;
    let shape = rectangle(&source)?;
    let mask = next(&mut args)?;
    let columns = direction(shape, rectangle(&mask)?)?;
    let mut selected = Vec::new();
    let size = length(shape, columns);
    if let Operand::Areas(areas) = &mask
        && use_sparse_index(engine, size)
    {
        let range = areas[0];
        for cell in engine.populated(range)? {
            if scalar::logical(&engine.value(cell)?)? {
                selected.push(if columns {
                    cell.column - range.first_column
                } else {
                    cell.row - range.first_row
                });
            }
        }
    } else {
        let mask = engine.materialize(mask)?;
        for (i, value) in mask.values.iter().enumerate() {
            engine.batch(i)?;
            if scalar::logical(value)? {
                selected.push(i as u32);
            }
        }
    }
    if selected.is_empty() {
        return Ok(args.next().filter(|v| !matches!(v, Operand::Missing)));
    }
    engine.charge(std::mem::size_of_val(selected.as_slice()))?;
    let output = orient(columns, selected.len() as u32, length(shape, !columns));
    let mut out = engine.grid(output)?;
    for (r, c) in coordinates(output) {
        let (major, minor) = axes(columns, r, c);
        let (row, col) = axes(columns, selected[major as usize], minor);
        let value = engine.selected(&source, row, col)?;
        store(engine, &mut out, value)?;
    }
    Ok(Some(out.result()))
}

fn take_axis(input: i64, size: u32) -> Checked<(u32, u32)> {
    if input == 0 {
        return Err(scalar::error("#CALC!").into());
    }
    let count = input.unsigned_abs().min(u64::from(size)) as u32;
    Ok((if input < 0 { size - count } else { 0 }, count))
}

fn take(
    engine: &mut Engine<'_>,
    source: Operand,
    shape: Shape,
    mut args: Args,
) -> Checked<Operand> {
    let rows = optional_number(engine, args.next(), i64::from(shape.rows))?;
    let columns = optional_number(engine, args.next(), i64::from(shape.columns))?;
    let (row, rows) = take_axis(rows, shape.rows)?;
    let (column, columns) = take_axis(columns, shape.columns)?;
    let selected = slice(engine, &source, row, column, Shape { rows, columns })?;
    Ok(selected)
}

struct SortKey {
    descending: bool,
    values: Vec<Key>,
}

impl SortKey {
    fn cmp(&self, a: usize, b: usize) -> Ordering {
        match (&self.values[a], &self.values[b]) {
            (Key::Blank, Key::Blank) => Ordering::Equal,
            (Key::Blank, _) => Ordering::Greater,
            (_, Key::Blank) => Ordering::Less,
            (x, y) if self.descending => y.cmp(x),
            (x, y) => x.cmp(y),
        }
    }
}

fn descending(order: i64) -> Checked<bool> {
    match order {
        -1 => Ok(true),
        1 => Ok(false),
        _ => Err(invalid().into()),
    }
}

fn order_grid(engine: &mut Engine<'_>, item: Option<Operand>) -> Checked<Grid> {
    match item {
        None | Some(Operand::Missing) => Ok(Grid::one(Value::Number(1.0))),
        Some(value) => Ok(engine.materialize(value)?),
    }
}

fn internal_keys(
    engine: &mut Engine<'_>,
    grid: &Grid,
    mut args: Args,
) -> Checked<(bool, Vec<SortKey>)> {
    let indices = order_grid(engine, args.next())?;
    let orders = order_grid(engine, args.next())?;
    if !orders.shape.single() && orders.values.len() != indices.values.len() {
        return Err(invalid().into());
    }
    for grid in [&indices, &orders] {
        for value in &grid.values {
            integer(value, engine.culture)?;
        }
    }
    let columns = optional_bool(engine, args.next(), false)?;
    let count = length(grid.shape, columns) as usize;
    let mut keys = Vec::new();
    let shape = indices.shape.join(orders.shape);
    if shape.rows != 1 && shape.columns != 1 {
        return Err(invalid().into());
    }
    for (row, col) in coordinates(shape) {
        let index = integer(value_at(&indices, row, col)?, engine.culture)?;
        if index < 1 || index > i64::from(length(grid.shape, !columns)) {
            return Err(invalid().into());
        }
        let reverse = descending(integer(value_at(&orders, row, col)?, engine.culture)?)?;
        engine.steps(count)?;
        engine.charge(count * size_of::<Key>() + size_of::<SortKey>())?;
        let mut values = Vec::with_capacity(count);
        for i in 0..count {
            engine.batch(i)?;
            let (r, c) = axes(columns, i as u32, index as u32 - 1);
            values.push(Key::new(engine, value_at(grid, r, c)?)?);
        }
        keys.push(SortKey {
            descending: reverse,
            values,
        });
    }
    Ok((columns, keys))
}

fn external_keys(
    engine: &mut Engine<'_>,
    shape: Shape,
    mut args: Args,
) -> Checked<(bool, Vec<SortKey>)> {
    let mut keys = Vec::new();
    let mut axis = None;
    while let Some(arg) = args.next() {
        let columns = direction(shape, rectangle(&arg)?)?;
        if axis.replace(columns).is_some_and(|old| old != columns) {
            return Err(invalid().into());
        }
        let grid = engine.materialize(arg)?;
        let reverse = descending(optional_number(engine, args.next(), 1)?)?;
        engine.steps(grid.values.len())?;
        engine.charge(grid.values.len() * size_of::<Key>())?;
        let values = grid
            .values
            .iter()
            .map(|v| Key::new(engine, v))
            .collect::<Checked<Vec<_>>>()?;
        keys.push(SortKey {
            descending: reverse,
            values,
        });
    }
    Ok((axis.ok_or_else(invalid)?, keys))
}

fn sort(engine: &mut Engine<'_>, source: Operand, args: Args, external: bool) -> Checked<Operand> {
    if let Some(error) = args.as_slice().iter().find_map(|arg| match arg {
        Operand::Scalar(error @ Value::Error(_)) => Some(error.clone()),
        _ => None,
    }) {
        return Err(error.into());
    }
    let data = engine.materialize(source)?;
    let (columns, keys) = if external {
        external_keys(engine, data.shape, args)?
    } else {
        internal_keys(engine, &data, args)?
    };
    let count = length(data.shape, columns);
    engine.charge(count as usize * size_of::<u32>())?;
    let mut order: Vec<_> = (0..count).collect();
    order.sort_unstable_by(|&a, &b| {
        for key in &keys {
            let cmp = key.cmp(a as usize, b as usize);
            if !cmp.is_eq() {
                return cmp;
            }
        }
        a.cmp(&b)
    });
    let mut output = engine.grid(data.shape)?;
    for (r, c) in coordinates(data.shape) {
        let (major, minor) = axes(columns, r, c);
        let (row, col) = axes(columns, order[major as usize], minor);
        let value = value_at(&data, row, col)?.clone();
        store(engine, &mut output, value)?;
    }
    Ok(output.result())
}

type Records = BTreeMap<u32, Vec<(u32, Value)>>;

fn records(engine: &mut Engine<'_>, source: Operand, columns: bool) -> Checked<Records> {
    let mut data = Records::new();
    let mut append = |row, col, value| {
        if !matches!(value, Value::Blank) {
            let (major, minor) = axes(columns, row, col);
            data.entry(major)
                .or_insert_with(|| Vec::with_capacity(1))
                .push((minor, value));
        }
    };
    if let Operand::Areas(areas) = &source {
        let range = areas[0];
        let addresses = engine.populated(range)?;
        engine.charge(addresses.len() * size_of::<(u32, Value)>())?;
        for cell in addresses {
            append(
                cell.row - range.first_row,
                cell.column - range.first_column,
                engine.value(cell)?,
            );
        }
    } else {
        let grid = engine.materialize(source)?;
        for ((row, col), value) in coordinates(grid.shape).zip(grid.values) {
            append(row, col, value);
        }
    }
    engine.charge(data.len() * size_of::<(u32, Vec<(u32, Value)>)>())?;
    Ok(data)
}

fn unique(
    engine: &mut Engine<'_>,
    source: Operand,
    shape: Shape,
    mut args: Args,
) -> Checked<Operand> {
    let columns = optional_bool(engine, args.next(), false)?;
    let once = optional_bool(engine, args.next(), false)?;
    let count = length(shape, columns);
    let mut data = records(engine, source, columns)?;
    // A run of empty rows contributes one possible key, regardless of its physical length.
    let blank = count - data.len() as u32;
    if blank != 0 && (!once || blank == 1) {
        let first = data
            .keys()
            .copied()
            .zip(0..)
            .take_while(|(a, b)| a == b)
            .count() as u32;
        data.insert(first, Vec::new());
    }
    engine.charge(data.len() * size_of::<(Option<u32>, usize)>())?;
    let mut unique = HashMap::new();
    let mut order = Vec::new();
    for (index, (&i, row)) in data.iter().enumerate() {
        engine.batch(index)?;
        engine.charge(row.len() * size_of::<(u32, Key)>() + size_of::<Vec<(u32, Key)>>())?;
        let key = row
            .iter()
            .map(|(j, v)| Ok((*j, Key::new(engine, v)?)))
            .collect::<Checked<Vec<_>>>()?;
        match unique.entry(key) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(order.len());
                order.push(Some(i));
            }
            std::collections::hash_map::Entry::Occupied(slot) if once => order[*slot.get()] = None,
            _ => {}
        }
    }
    let order: Vec<_> = order.into_iter().flatten().collect();
    if order.is_empty() {
        return Err(scalar::error("#CALC!").into());
    }
    let shape = orient(columns, order.len() as u32, length(shape, !columns));
    let mut out = engine.grid(shape)?;
    for (r, c) in coordinates(shape) {
        let (major, minor) = axes(columns, r, c);
        let row = &data[&order[major as usize]];
        let value = row
            .binary_search_by_key(&minor, |p| p.0)
            .map_or(Value::Blank, |i| row[i].1.clone());
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

pub(super) fn apply(engine: &mut Engine<'_>, name: &str, mut args: Args) -> Checked<Operand> {
    let source = match next(&mut args)? {
        Operand::Missing if matches!(name, "SORT" | "UNIQUE") => {
            Operand::Scalar(Value::Number(0.0))
        }
        source => source,
    };
    let shape = rectangle(&source)?;
    match name {
        "TAKE" => take(engine, source, shape, args),
        "SORT" | "SORTBY" => sort(engine, source, args, name == "SORTBY"),
        "UNIQUE" => unique(engine, source, shape, args),
        "TRANSPOSE" => {
            let data = engine.materialize(source)?;
            let transposed = Shape {
                rows: shape.columns,
                columns: shape.rows,
            };
            let mut out = engine.grid(transposed)?;
            for (r, c) in coordinates(transposed) {
                store(engine, &mut out, value_at(&data, c, r)?.clone())?;
            }
            Ok(out.result())
        }
        _ => Err(EvalError::Unsupported(name.into()).into()),
    }
}
