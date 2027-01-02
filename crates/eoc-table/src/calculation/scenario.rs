//! What-if data tables substitute input cells only for the duration of a single calculation.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::{
    CellKind, CellValue, EditTarget, FormulaKind, FormulaRegion, Object, ObjectId, Table,
    Transaction,
};

use super::{
    Address, Calculator, CellRange, Error, Model, ModelError, Round, Value, contains, origin,
    overlaps,
};
use crate::edit;
use crate::eval::{self, EvalError, Output};
use crate::formula::{self, Endpoint, ExpressionKind, Formula, Target};
use crate::workbook::table;

const MAX_RESULTS: u64 = 1_048_576;

/// Only the output rectangle. The row above and the column to its left supply values and formulas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DataTable {
    pub results: CellRange,
    pub row_input: Option<Address>,
    pub column_input: Option<Address>,
}

pub(super) fn single(cell: Address) -> CellRange {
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

    /// Read the TABLE inputs from the result anchor, before or after its region is installed.
    pub fn from_sheet(model: &Model, results: CellRange) -> Result<Self, Error> {
        Self::from_table(model, table(model, results.table)?, results)
    }

    pub(crate) fn from_table(
        model: &Model,
        sheet: &Table,
        results: CellRange,
    ) -> Result<Self, Error> {
        if let Some(region) = sheet.formula_region(results.first_row, results.first_column)
            && (region.kind != FormulaKind::DataTable || region.range(results.table) != results)
        {
            return Err(Error::InvalidSettings);
        }
        let source = sheet
            .formula(results.first_row, results.first_column)
            .ok_or(Error::InvalidSettings)?;
        let parsed = formula::parse(source).map_err(|_| Error::InvalidSettings)?;
        Self::from_formula(model, sheet, results, &parsed)
    }

    /// Whether an input cell of this table was deleted or went to another sheet.
    pub(crate) fn lost_input(model: &Model, sheet: &Table, results: CellRange) -> bool {
        let source = sheet.formula(results.first_row, results.first_column);
        let Some(parsed) = source.and_then(|source| formula::parse(source).ok()) else {
            return false;
        };
        let ExpressionKind::Call { name, arguments } = &parsed.nodes()[parsed.root()].kind else {
            return false;
        };
        name.eq_ignore_ascii_case("TABLE")
            && arguments.iter().any(|&argument| {
                let node = &parsed.nodes()[argument];
                match node.kind {
                    ExpressionKind::Error(_) => true,
                    ExpressionKind::Reference(index) => {
                        let reference = &parsed.references()[index];
                        let sheet = reference.sheet.as_deref();
                        sheet.is_some_and(|name| model.sheet_by_name(name) != Some(results.table))
                    }
                    _ => false,
                }
            })
    }

    fn from_formula(
        model: &Model,
        sheet: &Table,
        results: CellRange,
        parsed: &Formula,
    ) -> Result<Self, Error> {
        let ExpressionKind::Call { name, arguments } = &parsed.nodes()[parsed.root()].kind else {
            return Err(Error::InvalidSettings);
        };
        if !name.eq_ignore_ascii_case("TABLE") || arguments.len() != 2 {
            return Err(Error::InvalidSettings);
        }
        let input = |index: usize| match parsed.nodes()[arguments[index]].kind {
            ExpressionKind::Missing => Ok(None),
            ExpressionKind::Reference(i) => {
                let reference = &parsed.references()[i];
                let Target::Cells {
                    first:
                        Endpoint {
                            row: Some(row),
                            column: Some(column),
                            ..
                        },
                    last: None,
                } = reference.target
                else {
                    return Err(Error::InvalidSettings);
                };
                if reference.workbook.is_some()
                    || reference.end_sheet.is_some()
                    || reference
                        .sheet
                        .as_deref()
                        .is_some_and(|title| model.sheet_by_name(title) != Some(results.table))
                {
                    return Err(Error::InvalidSettings);
                }
                Ok(Some(Address {
                    table: results.table,
                    row,
                    column,
                }))
            }
            _ => Err(Error::InvalidSettings),
        };
        let spec = Self {
            results,
            row_input: input(0)?,
            column_input: input(1)?,
        };
        spec.check_layout(sheet)?;
        Ok(spec)
    }

    pub fn validate(&self, model: &Model) -> Result<(), Error> {
        if Self::from_sheet(model, self.results)? != *self {
            return Err(Error::InvalidSettings);
        }
        Ok(())
    }

    /// Install the formula and its result boundaries in one workbook edit.
    pub fn insert(&self, tx: &mut Transaction<'_>) -> Result<(), ModelError> {
        let area = self.results;
        let at = origin(area);
        let model = tx.model();
        let mut sheet = table(model, area.table)?.clone();
        if u64::from(area.row_count) * u64::from(area.column_count) > MAX_RESULTS {
            return Err(ModelError::ResourceLimit);
        }
        self.check_layout(&sheet)
            .map_err(|_| ModelError::InvalidRange(area))?;
        model.check_edit_target(EditTarget::Cell(at))?;
        let mut reports = sheet.pivots().iter().flat_map(|pivot| pivot.areas());
        if reports.any(|own| overlaps(own, area)) {
            return Err(ModelError::InvalidRange(area));
        }
        if sheet.cell_kind(at.row, at.column) == CellKind::Blank {
            let mut source = String::from("=TABLE(");
            for (input, separator) in [(self.row_input, ','), (self.column_input, ')')] {
                if let Some(cell) = input {
                    Endpoint {
                        row: Some(cell.row),
                        column: Some(cell.column),
                        absolute_row: true,
                        absolute_column: true,
                    }
                    .write(&mut source);
                }
                source.push(separator);
            }
            sheet
                .set_value(at.row, at.column, CellValue::Formula(source))
                .map_err(edit::error)?;
        } else {
            self.validate(model)
                .map_err(|_| ModelError::InvalidCell(at))?;
        }
        let mut regions = sheet.formula_regions().to_vec();
        regions.push(FormulaRegion {
            rows: at.row..at.row + area.row_count,
            columns: at.column..at.column + area.column_count,
            kind: FormulaKind::DataTable,
        });
        sheet.set_formula_regions(regions).map_err(edit::error)?;
        tx.replace(area.table, Object::Table(sheet))
    }

    /// Remove only this result group. Leave its input lists, templates and formatting intact.
    pub fn remove(&self, tx: &mut Transaction<'_>) -> Result<(), ModelError> {
        let area = self.results;
        let at = origin(area);
        let model = tx.model();
        let mut sheet = table(model, area.table)?.clone();
        let mut regions = sheet.formula_regions().to_vec();
        let index = regions
            .iter()
            .position(|r| r.kind == FormulaKind::DataTable && r.range(area.table) == area)
            .ok_or(ModelError::InvalidRange(area))?;
        self.validate(model)
            .map_err(|_| ModelError::InvalidCell(at))?;
        model.check_edit_target(EditTarget::Cell(at))?;
        regions.remove(index);
        sheet.set_formula_regions(regions).map_err(edit::error)?;
        sheet
            .set_value(at.row, at.column, CellValue::Blank)
            .map_err(edit::error)?;
        tx.replace(area.table, Object::Table(sheet))
    }

    fn check_layout(&self, sheet: &Table) -> Result<(), Error> {
        let area = self.results;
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
        for cell in [self.row_input, self.column_input].into_iter().flatten() {
            if cell.table != area.table
                || contains(whole, cell)
                || !sheet.is_anchor(cell.row, cell.column)
                || sheet
                    .cell(cell.row, cell.column)
                    .is_some_and(|item| item.row_span != 1 || item.column_span != 1)
            {
                return Err(Error::InvalidSettings);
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

impl Calculator {
    pub(super) fn restore_scenarios(
        &mut self,
        id: ObjectId,
        sheet: &Table,
        cancel: &AtomicBool,
    ) -> Result<(), Error> {
        for region in sheet.formula_regions() {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let area = region.range(id);
            // A committed formula group supersedes any old temporary registration.
            self.temporary_tables.retain(|at| {
                if at.table == id && overlaps(self.scenarios[at], area) {
                    self.scenarios.remove(at);
                    false
                } else {
                    true
                }
            });
            if region.kind == FormulaKind::DataTable {
                self.scenarios.insert(origin(area), area);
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
        let mut occupied = self.round.occupied(self.engine, area, &BTreeMap::new())?;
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
                .get(at)
                .ok_or(ModelError::InvalidCell(at))?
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
                if engine.formulas.contains(cell) {
                    return Err(EvalError::Pending(cell));
                }
                round.read(engine, cell, &values)
            };
            let trial = eval::evaluate_scanned(
                &parsed,
                at,
                (
                    round.base.model(),
                    Some(round.base),
                    None,
                    Some(round.cancel),
                ),
                (round.context, &engine.region),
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
    pub(super) fn scenario(&self, engine: &Calculator, &region: &CellRange) -> TrialResult<Output> {
        let count = u64::from(region.row_count) * u64::from(region.column_count);
        if count > self.context.cell_limit as u64 || count > MAX_RESULTS {
            return Err(EvalError::Limit);
        }
        let parsed = engine
            .formulas
            .get(origin(region))
            .and_then(Result::ok)
            .ok_or_else(unsupported)?;
        let model = self.base.model();
        let spec = DataTable::from_formula(model, table(model, region.table)?, region, &parsed)
            .map_err(|_| unsupported())?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(count as usize)
            .map_err(|_| EvalError::Limit)?;
        let mut trials = Trials {
            round: self,
            engine,
            spec: &spec,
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
