mod arrays;
mod matrix;
pub(super) mod places;
mod report;
mod search;
pub(super) use search::Indexes;

use super::{
    CellAddress, CellRange, Engine, EvalError, Grid, Operand, Result, Shape, Value, scalar, single,
};

type Args = std::vec::IntoIter<Operand>;
pub(super) type Checked<T> = std::result::Result<T, Failure>;

pub(super) enum Failure {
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

pub(super) fn finish<T: From<Operand>>(value: Checked<T>) -> Result<T> {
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

pub(super) fn rectangle(source: &Operand) -> Checked<Shape> {
    match source {
        Operand::Scalar(e @ Value::Error(_)) => Err(e.clone().into()),
        Operand::Areas(areas) if areas.len() != 1 => Err(invalid().into()),
        Operand::Missing => Err(invalid().into()),
        _ => Ok(source.shape()),
    }
}

fn integer(value: &Value, culture: super::Culture) -> scalar::Scalar<i64> {
    Ok(scalar::numeric(value, culture)?.trunc() as i64)
}

pub(super) fn optional_number(
    engine: &mut Engine<'_>,
    input: Option<Operand>,
    default: i64,
) -> Checked<i64> {
    match input {
        None | Some(Operand::Missing) => Ok(default),
        Some(input) => Ok(integer(&engine.scalar(input)?, engine.culture)?),
    }
}

pub(super) fn optional_bool(
    engine: &mut Engine<'_>,
    input: Option<Operand>,
    default: bool,
) -> Checked<bool> {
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

pub(super) fn store(engine: &mut Engine<'_>, grid: &mut Grid, value: Value) -> Checked<()> {
    engine.batch(grid.values.len())?;
    charge_value(engine, &value)?;
    grid.values.push(value);
    Ok(())
}

// The variant order also defines ascending sort order. A blank is distinct from zero and "".
#[derive(Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(super) enum Key {
    Number(u64),
    Text(String),
    Boolean(bool),
    Error(u8, String),
    Blank,
}

impl Key {
    fn new(engine: &mut Engine<'_>, value: &Value) -> Checked<Self> {
        let key = Self::of(value);
        engine.charge(key.bytes())?;
        Ok(key)
    }

    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Text(s) | Self::Error(_, s) => s.len(),
            _ => 0,
        }
    }

    pub(super) fn of(value: &Value) -> Self {
        match value {
            Value::Blank => Self::Blank,
            Value::Boolean(b) => Self::Boolean(*b),
            Value::Text(s) => Self::Text(eoc_model::collation::key(s)),
            Value::Error(s) => Self::Error(
                scalar::error_rank(s).map_or(u8::MAX, |rank| rank as u8),
                s.clone(),
            ),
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
        // An array of results cannot hold a reference.
        let fallback = match fallback {
            Operand::Areas(_) => Operand::error("#VALUE!"),
            other => other,
        };
        for index in missing {
            let value = self.selected(&fallback, 0, 0)?;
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
    if matches!(&input, Some(Operand::Areas(areas)) if areas.len() > 1) {
        return Err(scalar::error("#REF!").into());
    }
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

pub(super) fn slice(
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
    if index == 0 {
        Ok((0, size))
    } else if index > i64::from(size) {
        Err(scalar::error("#REF!"))
    } else {
        Ok((index as u32 - 1, 1))
    }
}

fn index(engine: &mut Engine<'_>, mut args: Args) -> Checked<Operand> {
    let source = next(&mut args)?;
    let rows = engine.materialize(next(&mut args)?)?;
    let column = args.next();
    let positional = column.is_none();
    let cols = engine.materialize(column.unwrap_or(Operand::Missing))?;
    let areas = match args.next() {
        None => Grid::one(Value::Number(1.0)),
        Some(area) => engine.materialize(area)?,
    };
    let choices: Vec<Operand> = match source {
        Operand::Areas(areas) => areas.into_iter().map(Operand::area).collect(),
        Operand::Missing => return Err(invalid().into()),
        other => vec![other],
    };
    let result = rows.shape.join(cols.shape).join(areas.shape);
    // Areas on several sheets have no single one to choose from.
    let mut sheets = choices.iter().filter_map(|choice| match choice {
        Operand::Areas(areas) => areas.first().map(|area| area.table),
        _ => None,
    });
    let first = sheets.next();
    let several = sheets.any(|sheet| Some(sheet) != first);
    let culture = engine.culture;
    let locate = |r, c| {
        if let [Operand::Scalar(error @ Value::Error(_))] = choices.as_slice() {
            return Err(error.clone());
        }
        let mut row = integer(value_at(&rows, r, c)?, culture)?;
        let mut column = integer(value_at(&cols, r, c)?, culture)?;
        let area = integer(value_at(&areas, r, c)?, culture)?;
        if row < 0 || column < 0 || area < 1 {
            return Err(invalid());
        }
        let source = usize::try_from(area - 1)
            .ok()
            .and_then(|area| choices.get(area))
            .ok_or_else(|| scalar::error("#REF!"))?;
        if several {
            return Err(invalid());
        }
        let input = source.shape();
        if positional && input.rows > 1 && input.columns > 1 && matches!(source, Operand::Areas(_))
        {
            return Err(scalar::error("#REF!"));
        }
        if positional && input.rows == 1 {
            std::mem::swap(&mut row, &mut column);
        }
        let (row, rows) = selected_axis(row, input.rows)?;
        let (column, columns) = selected_axis(column, input.columns)?;
        Ok::<_, Value>((source, row, column, Shape { rows, columns }))
    };
    if result.single() {
        let (source, row, column, shape) = locate(0, 0)?;
        return slice(engine, source, row, column, shape);
    }
    let mut out = engine.grid(result)?;
    for (r, c) in coordinates(result) {
        // A row or column inside an array of results shows its first element.
        let value = match locate(r, c) {
            Ok((source, row, column, _)) => engine.selected(source, row, column)?,
            Err(error) => error,
        };
        store(engine, &mut out, value)?;
    }
    Ok(out.result())
}
