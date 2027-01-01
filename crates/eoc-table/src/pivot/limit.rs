//! Filters of pivot fields by label, date and value. The rules were measured with Excel 16.
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use eoc_model::{
    CalculatedValue as Value, PivotCache, PivotField, PivotFieldKey, PivotItem, PivotLayout,
    PivotRule, PivotTest, PivotTop,
};

use super::axis::{Axis, grouped_items};
use super::form::label_text;
use super::{Error, Result};
use crate::format::DateSystem;
use crate::organize::wildcard;

type Totals = HashMap<(usize, usize), Vec<Value>>;

fn named(field: &PivotField, key: &PivotFieldKey) -> bool {
    field.field == key.field && field.name() == key.name.as_deref()
}

fn ordered(order: impl Fn(bool) -> Option<Ordering>, test: PivotTest) -> bool {
    let first = |accept: fn(Ordering) -> bool| order(true).is_some_and(accept);
    let second = |accept: fn(Ordering) -> bool| order(false).is_some_and(accept);
    match test {
        PivotTest::Equal => first(Ordering::is_eq),
        PivotTest::NotEqual => first(Ordering::is_ne),
        PivotTest::Greater => first(Ordering::is_gt),
        PivotTest::GreaterOrEqual => first(Ordering::is_ge),
        PivotTest::Less => first(Ordering::is_lt),
        PivotTest::LessOrEqual => first(Ordering::is_le),
        PivotTest::Between => first(Ordering::is_ge) && second(Ordering::is_le),
        PivotTest::NotBetween => first(Ordering::is_lt) || second(Ordering::is_gt),
        _ => false,
    }
}

fn label(text: &str, test: PivotTest, first: &str, second: &str) -> bool {
    let [text, first, second] = [text, first, second].map(str::to_uppercase);
    match test {
        PivotTest::Equal => wildcard(&text, &first),
        PivotTest::NotEqual => !wildcard(&text, &first),
        PivotTest::Begins => wildcard(&text, &format!("{first}*")),
        PivotTest::NotBegins => !wildcard(&text, &format!("{first}*")),
        PivotTest::Ends => wildcard(&text, &format!("*{first}")),
        PivotTest::NotEnds => !wildcard(&text, &format!("*{first}")),
        PivotTest::Contains => wildcard(&text, &format!("*{first}*")),
        PivotTest::NotContains => !wildcard(&text, &format!("*{first}*")),
        _ => ordered(
            |one| Some(text.cmp(if one { &first } else { &second })),
            test,
        ),
    }
}

/// The values of a source field that pass the rules about labels and dates.
pub(super) struct Passed<'a> {
    index: usize,
    values: HashSet<&'a PivotItem>,
}

impl Passed<'_> {
    pub fn holds(&self, record: &[PivotItem]) -> bool {
        self.values.contains(&record[self.index])
    }
}

pub(super) fn passed<'a>(layout: &PivotLayout, cache: &'a PivotCache) -> Result<Vec<Passed<'a>>> {
    let Some(texts) = &layout.report else {
        return Ok(Vec::new());
    };
    let system = if texts.excel1904 {
        DateSystem::Excel1904
    } else {
        DateSystem::Excel1900
    };
    let mut result = Vec::new();
    for limit in layout.limits.iter().filter(|l| l.rule.measure().is_none()) {
        let field = layout.placed().find(|field| named(field, &limit.field));
        let field = field.ok_or(Error::Grouping(limit.field.field))?;
        let distinct: HashSet<_> = cache.column(field.field).collect();
        let raw: Vec<_> = distinct.iter().map(|item| (*item).clone()).collect();
        let keys = grouped_items(field, &raw)?;
        let day = |item: &PivotItem| item.as_number().map(|n| n.floor());
        let month = |item: &PivotItem| Some(system.date(day(item)? as i64).ok()?.1);
        let accept = |value: &PivotItem, key: &PivotItem| match &limit.rule {
            PivotRule::Labels {
                test,
                first,
                second,
            } => label(&label_text(key, field, texts), *test, first, second),
            PivotRule::Dates {
                test,
                first,
                second,
            } => ordered(
                |one| day(value)?.partial_cmp(&f64::from(if one { *first } else { *second })),
                *test,
            ),
            PivotRule::Quarter(part) => month(value).is_some_and(|m| (m - 1) / 3 + 1 == *part),
            PivotRule::Month(part) => month(value) == Some(*part),
            PivotRule::Values { .. } | PivotRule::Top { .. } => true,
        };
        let pairs = distinct.into_iter().zip(&keys);
        result.push(Passed {
            index: field.field as usize,
            values: pairs
                .filter(|(value, key)| accept(value, key))
                .map(|(value, _)| value)
                .collect(),
        });
    }
    Ok(result)
}

fn total(
    totals: &Totals,
    rows: bool,
    [own, other]: [&Axis<'_>; 2],
    path: &[PivotItem],
    measure: u32,
) -> Option<f64> {
    let (own, other) = (own.id(path)?, other.id(&[])?);
    let key = if rows { (own, other) } else { (other, own) };
    match totals.get(&key)?.get(measure as usize)? {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

/// The items that the rules about values leave out, as paths in the rows and in the columns.
pub(super) fn hidden(
    layout: &PivotLayout,
    rows: &Axis<'_>,
    columns: &Axis<'_>,
    totals: &Totals,
) -> [HashSet<Vec<PivotItem>>; 2] {
    let mut result = [HashSet::new(), HashSet::new()];
    for limit in &layout.limits {
        let Some(measure) = limit.rule.measure() else {
            continue;
        };
        for (side, (fields, axes)) in [
            (&layout.rows, [rows, columns]),
            (&layout.columns, [columns, rows]),
        ]
        .into_iter()
        .enumerate()
        {
            let Some(level) = fields.iter().position(|field| named(field, &limit.field)) else {
                continue;
            };
            let value = |path: &[PivotItem]| total(totals, side == 0, axes, path, measure);
            // Each outer item has a list of its own.
            let mut groups = BTreeMap::<Vec<PivotItem>, Vec<Vec<PivotItem>>>::new();
            for path in axes[0].siblings(level + 1, |_| true) {
                groups.entry(path[..level].to_vec()).or_default().push(path);
            }
            for (parent, paths) in groups {
                let kept = kept(&limit.rule, value(&parent), &paths, value);
                let out = paths.into_iter().zip(kept).filter(|(_, kept)| !kept);
                result[side].extend(out.map(|(path, _)| path));
            }
        }
    }
    result
}

fn kept(
    rule: &PivotRule,
    whole: Option<f64>,
    paths: &[Vec<PivotItem>],
    value: impl Fn(&[PivotItem]) -> Option<f64>,
) -> Vec<bool> {
    let values: Vec<_> = paths.iter().map(|path| value(path)).collect();
    let number = |item: &PivotItem| item.as_number().unwrap_or(0.);
    match rule {
        PivotRule::Values {
            test,
            first,
            second,
            ..
        } => values
            .iter()
            .map(|value| {
                let limit = |one| number(if one { first } else { second });
                ordered(|one| (*value)?.partial_cmp(&limit(one)), *test)
            })
            .collect(),
        PivotRule::Top {
            kind,
            bottom,
            amount,
            ..
        } => {
            let mut order: Vec<_> = (0..values.len())
                .filter_map(|i| Some((values[i]?, i)))
                .collect();
            order.sort_by(|a, b| {
                let order = a.0.total_cmp(&b.0);
                if *bottom { order } else { order.reverse() }
            });
            let amount = number(amount);
            let count = match kind {
                PivotTop::Count => {
                    let last = (amount as usize).checked_sub(1);
                    let last = last.and_then(|last| order.get(last));
                    match last {
                        // Equal items share the last place.
                        Some(&(last, _)) => order
                            .iter()
                            .rposition(|(value, _)| *value == last)
                            .map_or(0, |at| at + 1),
                        None if amount < 1. => 0,
                        None => order.len(),
                    }
                }
                PivotTop::Percent | PivotTop::Sum => {
                    let goal = if *kind == PivotTop::Percent {
                        whole.unwrap_or(0.) * amount / 100.
                    } else {
                        amount
                    };
                    let mut sum = 0.;
                    let before = order.iter().take_while(|(value, _)| {
                        let open = sum < goal;
                        sum += value;
                        open
                    });
                    before.count()
                }
            };
            let mut kept = vec![false; values.len()];
            for (_, index) in &order[..count] {
                kept[*index] = true;
            }
            kept
        }
        _ => vec![true; values.len()],
    }
}

/// The totals by which fields are sorted, for the lines of one axis.
pub(super) fn weights(
    layout: &PivotLayout,
    rows: bool,
    axes: [&Axis<'_>; 2],
    totals: &Totals,
) -> HashMap<Vec<PivotItem>, f64> {
    let (fields, others) = if rows {
        (&layout.rows, &layout.columns)
    } else {
        (&layout.columns, &layout.rows)
    };
    let mut result = HashMap::new();
    for (level, field) in fields.iter().enumerate() {
        let Some(by) = &field.by else { continue };
        let line: Vec<_> = others
            .iter()
            .map_while(|field| {
                let item = by.line.iter().find(|(key, _)| named(field, key));
                item.map(|(_, item)| item.clone())
            })
            .collect();
        let Some(other) = axes[1].id(&line) else {
            continue;
        };
        for path in axes[0].siblings(level + 1, |_| true) {
            let Some(own) = axes[0].id(&path) else {
                continue;
            };
            let key = if rows { (own, other) } else { (other, own) };
            let value = totals.get(&key).and_then(|v| v.get(by.measure as usize));
            let weight = match value {
                Some(Value::Number(n)) => *n,
                _ => 0.,
            };
            result.insert(path, weight);
        }
    }
    result
}
