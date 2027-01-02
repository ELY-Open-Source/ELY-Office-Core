//! Conditional formats that compare a cell with all cells of their range, as Excel 16.0.20625 decides
//! them in tests/excel/look/conditions.xlsx.
use super::*;
use eoc_model::PivotCount;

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

/// The ranking of numbers, which leaves out all other values.
fn compared(values: &[Value], condition: &Condition) -> Ranking {
    let numbers = values.iter().filter_map(|value| match value {
        Value::Number(n) => Some(*n),
        _ => None,
    });
    let numbers: Vec<_> = numbers.collect();
    match *condition {
        Condition::Average {
            above,
            equal,
            deviations,
        } => {
            let errors = values.iter().any(|value| matches!(value, Value::Error(_)));
            average(&numbers, errors, above, equal, deviations)
        }
        Condition::Top {
            rank,
            percent,
            bottom,
        } => top(numbers, rank, percent, bottom),
        _ => Ranking::Nothing,
    }
}

/// The ranking of a rule, or those of the groups that a rule of a pivot table tells apart.
pub(super) enum Ranked {
    Whole(Ranking),
    Groups(PivotCount, BTreeMap<(u32, u32), Ranking>),
}

/// The group of a cell by its first line and the line across.
fn group(count: &PivotCount, at: CellAddress) -> Option<(u32, u32)> {
    let (line, across) = if count.by_rows {
        (at.row, at.column)
    } else {
        (at.column, at.row)
    };
    Some((count.group(line)?, across))
}

impl Ranked {
    pub(super) fn of(&mut self, at: CellAddress) -> Option<&mut Ranking> {
        match self {
            Self::Whole(ranking) => Some(ranking),
            Self::Groups(count, rankings) => rankings.get_mut(&group(count, at)?),
        }
    }
}

impl Evaluator<'_> {
    pub(super) fn ranked(&self, rule: &SheetRule, condition: &Condition) -> Result<Ranked> {
        let sheet = table(self.snapshot.model(), rule.range.table)?;
        let owned = matches!(rule.settings, RuleSettings::Preserved { .. });
        let mut counts = sheet.pivot_counts().iter().filter(|_| owned);
        let Some(count) = counts.find(|count| Some(count.priority) == rule.settings.priority())
        else {
            return Ok(Ranked::Whole(self.ranking(rule, condition)?));
        };
        let areas = sheet.annotations().rules.iter();
        let areas = areas.filter(|other| rule.shares_condition(other));
        let mut groups = BTreeMap::<_, Vec<Value>>::new();
        let mut cells = 0;
        for area in areas.map(|area| area.range) {
            for row in area.first_row..area.first_row + area.row_count {
                for column in area.first_column..area.first_column + area.column_count {
                    cells += 1;
                    if cells > self.context.cell_limit {
                        return Err(RuleError::Limit);
                    }
                    let at = CellAddress {
                        table: area.table,
                        row,
                        column,
                    };
                    let place = group(count, at).ok_or(RuleError::Unsupported)?;
                    groups.entry(place).or_default().push(self.value(at)?);
                }
            }
        }
        let rankings = groups.into_iter().map(|(place, values)| {
            let ranking = match *condition {
                // Excel shows nothing in a group where one value is missing.
                Condition::Average { .. } if values.contains(&Value::Blank) => Ranking::Nothing,
                Condition::Average { .. } | Condition::Top { .. } => compared(&values, condition),
                _ => return Err(RuleError::Unsupported),
            };
            Ok((place, ranking))
        });
        let rankings = rankings.collect::<Result<_>>()?;
        Ok(Ranked::Groups(count.clone(), rankings))
    }

    pub(super) fn ranking(&self, rule: &SheetRule, condition: &Condition) -> Result<Ranking> {
        let points = self.points(rule)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(points.len())
            .map_err(|_| RuleError::Limit)?;
        for at in points {
            values.push(self.value(at)?);
        }
        Ok(match *condition {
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
                let culture = eval::culture(model, self.context, &eval::locale(model)?.into());
                let mut repeats = eval::Repeats::new(culture, empty);
                for value in &values {
                    repeats.add(value);
                }
                Ranking::Repeats(Box::new(repeats), unique)
            }
            _ => compared(&values, condition),
        })
    }
}
