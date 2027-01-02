use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Condition, RuleKind, RuleSettings, SheetRule};
use eoc_table::formula;

use crate::{Error, MAX_EXPANDED_BYTES, Result};

#[cfg(test)]
mod tests;

fn same(left: &SheetRule, right: &SheetRule, open: bool, last: bool) -> Result<bool> {
    if left.kind != right.kind || left.formulas.len() != right.formulas.len() {
        return Ok(false);
    }
    let setting = match (&left.settings, &right.settings) {
        (RuleSettings::Conditional(a), RuleSettings::Conditional(b)) => {
            (a.condition == b.condition
                || open && a.condition.is_formula() && b.condition.is_formula())
                && a.style == b.style
                && (last || a.stop_if_true == b.stop_if_true)
                && (!matches!(a.condition, Condition::ColorScale(_))
                    || left.range
                        == eoc_model::CellRange {
                            table: left.range.table,
                            ..right.range
                        })
        }
        (a, b) => a == b,
    };
    if !setting {
        return Ok(false);
    }
    let row = i64::from(right.range.first_row) - i64::from(left.range.first_row);
    let col = i64::from(right.range.first_column) - i64::from(left.range.first_column);
    for (a, b) in left.formulas.iter().zip(&right.formulas) {
        let shifted;
        let source = if row == 0 && col == 0 {
            a
        } else {
            shifted = formula::parse(a)
                .and_then(|f| f.shifted(row, col))
                .map_err(|_| Error::Unrepresentable)?;
            &shifted
        };
        if !crate::conversion::same_formula(source, b, open) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn toggle<T: Copy + Ord>(active: &mut BTreeSet<T>, key: T) {
    if !active.remove(&key) {
        active.insert(key);
    }
}

// Repeated rows and cells may split a rectangle. Compare the ordered rules on each shared band.
pub(crate) fn verify(expected: &[SheetRule], actual: &[SheetRule], open: bool) -> Result<()> {
    let data = [expected, actual];
    let mut rows = BTreeMap::<u32, Vec<(usize, usize)>>::new();
    for (side, list) in data.iter().enumerate() {
        for (i, rule) in list.iter().enumerate() {
            let range = rule.range;
            for edge in [range.first_row, range.first_row + range.row_count] {
                rows.entry(edge).or_default().push((side, i));
            }
        }
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut active = BTreeSet::new();
    for edges in rows.into_values() {
        for key in edges {
            toggle(&mut active, key);
        }
        remaining = remaining
            .checked_sub(active.len() * size_of::<(usize, usize)>())
            .ok_or(Error::Limit)?;
        let mut cols = BTreeMap::<u32, Vec<(usize, usize)>>::new();
        for &(side, i) in &active {
            let range = data[side][i].range;
            for edge in [range.first_column, range.first_column + range.column_count] {
                cols.entry(edge).or_default().push((side, i));
            }
        }
        let mut current = [BTreeSet::new(), BTreeSet::new()];
        for edges in cols.into_values() {
            for (side, i) in edges {
                let rule = &data[side][i];
                let priority = match &rule.settings {
                    RuleSettings::Conditional(rule) => rule.priority,
                    _ => 0,
                };
                toggle(
                    &mut current[side],
                    (rule.kind == RuleKind::ConditionalFormat, priority, i),
                );
            }
            if current[0].len() != current[1].len() {
                return Err(Error::Unrepresentable);
            }
            for (position, (&(_, _, left), &(_, _, right))) in
                current[0].iter().zip(&current[1]).enumerate()
            {
                remaining = remaining
                    .checked_sub(size_of::<SheetRule>())
                    .ok_or(Error::Limit)?;
                if !open && expected[left].settings != actual[right].settings
                    || !same(
                        &expected[left],
                        &actual[right],
                        open,
                        open && position + 1 == current[0].len(),
                    )?
                {
                    return Err(Error::Unrepresentable);
                }
            }
        }
    }
    Ok(())
}
