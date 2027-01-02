//! Conditional formats that compare a cell with all cells of their range, as Excel 16.0.20625 decides
//! them in tests/excel/look/conditions.xlsx.
use super::*;

/// What is known about the range of one rule.
pub(super) enum Ranking {
    /// Numbers on one side of the limit, or also those that equal it.
    Above(f64, bool),
    Below(f64, bool),
    Repeats(Box<eval::Repeats>, bool),
    Nothing,
}

impl Ranking {
    pub(super) fn applies(&mut self, value: &Value) -> bool {
        match (self, value) {
            (Self::Above(limit, equal), Value::Number(n)) => *n > *limit || *equal && *n == *limit,
            (Self::Below(limit, equal), Value::Number(n)) => *n < *limit || *equal && *n == *limit,
            (Self::Repeats(..), Value::Blank) => false,
            (Self::Repeats(repeats, unique), value) => {
                let count = repeats.count(value);
                if *unique { count == 1 } else { count > 1 }
            }
            _ => false,
        }
    }
}

/// The limit of the first or last numbers. Equal numbers count one by one.
fn top(mut numbers: Vec<f64>, rank: u32, percent: bool, bottom: bool) -> Ranking {
    let count = numbers.len();
    if count == 0 {
        return Ranking::Nothing;
    }
    numbers.sort_unstable_by(f64::total_cmp);
    let rank = rank as usize;
    let shown = if percent { count * rank / 100 } else { rank };
    let shown = shown.clamp(1, count);
    if bottom {
        Ranking::Below(numbers[shown - 1], true)
    } else {
        Ranking::Above(numbers[count - shown], true)
    }
}

/// The deviation is that of a whole population. Any error in the range leaves it undefined.
fn average(numbers: &[f64], errors: bool, above: bool, equal: bool, deviations: u8) -> Ranking {
    if numbers.is_empty() || errors && deviations > 0 {
        return Ranking::Nothing;
    }
    let count = numbers.len() as f64;
    let mean = numbers.iter().sum::<f64>() / count;
    let squares = numbers.iter().map(|n| (n - mean).powi(2)).sum::<f64>();
    let distance = (squares / count).sqrt() * f64::from(deviations);
    let equal = equal || deviations > 0;
    if above {
        Ranking::Above(mean + distance, equal)
    } else {
        Ranking::Below(mean - distance, equal)
    }
}

impl Evaluator<'_> {
    pub(super) fn ranking(&self, rule: &SheetRule, condition: &Condition) -> Result<Ranking> {
        let points = self.points(rule)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(points.len())
            .map_err(|_| RuleError::Limit)?;
        for at in points {
            values.push(self.value(at)?);
        }
        let numbers = || {
            let number = |value: &Value| match value {
                Value::Number(n) => Some(*n),
                _ => None,
            };
            values.iter().filter_map(number).collect::<Vec<_>>()
        };
        Ok(match *condition {
            Condition::Average {
                above,
                equal,
                deviations,
            } => {
                let errors = values.iter().any(|value| matches!(value, Value::Error(_)));
                average(&numbers(), errors, above, equal, deviations)
            }
            Condition::Top {
                rank,
                percent,
                bottom,
            } => top(numbers(), rank, percent, bottom),
            Condition::Duplicates { unique } => {
                let model = self.snapshot.model();
                let sheet = table(model, rule.range.table)?;
                let areas = sheet.annotations().rules.iter();
                let areas = areas.filter(|other| rule.shares_condition(other));
                let cells: u64 = areas
                    .map(|area| {
                        u64::from(area.range.row_count) * u64::from(area.range.column_count)
                    })
                    .sum();
                let empty = cells.saturating_sub(values.len() as u64);
                let culture = eval::culture(model, self.context, eval::locale(model)?.into());
                let mut repeats = eval::Repeats::new(culture, empty);
                for value in &values {
                    repeats.add(value);
                }
                Ranking::Repeats(Box::new(repeats), unique)
            }
            _ => Ranking::Nothing,
        })
    }
}
