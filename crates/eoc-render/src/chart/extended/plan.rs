//! What the bars and axes of a chartex chart show, before anything is placed.
use eoc_model::format::{DateSystem, Locale};
use eoc_model::{
    ExtendedAxis, ExtendedChart, ExtendedData, ExtendedKind, ExtendedScale, Scalar, StepKind, bins,
    pareto, waterfall,
};
use eoc_text::{ChartWord, Fonts};

use super::super::ink::formatted;
use super::super::{RenderError, Result, invalid};

const MAX_INTERVALS: usize = 10;

pub(super) struct Bar {
    pub name: String,
    pub from: f64,
    pub to: f64,
    /// The number that its label shows.
    pub value: f64,
    pub color: usize,
    /// It starts at zero and continues from its end.
    pub total: bool,
}

/// An entry of the legend.
pub(super) struct Key {
    name: KeyName,
    pub series: usize,
    pub color: usize,
    /// The point that states its look.
    pub point: Option<u32>,
    /// Only the name is shown.
    pub plain: bool,
}

enum KeyName {
    Step(StepKind),
    Series(String),
}

impl Key {
    pub fn series(name: String, series: usize) -> Self {
        Self {
            name: KeyName::Series(name),
            series,
            color: series,
            point: None,
            plain: false,
        }
    }

    /// With the color and the point of one bar or group.
    pub fn painted(self, color: usize, point: Option<u32>) -> Self {
        Self {
            color,
            point,
            ..self
        }
    }

    pub fn name<'a>(&'a self, fonts: &'a Fonts) -> &'a str {
        match &self.name {
            KeyName::Step(StepKind::Increase) => fonts.chart_word(ChartWord::Increase),
            KeyName::Step(StepKind::Decrease) => fonts.chart_word(ChartWord::Decrease),
            KeyName::Step(StepKind::Total) => fonts.chart_word(ChartWord::Total),
            KeyName::Series(name) => name,
        }
    }
}

/// The bars of one series, with the running share when a line follows them.
pub(super) struct Plan {
    pub series: usize,
    pub bars: Vec<Option<Bar>>,
    pub connected: bool,
    pub keys: Vec<Key>,
    pub shares: Option<(usize, Vec<f64>)>,
}

pub(super) struct Scale {
    pub low: f64,
    pub high: f64,
    pub step: f64,
    pub ticks: Vec<f64>,
}

/// As many intervals of 1, 2 or 5 as fit, with some room beyond the values.
fn automatic(
    [low, high]: [f64; 2],
    fixed: [Option<f64>; 2],
    major: Option<f64>,
    intervals: usize,
) -> Result<Scale> {
    // Zero is left out when the values spread over less than a sixth of their size.
    let spread = high - low;
    let away = low * high > 0. && spread > 0. && spread <= low.abs().max(high.abs()) / 6.;
    let (low, high) = if away {
        (low, high)
    } else {
        (low.min(0.), high.max(0.))
    };
    let (low, high) = if low == high { (0., 1.) } else { (low, high) };
    let room = spread * 0.05;
    let near = if away { spread / 2. } else { 0. };
    let wanted = [
        fixed[0].unwrap_or(if low < 0. { low - room } else { low - near }),
        fixed[1].unwrap_or(if high > 0. { high + room } else { high + near }),
    ];
    if !(wanted[1] - wanted[0]).is_finite() || wanted[0] >= wanted[1] {
        return Err(RenderError::InvalidGeometry);
    }
    let ends = |step: f64| {
        let [low, high] = wanted.map(|value| value / step);
        [
            fixed[0].unwrap_or_else(|| (low + 1e-9).floor() * step),
            fixed[1].unwrap_or_else(|| (high - 1e-9).ceil() * step),
        ]
    };
    let step = match major {
        Some(step) => step,
        None => {
            let most = intervals.clamp(1, MAX_INTERVALS) as f64;
            let unit = 10f64.powf(((wanted[1] - wanted[0]) / most).log10().floor());
            [1., 2., 5., 10., 20., 50.]
                .into_iter()
                .map(|n| n * unit)
                .find(|&step| (wanted[1] - wanted[0]) / step <= most + 1e-9)
                .ok_or(RenderError::InvalidGeometry)?
        }
    };
    let [low, high] = ends(step);
    // A stated step keeps its multiples, and a chosen one counts from a stated minimum.
    let origin = fixed[0].filter(|_| major.is_none()).unwrap_or(0.);
    let first = ((low - origin) / step - 1e-9).ceil();
    let count = ((high - origin) / step + 1e-9).floor() - first;
    if !(0. ..1000.).contains(&count) {
        return Err(RenderError::InvalidGeometry);
    }
    let ticks = (0..=count as usize).map(|i| origin + (first + i as f64) * step);
    Ok(Scale {
        low,
        high,
        step,
        ticks: ticks.collect(),
    })
}

pub(super) fn plan(chart: &ExtendedChart, data: &[ExtendedData]) -> Result<Plan> {
    // Excel shows the first visible series and ignores the others.
    let (series, item) = chart
        .series
        .iter()
        .enumerate()
        .find(|(_, s)| !s.hidden && !matches!(s.kind, ExtendedKind::ParetoLine { .. }))
        .ok_or_else(invalid)?;
    let cells = &data[series];
    let line = chart.series.iter().position(
        |s| matches!(s.kind, ExtendedKind::ParetoLine { owner } if owner as usize == series && !s.hidden),
    );
    let mut plan = Plan {
        series,
        bars: Vec::new(),
        connected: false,
        keys: vec![Key::series(cells.name.clone(), series).painted(0, None)],
        shares: None,
    };
    let column = |name: String, value: f64| {
        Some(Bar {
            name,
            from: 0.,
            to: value,
            value,
            color: 0,
            total: false,
        })
    };
    match &item.kind {
        ExtendedKind::Waterfall { connected, totals } => {
            let steps = waterfall(&cells.values, |index| totals.contains(&index));
            let name = |index: usize| match &cells.categories {
                Some(names) => names.get(index).cloned().flatten().unwrap_or_default(),
                None => (index + 1).to_string(),
            };
            plan.connected = *connected;
            let kinds = [StepKind::Increase, StepKind::Decrease, StepKind::Total];
            // All three stand there whether they occur or not.
            let keys = kinds.into_iter().enumerate().map(|(color, kind)| Key {
                name: KeyName::Step(kind),
                series,
                color,
                point: None,
                plain: false,
            });
            plan.keys = keys.collect();
            plan.bars = (steps.into_iter().enumerate())
                .map(|(index, step)| {
                    step.map(|step| Bar {
                        name: name(index),
                        from: step.from,
                        to: step.to,
                        value: step.to - step.from,
                        color: match step.kind {
                            StepKind::Increase => 0,
                            StepKind::Decrease => 1,
                            StepKind::Total => 2,
                        },
                        total: step.kind == StepKind::Total,
                    })
                })
                .collect();
        }
        ExtendedKind::Histogram(how) => {
            let mut found = bins(&cells.values, how).ok_or(RenderError::InvalidGeometry)?;
            if line.is_some() {
                found.sort_by_key(|bin| std::cmp::Reverse(bin.points.len()));
            }
            let text = |value: f64| {
                formatted(value, "General", Locale::EnUs, DateSystem::Excel1900)
                    .unwrap_or_else(|| value.to_string())
            };
            plan.bars = found
                .iter()
                .map(|bin| {
                    let name = match (bin.low, bin.high) {
                        (Some(low), Some(high)) => format!(
                            "{}{}, {}{}",
                            if bin.low_closed { '[' } else { '(' },
                            text(low),
                            text(high),
                            if bin.high_closed { ']' } else { ')' },
                        ),
                        (None, Some(high)) if bin.high_closed => format!("≤ {}", text(high)),
                        (None, Some(high)) => format!("< {}", text(high)),
                        (Some(low), None) if bin.low_closed => format!("≥ {}", text(low)),
                        (Some(low), None) => format!("> {}", text(low)),
                        (None, None) => String::new(),
                    };
                    column(name, bin.points.len() as f64)
                })
                .collect();
        }
        ExtendedKind::Categories => {
            let names = cells.categories.as_deref().ok_or_else(invalid)?;
            let bars = pareto(names, &cells.values);
            plan.bars = bars
                .into_iter()
                .map(|bar| column(bar.name, bar.value))
                .collect();
        }
        _ => return Err(invalid()),
    }
    if let Some(line) = line {
        let whole: f64 = plan.bars.iter().flatten().map(|bar| bar.to).sum();
        let mut sum = 0.;
        let share = plan.bars.iter().map(|bar| {
            sum += bar.as_ref().map_or(0., |bar| bar.to);
            if whole > 0. { sum / whole } else { 0. }
        });
        plan.shares = Some((line, share.collect()));
    }
    Ok(plan)
}

/// The value axis that a series names, or the first one.
pub(super) fn value_axis(chart: &ExtendedChart, series: usize) -> Option<&ExtendedAxis> {
    let values = || {
        let is_value = |axis: &&ExtendedAxis| matches!(axis.scale, ExtendedScale::Value { .. });
        chart.axes.iter().filter(is_value)
    };
    let named = &chart.series[series].axes;
    values()
        .find(|axis| named.contains(&axis.id))
        .or_else(|| values().next())
}

pub(super) fn scale(
    axis: Option<&ExtendedAxis>,
    range: [f64; 2],
    intervals: usize,
) -> Result<Scale> {
    let get = |n: Option<Scalar>| n.map(Scalar::get);
    match axis.map(|axis| axis.scale) {
        Some(ExtendedScale::Value {
            minimum,
            maximum,
            major,
            ..
        }) => automatic(range, [get(minimum), get(maximum)], get(major), intervals),
        _ => automatic(range, [None; 2], None, intervals),
    }
}
