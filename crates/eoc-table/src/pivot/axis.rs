use std::collections::{HashMap, HashSet};

use eoc_model::{CalculatedValue, PivotField, PivotGroup, PivotItem, PivotPeriod};

use super::{AxisItem, Error, ItemKind, Result, charge};
use crate::format::DateSystem;

struct Field<'a> {
    index: usize,
    include: Option<HashSet<&'a PivotItem>>,
    subtotal: bool,
    group: Group<'a>,
}

enum Group<'a> {
    Raw,
    Items(HashMap<&'a PivotItem, PivotItem>),
    Numbers {
        start: f64,
        end: f64,
        step: f64,
        below: PivotItem,
        above: PivotItem,
    },
    Date(PivotPeriod, DateSystem),
}

fn text(s: String) -> Result<PivotItem> {
    Ok(PivotItem::try_from(CalculatedValue::Text(s))?)
}

fn quotient(n: f64, step: f64) -> f64 {
    let ratio = n / step;
    let nearest = ratio.round();
    if (ratio - nearest).abs() <= 4. * f64::EPSILON * ratio.abs() {
        nearest
    } else {
        ratio
    }
}

impl<'a> Field<'a> {
    fn new(field: &'a PivotField) -> Result<Self> {
        let group = match &field.group {
            None => Group::Raw,
            Some(PivotGroup::Items(groups)) => {
                let mut mapped = HashMap::new();
                for (caption, items) in groups {
                    let label = text(caption.clone())?;
                    mapped.extend(items.iter().map(|item| (item, label.clone())));
                }
                Group::Items(mapped)
            }
            Some(PivotGroup::Numbers { start, end, step }) => {
                let numeric =
                    |item: &PivotItem| item.as_number().ok_or(Error::Grouping(field.field));
                let (start, end, step) = (numeric(start)?, numeric(end)?, numeric(step)?);
                Group::Numbers {
                    start,
                    end,
                    step,
                    below: text(format!("<{start}"))?,
                    above: text(format!(">{end}"))?,
                }
            }
            Some(PivotGroup::Date { period, excel1904 }) => Group::Date(
                *period,
                if *excel1904 {
                    DateSystem::Excel1904
                } else {
                    DateSystem::Excel1900
                },
            ),
        };
        Ok(Self {
            index: field.field as usize,
            include: field.include.as_ref().map(|items| items.iter().collect()),
            subtotal: field.subtotal,
            group,
        })
    }

    fn key(&self, value: &PivotItem) -> Result<PivotItem> {
        if value.is_blank() && !matches!(self.group, Group::Items(_)) {
            return Ok(value.clone());
        }
        let bad = Error::Grouping(self.index as u32);
        match &self.group {
            Group::Raw => Ok(value.clone()),
            Group::Items(items) => Ok(items.get(value).unwrap_or(value).clone()),
            &Group::Numbers {
                start,
                end,
                step,
                ref below,
                ref above,
            } => {
                let n = value.as_number().ok_or(bad)?;
                if n < start {
                    Ok(below.clone())
                } else if n > end {
                    Ok(above.clone())
                } else {
                    // The upper extent belongs to the last interval.
                    let last = quotient(end - start, step).ceil() - 1.;
                    let index = quotient(n - start, step).floor().min(last);
                    Ok(PivotItem::number(index.mul_add(step, start))?)
                }
            }
            Group::Date(period, system) => {
                let serial = value.as_number().ok_or(bad)?.floor();
                let (year, month, _) = system.date(serial as i64).map_err(|_| bad)?;
                let number = match period {
                    PivotPeriod::Year => year,
                    PivotPeriod::Quarter => i32::from((month - 1) / 3 + 1),
                    PivotPeriod::Month => i32::from(month),
                    PivotPeriod::Day => return Ok(PivotItem::number(serial)?),
                };
                Ok(PivotItem::number(f64::from(number))?)
            }
        }
    }
}

/// Resolve cache members to their displayed group keys without applying a page filter.
pub fn grouped_items(field: &PivotField, values: &[PivotItem]) -> Result<Vec<PivotItem>> {
    let field = Field::new(field)?;
    values.iter().map(|value| field.key(value)).collect()
}

/// Prefixes identify subtotal buckets without materializing every possible field combination.
pub(super) struct Axis<'a> {
    fields: Vec<Field<'a>>,
    all: bool,
    ids: HashMap<Vec<PivotItem>, usize>,
    path: Vec<PivotItem>,
    pub selected: Vec<usize>,
}

impl<'a> Axis<'a> {
    pub fn new(fields: &'a [PivotField], grand: bool) -> Result<Self> {
        let mut ids = HashMap::new();
        let all = grand || fields.is_empty();
        if all {
            ids.insert(Vec::new(), 0);
        }
        Ok(Self {
            fields: fields.iter().map(Field::new).collect::<Result<_>>()?,
            all,
            ids,
            path: Vec::with_capacity(fields.len()),
            selected: Vec::with_capacity(fields.len() + 1),
        })
    }

    pub fn includes(&self, record: &[PivotItem]) -> bool {
        self.fields.iter().all(|f| {
            f.include
                .as_ref()
                .is_none_or(|items| items.contains(&record[f.index]))
        })
    }

    pub fn classify(&mut self, record: &[PivotItem], budget: &mut usize) -> Result<()> {
        self.selected.clear();
        if self.all {
            self.selected.push(0);
        }
        self.path.clear();
        for field in &self.fields {
            self.path.push(field.key(&record[field.index])?);
            if field.subtotal || self.path.len() == self.fields.len() {
                let id = if let Some(&id) = self.ids.get(self.path.as_slice()) {
                    id
                } else {
                    charge(budget, 128 + size_of_val(self.path.as_slice()))?;
                    let id = self.ids.len();
                    self.ids.insert(self.path.clone(), id);
                    id
                };
                self.selected.push(id);
            }
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn finish(self) -> (Vec<AxisItem>, Vec<usize>) {
        let mut ordered: Vec<_> = self.ids.into_iter().collect();
        ordered.sort_unstable_by(|(a, _), (b, _)| {
            let common = a.len().min(b.len());
            a[..common]
                .cmp(&b[..common])
                .then_with(|| b.len().cmp(&a.len()))
        });
        let mut index = vec![0; ordered.len()];
        let items = ordered
            .into_iter()
            .enumerate()
            .map(|(i, (path, id))| {
                index[id] = i;
                let kind = if path.len() == self.fields.len() {
                    ItemKind::Detail
                } else if path.is_empty() {
                    ItemKind::GrandTotal
                } else {
                    ItemKind::Subtotal
                };
                AxisItem { kind, path }
            })
            .collect();
        (items, index)
    }
}
