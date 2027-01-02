use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use eoc_model::{
    CalculatedValue, PivotCache, PivotField, PivotForm, PivotFunction, PivotGroup, PivotItem,
    PivotPeriod, PivotSort, collation,
};

use super::grouping::Grouping;
use super::{AxisItem, Error, ItemKind, Result, charge};
use crate::format::DateSystem;

pub(super) struct Field<'a> {
    index: usize,
    include: Option<HashSet<&'a PivotItem>>,
    closed: HashSet<&'a PivotItem>,
    subtotal: bool,
    /// Chosen functions in the order shown.
    totals: Vec<PivotFunction>,
    group: Group<'a>,
    rank: Rank<'a>,
}

struct Rank<'a> {
    descending: bool,
    /// Totals decide before the keys do.
    weighed: bool,
    order: HashMap<&'a PivotItem, usize>,
    /// Places of group labels by their limits.
    places: HashMap<PivotItem, usize>,
    /// Items sort by the label that they show.
    captions: HashMap<&'a PivotItem, PivotItem>,
}

impl<'a> Rank<'a> {
    fn new(field: &'a PivotField, labels: &[PivotItem]) -> Self {
        Self {
            descending: field.sort == PivotSort::Descending,
            weighed: field.by.is_some() && field.sort != PivotSort::Manual,
            order: field.order.iter().zip(0..).collect(),
            places: if field.sort != PivotSort::Manual && sorts_as_text(field) {
                HashMap::new()
            } else {
                labels.iter().cloned().zip(0..).collect()
            },
            captions: field
                .captions
                .iter()
                .filter_map(|(item, caption)| Some((item, text(caption.clone()).ok()?)))
                .collect(),
        }
    }

    fn natural(&self, a: &PivotItem, b: &PivotItem) -> Ordering {
        match (self.places.get(a), self.places.get(b)) {
            (Some(a), Some(b)) => a.cmp(b),
            _ => {
                let shown = |item| self.captions.get(item).unwrap_or(item);
                let (a, b) = (shown(a), shown(b));
                match (a.text(), b.text()) {
                    (Some(x), Some(y)) => collation::compare(x, y).then_with(|| a.cmp(b)),
                    _ => a.cmp(b),
                }
            }
        }
    }

    // Keys without a stored place follow the stored ones. Blanks close their part either way.
    fn compare(&self, a: &PivotItem, b: &PivotItem) -> Ordering {
        match (self.order.get(a), self.order.get(b)) {
            (Some(a), Some(b)) => a.cmp(b),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) if self.descending && !a.is_blank() && !b.is_blank() => self.natural(b, a),
            (None, None) => self.natural(a, b),
        }
    }

    fn paths(
        ranks: &[&Self],
        weights: &HashMap<Vec<PivotItem>, f64>,
        a: &[PivotItem],
        b: &[PivotItem],
    ) -> Ordering {
        ranks
            .iter()
            .zip(a.iter().zip(b))
            .enumerate()
            .map(|(level, (rank, (one, two)))| {
                if rank.weighed && one != two {
                    let weight = |path: &[PivotItem]| weights.get(&path[..=level]).copied();
                    let order = weight(a).unwrap_or(0.).total_cmp(&weight(b).unwrap_or(0.));
                    let order = if rank.descending {
                        order.reverse()
                    } else {
                        order
                    };
                    return order.then_with(|| rank.compare(one, two));
                }
                rank.compare(one, two)
            })
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    }
}

/// Excel sorts the labels of months, quarters and years by their meaning, and these as any text.
fn sorts_as_text(field: &PivotField) -> bool {
    matches!(
        field.group,
        Some(
            PivotGroup::Numbers { .. }
                | PivotGroup::Date {
                    period: PivotPeriod::Day,
                    ..
                }
        )
    )
}

/// Puts the keys of a field into the order the report shows them. Group labels come in the order of their limits.
pub fn arrange_keys(field: &PivotField, keys: &mut [PivotItem]) {
    let rank = Rank::new(field, if field.labelled() { keys } else { &[] });
    keys.sort_by(|a, b| rank.compare(a, b));
}

enum Group<'a> {
    Raw,
    Items(HashMap<&'a PivotItem, PivotItem>),
    Labels(HashMap<&'a PivotItem, PivotItem>),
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
    pub fn new(
        field: &'a PivotField,
        values: impl Iterator<Item = &'a PivotItem> + Clone,
    ) -> Result<Self> {
        let mut labels = Vec::new();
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
            Some(_) if field.labelled() => {
                let grouping = Grouping::new(field, values.clone())?;
                let keys = grouping.keys(values).ok_or(Error::Grouping(field.field))?;
                labels = grouping.labels;
                Group::Labels(keys)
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
            closed: field.closed.iter().collect(),
            subtotal: field.subtotal,
            totals: PivotFunction::SUBTOTALS
                .into_iter()
                .filter(|own| field.totals.contains(own))
                .collect(),
            group,
            rank: Rank::new(field, &labels),
        })
    }

    /// What a selection names: the label of a labelled group, else the value itself.
    fn selected<'b>(&'b self, value: &'b PivotItem) -> &'b PivotItem {
        match &self.group {
            Group::Labels(labels) => labels.get(value).unwrap_or(value),
            _ => value,
        }
    }

    pub fn key(&self, value: &PivotItem) -> Result<PivotItem> {
        if value.is_blank() && !matches!(self.group, Group::Items(_) | Group::Labels(_)) {
            return Ok(value.clone());
        }
        let bad = Error::Grouping(self.index as u32);
        match &self.group {
            Group::Raw => Ok(value.clone()),
            Group::Items(items) | Group::Labels(items) => {
                Ok(items.get(value).unwrap_or(value).clone())
            }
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
                    // Parts of a day have no number without the labels of a file.
                    PivotPeriod::Hour | PivotPeriod::Minute | PivotPeriod::Second => {
                        return Err(bad);
                    }
                };
                Ok(PivotItem::number(f64::from(number))?)
            }
        }
    }
}

/// Resolve cache members to their displayed group keys without applying a page filter.
pub fn grouped_items(field: &PivotField, values: &[PivotItem]) -> Result<Vec<PivotItem>> {
    let field = Field::new(field, values.iter())?;
    values.iter().map(|value| field.key(value)).collect()
}

/// Prefixes identify subtotal buckets without materializing every possible field combination.
pub(super) struct Axis<'a> {
    fields: Vec<Field<'a>>,
    all: bool,
    /// Every total is calculated, also those the report does not show.
    every: bool,
    ids: HashMap<Vec<PivotItem>, usize>,
    /// The first total of each item whose field has chosen functions. The others follow it.
    chosen: HashMap<Vec<PivotItem>, usize>,
    /// The same for the innermost field, over all items outside it.
    across: HashMap<PivotItem, usize>,
    /// An item outside the innermost field is closed. Excel leaves out the totals above then.
    shut: bool,
    /// The chosen function of each total.
    functions: Vec<Option<PivotFunction>>,
    path: Vec<PivotItem>,
    pub selected: Vec<usize>,
    /// Items that a filter of values leaves out.
    hidden: HashSet<Vec<PivotItem>>,
    weights: HashMap<Vec<PivotItem>, f64>,
}

impl<'a> Axis<'a> {
    pub fn new(
        fields: &'a [PivotField],
        cache: &'a PivotCache,
        grand: bool,
        every: bool,
    ) -> Result<Self> {
        let mut ids = HashMap::new();
        let mut functions = Vec::new();
        let all = grand || fields.is_empty();
        if all || every {
            ids.insert(Vec::new(), 0);
            functions.push(None);
        }
        Ok(Self {
            fields: fields
                .iter()
                .map(|field| Field::new(field, cache.column(field.field)))
                .collect::<Result<_>>()?,
            all,
            every,
            ids,
            chosen: HashMap::new(),
            across: HashMap::new(),
            shut: false,
            functions,
            path: Vec::with_capacity(fields.len()),
            selected: Vec::with_capacity(fields.len() + 1),
            hidden: HashSet::new(),
            weights: HashMap::new(),
        })
    }

    pub fn includes(&self, record: &[PivotItem]) -> bool {
        self.fields.iter().all(|f| {
            f.include
                .as_ref()
                .is_none_or(|items| items.contains(f.selected(&record[f.index])))
        })
    }

    pub fn hide(&mut self, hidden: HashSet<Vec<PivotItem>>) {
        self.hidden = hidden;
    }

    pub fn weigh(&mut self, weights: HashMap<Vec<PivotItem>, f64>) {
        self.weights = weights;
    }

    pub fn hides(&self, record: &[PivotItem]) -> Result<bool> {
        if self.hidden.is_empty() {
            return Ok(false);
        }
        let mut path = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            path.push(field.key(&record[field.index])?);
            if self.hidden.contains(&path) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn classify(&mut self, record: &[PivotItem], budget: &mut usize) -> Result<()> {
        self.selected.clear();
        if self.all || self.every {
            self.selected.push(0);
        }
        self.path.clear();
        for field in &self.fields {
            let key = field.key(&record[field.index])?;
            let leaf = self.path.len() + 1 == self.fields.len() || field.closed.contains(&key);
            self.path.push(key);
            if field.subtotal && !field.totals.is_empty() && !leaf {
                let first = if let Some(&first) = self.chosen.get(self.path.as_slice()) {
                    first
                } else {
                    let count = field.totals.len();
                    charge(budget, 128 + 16 * count + size_of_val(self.path.as_slice()))?;
                    let first = self.functions.len();
                    self.functions
                        .extend(field.totals.iter().copied().map(Some));
                    self.chosen.insert(self.path.clone(), first);
                    first
                };
                self.selected.extend(first..first + field.totals.len());
            }
            if field.subtotal && field.totals.is_empty() || leaf || self.every {
                let id = if let Some(&id) = self.ids.get(self.path.as_slice()) {
                    id
                } else {
                    charge(budget, 128 + size_of_val(self.path.as_slice()))?;
                    let id = self.functions.len();
                    self.functions.push(None);
                    self.ids.insert(self.path.clone(), id);
                    id
                };
                self.selected.push(id);
            }
            if leaf {
                break;
            }
        }
        self.shut |= self.path.len() < self.fields.len();
        if let [_, .., last] = self.fields.as_slice()
            && !last.totals.is_empty()
            && !self.shut
        {
            let key = last.key(&record[last.index])?;
            let first = if let Some(&first) = self.across.get(&key) {
                first
            } else {
                charge(budget, 128 + 16 * last.totals.len())?;
                let first = self.functions.len();
                self.functions.extend(last.totals.iter().copied().map(Some));
                self.across.insert(key, first);
                first
            };
            self.selected.extend(first..first + last.totals.len());
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.functions.len()
    }

    pub fn functions(&self) -> &[Option<PivotFunction>] {
        &self.functions
    }

    /// The total that a line with a chosen function shows.
    pub fn total(&self, item: &AxisItem) -> Option<usize> {
        let function = item.function?;
        let (first, totals) = if item.kind == ItemKind::Across {
            (
                self.across.get(item.path.first()?)?,
                &self.fields.last()?.totals,
            )
        } else {
            let level = item.path.len().checked_sub(1)?;
            (self.chosen.get(&item.path)?, &self.fields[level].totals)
        };
        Some(first + totals.iter().position(|own| *own == function)?)
    }

    /// Whether each total belongs to an innermost line. Those of closed items do.
    pub fn innermost(&self) -> Vec<bool> {
        let mut inner = vec![false; self.functions.len()];
        for (path, id) in &self.ids {
            inner[*id] = self.leaf(path);
        }
        inner
    }

    /// The innermost lines, and those of closed items.
    pub fn leaf(&self, path: &[PivotItem]) -> bool {
        path.len() == self.fields.len()
            || path
                .last()
                .is_some_and(|key| self.fields[path.len() - 1].closed.contains(key))
    }

    pub fn id(&self, path: &[PivotItem]) -> Option<usize> {
        self.ids.get(path).copied()
    }

    /// Whether any line has this key at a level.
    pub fn shows(&self, level: usize, key: &PivotItem) -> bool {
        self.ids.keys().any(|path| path.get(level) == Some(key))
    }

    /// The lines of one length that pass a test, in the order shown.
    pub fn siblings(
        &self,
        length: usize,
        test: impl Fn(&[PivotItem]) -> bool,
    ) -> Vec<Vec<PivotItem>> {
        let ranks: Vec<_> = self.fields.iter().map(|f| &f.rank).collect();
        let lines = self.ids.keys();
        let mut lines: Vec<_> = lines
            .filter(|path| path.len() == length && test(path))
            .cloned()
            .collect();
        lines.sort_unstable_by(|a, b| Rank::paths(&ranks, &self.weights, a, b));
        lines
    }

    /// The lines and the place of each total among them. A total that is not shown has none.
    pub fn finish(self) -> (Vec<AxisItem>, Vec<Option<usize>>) {
        let mut ordered: Vec<_> = self.ids.into_iter().collect();
        let ranks: Vec<_> = self.fields.iter().map(|f| &f.rank).collect();
        ordered.sort_unstable_by(|(a, _), (b, _)| {
            Rank::paths(&ranks, &self.weights, a, b).then_with(|| b.len().cmp(&a.len()))
        });
        let mut index = vec![None; ordered.len()];
        let items = ordered
            .into_iter()
            .enumerate()
            .map(|(i, (path, id))| {
                index[id] = Some(i);
                let kind = if path.len() == self.fields.len() {
                    ItemKind::Detail
                } else if path.is_empty() {
                    ItemKind::GrandTotal
                } else {
                    ItemKind::Subtotal
                };
                AxisItem {
                    kind,
                    path,
                    value: None,
                    function: None,
                }
            })
            .collect();
        (items, index)
    }

    /// The lines of a report layout. Only row fields have headings of their own.
    pub fn lines(&self, fields: &[PivotField], rows: bool) -> (Vec<AxisItem>, Vec<Option<usize>>) {
        let depth = self.fields.len();
        let headed = |level: usize| rows && fields[level].form != PivotForm::Tabular;
        let on_top = |level: usize| {
            headed(level) && fields[level].subtotal_top && self.fields[level].totals.len() < 2
        };
        let ranks: Vec<_> = self.fields.iter().map(|f| &f.rank).collect();
        let mut leaves: Vec<_> = self.ids.keys().filter(|path| self.leaf(path)).collect();
        leaves.sort_unstable_by(|a, b| Rank::paths(&ranks, &self.weights, a, b));
        let mut index = vec![None; self.functions.len()];
        let mut items = Vec::new();
        let mut push = |kind: ItemKind, path: &[PivotItem], function: Option<PivotFunction>| {
            let item = AxisItem {
                kind,
                path: path.to_vec(),
                value: None,
                function,
            };
            // A heading without a subtotal stays empty.
            let level = path.len().saturating_sub(1);
            let empty = kind == ItemKind::Heading && !(fields[level].subtotal && on_top(level));
            let id = match function {
                Some(_) => self.total(&item),
                None => self.ids.get(path).copied(),
            };
            if let Some(id) = id.filter(|_| !empty) {
                index[id] = Some(items.len());
            }
            items.push(item);
        };
        let mut open: &[PivotItem] = &[];
        for leaf in leaves.into_iter().map(Some).chain([None]) {
            let next = leaf.map_or(&[][..], |leaf| &leaf[..leaf.len().saturating_sub(1)]);
            let shared = open.iter().zip(next).take_while(|(a, b)| a == b).count();
            for level in (shared..open.len()).rev() {
                let totals = &self.fields[level].totals;
                if !fields[level].subtotal || on_top(level) {
                    continue;
                }
                if totals.is_empty() {
                    push(ItemKind::Subtotal, &open[..=level], None);
                }
                for &function in totals {
                    push(ItemKind::Subtotal, &open[..=level], Some(function));
                }
            }
            let Some(leaf) = leaf else { break };
            for level in (shared..next.len()).filter(|&level| headed(level)) {
                let function = match self.fields[level].totals.as_slice() {
                    [only] if fields[level].subtotal && on_top(level) => Some(*only),
                    _ => None,
                };
                push(ItemKind::Heading, &leaf[..=level], function);
            }
            push(ItemKind::Detail, leaf, None);
            open = next;
        }
        if let Some(last) = self.fields.last().filter(|_| !self.shut) {
            let mut keys: Vec<_> = self.across.keys().collect();
            let one = std::slice::from_ref::<PivotItem>;
            keys.sort_unstable_by(|a, b| {
                Rank::paths(&[&last.rank], &HashMap::new(), one(a), one(b))
            });
            for key in keys {
                for &function in &last.totals {
                    push(ItemKind::Across, std::slice::from_ref(key), Some(function));
                }
            }
        }
        if self.all && depth > 0 {
            push(ItemKind::GrandTotal, &[], None);
        }
        (items, index)
    }
}
