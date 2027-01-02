//! Group labels as Excel writes them. The words and the date pattern come from the file, in its author's language.
use std::collections::{HashMap, HashSet};

use eoc_model::{
    CalculatedValue, PivotCache, PivotField, PivotFieldKey, PivotGroup, PivotItem, PivotLayout,
    PivotPeriod, PivotTexts,
};

use super::{Error, Result};
use crate::format::DateSystem;

/// Groups beyond this number cannot be stored in a workbook.
const MOST: f64 = 1_048_574.;

/// All labels of a group in their order, from the one below the limits to the one above them.
pub struct Grouping {
    pub labels: Vec<PivotItem>,
    /// The limits in use. Automatic ones follow the values.
    pub first: f64,
    pub last: f64,
    kind: Kind,
}

enum Kind {
    /// Equal steps from a start, in whole days or in numbers.
    Steps {
        start: f64,
        step: f64,
        days: bool,
    },
    Period(PivotPeriod, DateSystem, i32),
}

fn text(label: String) -> Result<PivotItem> {
    Ok(PivotItem::try_from(CalculatedValue::Text(label))?)
}

/// Writes a day with a pattern of the letters y, m and d, such as m/d/yyyy.
fn day(pattern: &str, serial: f64, system: DateSystem) -> Option<String> {
    let (year, month, day) = system.date(serial.floor() as i64).ok()?;
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(letter) = rest.chars().next() {
        let length = rest.chars().take_while(|&c| c == letter).count();
        match letter {
            'y' if length == 2 => out.push_str(&format!("{:02}", year.rem_euclid(100))),
            'y' => out.push_str(&format!("{year:04}")),
            'm' => out.push_str(&format!("{month:0length$}")),
            'd' => out.push_str(&format!("{day:0length$}")),
            other => out.extend(std::iter::repeat_n(other, length)),
        }
        rest = &rest[length * letter.len_utf8()..];
    }
    Some(out)
}

/// The pattern that writes each of these days as its text. None when no order of the parts fits all.
pub fn date_pattern(samples: &[(f64, &str)], system: DateSystem) -> Option<String> {
    let (_, sample) = samples.first()?;
    let mut parts: Vec<(bool, &str)> = Vec::new();
    let mut rest = *sample;
    while let Some(c) = rest.chars().next() {
        let digits = c.is_ascii_digit();
        let end = rest
            .find(|c: char| c.is_ascii_digit() != digits)
            .unwrap_or(rest.len());
        parts.push((digits, &rest[..end]));
        rest = &rest[end..];
    }
    // Letters of the pattern itself cannot stand between the numbers.
    if parts.iter().filter(|(digits, _)| *digits).count() != 3
        || parts.iter().any(|(d, s)| !d && s.contains(['y', 'm', 'd']))
    {
        return None;
    }
    let orders = ["mdy", "dmy", "ymd", "ydm", "myd", "dym"];
    let widths = [1, 2];
    orders
        .into_iter()
        .flat_map(|order| widths.map(|m| (order, m)))
        .flat_map(|(order, m)| widths.map(|d| (order, m, d)))
        .flat_map(|(order, m, d)| [4, 2].map(|y| (order, m, d, y)))
        .find_map(|(order, m, d, y)| {
            let mut letters = order.chars();
            let pattern: String = parts
                .iter()
                .map(|&(digits, separator)| {
                    if !digits {
                        return Some(separator.to_owned());
                    }
                    let letter = letters.next()?;
                    let width = match letter {
                        'm' => m,
                        'd' => d,
                        _ => y,
                    };
                    Some(letter.to_string().repeat(width))
                })
                .collect::<Option<_>>()?;
            samples
                .iter()
                .all(|&(serial, text)| day(&pattern, serial, system).as_deref() == Some(text))
                .then_some(pattern)
        })
}

/// Words that label the parts of a period by position, or None when the labels follow from the dates.
pub fn word_count(period: PivotPeriod, days: u32) -> Option<usize> {
    match period {
        PivotPeriod::Year => None,
        PivotPeriod::Quarter => Some(4),
        PivotPeriod::Month => Some(12),
        PivotPeriod::Day if days > 1 => None,
        PivotPeriod::Day => Some(366),
        PivotPeriod::Hour => Some(24),
        PivotPeriod::Minute | PivotPeriod::Second => Some(60),
    }
}

// The days of a leap year, so that 29 February has a place of its own.
fn day_of_year(month: u8, day: u8) -> usize {
    const BEFORE: [usize; 12] = [0, 31, 60, 91, 121, 152, 182, 213, 244, 274, 305, 335];
    BEFORE[usize::from(month) - 1] + usize::from(day) - 1
}

impl Grouping {
    /// Fails when a value is not of the kind of the group. Excel dissolves such a group.
    pub fn new<'a>(
        field: &PivotField,
        values: impl Iterator<Item = &'a PivotItem>,
    ) -> Result<Self> {
        let bad = Error::Grouping(field.field);
        let texts = field.texts.as_ref().ok_or(bad)?;
        let mut range: Option<(f64, f64)> = None;
        let mut whole = true;
        for value in values {
            let n = value.as_number().ok_or(bad)?;
            whole &= n.fract() == 0.;
            range = Some(range.map_or((n, n), |(low, high)| (low.min(n), high.max(n))));
        }
        let (low, high) = range.ok_or(bad)?;
        let limit = |item: &Option<PivotItem>| item.as_ref().and_then(PivotItem::as_number);
        let first = limit(&texts.first).unwrap_or(low);
        match &field.group {
            Some(PivotGroup::Numbers { step, .. }) => {
                let step = step.as_number().ok_or(bad)?;
                let last = limit(&texts.last).unwrap_or(high);
                Self::numbers(first, last, step, whole).ok_or(bad)?
            }
            Some(PivotGroup::Date { period, excel1904 }) => {
                let system = if *excel1904 {
                    DateSystem::Excel1904
                } else {
                    DateSystem::Excel1900
                };
                let last = limit(&texts.last).unwrap_or(high.floor() + 1.);
                Self::dates(texts, *period, system, first, last).ok_or(bad)?
            }
            _ => Err(bad),
        }
    }

    /// The label of each value.
    pub fn keys<'a>(
        &self,
        values: impl Iterator<Item = &'a PivotItem>,
    ) -> Option<HashMap<&'a PivotItem, PivotItem>> {
        let mut keys = HashMap::new();
        for value in values {
            if !keys.contains_key(value) {
                keys.insert(value, self.labels[self.index(value)?].clone());
            }
        }
        Some(keys)
    }

    /// Groups of whole values end before the next one starts: 2-6, 7-12. Others share their edges.
    fn numbers(first: f64, last: f64, step: f64, whole: bool) -> Option<Result<Self>> {
        let ratio = (last - first) / step;
        let exact = (ratio - ratio.round()).abs() <= 4. * f64::EPSILON * ratio.abs();
        let count = if exact { ratio.round() } else { ratio.ceil() }.max(1.);
        if step.is_nan() || step <= 0. || last < first || count > MOST {
            return None;
        }
        let edge = |index: f64| index.mul_add(step, first);
        let whole = whole && first.fract() == 0. && step.fract() == 0. && last.fract() == 0.;
        let count = count as u32;
        let above = edge(f64::from(count));
        let mut labels = vec![format!("<{first}")];
        for index in 0..count {
            let low = edge(f64::from(index));
            let high = edge(f64::from(index + 1));
            let closed = index + 1 == count && exact;
            let high = if whole && !closed { high - 1. } else { high };
            labels.push(if whole && low == high {
                low.to_string()
            } else {
                format!("{low}-{high}")
            });
        }
        labels.push(format!(">{above}"));
        Some(
            labels
                .into_iter()
                .map(text)
                .collect::<Result<_>>()
                .map(|labels| Self {
                    labels,
                    first,
                    last,
                    kind: Kind::Steps {
                        start: first,
                        step,
                        days: false,
                    },
                }),
        )
    }

    fn dates(
        texts: &PivotTexts,
        period: PivotPeriod,
        system: DateSystem,
        first: f64,
        last: f64,
    ) -> Option<Result<Self>> {
        if last < first {
            return None;
        }
        let write = |serial| day(&texts.pattern, serial, system);
        let (year, ..) = system.date(first.floor() as i64).ok()?;
        let mut labels = vec![format!("<{}", write(first)?)];
        let kind = if period == PivotPeriod::Day && texts.days > 1 {
            let step = f64::from(texts.days);
            let mut start = first.floor();
            while start < last {
                let end = (start + step - 1.).min(last);
                labels.push(format!("{} - {}", write(start)?, write(end)?));
                start += step;
            }
            Kind::Steps {
                start: first.floor(),
                step,
                days: true,
            }
        } else {
            match word_count(period, texts.days) {
                Some(count) if texts.words.len() == count => labels.extend(texts.words.clone()),
                Some(_) => return None,
                None => {
                    let (end, ..) = system.date(last.floor() as i64).ok()?;
                    labels.extend((year..=end).map(|year| year.to_string()));
                }
            }
            Kind::Period(period, system, year)
        };
        labels.push(format!(">{}", write(last)?));
        Some(
            labels
                .into_iter()
                .map(text)
                .collect::<Result<_>>()
                .map(|labels| Self {
                    labels,
                    first,
                    last,
                    kind,
                }),
        )
    }

    /// The label of a value, by its place in `labels`.
    pub fn index(&self, value: &PivotItem) -> Option<usize> {
        let n = value.as_number()?;
        let above = self.labels.len() - 1;
        if n < self.first {
            return Some(0);
        }
        let place = match self.kind {
            // The label of the last group may reach further than the limit. Excel counts by the limit.
            Kind::Steps { days, .. } if (if days { n.floor() } else { n }) > self.last => {
                return Some(above);
            }
            Kind::Steps { start, step, .. } => {
                let ratio = (n - start) / step;
                let nearest = ratio.round();
                let close = (ratio - nearest).abs() <= 4. * f64::EPSILON * ratio.abs();
                let place = if close { nearest } else { ratio.floor() } as usize;
                // The last limit belongs to the last group.
                if n == self.last {
                    place.min(above - 2)
                } else {
                    place
                }
            }
            Kind::Period(..) if n.floor() > self.last => return Some(above),
            Kind::Period(period, system, first_year) => {
                let (year, month, date) = system.date(n.floor() as i64).ok()?;
                let seconds = (n.fract() * 86_400.).round() as usize;
                match period {
                    PivotPeriod::Year => usize::try_from(year - first_year).ok()?,
                    PivotPeriod::Quarter => usize::from(month - 1) / 3,
                    PivotPeriod::Month => usize::from(month) - 1,
                    PivotPeriod::Day => day_of_year(month, date),
                    PivotPeriod::Hour => seconds / 3600 % 24,
                    PivotPeriod::Minute => seconds / 60 % 60,
                    PivotPeriod::Second => seconds % 60,
                }
            }
        };
        Some((place + 1).min(above))
    }
}

/// Brings the limits that a group of numbers records up to those of its values.
/// A selection keeps the labels that still exist. As in Excel, new labels are not selected.
pub(super) fn settle(layout: &mut PivotLayout, cache: &PivotCache) -> Result<()> {
    let axes = [
        &mut layout.rows,
        &mut layout.columns,
        &mut layout.pages,
        &mut layout.filters,
    ];
    let mut shown = Vec::new();
    for field in axes.into_iter().flatten().filter(|f| f.labelled()) {
        let Grouping {
            labels,
            first,
            last,
            ..
        } = Grouping::new(field, cache.column(field.field))?;
        if !layout.painted.is_empty() {
            let key = PivotFieldKey {
                field: field.field,
                name: field.name().map(str::to_owned),
            };
            shown.push((key, labels.iter().cloned().collect()));
        }
        let labels: HashSet<_> = labels.iter().collect();
        field.closed.retain(|label| labels.contains(label));
        if let Some(include) = &mut field.include {
            include.retain(|label| labels.contains(label));
        }
        if let Some(PivotGroup::Numbers { start, end, .. }) = &mut field.group {
            (*start, *end) = (PivotItem::number(first)?, PivotItem::number(last)?);
        }
    }
    super::painted::settle(layout, &shown);
    Ok(())
}
