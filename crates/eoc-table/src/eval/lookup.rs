mod arrays;
mod matrix;
mod search;
pub(super) use search::Indexes;

use super::{
    CellAddress, CellRange, Engine, EvalError, Grid, Operand, Result, Shape, Value, scalar, single,
};

type Args = std::vec::IntoIter<Operand>;
type Checked<T> = std::result::Result<T, Failure>;

enum Failure {
    Cell(Value),
    Eval(EvalError),
}

impl From<EvalError> for Failure {
    fn from(error: EvalError) -> Self {
        Self::Eval(error)
    }
}

impl From<Value> for Failure {
    fn from(value: Value) -> Self {
        Self::Cell(value)
    }
}

fn finish<T: From<Operand>>(value: Checked<T>) -> Result<T> {
    match value {
        Ok(found) => Ok(found),
        Err(Failure::Cell(value)) => Ok(Operand::Scalar(value).into()),
        Err(Failure::Eval(err)) => Err(err),
    }
}

fn invalid() -> Value {
    scalar::error("#VALUE!")
}

fn unavailable() -> Value {
    scalar::error("#N/A")
}

fn next(args: &mut Args) -> Checked<Operand> {
    Ok(args.next().ok_or_else(invalid)?)
}

fn rectangle(source: &Operand) -> Checked<Shape> {
    match source {
        Operand::Scalar(e @ Value::Error(_)) => Err(e.clone().into()),
        Operand::Areas(areas) if areas.len() != 1 => Err(invalid().into()),
        Operand::Missing => Err(invalid().into()),
        _ => Ok(source.shape()),
    }
}

fn integer(value: &Value, locale: super::Locale) -> scalar::Scalar<i64> {
    Ok(scalar::numeric(value, locale)?.trunc() as i64)
}

fn optional_number(engine: &mut Engine<'_>, input: Option<Operand>, default: i64) -> Checked<i64> {
    match input {
        None | Some(Operand::Missing) => Ok(default),
        Some(input) => Ok(integer(&engine.scalar(input)?, engine.locale)?),
    }
}

fn optional_bool(engine: &mut Engine<'_>, input: Option<Operand>, default: bool) -> Checked<bool> {
    match input {
        None | Some(Operand::Missing) => Ok(default),
        Some(input) => Ok(scalar::logical(&engine.scalar(input)?)?),
    }
}

fn value_at(grid: &Grid, row: u32, column: u32) -> scalar::Scalar<&Value> {
    grid.get(row, column).ok_or_else(unavailable)
}

fn coordinates(shape: Shape) -> impl Iterator<Item = (u32, u32)> {
    (0..shape.rows).flat_map(move |r| (0..shape.columns).map(move |c| (r, c)))
}
fn use_sparse_index(engine: &Engine<'_>, count: u32) -> bool {
    count as usize > engine.reads || count > 4096
}

fn charge_value(engine: &mut Engine<'_>, value: &Value) -> Result<()> {
    if let Value::Text(text) | Value::Error(text) = value {
        engine.charge(text.len())?;
    }
    Ok(())
}

fn store(engine: &mut Engine<'_>, grid: &mut Grid, value: Value) -> Checked<()> {
    engine.batch(grid.values.len())?;
    charge_value(engine, &value)?;
    grid.values.push(value);
    Ok(())
}

// The variant order also defines ascending sort order. A blank is distinct from zero and "".
#[derive(Eq, PartialEq, Ord, PartialOrd, Hash)]
enum Key {
    Number(u64),
    Text(String),
    Boolean(bool),
    Error(String),
    Blank,
}

impl Key {
    fn new(engine: &mut Engine<'_>, value: &Value) -> Checked<Self> {
        let key = Self::of(value);
        engine.charge(key.bytes())?;
        Ok(key)
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Text(s) | Self::Error(s) => s.len(),
            _ => 0,
        }
    }

    fn of(value: &Value) -> Self {
        match value {
            Value::Blank => Self::Blank,
            Value::Boolean(b) => Self::Boolean(*b),
            Value::Text(s) => Self::Text(s.to_uppercase()),
            Value::Error(s) => Self::Error(s.clone()),
            Value::Number(n) => {
                // Flip the sign bit for positives and reverse all bits for negative doubles.
                let bits = if *n == 0.0 { 0 } else { n.to_bits() };
                Self::Number(if *n < 0.0 { !bits } else { bits ^ (1 << 63) })
            }
        }
    }
}

impl Engine<'_> {
    pub(super) fn lookup(&mut self, name: &str, args: Vec<Operand>) -> Result<Operand> {
        if name == "XLOOKUP" {
            return Ok(self
                .xlookup(args, None)?
                .unwrap_or_else(|| Operand::error("#N/A")));
        }
        if name == "FILTER" {
            return Ok(self
                .filter(args)?
                .unwrap_or_else(|| Operand::error("#CALC!")));
        }
        let mut args = args.into_iter();
        let result = match name {
            "ROW" | "ROWS" | "COLUMN" | "COLUMNS" => location(self, name, args.next()),
            "ISREF" => Ok(Operand::Scalar(Value::Boolean(matches!(
                args.next(),
                Some(Operand::Areas(_))
            )))),
            "INDEX" => index(self, args),
            "MATCH" | "XMATCH" | "VLOOKUP" => search::find(self, name, args),
            "SORT" | "SORTBY" | "UNIQUE" | "TAKE" | "TRANSPOSE" => arrays::apply(self, name, args),
            "MUNIT" | "MMULT" | "MINVERSE" | "MDETERM" => matrix::apply(self, name, args),
            _ => return Err(EvalError::Unsupported(name.into())),
        };
        finish(result)
    }

    pub(super) fn xlookup(
        &mut self,
        args: Vec<Operand>,
        missing: Option<&mut Vec<usize>>,
    ) -> Result<Option<Operand>> {
        finish(search::xlookup(self, args.into_iter(), missing))
    }

    pub(super) fn fill_lookup(
        &mut self,
        mut grid: Grid,
        missing: Vec<usize>,
        fallback: Operand,
    ) -> Result<Operand> {
        let width = grid.shape.columns as usize;
        for index in missing {
            let value = self.selected(&fallback, (index / width) as u32, (index % width) as u32)?;
            charge_value(self, &value)?;
            grid.values[index] = value;
        }
        Ok(grid.result())
    }

    pub(super) fn filter(&mut self, args: Vec<Operand>) -> Result<Option<Operand>> {
        finish(arrays::filter(self, args.into_iter()))
    }
}

fn location(engine: &mut Engine<'_>, name: &str, input: Option<Operand>) -> Checked<Operand> {
    let rows = name.starts_with("ROW");
    if matches!(name, "ROWS" | "COLUMNS") {
        let shape = rectangle(&input.ok_or_else(invalid)?)?;
        let size = if rows { shape.rows } else { shape.columns };
        return Ok(Operand::Scalar(Value::Number(f64::from(size))));
    }
    let area = match input {
        None | Some(Operand::Missing) => single(engine.at),
        Some(Operand::Areas(areas)) if areas.len() == 1 => areas[0],
        Some(Operand::Scalar(error @ Value::Error(_))) => return Err(error.into()),
        _ => return Err(invalid().into()),
    };
    let shape = if rows {
        Shape {
            rows: area.row_count,
            columns: 1,
        }
    } else {
        Shape {
            rows: 1,
            columns: area.column_count,
        }
    };
    Ok(engine.generate(shape, |row, column| {
        let position = if rows {
            area.first_row + row
        } else {
            area.first_column + column
        };
        Value::Number(f64::from(position) + 1.0)
    })?)
}

fn slice(
    engine: &mut Engine<'_>,
    source: &Operand,
    row: u32,
    column: u32,
    shape: Shape,
) -> Checked<Operand> {
    if let Operand::Areas(areas) = source {
        let [area] = areas.as_slice() else {
            return Err(invalid().into());
        };
        return Ok(Operand::area(CellRange {
            table: area.table,
            first_row: area.first_row + row,
            first_column: area.first_column + column,
            row_count: shape.rows,
            column_count: shape.columns,
        }));
    }
    let mut out = engine.grid(shape)?;
    for (r, c) in coordinates(shape) {
        let value = engine.selected(source, row + r, column + c)?;
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}

fn selected_axis(index: i64, size: u32) -> scalar::Scalar<(u32, u32)> {
    if index < 0 {
        Err(invalid())
    } else if index == 0 {
        Ok((0, size))
    } else if index > i64::from(size) {
        Err(scalar::error("#REF!"))
    } else {
        Ok((index as u32 - 1, 1))
    }
}

fn index(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let mut source = next(&mut args)?;
    let rows = engine.materialize(next(&mut args)?)?;
    let column = args.next();
    let positional = column.is_none();
    let cols = engine.materialize(column.unwrap_or(Operand::Missing))?;
    let area = optional_number(engine, args.next(), 1)?;
    if let Operand::Areas(areas) = &source {
        let selected = usize::try_from(area)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| areas.get(i))
            .copied()
            .ok_or_else(|| scalar::error("#REF!"))?;
        if areas.iter().any(|a| a.table != selected.table) {
            return Err(invalid().into());
        }
        source = Operand::area(selected);
    } else if area != 1 {
        return Err(invalid().into());
    }
    let input = rectangle(&source)?;
    let result = rows.shape.join(cols.shape);
    let locale = engine.locale;
    let indices = |r, c| {
        let mut row = integer(value_at(&rows, r, c)?, locale)?;
        let mut column = integer(value_at(&cols, r, c)?, locale)?;
        if positional && input.rows == 1 && input.columns > 1 {
            std::mem::swap(&mut row, &mut column);
        }
        let (row, row_count) = selected_axis(row, input.rows)?;
        let (column, column_count) = selected_axis(column, input.columns)?;
        Ok::<_, Value>((
            row,
            column,
            Shape {
                rows: row_count,
                columns: column_count,
            },
        ))
    };
    if result.single() {
        let (row, column, shape) = indices(0, 0)?;
        return slice(engine, &source, row, column, shape);
    }
    let mut out = engine.grid(result)?;
    for (r, c) in coordinates(result) {
        let value = match indices(r, c) {
            Ok((row, col, shape)) if shape.single() => engine.selected(&source, row, col)?,
            Ok(_) => scalar::error("#CALC!"),
            Err(error) => error,
        };
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}
