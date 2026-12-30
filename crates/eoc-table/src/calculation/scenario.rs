//! What-if data tables substitute input cells only for the duration of a single calculation.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::Ordering;

use super::{
    Address, Calculator, CellRange, Error, Model, ModelError, Round, Value, contains, origin,
};
use crate::eval::{self, EvalError, Output};
use crate::formula::{self, ExpressionKind, Target};
use crate::workbook::table;

/// Only the output rectangle. The row above and the column to its left supply values and formulas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DataTable {
    pub results: CellRange,
    pub row_input: Option<Address>,
    pub column_input: Option<Address>,
}

fn single(cell: Address) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count: 1,
        column_count: 1,
    }
}

impl DataTable {
    fn template(&self, r: u32, c: u32) -> Address {
        let at = origin(self.results);
        Address {
            row: if self.column_input.is_some() {
                at.row - 1
            } else {
                at.row + r
            },
            column: if self.row_input.is_some() {
                at.column - 1
            } else {
                at.column + c
            },
            ..at
        }
    }

    pub fn validate(&self, model: &Model) -> Result<(), Error> {
        let area = self.results;
        let sheet = table(model, area.table)?;
        if self.row_input == self.column_input
            || !area.fits(sheet)
            || area.first_row == 0
            || area.first_column == 0
        {
            return Err(Error::InvalidSettings);
        }
        let whole = CellRange {
            first_row: area.first_row - 1,
            first_column: area.first_column - 1,
            row_count: area.row_count + 1,
            column_count: area.column_count + 1,
            ..area
        };
        let source = sheet
            .formula(area.first_row, area.first_column)
            .ok_or(Error::InvalidSettings)?;
        let parsed = formula::parse(source).map_err(|_| Error::InvalidSettings)?;
        let ExpressionKind::Call { name, arguments } = &parsed.nodes()[parsed.root()].kind else {
            return Err(Error::InvalidSettings);
        };
        if !name.eq_ignore_ascii_case("TABLE") || arguments.len() != 2 {
            return Err(Error::InvalidSettings);
        }
        for (&id, input) in arguments.iter().zip([self.row_input, self.column_input]) {
            match (&parsed.nodes()[id].kind, input) {
                (ExpressionKind::Missing, None) => {}
                (ExpressionKind::Reference(index), Some(cell)) => {
                    let reference = &parsed.references()[*index];
                    if cell.table != area.table
                        || contains(whole, cell)
                        || !sheet.is_anchor(cell.row, cell.column)
                        || sheet
                            .cell(cell.row, cell.column)
                            .is_some_and(|item| item.row_span != 1 || item.column_span != 1)
                        || reference.workbook.is_some()
                        || reference.end_sheet.is_some()
                        || !matches!(reference.target, Target::Cells { last: None, .. })
                        || reference
                            .sheet
                            .as_deref()
                            .is_some_and(|title| model.sheet_by_name(title) != Some(cell.table))
                        || reference.range(cell.table) != Some(single(cell))
                    {
                        return Err(Error::InvalidSettings);
                    }
                }
                _ => return Err(Error::InvalidSettings),
            }
        }
        let templates = if self.column_input.is_none() {
            area.row_count
        } else if self.row_input.is_none() {
            area.column_count
        } else {
            1
        };
        for index in 0..templates {
            let cell = self.template(index, index);
            if sheet.formula(cell.row, cell.column).is_none() {
                return Err(Error::InvalidSettings);
            }
        }
        Ok(())
    }
}

type TrialResult<T> = Result<T, EvalError>;

struct Trials<'a, 's> {
    round: &'a Round<'s>,
    engine: &'a Calculator,
    spec: &'a DataTable,
    output: Output,
    seen: HashSet<CellRange>,
    work: usize,
    bytes: usize,
}

fn unsupported() -> EvalError {
    EvalError::Unsupported("TABLE".into())
}

fn charge(budget: &mut usize, amount: usize) -> TrialResult<()> {
    *budget = budget.checked_sub(amount).ok_or(EvalError::Limit)?;
    Ok(())
}

fn cost(value: &Value) -> usize {
    match value {
        Value::Text(s) | Value::Error(s) => s.len(),
        _ => 0,
    }
}

impl Trials<'_, '_> {
    fn remember(&mut self, range: CellRange) -> TrialResult<()> {
        if self.seen.insert(range) {
            charge(&mut self.bytes, 3 * size_of::<CellRange>())?;
            self.output.dependencies.push(range);
        }
        Ok(())
    }

    fn inputs(&mut self, row: bool) -> TrialResult<Vec<Value>> {
        let region = self.spec.results;
        let first = origin(region);
        let Some(input) = (if row {
            self.spec.row_input
        } else {
            self.spec.column_input
        }) else {
            return Ok(Vec::new());
        };
        self.remember(single(input))?;
        let line = if row {
            CellRange {
                first_row: first.row - 1,
                row_count: 1,
                ..region
            }
        } else {
            CellRange {
                first_column: first.column - 1,
                column_count: 1,
                ..region
            }
        };
        self.remember(line)?;
        let empty = BTreeMap::new();
        let mut values = Vec::new();
        for cell in super::members(line) {
            let value = self.round.read(self.engine, cell, &empty)?;
            charge(&mut self.bytes, size_of::<Value>() + cost(&value))?;
            values.push(value);
        }
        Ok(values)
    }

    fn occupied(
        &self,
        area: CellRange,
        values: &BTreeMap<Address, Value>,
    ) -> TrialResult<Vec<Address>> {
        let mut occupied = self.round.occupied(self.engine, area)?;
        for input in [self.spec.row_input, self.spec.column_input]
            .into_iter()
            .flatten()
        {
            if contains(area, input)
                && values.get(&input) != Some(&Value::Blank)
                && !occupied.contains(&input)
            {
                occupied.push(input);
            }
        }
        Ok(occupied)
    }

    // Resolve intermediate formulas against the trial overlay, even when the workbook has clean caches.
    fn calculate(
        &mut self,
        root: Address,
        mut values: BTreeMap<Address, Value>,
    ) -> TrialResult<Value> {
        self.remember(single(root))?;
        let mut stack = vec![root];
        let mut active = BTreeSet::from([root]);
        let mut temporary = self.bytes;
        while let Some(&at) = stack.last() {
            if self.round.cancel.load(Ordering::Relaxed) {
                return Err(EvalError::Limit);
            }
            let parsed = self
                .engine
                .formulas
                .get(&at)
                .ok_or(ModelError::InvalidCell(at))?
                .as_ref()
                .map_err(|_| unsupported())?;
            charge(&mut self.work, parsed.nodes().len())?;
            let mut work = self.work;
            let round = self.round;
            let engine = self.engine;
            let spec = self.spec;
            let read = |cell| {
                charge(&mut work, 1)?;
                if let Some(value) = values.get(&cell) {
                    return Ok(value.clone());
                }
                if contains(spec.results, cell)
                    || engine.tables.contains(&cell)
                    || engine.owners.contains_key(&cell)
                {
                    return Err(unsupported());
                }
                if engine.formulas.contains_key(&cell) {
                    return Err(EvalError::Pending(cell));
                }
                round.read(engine, cell, &values)
            };
            let trial = eval::evaluate_in(
                parsed,
                at,
                (round.base.model(), Some(round.base)),
                round.context,
                read,
                |cell| engine.spills.get(&cell).copied(),
                |area| self.occupied(area, &values),
            );
            self.work = work;
            match trial {
                Err(EvalError::Pending(next)) => {
                    if !active.insert(next) {
                        return Err(unsupported());
                    }
                    charge(&mut temporary, 2 * size_of::<Address>() + 64)?;
                    stack.push(next);
                }
                Err(error) => return Err(error),
                Ok(mut result) => {
                    if result.values.len() != 1 {
                        return Err(unsupported());
                    }
                    for area in result.dependencies {
                        self.remember(area)?;
                    }
                    let value = result.values.pop().unwrap();
                    stack.pop();
                    active.remove(&at);
                    if stack.is_empty() {
                        return Ok(value);
                    }
                    charge(&mut temporary, size_of::<Value>() + cost(&value))?;
                    values.insert(at, value);
                }
            }
        }
        Err(unsupported())
    }
}

impl Round<'_> {
    pub(super) fn scenario(&self, engine: &Calculator, spec: &DataTable) -> TrialResult<Output> {
        let region = spec.results;
        let count = u64::from(region.row_count) * u64::from(region.column_count);
        if count > self.context.cell_limit as u64 || count > 1_048_576 {
            return Err(EvalError::Limit);
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(count as usize)
            .map_err(|_| EvalError::Limit)?;
        let mut trials = Trials {
            round: self,
            engine,
            spec,
            output: Output {
                rows: region.row_count,
                columns: region.column_count,
                values,
                dependencies: Vec::new(),
            },
            seen: HashSet::new(),
            work: 4_194_304,
            bytes: 256 * 1024 * 1024 - count as usize * size_of::<Value>(),
        };
        let rows = trials.inputs(true)?;
        let columns = trials.inputs(false)?;
        for r in 0..region.row_count {
            for c in 0..region.column_count {
                let mut inputs = BTreeMap::new();
                if let Some(cell) = spec.row_input {
                    inputs.insert(cell, rows[c as usize].clone());
                }
                if let Some(cell) = spec.column_input {
                    inputs.insert(cell, columns[r as usize].clone());
                }
                let value = trials.calculate(spec.template(r, c), inputs)?;
                charge(&mut trials.bytes, cost(&value))?;
                trials.output.values.push(value);
            }
        }
        Ok(trials.output)
    }
}
