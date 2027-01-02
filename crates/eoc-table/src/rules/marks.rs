//! Data bars and icons in cells, as Excel 16.0.20625 places them. See bench/office/excel_icon_place.ps1.
use eoc_model::{BarAxis, DataBar, IconRule, IconSet, Model, RuleDrawing, ScaleValue, SheetColor};

use super::*;

/// What a conditional format draws into a cell beside its text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CellMark {
    pub bar: Option<BarMark>,
    pub icon: Option<(IconSet, u8)>,
    /// Only the bar or icon is shown.
    pub hides_value: bool,
}

/// Places are shares of the cell from its left edge, between the margins.
#[derive(Clone, Debug, PartialEq)]
pub struct BarMark {
    /// From zero or the lowest value to that of the cell, which can lie on its left.
    pub ends: [f64; 2],
    pub rgb: [u8; 3],
    /// The color gets lighter from the first end to the second.
    pub gradient: bool,
    pub border: Option<[u8; 3]>,
    pub axis: Option<(f64, [u8; 3])>,
}

/// A rule with the numbers of its range.
pub(super) enum Drawing {
    Bar {
        bar: DataBar,
        colors: BarColors,
        low: f64,
        high: f64,
        mirror: bool,
    },
    Icons {
        rule: IconRule,
        limits: Vec<f64>,
    },
    Nothing,
}

/// The colors of a bar and its border, and that of the axis, in the theme of the workbook.
pub(super) struct BarColors {
    usual: ([u8; 3], Option<[u8; 3]>),
    negative: ([u8; 3], Option<[u8; 3]>),
    axis: [u8; 3],
}

impl BarColors {
    fn new(bar: &DataBar, model: &Model) -> Self {
        let rgb = |color: SheetColor| color.rgb(model);
        Self {
            usual: (rgb(bar.color), bar.border.map(rgb)),
            negative: (
                rgb(bar.negative.unwrap_or(bar.color)),
                bar.negative_border.map(rgb),
            ),
            axis: rgb(bar.axis_color),
        }
    }
}

fn bar(
    (rule, colors): (&DataBar, &BarColors),
    [low, high]: [f64; 2],
    mirror: bool,
    value: f64,
) -> Option<BarMark> {
    if low >= high {
        return None;
    }
    let value = value.clamp(low, high);
    let share = |from: f64, to: f64| (to - from) / (high - low);
    let middle = rule.axis == BarAxis::Middle;
    let (ends, axis) = match rule.axis {
        BarAxis::Middle => {
            let most = low.abs().max(high.abs());
            (Some([0.5, 0.5 + value / most / 2.]), Some(0.5))
        }
        BarAxis::Automatic if low < 0. && high > 0. => {
            let zero = share(low, 0.);
            (Some([zero, zero + share(0., value)]), Some(zero))
        }
        // Negative values alone start at the right end.
        BarAxis::Automatic if high <= 0. => (Some([1., share(low, value)]), None),
        _ => {
            let [short, long] = rule.lengths.map(|length| f64::from(length) / 100.);
            let length = short + (long - short) * share(low, value);
            (Some([0., length]), None)
        }
    };
    let ends = ends.filter(|[from, to]| from != to);
    if ends.is_none() && axis.is_none() {
        return None;
    }
    let negative = value < 0. && (axis.is_some() || high <= 0. && rule.axis != BarAxis::None);
    let (rgb, border) = if negative {
        colors.negative
    } else {
        colors.usual
    };
    let turn = |at: f64| if mirror { 1. - at } else { at };
    let start = axis.unwrap_or(if middle { 0.5 } else { 0. });
    Some(BarMark {
        ends: ends.unwrap_or([start; 2]).map(turn),
        rgb,
        gradient: rule.gradient,
        border,
        axis: axis.map(|at| (turn(at), colors.axis)),
    })
}

fn icon(rule: &IconRule, limits: &[f64], value: f64) -> Option<(IconSet, u8)> {
    let reached = |&(step, limit): &(usize, &f64)| {
        let inclusive = rule.limits.get(step).is_some_and(|(_, equal)| *equal);
        value > *limit || inclusive && value == *limit
    };
    // The first limit never leaves a number without an icon.
    let steps = limits.iter().enumerate().skip(1);
    let step = steps.filter(reached).map(|(step, _)| step).max();
    rule.icons.get(step.unwrap_or(0)).copied().flatten()
}

impl Evaluator<'_> {
    pub(super) fn drawing(&self, rule: &SheetRule, source: &RuleDrawing) -> Result<Drawing> {
        let sheet = table(self.snapshot.model(), rule.range.table)?;
        let rules = &sheet.annotations().rules;
        let first = rules.iter().find(|other| rule.shares_condition(other));
        let rule = first.ok_or(RuleError::InvalidRule)?;
        let mut data = Vec::new();
        for at in self.points(rule)? {
            if let Value::Number(n) = self.value(at)? {
                data.push(n);
            }
        }
        let (Some(_), false) = (data.first(), matches!(source, RuleDrawing::Extension)) else {
            return Ok(Drawing::Nothing);
        };
        data.sort_unstable_by(f64::total_cmp);
        let mut index = 0;
        Ok(match source {
            RuleDrawing::Bar(bar) => {
                let low = match &bar.low {
                    ScaleValue::Automatic => data[0].min(0.),
                    value => self.limit(rule, &data, value, &mut index)?,
                };
                let high = match &bar.high {
                    ScaleValue::Automatic => data[data.len() - 1].max(0.),
                    value => self.limit(rule, &data, value, &mut index)?,
                };
                let rtl = sheet.grid().is_some_and(|grid| grid.rtl);
                Drawing::Bar {
                    bar: bar.clone(),
                    colors: BarColors::new(bar, self.snapshot.model()),
                    low,
                    high,
                    mirror: bar.right_to_left.unwrap_or(rtl),
                }
            }
            RuleDrawing::Icons(icons) => {
                let mut limits = Vec::new();
                for (value, _) in &icons.limits {
                    limits.push(self.limit(rule, &data, value, &mut index)?);
                }
                Drawing::Icons {
                    rule: icons.clone(),
                    limits,
                }
            }
            RuleDrawing::Extension => Drawing::Nothing,
        })
    }
}

impl Drawing {
    /// Adds what this rule draws for the value. A rule of the same kind before it stays.
    pub(super) fn add(&self, value: &Value, mark: &mut CellMark) {
        let Value::Number(value) = value else { return };
        match self {
            Self::Bar {
                bar: rule,
                colors,
                low,
                high,
                mirror,
            } if mark.bar.is_none() => {
                mark.bar = bar((rule, colors), [*low, *high], *mirror, *value);
                mark.hides_value |= !rule.shows_value;
            }
            Self::Icons { rule, limits } if mark.icon.is_none() => {
                mark.icon = icon(rule, limits, *value);
                mark.hides_value |= !rule.shows_value;
            }
            _ => {}
        }
    }
}
