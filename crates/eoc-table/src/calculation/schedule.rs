use super::*;
use crate::eval::{EvalError, Output};
use eoc_model::ObjectId;
use std::collections::HashMap;

enum Step {
    Ready(Output),
    Failed(Failure),
    Require(Address),
    Deferred,
}

fn check_stop(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

/// Results a formula waits for one by one before the rest of its range is calculated ahead of it.
const SINGLE: usize = 16;

/// A formula on the path that found several cells of one range without a result.
struct Reading {
    owner: usize,
    area: CellRange,
    found: usize,
    /// Cells still to calculate before the owner is evaluated again. The number doubles each time.
    left: usize,
    /// The path above the owner starts with a cell that the owner has not asked for yet.
    ahead: bool,
}

// Ordinary precedents occupy one address slot each. Only a detected back-edge needs iteration state.
#[derive(Default)]
struct Path {
    cells: Vec<Address>,
    active: HashMap<Address, usize>,
    groups: Vec<Group>,
    readings: Vec<Reading>,
    /// A cycle passed through a cell calculated ahead, so every request must be a real one.
    exact: bool,
    sheets: HashMap<ObjectId, usize>,
}

impl Path {
    fn push(&mut self, at: Address) {
        self.active.insert(at, self.cells.len());
        self.cells.push(at);
    }

    fn pop(&mut self, start: usize) {
        for at in self.cells.drain(start..) {
            self.active.remove(&at);
        }
        self.readings.retain(|r| r.owner < start);
    }

    /// Notes that the last formula on the path needs this cell.
    fn wait(&mut self, next: Address, inputs: &[CellRange]) {
        let owner = self.cells.len() - 1;
        if let Some(reading) = self.readings.last_mut().filter(|r| r.owner == owner) {
            if contains(reading.area, next) {
                reading.found += 1;
                reading.ahead = false;
                if reading.found >= SINGLE {
                    reading.left = reading.found;
                }
                return;
            }
            self.readings.pop();
        }
        let area = inputs
            .iter()
            .find(|&&area| contains(area, next) && (area.row_count > 1 || area.column_count > 1));
        if let Some(&area) = area {
            self.readings.push(Reading {
                owner,
                area,
                found: 1,
                left: 0,
                ahead: false,
            });
        }
    }

    /// The cell after this one in the range that the last formula reads. It is due in this round anyway.
    fn follow(&mut self, done: Address, round: &Round<'_>, dirty: &CellSet) -> Option<Address> {
        let owner = self.cells.len().checked_sub(1)?;
        let reading = self.readings.last_mut().filter(|r| r.owner == owner)?;
        reading.ahead = false;
        if reading.left == 0 || self.exact || !self.groups.is_empty() {
            return None;
        }
        let rows = done.row..reading.area.rows().end;
        let rest = CellRange {
            first_row: rows.start,
            row_count: rows.end - rows.start,
            ..reading.area
        };
        let next = round
            .todo
            .range(rest)
            .find(|&at| at > done && dirty.contains(&at) && !round.failures.contains_key(&at));
        reading.left = if next.is_some() { reading.left - 1 } else { 0 };
        reading.found += usize::from(next.is_some());
        reading.ahead = next.is_some();
        next
    }

    /// Goes back to the first formula with a cell calculated ahead of it, when there is one.
    fn retreat(&mut self) -> bool {
        let Some(owner) = self.readings.iter().find(|r| r.ahead).map(|r| r.owner) else {
            return false;
        };
        self.pop(owner + 1);
        self.readings.clear();
        self.exact = true;
        true
    }

    fn current(&self) -> Option<&Group> {
        self.groups.last().filter(|g| g.end == self.cells.len())
    }

    fn order(&mut self, start: usize, round: &Round<'_>) -> Result<(), Error> {
        let cells = &mut self.cells[start..];
        if cells.iter().all(|at| at.table == cells[0].table) {
            if cells.is_sorted() {
                return Ok(());
            }
            cells.sort_unstable();
        } else {
            if self.sheets.is_empty() {
                self.sheets.extend(
                    round
                        .base
                        .model()
                        .order()
                        .iter()
                        .enumerate()
                        .map(|(i, &id)| (id, i)),
                );
            }
            cells.sort_unstable_by_key(|at| (self.sheets[&at.table], at.row, at.column));
        }
        for (i, &cell) in cells.iter().enumerate() {
            check_stop(round.cancel)?;
            self.active.insert(cell, start + i);
        }
        Ok(())
    }

    // A request to any member of a suspended component closes the entire active suffix.
    fn request(
        &mut self,
        at: Address,
        round: &Round<'_>,
        iteration: Option<Iteration>,
    ) -> Result<bool, Error> {
        let Some(&index) = self.active.get(&at) else {
            self.push(at);
            return Ok(true);
        };
        let pos = self.groups.partition_point(|g| g.end <= index);
        let mut start = index;
        if let Some(group) = self.groups.get_mut(pos)
            && group.start <= index
        {
            if group.end == self.cells.len() {
                // A simulation table or an array with unknown dimensions can demand an unresolved member.
                return Ok(false);
            }
            start = group.start;
            if iteration.is_none() {
                // Already probed cells never change during disabled-cycle discovery.
                let seeded = group.seed(round, &self.cells[group.end..])?;
                group.end = self.cells.len();
                self.groups.truncate(pos + 1);
                return Ok(seeded);
            }
        }
        self.groups.truncate(pos);
        if iteration.is_some() {
            self.order(start, round)?;
        }
        let mut group = Group {
            start,
            end: self.cells.len(),
            cursor: start,
            iteration,
            iterations: 0,
            change: Some(0.),
            estimates: BTreeMap::new(),
            arrays: BTreeMap::new(),
            remaining: round.context.cell_limit,
            results: Vec::new(),
        };
        let seeded = group.seed(round, &self.cells[start..])?;
        self.groups.push(group);
        Ok(seeded)
    }
}

struct Group {
    start: usize,
    end: usize,
    cursor: usize,
    iteration: Option<Iteration>,
    iterations: u32,
    change: Option<f64>,
    estimates: BTreeMap<Address, Value>,
    arrays: BTreeMap<Address, CellRange>,
    remaining: usize,
    results: Vec<Output>,
}

impl Group {
    fn seed(&mut self, round: &Round<'_>, cells: &[Address]) -> Result<bool, Error> {
        let snapshot = round.base;
        for &at in cells {
            check_stop(round.cancel)?;
            let sheet = table(snapshot.model(), at.table)?;
            let region = sheet
                .formula_region(at.row, at.column)
                .filter(|r| r.kind == FormulaKind::Array);
            let area = if let Some(region) = region {
                let area = region.range(at.table);
                let count = u64::from(area.row_count) * u64::from(area.column_count);
                if count > self.remaining as u64 {
                    return Ok(false);
                }
                self.remaining -= count as usize;
                self.arrays.insert(at, area);
                area
            } else {
                scenario::single(at)
            };
            for cell in members(area) {
                check_stop(round.cancel)?;
                let value = snapshot
                    .result(cell)
                    .or_else(|| snapshot.model().formula_cache(cell))
                    .filter(|v| matches!(v, Value::Number(_)))
                    .cloned()
                    .unwrap_or(Value::Number(0.));
                self.estimates.insert(cell, value);
            }
        }
        Ok(true)
    }

    fn advance(
        &mut self,
        at: Address,
        step: Step,
        cancel: &AtomicBool,
    ) -> Result<Option<Stop>, Failure> {
        self.cursor += 1;
        let Some(iteration) = self.iteration else {
            // Probe each member with fixed seeds to discover additional live branches, never publish a trial.
            return Ok(
                (self.cursor == self.end || matches!(step, Step::Failed(Failure::Limit)))
                    .then_some(Stop::Disabled),
            );
        };
        let output = match step {
            Step::Ready(output) => output,
            Step::Failed(reason) => return Err(reason),
            Step::Deferred | Step::Require(_) => unreachable!(),
        };
        let area = self
            .arrays
            .get(&at)
            .copied()
            .unwrap_or_else(|| scenario::single(at));
        if output.rows != area.row_count
            || output.columns != area.column_count
            || output.values.len() as u64
                != u64::from(area.row_count) * u64::from(area.column_count)
        {
            return Err(Failure::Limit);
        }
        // Evaluation has materialized the complete block against one set of estimates.
        for (cell, value) in members(area).zip(&output.values) {
            if cancel.load(Ordering::Relaxed) {
                return Err(Failure::Limit);
            }
            let previous = self.estimates.get_mut(&cell).expect("active cycle member");
            match (&*previous, value) {
                (Value::Number(a), Value::Number(b)) => {
                    self.change = self
                        .change
                        .map(|v| v.max((a - b).abs()))
                        .filter(|v| v.is_finite());
                }
                (a, b) if a != b => self.change = None,
                _ => {}
            }
            *previous = value.clone();
        }
        let stable = self
            .change
            .is_some_and(|change| change <= iteration.max_change);
        if stable {
            self.results.push(output);
        }
        if self.cursor < self.end {
            return Ok(None);
        }
        self.iterations += 1;
        if stable {
            return Ok(Some(Stop::Converged));
        }
        if self.iterations == iteration.max_iterations {
            return Ok(Some(Stop::Limit));
        }
        self.cursor = self.start;
        self.change = Some(0.);
        self.results.clear();
        Ok(None)
    }
}

impl Round<'_> {
    pub(super) fn compute(&mut self, engine: &mut Calculator, root: Address) -> Result<(), Error> {
        let settings = self.base.model().calculation_settings();
        let iteration = engine.iteration.or(settings.iterate.then_some(Iteration {
            max_iterations: settings.iterate_count,
            max_change: settings.iterate_delta,
        }));
        let empty = BTreeMap::new();
        let mut path = Path::default();
        loop {
            self.pause()?;
            let (at, estimates) = match path.current() {
                Some(g) => (path.cells[g.cursor], &g.estimates),
                None => (path.cells.last().copied().unwrap_or(root), &empty),
            };
            self.attempts += 1;
            let mut step = self.poll(engine, at, estimates)?;
            if let Step::Require(next) = step {
                if path.cells.is_empty() {
                    path.push(root);
                }
                if !path.active.contains_key(&next) {
                    self.mark_precedent(next)?;
                    if path.groups.is_empty() && !path.exact {
                        path.wait(next, &engine.inputs(at));
                    }
                } else if path.retreat() {
                    continue;
                }
                if path.request(next, self, iteration)? {
                    continue;
                }
                step = Step::Failed(Failure::Limit);
            }
            if matches!(step, Step::Deferred) && path.retreat() {
                continue;
            }
            if matches!(step, Step::Deferred) && (path.current().is_none() || iteration.is_some()) {
                return Ok(());
            }
            if let Some(group) = path.groups.last_mut().filter(|g| g.end == path.cells.len()) {
                let result = match group.advance(at, step, self.cancel) {
                    Ok(None) => continue,
                    Ok(Some(stop)) => Ok(stop),
                    Err(failure) => Err(failure),
                };
                let group = path.groups.pop().expect("completed cycle");
                let start = group.start;
                if iteration.is_none() {
                    path.order(start, self)?;
                }
                self.finish_group(engine, group, &path.cells[start..], result)?;
                path.pop(start);
            } else {
                match step {
                    Step::Ready(output) => self.accept(engine, at, output)?,
                    Step::Failed(failure) => self.fail(at, failure)?,
                    Step::Deferred | Step::Require(_) => unreachable!(),
                }
                if !path.cells.is_empty() {
                    path.pop(path.cells.len() - 1);
                }
                if let Some(next) = path.follow(at, self, &engine.dirty) {
                    path.push(next);
                }
            }
            if path.cells.is_empty() {
                return Ok(());
            }
        }
    }

    fn poll(
        &self,
        engine: &Calculator,
        at: Address,
        estimates: &BTreeMap<Address, Value>,
    ) -> Result<Step, Error> {
        if let Some(Err(e)) = engine.formulas.get(at) {
            return Ok(Step::Failed(Failure::Syntax(e.clone())));
        }
        Ok(match self.evaluate(engine, at, estimates) {
            Ok(output) => Step::Ready(output),
            Err(EvalError::Pending(next)) if self.failures.contains_key(&next) => {
                Step::Failed(Failure::Dependency(next))
            }
            Err(EvalError::Pending(next))
                if engine.mode(self.base, self.command) == Mode::AutomaticExceptTables
                    && engine.tables.contains(&next) =>
            {
                Step::Deferred
            }
            Err(EvalError::Pending(next)) => Step::Require(next),
            Err(EvalError::Unsupported(name)) => Step::Failed(Failure::Unsupported(name)),
            Err(EvalError::Limit) if self.cancel.load(Ordering::Relaxed) => {
                return Err(Error::Cancelled);
            }
            Err(EvalError::Limit) => Step::Failed(Failure::Limit),
            Err(EvalError::Model(err)) => return Err(err.into()),
        })
    }

    fn finish_group(
        &mut self,
        engine: &mut Calculator,
        mut group: Group,
        cells: &[Address],
        result: Result<Stop, Failure>,
    ) -> Result<(), Error> {
        let stop = match result {
            Ok(stop) => stop,
            Err(failure) => {
                for &cell in cells {
                    check_stop(self.cancel)?;
                    self.fail(cell, failure.clone())?;
                }
                return Ok(());
            }
        };
        if stop == Stop::Converged {
            for (&cell, output) in cells.iter().zip(group.results) {
                check_stop(self.cancel)?;
                self.accept(engine, cell, output)?;
            }
            // First publication of a fixed block wakes its users, including peers already accepted above.
            if !group.arrays.is_empty() {
                for cell in cells {
                    check_stop(self.cancel)?;
                    engine.dirty.remove(cell);
                }
            }
        } else {
            for &cell in cells {
                check_stop(self.cancel)?;
                self.fail(cell, Failure::Cycle(stop))?;
            }
        }
        if stop == Stop::Disabled {
            group.estimates.clear();
            group.change = None;
        }
        self.cycles.push(Cycle {
            members: cells.to_vec(),
            stop,
            iterations: group.iterations,
            change: group.change,
            estimates: group.estimates,
        });
        Ok(())
    }
}
