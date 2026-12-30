//! Workbook formula evaluation. A reference stays an address until an operation needs its values.
mod aggregate;
mod array;
mod call;
pub(crate) use call::function as function_name;
mod execute;
mod lookup;
mod ordinary;
mod reference;
mod scalar;
mod scans;
pub use scans::ScanStats;
pub(crate) use scans::Scans;
mod special;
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
    snapshot: Option<&'a eoc_model::Snapshot>,
    linked: HashMap<ObjectId, &'a Table>,
    at: CellAddress,
    context: &'a Context,
    read: &'a mut dyn FnMut(CellAddress) -> Result<Value>,
    spill: &'a mut dyn FnMut(CellAddress) -> Option<CellRange>,
    occupied: &'a mut dyn FnMut(CellRange) -> Result<Vec<CellAddress>>,
    scans: Option<&'a mut Scans>,
    seen: HashSet<CellRange>,
    probed: HashMap<CellAddress, Value>,
    dependencies: Vec<CellRange>,
    evaluating_criteria: bool,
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

impl<'a> Engine<'a> {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(EvalError::Limit)?;
        Ok(())
    }

    fn steps(&mut self, count: usize) -> Result<()> {
        self.work = self.work.checked_sub(count).ok_or(EvalError::Limit)?;
        Ok(())
    }

    fn sheet_values(&self, id: ObjectId) -> Result<&'a Table> {
        match self.linked.get(&id) {
            Some(t) => Ok(*t),
            None => table(self.model, id),
        }
    }

    fn dependency(&mut self, area: CellRange) -> Result<()> {
        if self.linked.contains_key(&area.table) {
            return Ok(());
        }
        if self.seen.insert(area) {
            self.charge(3 * size_of::<CellRange>())?;
            self.dependencies.push(area);
        }
        Ok(())
    }

    fn populated(&mut self, area: CellRange) -> Result<Vec<CellAddress>> {
        self.dependency(area)?;
        let mut cells = if let Some(t) = self.linked.get(&area.table) {
            t.cells_in(
                area.first_row..area.first_row + area.row_count,
                area.first_column..area.first_column + area.column_count,
            )
            .take(self.context.cell_limit.saturating_add(1))
            .map(|((row, column), _)| CellAddress {
                table: area.table,
                row,
                column,
            })
            .collect()
        } else {
            (self.occupied)(area)?
        };
        if cells.len() > self.context.cell_limit {
            return Err(EvalError::Limit);
        }
        self.charge(std::mem::size_of_val(cells.as_slice()))?;
        if !cells.is_sorted() {
            cells.sort_unstable();
        }
        cells.dedup();
        for &cell in &cells {
            if cell.table != area.table
                || !(area.first_row..area.first_row + area.row_count).contains(&cell.row)
                || !(area.first_column..area.first_column + area.column_count)
                    .contains(&cell.column)
            {
                return Err(ModelError::InvalidCell(cell).into());
            }
        }
        Ok(cells)
    }

    fn value(&mut self, address: CellAddress) -> Result<Value> {
        let value = if let Some(value) = self.probed.get(&address) {
            value.clone()
        } else {
            self.reads = self.reads.checked_sub(1).ok_or(EvalError::Limit)?;
            if let Some(t) = self.linked.get(&address.table) {
                stored(t, address)?
            } else {
                (self.read)(address)?
            }
        };
        match value {
            Value::Number(n) => return Ok(scalar::number(n)),
            Value::Text(ref text) | Value::Error(ref text) => self.charge(text.len())?,
            _ => {}
        }
        Ok(value)
    }
}

pub(crate) fn stored(t: &Table, cell: CellAddress) -> Result<Value> {
    use eoc_model::CellValue;
    Ok(match t.value(cell.row, cell.column) {
        CellValue::Number(n) => Value::Number(n),
        CellValue::Text(s) => Value::Text(s),
        CellValue::Boolean(b) => Value::Boolean(b),
        CellValue::Error(e) => Value::Error(e),
        CellValue::Blank => Value::Blank,
        CellValue::Formula(_) => return Err(ModelError::InvalidCell(cell).into()),
    })
}

/// The sparse index must include formula cells and currently occupied spill coordinates.
/// The reader supplies workbook values or requests scheduling with EvalError::Pending.
pub fn evaluate(
    formula: &Formula,
    at: CellAddress,
    model: &Model,
    context: &Context,
    read: impl FnMut(CellAddress) -> Result<Value>,
    spill: impl FnMut(CellAddress) -> Option<CellRange>,
    occupied: impl FnMut(CellRange) -> Result<Vec<CellAddress>>,
) -> Result<Output> {
    evaluate_in(formula, at, (model, None), context, read, spill, occupied)
}

pub(crate) fn evaluate_in(
    formula: &Formula,
    at: CellAddress,
    (model, snapshot): (&Model, Option<&eoc_model::Snapshot>),
    context: &Context,
    read: impl FnMut(CellAddress) -> Result<Value>,
    spill: impl FnMut(CellAddress) -> Option<CellRange>,
    occupied: impl FnMut(CellRange) -> Result<Vec<CellAddress>>,
) -> Result<Output> {
    evaluate_scanned(
        formula,
        at,
        (model, snapshot, None),
        context,
        read,
        spill,
        occupied,
    )
}

pub(crate) fn evaluate_scanned(
    formula: &Formula,
    at: CellAddress,
    (model, snapshot, scans): (&Model, Option<&eoc_model::Snapshot>, Option<&mut Scans>),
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
        snapshot,
        linked: HashMap::new(),
        at,
        context,
        read: &mut read,
        spill: &mut spill,
        occupied: &mut occupied,
        scans,
        seen: HashSet::new(),
        probed: HashMap::new(),
        dependencies: Vec::new(),
        evaluating_criteria: false,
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
