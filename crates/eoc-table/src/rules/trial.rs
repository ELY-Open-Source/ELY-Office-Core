use super::*;
use eval::EvalError;
type Read<T> = std::result::Result<T, EvalError>;

// Evaluate the candidate in isolation. No value computed here is published to the document.
pub(super) struct Trial<'a> {
    snapshot: &'a Snapshot,
    context: &'a Context,
    target: CellAddress,
    candidate: Option<&'a Value>,
    // None marks an active formula. The flag distinguishes a dependent result from the saved value.
    cells: BTreeMap<CellAddress, Option<(Value, bool)>>,
    reads: usize,
    source: usize,
    storage: usize,
}

impl<'a> Trial<'a> {
    pub(super) fn new(
        snapshot: &'a Snapshot,
        context: &'a Context,
        target: CellAddress,
        candidate: Option<&'a Value>,
    ) -> Self {
        Self {
            snapshot,
            context,
            target,
            candidate,
            cells: BTreeMap::new(),
            reads: context.cell_limit,
            source: 4 * 1024 * 1024,
            storage: 256 * 1024 * 1024,
        }
    }

    pub(super) fn evaluate(&mut self, formula: &str) -> Result<eval::Output> {
        let (output, _) = self.run(self.target, formula, 0)?;
        if let Some(Value::Error(code)) =
            output.values.iter().find(|v| matches!(v, Value::Error(_)))
        {
            return Err(RuleError::Formula(code.clone()));
        }
        Ok(output)
    }

    pub(super) fn get(&mut self, at: CellAddress) -> Result<Value> {
        Ok(self.read(at, 0)?.0)
    }

    fn run(&mut self, at: CellAddress, formula: &str, depth: u8) -> Read<(eval::Output, bool)> {
        if depth >= 32 {
            return Err(EvalError::Limit);
        }
        self.source = self
            .source
            .checked_sub(formula.len())
            .ok_or(EvalError::Limit)?;
        let mut dependent = false;
        let target = self.target;
        let replacement = self.candidate.map(|v| (target, v));
        let output = expression::execute(
            self.snapshot,
            at,
            formula,
            self.context,
            replacement,
            false,
            |point| {
                let (value, changed) = self.read(point, depth + 1)?;
                dependent |= changed;
                Ok(value)
            },
        )?;
        dependent |= output
            .dependencies
            .iter()
            .any(|&range| includes(range, target));
        Ok((output, dependent))
    }

    fn read(&mut self, point: CellAddress, depth: u8) -> Read<(Value, bool)> {
        self.reads = self.reads.checked_sub(1).ok_or(EvalError::Limit)?;
        if point == self.target {
            let proposed = self.candidate.ok_or(ModelError::InvalidFormula)?;
            return Ok((proposed.clone(), true));
        }
        if let Some(cached) = self.cells.get(&point) {
            return cached.clone().ok_or(ModelError::InvalidFormula.into());
        }
        let snapshot = self.snapshot;
        let sheet = table(snapshot.model(), point.table)?;
        let saved = expression::value(snapshot, point)?;
        if snapshot.result(point).is_none() {
            return Ok((saved, false));
        }
        let owner = if sheet.formula(point.row, point.column).is_some() {
            point
        } else {
            snapshot
                .spills()
                .find(|(_, r)| includes(*r, point))
                .map(|(anchor, _)| anchor)
                .ok_or(ModelError::InvalidFormula)?
        };
        if owner == self.target || self.cells.contains_key(&owner) {
            return Err(ModelError::InvalidFormula.into());
        }
        let formula = sheet
            .formula(owner.row, owner.column)
            .ok_or(ModelError::InvalidFormula)?;
        self.cells.insert(owner, None);
        let (output, changed) = self.run(owner, formula, depth)?;
        let shape = snapshot
            .spill(owner)
            .map_or((1, 1), |r| (r.row_count, r.column_count));
        if shape != (output.rows, output.columns) {
            return Err(ModelError::InvalidFormula.into());
        }
        if output.values.len() > self.context.cell_limit.saturating_sub(self.cells.len() - 1) {
            return Err(EvalError::Limit);
        }
        for (index, value) in output.values.into_iter().enumerate() {
            let n = u32::try_from(index).map_err(|_| EvalError::Limit)?;
            let cell = CellAddress {
                row: owner.row + n / shape.1,
                column: owner.column + n % shape.1,
                ..owner
            };
            let previous = snapshot
                .confirmed_result(cell)
                .ok_or(EvalError::Pending(cell))?;
            let item = if changed { value } else { previous.clone() };
            let bytes = match &item {
                Value::Text(s) | Value::Error(s) => s.len(),
                _ => 0,
            };
            self.storage = self
                .storage
                .checked_sub(bytes + size_of::<(CellAddress, Value)>())
                .ok_or(EvalError::Limit)?;
            self.cells.insert(cell, Some((item, changed)));
        }
        self.cells
            .get(&point)
            .and_then(Clone::clone)
            .ok_or(ModelError::InvalidFormula.into())
    }
}
