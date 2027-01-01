use super::*;
use eval::EvalError;
use std::{cmp::Ordering, collections::BTreeSet};

type Read<T> = std::result::Result<T, EvalError>;

pub(crate) fn value(snapshot: &Snapshot, at: CellAddress) -> Read<Value> {
    let t = table(snapshot.model(), at.table)?;
    match snapshot.checked_result(at) {
        Ok(Some(result)) => return Ok(result.clone()),
        Err(ModelError::UnconfirmedCell(cell)) => return Err(EvalError::Pending(cell)),
        Err(error) => return Err(error.into()),
        Ok(None) => {}
    }
    match t.value(at.row, at.column) {
        CellValue::Blank => Ok(Value::Blank),
        CellValue::Number(n) => Ok(Value::Number(n)),
        CellValue::Boolean(b) => Ok(Value::Boolean(b)),
        CellValue::Text(text) => Ok(Value::Text(text)),
        CellValue::Error(code) => Ok(Value::Error(code)),
        CellValue::Formula(_) => Err(EvalError::Pending(at)),
    }
}

/// With `last` a formula without a confirmed result has its last value.
fn read(snapshot: &Snapshot, at: CellAddress, last: bool) -> Read<Value> {
    match value(snapshot, at) {
        Err(EvalError::Pending(cell)) if last => {
            last_value(snapshot, cell).ok_or(EvalError::Pending(cell))
        }
        result => result,
    }
}

pub(super) fn occupied(
    snapshot: &Snapshot,
    range: CellRange,
    limit: usize,
    last: bool,
) -> Read<Vec<CellAddress>> {
    let t = table(snapshot.model(), range.table)?;
    if !range.fits(t) {
        return Err(ModelError::InvalidRange(range).into());
    }
    if !last
        && let Some(area) = snapshot
            .unconfirmed_arrays(range.table)?
            .find(|&area| intersects(range, area))
    {
        return Err(EvalError::Pending(CellAddress {
            table: range.table,
            row: range.first_row.max(area.first_row),
            column: range.first_column.max(area.first_column),
        }));
    }
    let mut keys = BTreeSet::new();
    let mut insert = |row, column| -> Read<()> {
        keys.insert(CellAddress {
            table: range.table,
            row,
            column,
        });
        if keys.len() > limit {
            return Err(EvalError::Limit);
        }
        Ok(())
    };
    for (row, column) in t.occupied(
        range.first_row..range.first_row + range.row_count,
        range.first_column..range.first_column + range.column_count,
    ) {
        insert(row, column)?;
    }
    for (_, spill) in snapshot.spills() {
        if !intersects(range, spill) {
            continue;
        }
        let bottom = (range.first_row + range.row_count).min(spill.first_row + spill.row_count);
        let right =
            (range.first_column + range.column_count).min(spill.first_column + spill.column_count);
        for row in range.first_row.max(spill.first_row)..bottom {
            for col in range.first_column.max(spill.first_column)..right {
                insert(row, col)?;
            }
        }
    }
    Ok(keys.into_iter().collect())
}

pub(super) fn shifted(rule: &SheetRule, at: CellAddress, index: usize) -> Result<String> {
    let body = rule.formulas.get(index).ok_or(RuleError::InvalidRule)?;
    formula::shift(
        body,
        i64::from(at.row) - i64::from(rule.range.first_row),
        i64::from(at.column) - i64::from(rule.range.first_column),
    )
    .map_err(|_| RuleError::InvalidRule)
}

pub(super) fn evaluate(
    snapshot: &Snapshot,
    at: CellAddress,
    expression: &str,
    context: &Context,
    proposed: Option<&Value>,
    last: bool,
) -> Result<eval::Output> {
    if let Some(candidate) = proposed {
        return trial::Trial::new(snapshot, context, at, Some(candidate)).evaluate(expression);
    }
    Ok(execute(
        snapshot,
        at,
        expression,
        context,
        None,
        last,
        |point| read(snapshot, point, last),
    )?)
}

pub(super) fn execute(
    snapshot: &Snapshot,
    at: CellAddress,
    expression: &str,
    context: &Context,
    proposed: Option<(CellAddress, &Value)>,
    last: bool,
    read: impl FnMut(CellAddress) -> Read<Value>,
) -> Read<eval::Output> {
    let parsed = formula::parse(expression).map_err(|_| ModelError::InvalidFormula)?;
    eval::evaluate(
        &parsed,
        at,
        snapshot.model(),
        context,
        read,
        |anchor| snapshot.spill(anchor),
        |range| {
            let mut cells = occupied(snapshot, range, context.cell_limit, last)?;
            if let Some((at, proposal)) = proposed
                && includes(range, at)
            {
                match (cells.binary_search(&at), proposal) {
                    (Ok(i), Value::Blank) => {
                        cells.remove(i);
                    }
                    (Err(_), Value::Blank) => {}
                    (Err(i), _) => {
                        if cells.len() >= context.cell_limit {
                            return Err(EvalError::Limit);
                        }
                        cells.insert(i, at);
                    }
                    _ => {}
                }
            }
            Ok(cells)
        },
    )
}

pub(super) fn single(output: eval::Output) -> Result<Value> {
    if output.rows != 1 || output.columns != 1 {
        return Err(RuleError::InvalidRule);
    }
    output
        .values
        .into_iter()
        .next()
        .ok_or(RuleError::InvalidRule)
}

pub(super) fn logical(value: Value) -> bool {
    match value {
        Value::Boolean(b) => b,
        Value::Number(v) => v != 0.,
        Value::Text(t) => t.eq_ignore_ascii_case("TRUE"),
        _ => false,
    }
}

fn compare(a: &Value, b: &Value) -> Option<Ordering> {
    use Value::*;
    Some(match (a, b) {
        (Error(_), _) | (_, Error(_)) => return None,
        (Number(a), Number(b)) => a.partial_cmp(b)?,
        (Boolean(a), Boolean(b)) => a.cmp(b),
        (Text(a), Text(b)) => eoc_model::collation::compare(a, b),
        (Blank, Blank) => Ordering::Equal,
        (Blank, Number(n)) => 0f64.partial_cmp(n)?,
        (Blank, Text(s)) => str::cmp("", s),
        (Blank, Boolean(b)) => false.cmp(b),
        (_, Blank) => compare(b, a)?.reverse(),
        (Number(_), _) | (Text(_), Boolean(_)) => Ordering::Less,
        _ => Ordering::Greater,
    })
}

impl Evaluator<'_> {
    pub(super) fn value(&self, at: CellAddress) -> Result<Value> {
        Ok(read(self.snapshot, at, self.last_values)?)
    }

    pub(super) fn eval_rule(
        &self,
        rule: &SheetRule,
        at: CellAddress,
        index: usize,
        candidate: Option<&Value>,
    ) -> Result<Value> {
        single(evaluate(
            self.snapshot,
            at,
            &shifted(rule, at, index)?,
            self.context,
            candidate,
            self.last_values,
        )?)
    }

    pub(super) fn compares(
        &self,
        rule: &SheetRule,
        at: CellAddress,
        op: RuleOperator,
        actual: &Value,
        proposed: Option<&Value>,
    ) -> Result<bool> {
        let low = self.eval_rule(rule, at, 0, proposed)?;
        let Some(a) = compare(actual, &low) else {
            return Ok(false);
        };
        if proposed.is_some() && !matches!(low, Value::Number(_)) {
            return Ok(false);
        }
        Ok(match op {
            RuleOperator::Between | RuleOperator::NotBetween => {
                let high = self.eval_rule(rule, at, 1, proposed)?;
                let Some(b) = compare(actual, &high) else {
                    return Ok(false);
                };
                if proposed.is_some() && !matches!(high, Value::Number(_)) {
                    return Ok(false);
                }
                let inside = a.is_eq() || b.is_eq() || a != b;
                inside == (op == RuleOperator::Between)
            }
            RuleOperator::Equal => a.is_eq(),
            RuleOperator::NotEqual => !a.is_eq(),
            RuleOperator::GreaterThan => a.is_gt(),
            RuleOperator::LessThan => a.is_lt(),
            RuleOperator::GreaterThanOrEqual => a.is_ge(),
            RuleOperator::LessThanOrEqual => a.is_le(),
        })
    }
}
