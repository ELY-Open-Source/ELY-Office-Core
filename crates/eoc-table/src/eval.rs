//! Workbook formula evaluation. A reference stays an address until an operation needs its values.
mod aggregate;
mod array;
mod call;
mod execute;
mod reference;
mod scalar;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, Model, ModelError, Object, ObjectId, Table,
};

use crate::formula::{Binary, ExpressionKind as Expr, Formula, Unary};
use array::{Grid, Operand, Shape};
pub use reference::volatile;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Context {
    /// Serial date and fractional day in the workbook's date system.
    pub now: f64,
    pub seed: u64,
    /// Upper bound on the number of cells read or the size of a single array.
    pub cell_limit: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub rows: u32,
    pub columns: u32,
    pub values: Vec<Value>,
    pub dependencies: Vec<CellRange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvalError {
    Pending(CellAddress),
    Unsupported(String),
    Limit,
    Model(ModelError),
}

impl From<ModelError> for EvalError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

type Result<T> = std::result::Result<T, EvalError>;
const MAX_BYTES: usize = 256 * 1024 * 1024;
const MAX_WORK: usize = 1_048_576;
const MAX_SOURCE: usize = 4 * 1024 * 1024;

struct Engine<'a> {
    model: &'a Model,
    at: CellAddress,
    context: &'a Context,
    read: &'a mut dyn FnMut(CellAddress) -> Result<Value>,
    spill: &'a mut dyn FnMut(CellAddress) -> Option<CellRange>,
    occupied: &'a mut dyn FnMut(CellRange) -> Result<Vec<CellAddress>>,
    seen: HashSet<CellRange>,
    probed: HashMap<CellAddress, Value>,
    dependencies: Vec<CellRange>,
    reads: usize,
    bytes: usize,
    source: usize,
    work: usize,
}

fn single(at: CellAddress) -> CellRange {
    CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        row_count: 1,
        column_count: 1,
    }
}

fn start(area: CellRange) -> CellAddress {
    CellAddress {
        table: area.table,
        row: area.first_row,
        column: area.first_column,
    }
}

fn table(model: &Model, sheet: ObjectId) -> Result<&Table> {
    match model.object(sheet)? {
        Object::Table(table) => Ok(table),
        _ => Err(ModelError::InvalidLocation.into()),
    }
}

impl Engine<'_> {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(EvalError::Limit)?;
        Ok(())
    }

    fn steps(&mut self, count: usize) -> Result<()> {
        self.work = self.work.checked_sub(count).ok_or(EvalError::Limit)?;
        Ok(())
    }

    fn dependency(&mut self, area: CellRange) -> Result<()> {
        if self.seen.insert(area) {
            self.charge(3 * size_of::<CellRange>())?;
            self.dependencies.push(area);
        }
        Ok(())
    }

    fn value(&mut self, address: CellAddress) -> Result<Value> {
        let value = if let Some(value) = self.probed.get(&address) {
            value.clone()
        } else {
            self.reads = self.reads.checked_sub(1).ok_or(EvalError::Limit)?;
            (self.read)(address)?
        };
        match value {
            Value::Number(n) => return Ok(scalar::number(n)),
            Value::Text(ref text) | Value::Error(ref text) => self.charge(text.len())?,
            _ => {}
        }
        Ok(value)
    }
}

/// The sparse index must include formula cells and currently occupied spill coordinates.
/// The reader supplies workbook values or requests scheduling with EvalError::Pending.
pub fn evaluate(
    formula: &Formula,
    at: CellAddress,
    model: &Model,
    context: &Context,
    mut read: impl FnMut(CellAddress) -> Result<Value>,
    mut spill: impl FnMut(CellAddress) -> Option<CellRange>,
    mut occupied: impl FnMut(CellRange) -> Result<Vec<CellAddress>>,
) -> Result<Output> {
    if !single(at).fits(table(model, at.table)?) {
        return Err(ModelError::InvalidCell(at).into());
    }
    if context.cell_limit == 0 {
        return Err(EvalError::Limit);
    }
    let mut engine = Engine {
        model,
        at,
        context,
        read: &mut read,
        spill: &mut spill,
        occupied: &mut occupied,
        seen: HashSet::new(),
        probed: HashMap::new(),
        dependencies: Vec::new(),
        reads: context.cell_limit,
        bytes: MAX_BYTES,
        source: MAX_SOURCE,
        work: MAX_WORK,
    };
    let result = engine.run(formula)?;
    let mut grid = engine.materialize(result)?;
    for value in &mut grid.values {
        if *value == Value::Blank {
            *value = Value::Number(0.0);
        }
    }
    Ok(Output {
        rows: grid.shape.rows,
        columns: grid.shape.columns,
        values: grid.values,
        dependencies: engine.dependencies,
    })
}
