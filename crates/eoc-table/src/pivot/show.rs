//! Values shown in relation to others of the report. The rules were measured with Excel 16.
use std::collections::HashMap;

use eoc_model::{
    CalculatedValue as Value, PivotBase, PivotFieldKey, PivotItem, PivotLayout, PivotShow,
};

use super::axis::Axis;

/// The keys of a line, from the outermost field inwards.
type Line = [PivotItem];

/// The ordinary values of a report with all its totals, whether it shows them or not.
pub(super) struct Shown<'a> {
    layout: &'a PivotLayout,
    rows: &'a Axis<'a>,
    columns: &'a Axis<'a>,
    values: &'a HashMap<(usize, usize), Vec<Value>>,
    /// Lines that differ only in the key of a base field, in the order shown.
    groups: HashMap<(bool, usize, Vec<PivotItem>), Vec<Vec<PivotItem>>>,
    /// Running sums or ordered values of one group, for a measure and a line of the other axis.
    series: HashMap<(usize, Vec<PivotItem>, Vec<PivotItem>), Vec<Value>>,
}

/// Where a base field lies.
struct Place {
    rows: bool,
    level: usize,
}

fn error(code: &str) -> Value {
    Value::Error(code.into())
}

/// A missing value counts as zero.
fn number(value: Option<&Value>) -> Result<f64, Value> {
    match value {
        None => Ok(0.),
        Some(Value::Number(n)) => Ok(*n),
        Some(other) => Err(other.clone()),
    }
}

fn finite(n: f64) -> Value {
    if n.is_finite() {
        Value::Number(n)
    } else {
        error("#NUM!")
    }
}

/// A share of a total of the report.
fn share(value: Option<&Value>, whole: Option<&Value>) -> Result<Value, Value> {
    let whole = number(whole)?;
    if whole == 0. {
        return Err(error("#DIV/0!"));
    }
    Ok(finite(number(value)? / whole))
}

/// A share of the group above.
fn part(value: Option<&Value>, whole: Option<&Value>) -> Result<Value, Value> {
    match whole {
        Some(Value::Number(whole)) if *whole != 0. => Ok(finite(number(value)? / whole)),
        _ => Ok(Value::Blank),
    }
}

/// A value in relation to the one of its base line.
fn relation(value: Option<&Value>, base: Option<&Value>, less: bool) -> Result<Value, Value> {
    let Some(value) = value else {
        return Err(error("#NULL!"));
    };
    if matches!(base, Some(Value::Error(_))) {
        return Ok(Value::Blank);
    }
    let value = number(Some(value))?;
    let Some(base) = base else {
        return Ok(Value::Blank);
    };
    let base = number(Some(base))?;
    if base == 0. {
        return Err(error("#DIV/0!"));
    }
    let change = if less { value - base } else { value };
    Ok(finite(change / base))
}

impl<'a> Shown<'a> {
    pub fn new(
        layout: &'a PivotLayout,
        rows: &'a Axis<'a>,
        columns: &'a Axis<'a>,
        values: &'a HashMap<(usize, usize), Vec<Value>>,
    ) -> Self {
        Self {
            layout,
            rows,
            columns,
            values,
            groups: HashMap::new(),
            series: HashMap::new(),
        }
    }

    fn value(&self, row: &Line, column: &Line, measure: usize) -> Option<&'a Value> {
        let key = (self.rows.id(row)?, self.columns.id(column)?);
        let value = self.values.get(&key)?.get(measure)?;
        (*value != Value::Blank).then_some(value)
    }

    fn place(&self, key: &PivotFieldKey) -> Option<Place> {
        let layout = self.layout;
        [(true, &layout.rows), (false, &layout.columns)]
            .into_iter()
            .find_map(|(rows, fields)| {
                let level = fields.iter().position(|field| {
                    field.field == key.field && field.name() == key.name.as_deref()
                })?;
                Some(Place { rows, level })
            })
    }

    /// The value a report shows for a measure in one of its cells.
    pub fn cell(&mut self, show: &PivotShow, measure: usize, row: &Line, column: &Line) -> Value {
        self.compute(show, measure, row, column)
            .unwrap_or_else(|error| error)
    }

    /// The share of a chosen subtotal, given by its number. Its whole keeps the function of the value.
    pub fn chosen(&self, show: &PivotShow, measure: usize, row: usize, column: &Line) -> Value {
        let whole = match show {
            PivotShow::PercentOfColumn => self.value(&[], column, measure),
            _ => self.value(&[], &[], measure),
        };
        let own = self.columns.id(column);
        let own = own.and_then(|column| self.values.get(&(row, column))?.get(measure));
        let own = own.filter(|value| **value != Value::Blank);
        share(own, whole).unwrap_or_else(|error| error)
    }

    fn compute(
        &mut self,
        show: &PivotShow,
        measure: usize,
        row: &Line,
        column: &Line,
    ) -> Result<Value, Value> {
        let own = self.value(row, column, measure);
        let all: &Line = &[];
        // The outermost lines belong to the total, which is its own parent.
        let parent = |path: &Line| path.len().saturating_sub(1);
        match show {
            PivotShow::PercentOfRow => share(own, self.value(row, all, measure)),
            PivotShow::PercentOfColumn => share(own, self.value(all, column, measure)),
            PivotShow::PercentOfTotal => share(own, self.value(all, all, measure)),
            PivotShow::Index => {
                let total = number(self.value(all, all, measure))?;
                let across = number(self.value(row, all, measure))?;
                let down = number(self.value(all, column, measure))?;
                if across * down == 0. {
                    return Err(error("#DIV/0!"));
                }
                Ok(finite(number(own)? * total / (across * down)))
            }
            PivotShow::PercentOfParentRow => {
                part(own, self.value(&row[..parent(row)], column, measure))
            }
            PivotShow::PercentOfParentColumn if self.layout.columns.is_empty() => Ok(Value::Blank),
            PivotShow::PercentOfParentColumn => {
                part(own, self.value(row, &column[..parent(column)], measure))
            }
            PivotShow::PercentOfParent(key) => {
                let Some(Place { rows, level }) = self.place(key) else {
                    return Err(error("#N/A"));
                };
                let path = if rows { row } else { column };
                if path.len() <= level {
                    return Ok(Value::Blank);
                }
                let above = &path[..=level];
                let whole = if rows {
                    self.value(above, column, measure)
                } else {
                    self.value(row, above, measure)
                };
                part(own, whole)
            }
            PivotShow::Running(key) | PivotShow::PercentOfRunning(key) => {
                let whole = matches!(show, PivotShow::PercentOfRunning(_));
                self.running(key, whole, measure, row, column)
            }
            PivotShow::RankAscending(key) => self.rank(key, false, measure, row, column),
            PivotShow::RankDescending(key) => self.rank(key, true, measure, row, column),
            PivotShow::Difference(key, base)
            | PivotShow::PercentOf(key, base)
            | PivotShow::PercentDifference(key, base) => {
                self.compared(show, (key, base), measure, row, column)
            }
        }
    }

    /// Whether a line that ends before the base field does so because its item is closed.
    fn shut(path: &Line, axis: &Axis<'_>) -> bool {
        !path.is_empty() && axis.leaf(path)
    }

    fn group(&mut self, place: &Place, path: &Line) -> &[Vec<PivotItem>] {
        let Place { rows, level } = *place;
        let mut key = path.to_vec();
        key.remove(level);
        let axis = if rows { self.rows } else { self.columns };
        self.groups
            .entry((rows, level, key))
            .or_insert_with_key(|(_, _, rest)| {
                axis.siblings(path.len(), |line| {
                    line[..level] == rest[..level] && line[level + 1..] == rest[level..]
                })
            })
    }

    /// The values of a group across one line of the other axis.
    fn across(
        &mut self,
        place: &Place,
        measure: usize,
        row: &Line,
        column: &Line,
    ) -> Vec<Option<&'a Value>> {
        let lines = self
            .group(place, if place.rows { row } else { column })
            .to_vec();
        lines
            .iter()
            .map(|line| {
                if place.rows {
                    self.value(line, column, measure)
                } else {
                    self.value(row, line, measure)
                }
            })
            .collect()
    }

    fn series(
        &mut self,
        place: &Place,
        measure: usize,
        row: &Line,
        column: &Line,
        make: impl Fn(&[Option<&Value>]) -> Vec<Value>,
    ) -> &[Value] {
        let (path, other) = if place.rows {
            (row, column)
        } else {
            (column, row)
        };
        let mut rest = path.to_vec();
        rest.remove(place.level);
        let key = (measure, rest, other.to_vec());
        if !self.series.contains_key(&key) {
            let values = self.across(place, measure, row, column);
            self.series.insert(key.clone(), make(&values));
        }
        &self.series[&key]
    }

    fn running(
        &mut self,
        key: &PivotFieldKey,
        whole: bool,
        measure: usize,
        row: &Line,
        column: &Line,
    ) -> Result<Value, Value> {
        let Some(place) = self.place(key) else {
            return Err(error("#N/A"));
        };
        let (path, axis) = if place.rows {
            (row, self.rows)
        } else {
            (column, self.columns)
        };
        if path.len() <= place.level {
            return if Self::shut(path, axis) {
                Err(error("#N/A"))
            } else {
                Ok(Value::Blank)
            };
        }
        let at = self
            .group(&place, path)
            .iter()
            .position(|line| line == path);
        let at = at.ok_or_else(|| error("#N/A"))?;
        let sums = self.series(&place, measure, row, column, |values| {
            values
                .iter()
                .scan(Ok(0.), |sum, value| {
                    if let Ok(before) = sum {
                        *sum = number(*value).map(|n| *before + n);
                    }
                    Some(sum.clone().map_or_else(|error| error, finite))
                })
                .collect()
        });
        if whole {
            part(sums.get(at), sums.last())
        } else {
            Ok(sums[at].clone())
        }
    }

    fn rank(
        &mut self,
        key: &PivotFieldKey,
        descending: bool,
        measure: usize,
        row: &Line,
        column: &Line,
    ) -> Result<Value, Value> {
        let Some(place) = self.place(key) else {
            return Err(error("#N/A"));
        };
        let path = if place.rows { row } else { column };
        let Some(own) = self.value(row, column, measure) else {
            return Ok(Value::Blank);
        };
        if path.len() <= place.level {
            return Ok(Value::Blank);
        }
        let own = number(Some(own))?;
        // Equal values share a rank, and the next one follows without a gap.
        let ranks = self.series(&place, measure, row, column, |values| {
            let mut ranks: Vec<_> = values
                .iter()
                .filter_map(|value| number(Some((*value)?)).ok())
                .collect();
            ranks.sort_by(f64::total_cmp);
            ranks.dedup();
            ranks.into_iter().map(Value::Number).collect()
        });
        let before = |other: &&Value| match other {
            Value::Number(n) if descending => *n > own,
            Value::Number(n) => *n < own,
            _ => false,
        };
        let below = ranks.iter().filter(before).count();
        Ok(Value::Number(below as f64 + 1.))
    }

    fn compared(
        &mut self,
        show: &PivotShow,
        (key, base): (&PivotFieldKey, &PivotBase),
        measure: usize,
        row: &Line,
        column: &Line,
    ) -> Result<Value, Value> {
        let Some(place) = self.place(key) else {
            return Err(error("#N/A"));
        };
        let (path, axis) = if place.rows {
            (row, self.rows)
        } else {
            (column, self.columns)
        };
        if let PivotBase::Item(item) = base
            && !axis.shows(place.level, item)
        {
            return Err(error("#N/A"));
        }
        if path.len() <= place.level {
            return if Self::shut(path, axis) {
                Err(error("#N/A"))
            } else {
                Ok(Value::Blank)
            };
        }
        let other = match base {
            PivotBase::Item(item) => {
                let mut other = path.to_vec();
                other[place.level] = item.clone();
                if axis.id(&other).is_none() {
                    return Err(error("#N/A"));
                }
                (other != path).then_some(other)
            }
            PivotBase::Previous | PivotBase::Next => {
                let lines = self.group(&place, path);
                let at = lines.iter().position(|line| line == path);
                let at = at.ok_or_else(|| error("#N/A"))?;
                let beside = if *base == PivotBase::Previous {
                    at.checked_sub(1)
                } else {
                    Some(at + 1)
                };
                beside.and_then(|at| lines.get(at)).cloned()
            }
        };
        let own = self.value(row, column, measure);
        let Some(other) = other else {
            // The base line itself.
            return match (show, own) {
                (PivotShow::PercentOf(..), Some(Value::Number(_))) => relation(own, own, false),
                _ => Ok(Value::Blank),
            };
        };
        let base = if place.rows {
            self.value(&other, column, measure)
        } else {
            self.value(row, &other, measure)
        };
        match show {
            PivotShow::Difference(..) => Ok(finite(number(own)? - number(base)?)),
            PivotShow::PercentOf(..) => relation(own, base, false),
            _ => relation(own, base, true),
        }
    }
}
