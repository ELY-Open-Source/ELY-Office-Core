use std::cell::RefCell;
use std::sync::atomic::AtomicBool;

use eoc_model::tasks::Watch;
use eoc_model::{Calculation, CellMap, FormulaKind};

use super::*;
use crate::eval::{EvalError, Output};

pub(super) struct Round<'a> {
    pub base: &'a Snapshot,
    pub context: &'a Context,
    pub command: Command,
    pub cancel: &'a AtomicBool,
    pub updates: CellMap<Value>,
    pub evaluated: CellSet,
    pub failures: BTreeMap<Address, Failure>,
    pub cycles: Vec<Cycle>,
    ticket: Option<Calculation>,
    uncomputed: CellSet,
    pub(super) todo: CellSet,
    resizes: usize,
    steps: usize,
    watch: Option<Arc<Watch>>,
    planned: usize,
    pub(super) attempts: usize,
    scans: RefCell<eval::Scans>,
    pub(super) blocks: BlockStats,
}

impl<'a> Round<'a> {
    pub fn new(
        base: &'a Snapshot,
        context: &'a Context,
        command: Command,
        cancel: &'a AtomicBool,
    ) -> Self {
        Self {
            base,
            context,
            command,
            cancel,
            updates: CellMap::new(),
            evaluated: CellSet::new(),
            failures: BTreeMap::new(),
            cycles: Vec::new(),
            ticket: None,
            uncomputed: CellSet::new(),
            todo: CellSet::new(),
            resizes: 0,
            steps: 0,
            watch: None,
            planned: 0,
            attempts: 0,
            scans: RefCell::default(),
            blocks: BlockStats::default(),
        }
    }

    pub(super) fn pause(&mut self) -> Result<(), Error> {
        self.steps += 1;
        if self.steps.is_multiple_of(WIDTH) {
            self.report(self.evaluated.len());
        }
        pause(self.cancel, self.steps)
    }

    /// Precedents outside the plan count once they have a result.
    pub(super) fn report(&self, done: usize) {
        if let Some(watch) = &self.watch {
            watch.advance(done as u64, Some(self.planned.max(done) as u64));
        }
    }

    pub(super) fn mark_precedent(&mut self, at: Address) -> Result<(), Error> {
        if let Some(ticket) = &mut self.ticket
            && !self.todo.contains(&at)
        {
            ticket.mark_computing([at])?;
        }
        Ok(())
    }

    pub(super) fn fail(&mut self, at: Address, failure: Failure) -> Result<(), Error> {
        if let Some(ticket) = &mut self.ticket {
            // Dependency failures are encountered after the failed precedent, even in a long chain.
            let unavailable = match &failure {
                Failure::Unsupported(name) => name != "[]",
                Failure::Dependency(input) => self.uncomputed.contains(input),
                Failure::Syntax(_) | Failure::Cycle(_) | Failure::Limit => false,
            };
            if unavailable {
                ticket.mark_uncomputed(at)?;
                self.uncomputed.insert(at);
            } else {
                ticket.mark_failed(at)?;
            }
        }
        self.failures.insert(at, failure);
        Ok(())
    }

    pub(super) fn evaluate_roots(
        &mut self,
        engine: &mut Calculator,
        roots: CellSet,
    ) -> Result<(), Error> {
        self.evaluate_fills(engine, &roots)?;
        self.todo = roots.common(&engine.dirty);
        self.evaluate_blocks(engine)?;
        while let Some(at) = self.todo.pop_first() {
            if engine.dirty.contains(&at) && !self.failures.contains_key(&at) {
                self.compute(engine, at)?;
            }
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        Ok(())
    }

    pub fn run(
        mut self,
        engine: &mut Calculator,
        doc: &Document,
        mut ticket: Calculation,
        roots: CellSet,
    ) -> Result<Report, Error> {
        if !roots.is_empty() {
            ticket.mark_all_computing(&roots)?;
        }
        self.ticket = Some(ticket);
        self.watch.clone_from(&engine.watch);
        self.planned = roots.len();
        self.report(0);
        self.evaluate_roots(engine, roots)?;
        let mut ticket = self.ticket.take().expect("active calculation");
        let mut retained = engine.formulas.cells().clone();
        retained.subtract(&engine.dirty);
        retained.subtract(&CellSet::from(&self.updates));
        retained.subtract(self.base.confirmed());
        for at in engine.dirty.common(self.base.confirmed()).iter() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if !self.failures.contains_key(&at) {
                ticket.withdraw(at)?;
            }
        }
        self.updates.subtract(&engine.dirty);
        for (&at, &span) in &engine.spills {
            if engine.dirty.contains(&at) {
                for c in members(span).skip(1) {
                    self.updates.remove(&c);
                }
                continue;
            }
            if retained.contains(&at) {
                for c in members(span) {
                    if self.cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    retained.insert(c);
                }
            } else if !self.updates.contains_key(&at) {
                continue;
            }
            ticket.set_spill(span)?;
        }
        ticket.retain_results(&retained)?;
        let pending_changed = self.base.pending() != &engine.dirty;
        if pending_changed {
            ticket.mark_all_pending(&engine.dirty)?;
        }
        let on_load = self.base.model().calculation_settings().full_calc_on_load;
        let previous = self.base.recalculate_on_load();
        let flag_changed = if self.command == Command::Save && !engine.dirty.is_empty() {
            ticket.set_recalculate_on_load(true);
            !previous.unwrap_or(on_load)
        } else if engine.dirty.is_empty()
            && previous == Some(true)
            && !self.base.pending().is_empty()
        {
            ticket.set_recalculate_on_load(on_load);
            true
        } else {
            false
        };
        if self.cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        let snapshot = if !pending_changed
            && !flag_changed
            && self.updates.is_empty()
            && retained.is_empty()
            && self.failures.is_empty()
            && engine.dirty.common(self.base.confirmed()).is_empty()
        {
            doc.checked_snapshot(self.base.version())?
        } else {
            doc.publish_results(ticket, std::mem::take(&mut self.updates), self.cancel)?
        };
        for (owner, range) in self.base.spills() {
            if snapshot.spill(owner).is_none() && engine.spills.remove(&owner).is_some() {
                for cell in members(range).skip(1) {
                    if engine.owners.get(&cell) == Some(&owner) {
                        engine.owners.remove(&cell);
                    }
                }
            }
        }
        Ok(self.finish(engine, snapshot))
    }

    pub(super) fn finish(self, engine: &mut Calculator, snapshot: Snapshot) -> Report {
        Report {
            snapshot,
            evaluated: self.evaluated.iter().collect(),
            failures: self.failures,
            cycles: self.cycles,
            rebuilt: false,
            attempts: self.attempts,
            scans: self.scans.into_inner().stats,
            blocks: self.blocks,
            expanded: std::mem::take(&mut engine.expanded),
        }
    }

    pub(super) fn read(
        &self,
        engine: &Calculator,
        cell: Address,
        provisional: &BTreeMap<Address, Value>,
    ) -> Result<Value, EvalError> {
        let model = self.base.model();
        if let Some(v) = provisional.get(&cell) {
            return Ok(v.clone());
        }
        if self.cancel.load(Ordering::Relaxed) {
            return Err(EvalError::Limit);
        }
        let sheet = table(model, cell.table)?;
        let anchor = engine
            .owners
            .get(&cell)
            .copied()
            .or_else(|| {
                let group = sheet.formula_region(cell.row, cell.column)?;
                (group.kind == FormulaKind::Array).then(|| origin(group.range(cell.table)))
            })
            .or_else(|| {
                engine.scenarios.iter().find_map(|(&at, spec)| {
                    (engine.dirty.contains(&at) && contains(*spec, cell)).then_some(at)
                })
            })
            .unwrap_or(cell);
        if engine.dirty.contains(&anchor) {
            return Err(EvalError::Pending(anchor));
        }
        if engine.formulas.contains(anchor) {
            return self
                .updates
                .get(&cell)
                .or_else(|| self.base.result(cell))
                .cloned()
                .ok_or(EvalError::Model(ModelError::InvalidCell(cell)));
        }
        let mut value = eval::stored(sheet, cell)?;
        model.apply_precision(cell, &mut value)?;
        Ok(value)
    }

    pub(super) fn occupied(
        &self,
        engine: &Calculator,
        range: CellRange,
        provisional: &BTreeMap<Address, Value>,
    ) -> Result<Vec<Address>, EvalError> {
        let model = self.base.model();
        let sheet = table(model, range.table)?;
        if !range.fits(sheet) {
            return Err(ModelError::InvalidCell(origin(range)).into());
        }
        for group in sheet.formula_regions() {
            if group.kind == FormulaKind::Array && overlaps(group.range(range.table), range) {
                let at = origin(group.range(range.table));
                if engine.dirty.contains(&at) && !provisional.contains_key(&at) {
                    return Err(EvalError::Pending(at));
                }
            }
        }
        if let Some((&at, _)) = engine
            .scenarios
            .iter()
            .find(|(at, spec)| engine.dirty.contains(at) && overlaps(**spec, range))
        {
            return Err(EvalError::Pending(at));
        }
        let entries = sheet
            .occupied(
                range.first_row..range.first_row + range.row_count,
                range.first_column..range.first_column + range.column_count,
            )
            .map(|(row, column)| Address {
                row,
                column,
                table: range.table,
            });
        let end = Address {
            table: range.table,
            row: range.first_row + range.row_count - 1,
            column: range.first_column + range.column_count - 1,
        };
        let spill = engine
            .owners
            .range(origin(range)..=end)
            .filter_map(|(&c, _)| contains(range, c).then_some(c));
        let estimates = provisional
            .range(origin(range)..=end)
            .filter_map(|(&cell, _)| {
                (contains(range, cell)
                    && !engine.owners.contains_key(&cell)
                    && sheet.cell_kind(cell.row, cell.column) == CellKind::Blank)
                    .then_some(cell)
            });
        let mut cells = Vec::new();
        for cell in entries.chain(spill).chain(estimates) {
            if cells.len() == self.context.cell_limit || self.cancel.load(Ordering::Relaxed) {
                return Err(EvalError::Limit);
            }
            cells.push(cell);
        }
        Ok(cells)
    }

    pub fn evaluate(
        &self,
        engine: &Calculator,
        at: Address,
        provisional: &BTreeMap<Address, Value>,
    ) -> Result<Output, EvalError> {
        let mut output = if let Some(spec) = engine.scenarios.get(&at) {
            self.scenario(engine, spec)?
        } else {
            let formula = engine
                .formulas
                .get(at)
                .ok_or(ModelError::InvalidCell(at))?
                .map_err(|_| EvalError::Model(ModelError::InvalidCell(at)))?;
            let mut scans = self.scans.borrow_mut();
            eval::evaluate_scanned(
                &formula,
                at,
                (
                    self.base.model(),
                    Some(self.base),
                    provisional.is_empty().then_some(&mut *scans),
                    Some(self.cancel),
                ),
                (self.context, &engine.region),
                |cell| self.read(engine, cell, provisional),
                |cell| engine.spills.get(&cell).copied(),
                |area| self.occupied(engine, area, provisional),
            )?
        };
        let model = self.base.model();
        let sheet = table(model, at.table)?;
        if let Some(group) = sheet.formula_region(at.row, at.column)
            && group.kind == FormulaKind::Array
        {
            fit_array(
                &mut output,
                group.range(at.table),
                self.context.cell_limit,
                self.cancel,
            )?;
        }
        if !model.calculation_settings().full_precision {
            let area = rectangle(at, output.rows, output.columns);
            if area.fits(sheet) {
                for (cell, value) in members(area).zip(&mut output.values) {
                    if self.cancel.load(Ordering::Relaxed) {
                        return Err(ModelError::Cancelled.into());
                    }
                    model.apply_precision(cell, value)?;
                }
            }
        }
        Ok(output)
    }

    pub fn accept(
        &mut self,
        engine: &mut Calculator,
        at: Address,
        mut output: Output,
    ) -> Result<(), Error> {
        let sheet = table(self.base.model(), at.table)?;
        let mut range = rectangle(at, output.rows, output.columns);
        if output.values.is_empty()
            || u64::from(output.rows) * u64::from(output.columns) != output.values.len() as u64
        {
            return Err(ModelError::InvalidCell(at).into());
        }
        let kind = sheet.formula_kind(at.row, at.column);
        let fixed = matches!(kind, Some(FormulaKind::Array | FormulaKind::DataTable));
        if output.values.len() > 1 && !fixed {
            let inside = range.fits(sheet);
            if inside {
                output.dependencies.push(range);
            }
            if !inside
                || members(range).any(|c| {
                    c != at && sheet.cell_kind(c.row, c.column) != CellKind::Blank
                        || sheet.structured_at(c.row, c.column).is_some()
                        || sheet
                            .formula_region(c.row, c.column)
                            .is_some_and(|g| g.fixed())
                        || engine
                            .scenarios
                            .iter()
                            .any(|(&start, &span)| start != at && contains(span, c))
                        || engine.owners.get(&c).is_some_and(|&owner| owner != at)
                        || !sheet.is_anchor(c.row, c.column)
                        || sheet
                            .cell(c.row, c.column)
                            .is_some_and(|x| x.row_span > 1 || x.column_span > 1)
                })
            {
                if inside {
                    for ((row, column), cell) in sheet.merged_cells() {
                        let anchor = Address {
                            table: at.table,
                            row,
                            column,
                        };
                        if !contains(range, anchor)
                            && overlaps(range, rectangle(anchor, cell.row_span, cell.column_span))
                        {
                            output.dependencies.push(rectangle(anchor, 1, 1));
                        }
                    }
                }
                range = rectangle(at, 1, 1);
                output.values = vec![Value::Error("#SPILL!".into())];
            }
        }
        let before = engine.spills.get(&at).copied();
        let after = (fixed
            || output.values.len() > 1
            || !matches!(&output.values[0], Value::Error(_))
                // Excel stores many formulas as an array that fill one cell, and none of them counts as a spill.
                && engine
                    .formulas
                    .get(at)
                    .is_some_and(|f| f.is_ok_and(|f| f.array_result()))
                && sheet.structured_at(at.row, at.column).is_none()
                && sheet.is_anchor(at.row, at.column)
                && sheet
                    .cell(at.row, at.column)
                    .is_none_or(|c| c.row_span == 1 && c.column_span == 1))
        .then_some(range);
        let mut touched = Vec::new();
        if before != after {
            self.scans.get_mut().resize(before, after);
            self.resizes += 1;
            if self.resizes > engine.formulas.len().saturating_mul(4).max(32) {
                return Err(Error::UnstableSpill);
            }
            if let Some(old) = engine.spills.remove(&at) {
                for cell in members(old).skip(1) {
                    engine.owners.remove(&cell);
                    self.updates.remove(&cell);
                    touched.push(cell);
                }
            }
            if let Some(new) = after {
                engine.spills.insert(at, new);
                for cell in members(new).skip(1) {
                    engine.owners.insert(cell, at);
                    touched.push(cell);
                }
            }
        }
        let mut touched = engine.users(touched);
        touched.remove(&at);
        engine.record_inputs(at, output.dependencies);
        if !touched.is_empty() {
            // Results derived from the old extent may already be indexed.
            self.scans.get_mut().forget();
            let affected = engine.invalidate(&touched);
            for cell in affected.iter() {
                if cell != at && self.selected(engine, cell) && !self.failures.contains_key(&cell) {
                    self.mark_precedent(cell)?;
                    self.todo.insert(cell);
                }
            }
        }
        engine.dirty.remove(&at);
        self.updates.extend(members(range).zip(output.values));
        self.evaluated.insert(at);
        Ok(())
    }

    pub fn selected(&self, engine: &Calculator, cell: Address) -> bool {
        match self.command {
            Command::Range(area) => contains(area, cell),
            Command::Edit | Command::Save => match engine.mode(self.base, self.command) {
                Mode::Manual => false,
                Mode::AutomaticExceptTables => !engine.tables.contains(&cell),
                Mode::Automatic => true,
            },
            _ => true,
        }
    }
}

fn fit_array(
    output: &mut Output,
    area: CellRange,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<(), EvalError> {
    if output.rows == area.row_count && output.columns == area.column_count {
        return Ok(());
    }
    let count = u64::from(area.row_count) * u64::from(area.column_count);
    if count > limit as u64 {
        return Err(EvalError::Limit);
    }
    let mut values = Vec::new();
    values
        .try_reserve_exact(count as usize)
        .map_err(|_| EvalError::Limit)?;
    let mut text_bytes = 0usize;
    for row in 0..area.row_count {
        let r = if output.rows == 1 { 0 } else { row };
        for column in 0..area.column_count {
            if values.len().is_multiple_of(256) && cancel.load(Ordering::Relaxed) {
                return Err(ModelError::Cancelled.into());
            }
            let c = if output.columns == 1 { 0 } else { column };
            if r >= output.rows || c >= output.columns {
                values.push(Value::Error("#N/A".into()));
                continue;
            }
            let value = &output.values[(r as usize) * output.columns as usize + c as usize];
            if let Value::Text(text) | Value::Error(text) = value {
                text_bytes = text_bytes.checked_add(text.len()).ok_or(EvalError::Limit)?;
                if text_bytes > 256 * 1024 * 1024 {
                    return Err(EvalError::Limit);
                }
            }
            values.push(value.clone());
        }
    }
    output.rows = area.row_count;
    output.columns = area.column_count;
    output.values = values;
    Ok(())
}

fn rectangle(at: Address, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        row_count: rows,
        column_count: columns,
    }
}
