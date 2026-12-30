use super::*;
use crate::eval::{EvalError, Output};

struct Group {
    cells: Vec<Address>,
    cyclic: bool,
}

enum Step {
    Values(Vec<Output>, Option<Cycle>),
    Stopped(Cycle),
    Failed(Failure),
    Require(Address),
}

impl Round<'_> {
    pub(super) fn compute(&mut self, engine: &mut Calculator, at: Address) -> Result<(), Error> {
        let mut path: Vec<Group> = vec![Group {
            cells: vec![at],
            cyclic: false,
        }];
        let mut in_path = BTreeMap::from([(at, 0usize)]);
        while let Some(group) = path.last() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let step = match self.poll(engine, group) {
                Ok(v) => v,
                Err(EvalError::Pending(next)) if self.failures.contains_key(&next) => {
                    Step::Failed(Failure::Dependency(next))
                }
                Err(EvalError::Pending(next))
                    if self.command == Command::Edit
                        && engine.mode(self.base) == Mode::AutomaticExceptTables
                        && engine.tables.contains(&next) =>
                {
                    return Ok(());
                }
                Err(EvalError::Pending(next)) => Step::Require(next),
                Err(EvalError::Unsupported(name)) => Step::Failed(Failure::Unsupported(name)),
                Err(EvalError::Limit) => Step::Failed(Failure::Limit),
                Err(EvalError::Model(err)) => return Err(err.into()),
            };
            if let Step::Require(next) = step {
                if group.cyclic && group.cells.binary_search(&next).is_ok() {
                    return Err(Error::UnstableSpill);
                }
                if let Some(&start) = in_path.get(&next) {
                    let mut cells = Vec::new();
                    for item in path.drain(start..) {
                        cells.extend(item.cells);
                    }
                    cells.sort_unstable();
                    for &cell in &cells {
                        in_path.insert(cell, start);
                    }
                    path.push(Group {
                        cells,
                        cyclic: true,
                    });
                } else {
                    in_path.insert(next, path.len());
                    path.push(Group {
                        cells: vec![next],
                        cyclic: false,
                    });
                }
                continue;
            }
            for cell in &group.cells {
                in_path.remove(cell);
            }
            match step {
                Step::Values(results, cycle) => {
                    if let Some(cycle) = cycle {
                        self.cycles.push(cycle);
                    }
                    for (&cell, result) in group.cells.iter().zip(results) {
                        self.accept(engine, cell, result)?;
                    }
                }
                Step::Stopped(cycle) => {
                    for &cell in &group.cells {
                        self.failures.insert(cell, Failure::Cycle(cycle.stop));
                    }
                    self.cycles.push(cycle);
                }
                Step::Failed(reason) => {
                    for &cell in &group.cells {
                        self.failures.insert(cell, reason.clone());
                    }
                }
                Step::Require(_) => unreachable!(),
            }
            path.pop();
        }
        Ok(())
    }

    fn poll(&self, engine: &Calculator, group: &Group) -> Result<Step, EvalError> {
        let at = group.cells[0];
        if let Some(Err(err)) = engine.formulas.get(&at) {
            return Ok(Step::Failed(Failure::Syntax(err.clone())));
        }
        if !group.cyclic {
            return self
                .evaluate(engine, at, &BTreeMap::new())
                .map(|result| Step::Values(vec![result], None));
        }
        let mut cycle = Cycle {
            members: group.cells.clone(),
            stop: Stop::Disabled,
            iterations: 0,
            change: None,
            estimates: BTreeMap::new(),
        };
        let settings = self.base.model().calculation_settings();
        let Some(iteration) = engine.iteration.or(settings.iterate.then_some(Iteration {
            max_iterations: settings.iterate_count,
            max_change: settings.iterate_delta,
        })) else {
            return Ok(Step::Stopped(cycle));
        };
        cycle.estimates = group
            .cells
            .iter()
            .map(|&c| {
                let value = self
                    .base
                    .result(c)
                    .or_else(|| self.base.model().formula_cache(c))
                    .filter(|value| matches!(value, Value::Number(_)))
                    .cloned()
                    .unwrap_or(Value::Number(0.0));
                (c, value)
            })
            .collect();
        let mut results = Vec::with_capacity(group.cells.len());
        for round in 1..=iteration.max_iterations {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(EvalError::Limit);
            }
            let mut delta = 0.0f64;
            let mut stable = true;
            results.clear();
            for &cell in &group.cells {
                let item = self.evaluate(engine, cell, &cycle.estimates)?;
                let [value] = &item.values[..] else {
                    return Ok(Step::Failed(Failure::Limit));
                };
                let previous = &cycle.estimates[&cell];
                match (previous, value) {
                    (Value::Number(a), Value::Number(b)) => delta = delta.max((a - b).abs()),
                    _ if previous != value => stable = false,
                    _ => {}
                }
                cycle.estimates.insert(cell, value.clone());
                results.push(item);
            }
            cycle.iterations = round;
            cycle.change = (stable && delta.is_finite()).then_some(delta);
            if stable && delta <= iteration.max_change {
                cycle.stop = Stop::Converged;
                return Ok(Step::Values(results, Some(cycle)));
            }
        }
        cycle.stop = Stop::Limit;
        Ok(Step::Stopped(cycle))
    }
}
