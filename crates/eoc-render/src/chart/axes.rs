use super::{
    Builder, ChartKind, LabelKind, Point, Rect, RenderError, Result, Shape,
    depth::{Facing, Out},
    errors, ink, invalid,
    series::Prepared,
    table,
    table::place_table,
    text,
};
use crate::MAX_EMU;
use eoc_model::format::DateSystem;
use eoc_text::Paragraph;
use std::mem::size_of;
use std::ops::Range;

use eoc_model::{Axis, AxisScale, Crossing, SeriesData, Stacking, TickLabels, TickMark, TimeUnit};

const LINE: [u8; 4] = [117, 132, 151, 255];
const GRID: [u8; 4] = [223, 229, 236, 255];
const SCENE: f64 = 0.853;
const MINOR_GRID: [u8; 4] = [237, 241, 245, 255];
/// More ticks than this cannot be told apart in any image.
const TICKS: usize = 2_000;

/// Physical axes. A bar chart has its categories on y and its numeric values on x.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartAxes {
    pub horizontal: bool,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub x_reversed: bool,
    pub y_reversed: bool,
    pub x_logarithmic: bool,
    pub y_logarithmic: bool,
}

/// The place of a value between the ends of its axis, before reversal.
fn part(value: f64, min: f64, max: f64, logarithmic: bool) -> f64 {
    if logarithmic {
        (value.max(min).ln() - min.ln()) / (max.ln() - min.ln())
    } else {
        (value - min) / (max - min)
    }
}

impl ChartAxes {
    fn fraction(self, x: bool, value: f64) -> f64 {
        let (at, reversed) = if x {
            let at = part(value, self.x_min, self.x_max, self.x_logarithmic);
            (at, self.x_reversed)
        } else {
            let at = part(value, self.y_min, self.y_max, self.y_logarithmic);
            (at, self.y_reversed)
        };
        if reversed { 1. - at } else { at }
    }

    pub fn project(self, plot: Rect, value: Point) -> Point {
        Point {
            x: plot.left + (plot.right - plot.left) * self.fraction(true, value.x),
            y: plot.bottom - (plot.bottom - plot.top) * self.fraction(false, value.y),
        }
    }

    pub(super) fn observation(self, plot: Rect, value: Point) -> Point {
        self.project(
            plot,
            if self.horizontal {
                Point {
                    x: value.y,
                    y: value.x,
                }
            } else {
                value
            },
        )
    }

    pub(super) fn category_span(self) -> f64 {
        if self.horizontal {
            self.y_max - self.y_min
        } else {
            self.x_max - self.x_min
        }
    }

    /// The ends of the numeric axis, which bars and areas do not leave.
    pub(super) fn values(self) -> (f64, f64) {
        if self.horizontal {
            (self.x_min, self.x_max)
        } else {
            (self.y_min, self.y_max)
        }
    }

    pub(super) fn logarithmic(self) -> bool {
        if self.horizontal {
            self.x_logarithmic
        } else {
            self.y_logarithmic
        }
    }

    /// Where columns and areas start.
    pub(super) fn floor(self) -> f64 {
        let (low, high) = self.values();
        0_f64.clamp(low, high)
    }
}

/// How categories become places on their axis.
#[derive(Clone, Copy, Debug)]
pub(super) enum Domain {
    Numbers,
    Ordinal,
    Dates { unit: TimeUnit, system: DateSystem },
}

impl Domain {
    /// Months and years count whole units, so that every one is equally wide.
    pub fn place(self, rank: usize, number: Option<f64>) -> Option<f64> {
        match self {
            Self::Numbers => number,
            Self::Ordinal => Some(rank as f64 + 1.),
            Self::Dates { unit, system } => {
                let serial = number?.floor();
                if unit == TimeUnit::Days {
                    return Some(serial);
                }
                let (year, month, _) = system.date(serial as i64).ok()?;
                Some(match unit {
                    TimeUnit::Years => f64::from(year),
                    _ => f64::from(year) * 12. + f64::from(month) - 1.,
                })
            }
        }
    }

    fn serial(self, place: f64) -> Option<f64> {
        let Self::Dates { unit, system } = self else {
            return None;
        };
        let place = place as i64;
        let first = |year: i64, month: i64| {
            let serial = system.serial(i32::try_from(year).ok()?, month as u8, 1);
            Some(serial.ok()? as f64)
        };
        match unit {
            TimeUnit::Days => Some(place as f64),
            TimeUnit::Months => first(place.div_euclid(12), place.rem_euclid(12) + 1),
            TimeUnit::Years => first(place, 1),
        }
    }
}

/// The finest unit that tells all dates apart.
fn base_unit(rows: &[&SeriesData], system: DateSystem) -> TimeUnit {
    let mut dates: Vec<_> = rows
        .iter()
        .filter_map(|row| row.category_numbers.as_ref())
        .flatten()
        .flatten()
        .filter_map(|&serial| system.date(serial.floor() as i64).ok())
        .collect();
    dates.sort_unstable();
    dates.dedup();
    type Day = (i32, u8, u8);
    let distinct = |same: fn(Day, Day) -> bool| {
        dates.len() > 1 && !dates.windows(2).any(|pair| same(pair[0], pair[1]))
    };
    if distinct(|a, b| a.0 == b.0) {
        TimeUnit::Years
    } else if distinct(|a, b| (a.0, a.1) == (b.0, b.1)) {
        TimeUnit::Months
    } else {
        TimeUnit::Days
    }
}

/// Everything about one pair of axes that is known before the plot area is.
pub(super) struct Field {
    pub domain: Domain,
    pub percent: bool,
    /// Ticks in values of the axis, for x and y.
    major: [Vec<f64>; 2],
    minor: [Vec<f64>; 2],
    labels: [Vec<(f64, String)>; 2],
    extents: [f64; 2],
    /// How far the innermost labels reach, and how high the axis titles are.
    inner: [f64; 2],
    titles: [f64; 2],
    /// Labels above the categories with the places they span, the nearest level first.
    tiers: Vec<Vec<(Range<usize>, String)>>,
    pub category_series: usize,
}

/// The distance between an axis and its labels in ems. The same in Excel and PowerPoint 16.0.20625
/// for sizes from 9 to 24 points.
pub(super) const BELOW: f64 = 0.635;
const BESIDE: f64 = 0.928;
/// How many points labels stick out of the space around the plot, and the ends of an upright axis.
pub(super) const OVERHANG: f64 = 4.5;
const ENDS: f64 = 6.;
/// The height of a level of categories in ems.
const LEVEL: f64 = 1.9387;

/// The space of tick labels from their axis outwards.
struct Reach {
    /// The end of the innermost labels and of all levels.
    inner: f64,
    end: f64,
    /// The text lies level, so the outermost labels can stick out.
    level: bool,
    /// Places of the first and the last label and half their width, or height beside an axis.
    halves: [(f64, f64); 2],
}

/// Space that an automatic axis leaves around its values.
#[derive(Clone, Copy, PartialEq)]
enum Padding {
    /// Charts with depth end at the first step that holds all values.
    Deep,
    None,
    Scatter,
    Plain,
}

// Microsoft KB 214075, corrected by the answers of Excel 16.0.20625 in tests/fixtures/charts/axes.tsv.
/// Where an automatic axis has to reach before its ends are rounded.
fn reach(low: f64, high: f64, padding: Padding) -> (f64, f64) {
    if padding == Padding::None {
        return (low.min(0.), high.max(0.));
    }
    if low == 0. && high == 0. {
        return (0., 1.);
    }
    let spread = high - low;
    let beyond = if padding == Padding::Deep { 0. } else { 0.05 };
    if high <= 0. {
        let (from, to) = reach(-high, -low, padding);
        return (-to, -from);
    }
    if low < 0. {
        return (low - spread * beyond, high + spread * beyond);
    }
    // Zero leaves the axis only when the values lie close together.
    if spread == 0. || spread > high / 6. * (1. + 1e-12) {
        return (0., high * (1. + beyond));
    }
    let below = if padding == Padding::Scatter {
        0.05
    } else {
        0.5
    };
    (low - spread * below, high + spread * beyond)
}

/// The distance between two ticks.
#[derive(Clone, Copy)]
struct Step {
    size: f64,
    /// Whole number of steps in one, so that multiples of 0.1 are exact.
    parts: Option<f64>,
}

impl Step {
    fn decimal(digit: f64, power: i32) -> Self {
        let size = digit * 10_f64.powi(power);
        let parts = (power < 0).then(|| 10_f64.powi(-power) / digit);
        Self { size, parts }
    }

    fn times(self, count: f64) -> f64 {
        self.parts.map_or(count * self.size, |parts| count / parts)
    }

    /// Places between the ends, where an end that lies on a step stays there.
    fn around(self, from: f64, to: f64) -> (f64, f64) {
        let first = (from / self.size + 1e-7).floor();
        let last = (to / self.size - 1e-7).ceil();
        (first, last.max(first + 1.))
    }
}

/// How many steps fit, for a distance and the values at both ends.
type Fits<'f> = &'f mut dyn FnMut(f64, [f64; 2]) -> Result<f64>;

/// The finest of 1, 2 and 5 times a power of ten with at most ten steps and room for the labels.
fn automatic_step(from: f64, to: f64, fits: Fits<'_>) -> Result<Step> {
    let span = to - from;
    if !span.is_finite() || span <= 0. {
        return Err(RenderError::InvalidGeometry);
    }
    let first = (span / 10.).log10().floor() as i32;
    for power in first..first + 4 {
        for digit in [1., 2., 5.] {
            let step = Step::decimal(digit, power);
            let count = span / step.size;
            if count > 10. * (1. + 1e-9) {
                continue;
            }
            let (low, high) = step.around(from, to);
            let most = fits(step.size, [step.times(low), step.times(high)])?;
            if count <= most.floor().max(1.) * (1. + 1e-9) {
                return Ok(step);
            }
        }
    }
    Err(RenderError::InvalidGeometry)
}

/// The length of an axis and the font of its labels.
struct Room {
    length: f64,
    /// Size of the font.
    em: f64,
    /// Length of one point.
    point: f64,
    /// Line spacing and the width of a digit in ems.
    spacing: f64,
    digit: f64,
    across: bool,
    /// Along an edge of a box in perspective.
    slanted: bool,
}

impl Room {
    // Measured in Excel 16.0.20625. The margin of a vertical axis is a fit and not explained.
    /// How many steps fit, for the widths of the labels at both ends in ems.
    fn steps(&self, [first, last]: [f64; 2]) -> f64 {
        if self.across {
            let label = first.max(last).max(6. * self.digit) * self.em;
            let beyond = (last * 0.5 + 2.8 * self.digit) * self.em - 4.6 * self.point;
            (self.length + beyond) / (1.25 * label)
        } else if self.slanted {
            (self.length / self.em - 2.11) / 1.11
        } else {
            let margin = (4. * self.point + 0.65 * self.em).min(10. * self.point);
            (self.length - margin) / (self.spacing * self.em)
        }
    }
}

pub(super) fn number(value: f64, span: f64) -> String {
    if value.abs() <= span * 1e-12 {
        return 0.to_string();
    }
    if !(0.0001..10_000_000.).contains(&value.abs()) {
        let decimals =
            (value.abs().log10().floor() - span.log10().floor() + 2.).clamp(1., 16.) as usize;
        return format!("{value:.decimals$e}");
    }
    let precision = (2. - span.log10().floor()).clamp(0., 14.) as usize;
    if precision == 0 {
        return format!("{value:.0}");
    }
    format!("{value:.precision$}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn steps(low: f64, high: f64, step: f64) -> Vec<f64> {
    let count = ((high - low) / step + 1e-9).floor();
    if !(0. ..TICKS as f64).contains(&count) {
        return Vec::new();
    }
    (0..=count as usize)
        .map(|i| low + step * i as f64)
        .collect()
}

struct Scale {
    low: f64,
    high: f64,
    major: Vec<f64>,
    minor: Vec<f64>,
}

fn scale(
    low: f64,
    high: f64,
    padding: Padding,
    stored: &AxisScale,
    fits: Fits<'_>,
) -> Result<Scale> {
    let fixed = [stored.minimum, stored.maximum].map(|v| v.map(|v| v.get()));
    if let Some(base) = stored.log_base.map(|v| v.get()) {
        let (low, high) = if low > high { (1., base) } else { (low, high) };
        let exponent = |value: f64| value.max(f64::MIN_POSITIVE).ln() / base.ln();
        let low = fixed[0]
            .filter(|&v| v > 0.)
            .unwrap_or_else(|| base.powf((exponent(low) + 1e-9).floor()));
        let mut high = fixed[1].unwrap_or_else(|| base.powf((exponent(high) - 1e-9).ceil()));
        if high <= low {
            high = low * base;
        }
        let first = (exponent(low) - 1e-9).ceil() as i32;
        let last = (exponent(high) + 1e-9).floor() as i32;
        let major: Vec<_> = (first..=last).take(TICKS).map(|n| base.powi(n)).collect();
        let minor = major
            .iter()
            .flat_map(|&at| (2..base.ceil() as usize).map(move |n| at * n as f64))
            .filter(|&at| at < high)
            .take(TICKS)
            .collect();
        return Ok(Scale {
            low,
            high,
            major,
            minor,
        });
    }
    let empty = low > high;
    let (low, high) = if empty { (0., 0.) } else { (low, high) };
    let values = match reach(low, high, padding) {
        (from, to) if from < to => (from, to),
        _ => (0., 1.),
    };
    let (mut from, mut to) = match fixed {
        [Some(from), Some(to)] => (from, to),
        [Some(from), None] if padding == Padding::None => (from, high.max(0.)),
        // Zero ends an axis of negative values also when its minimum is fixed.
        [Some(from), None] if from < high && high <= 0. => (from, reach(from, high, padding).1),
        [Some(from), None] if padding == Padding::Deep => (from, high),
        [Some(from), None] => (from, high + (high - from) * 0.05),
        [None, Some(to)] => (reach(low.min(to), to, padding).0, to),
        [None, None] => values,
    };
    // A fixed end beyond all values leaves one step.
    let beyond = to <= from;
    let mut step = match stored.major.map(|v| v.get()) {
        Some(size) => Step { size, parts: None },
        None if beyond => automatic_step(values.0, values.1, fits)?,
        None => automatic_step(from, to, fits)?,
    };
    while !beyond && (to - from) / step.size > 200. {
        step = Step {
            size: step.size * 10.,
            parts: None,
        };
    }
    let count = |span: f64| (span / step.size - 1e-7).ceil().max(1.);
    let mut first = None;
    match fixed {
        [None, None] => {
            let (low, high) = step.around(from, to);
            first = Some(low);
            (from, to) = (step.times(low), step.times(high));
        }
        [Some(_), None] => to = from + step.times(count(to - from)),
        [None, Some(_)] => from = to - step.times(count(to - from)),
        [Some(_), Some(_)] if beyond => to = from + step.size,
        [Some(_), Some(_)] => {}
    }
    if !(to - from).is_finite() || to <= from {
        return Err(RenderError::InvalidGeometry);
    }
    let ticks = ((to - from) / step.size + 1e-7).floor();
    let major = if empty && fixed == [None; 2] || ticks >= TICKS as f64 {
        Vec::new()
    } else {
        (0..=ticks as usize)
            .map(|i| match first {
                Some(first) => step.times(first + i as f64),
                None => from + step.times(i as f64),
            })
            .collect()
    };
    let small = stored.minor.map_or(step.size / 5., |v| v.get());
    Ok(Scale {
        low: from,
        high: to,
        major,
        minor: steps(from, to, small),
    })
}

/// Which edge an axis is drawn at and which side its labels stand on.
#[derive(Clone, Copy)]
struct Side {
    /// From the left or the bottom edge of the plot area, between 0 and 1.
    line: f64,
    labels: Option<f64>,
    /// Labels, ticks and the title are above or on the right.
    far: bool,
}

/// `scattered` axes both hold numbers and cross at zero.
fn side(axes: ChartAxes, axis: &Axis, x: bool, secondary: bool, scattered: bool) -> Side {
    let (low, high) = if x {
        (axes.y_min, axes.y_max)
    } else {
        (axes.x_min, axes.x_max)
    };
    let numeric = scattered || x != axes.horizontal;
    let origin = if numeric { 0_f64.clamp(low, high) } else { low };
    let at = match axis.look.crossing {
        Crossing::Automatic if secondary => high,
        Crossing::Automatic | Crossing::Origin => origin,
        Crossing::Minimum => low,
        Crossing::Maximum => high,
        Crossing::At(value) => value.get().clamp(low, high),
    };
    let line = axes.fraction(!x, at);
    let labels = match axis.look.labels {
        TickLabels::NextToAxis => Some(line),
        TickLabels::Low => Some(axes.fraction(!x, low)),
        TickLabels::High => Some(axes.fraction(!x, high)),
        TickLabels::None => None,
    };
    Side {
        line,
        labels,
        far: labels.unwrap_or(line) > 0.999,
    }
}

fn at_edge(fraction: f64) -> bool {
    !(0.001..=0.999).contains(&fraction)
}

impl Builder<'_> {
    pub(super) fn category_field(&self, secondary: bool) -> Result<(Domain, usize)> {
        let chart = self.chart;
        let own = (0..chart.series.len()).filter(|&i| chart.series[i].secondary == secondary);
        let own: Vec<_> = own
            .filter(|&i| chart.series[i].kind != ChartKind::Scatter)
            .collect();
        let Some(&first) = own.first() else {
            return Ok((Domain::Numbers, 0));
        };
        let named = own
            .iter()
            .find(|&&i| self.data.series[i].categories.is_some());
        let axes = if secondary {
            &chart.secondary
        } else {
            &chart.primary
        };
        let horizontal = own.iter().any(|&i| chart.series[i].kind == ChartKind::Bar);
        let axis = if horizontal { &axes.y } else { &axes.x };
        let rows: Vec<_> = own.iter().map(|&i| &self.data.series[i]).collect();
        let dated = rows.iter().all(|row| row.category_numbers.is_some());
        let domain = match axis.look.scale.dates {
            Some(dates) if dated => Domain::Dates {
                unit: dates.base.unwrap_or_else(|| base_unit(&rows, self.system)),
                system: self.system,
            },
            _ => Domain::Ordinal,
        };
        Ok((domain, *named.unwrap_or(&first)))
    }

    fn choose(&mut self, series: &[Prepared], room: Rect) -> Result<()> {
        let chart = self.chart;
        for secondary in [false, true] {
            let settings = if secondary {
                &chart.secondary
            } else {
                &chart.primary
            };
            let mut horizontal = false;
            let mut columns = false;
            let mut between = false;
            let mut categories = 0;
            let mut percent = false;
            let mut used = false;
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            for (i, source) in chart.series.iter().enumerate() {
                if source.secondary != secondary {
                    continue;
                }
                used = true;
                let bars = matches!(source.kind, ChartKind::Bar | ChartKind::Column);
                horizontal |= source.kind == ChartKind::Bar;
                columns |= source.kind == ChartKind::Column;
                between |= bars;
                percent |= source.stacking == Stacking::Percent;
                if source.kind != ChartKind::Scatter {
                    categories = categories.max(series[i].shown);
                }
                for p in series[i]
                    .values
                    .iter()
                    .flatten()
                    .chain(series[i].trends.iter().flatten())
                {
                    left = left.min(p.x);
                    right = right.max(p.x);
                    low = low.min(p.y);
                    high = high.max(p.y);
                }
                for (place, bars) in source.look.errors.iter().enumerate() {
                    let own = self.data.series[i].errors.get(place);
                    // A share of a negative value has its upper end below the lower one.
                    let reaches = errors::reaches(bars, &series[i], own);
                    for end in reaches.iter().flat_map(|reach| reach.ends) {
                        if bars.across {
                            left = left.min(end);
                            right = right.max(end);
                        } else {
                            low = low.min(end);
                            high = high.max(end);
                        }
                    }
                }
            }
            if !used {
                continue;
            }
            if horizontal && columns {
                return Err(invalid());
            }
            let (domain, category_series) = self.category_field(secondary)?;
            let (across, along) = if horizontal {
                (&settings.y, &settings.x)
            } else {
                (&settings.x, &settings.y)
            };
            between |= along.look.between.unwrap_or(true);
            let slot = usize::from(secondary);
            // Shares end at the first step that holds them, also with error bars beyond the whole.
            let padding = match (percent, categories) {
                (true, _) => Padding::None,
                (false, 0) => Padding::Scatter,
                (false, _) if chart.look.view.is_some() => Padding::Deep,
                (false, _) => Padding::Plain,
            };
            let values = self.values(slot, along, [low, high], padding, horizontal, room)?;
            let place = match domain {
                Domain::Numbers => {
                    let ends = [left, right];
                    self.values(slot, across, ends, Padding::Scatter, !horizontal, room)?
                }
                Domain::Ordinal => {
                    let last = categories.max(1) as f64;
                    let (from, to) = if between || last < 2. {
                        (0.5, last + 0.5)
                    } else {
                        (1., last)
                    };
                    let step = across.look.tick_step.unwrap_or(1).max(1);
                    Scale {
                        low: left.min(from),
                        high: right.max(to),
                        major: steps(from, to, f64::from(step)),
                        minor: Vec::new(),
                    }
                }
                Domain::Dates { .. } => dates(domain, &across.look.scale, [left, right], between),
            };
            let (x, y) = if horizontal {
                (values, place)
            } else {
                (place, values)
            };
            self.axes[usize::from(secondary)] = Some(ChartAxes {
                horizontal,
                x_min: x.low,
                x_max: x.high,
                y_min: y.low,
                y_max: y.high,
                x_reversed: settings.x.reversed,
                y_reversed: settings.y.reversed,
                x_logarithmic: settings.x.look.scale.log_base.is_some(),
                y_logarithmic: settings.y.look.scale.log_base.is_some(),
            });
            self.fields[usize::from(secondary)] = Some(Field {
                domain,
                percent,
                major: [x.major, y.major],
                minor: [x.minor, y.minor],
                labels: [Vec::new(), Vec::new()],
                extents: [0.; 2],
                inner: [0.; 2],
                titles: [0.; 2],
                tiers: Vec::new(),
                category_series,
            });
            self.reserve(size_of::<Field>())?;
        }
        Ok(())
    }

    fn values(
        &mut self,
        slot: usize,
        axis: &Axis,
        [low, high]: [f64; 2],
        padding: Padding,
        across: bool,
        area: Rect,
    ) -> Result<Scale> {
        let font = self.font(&axis.look.text, self.em * 0.8);
        // An axis without labels needs no font, so usual proportions stand in.
        let labelled = !axis.hidden && axis.look.labels != TickLabels::None;
        let (digit, spacing) = if labelled {
            self.measure("0", &font)?
        } else {
            (0.5, 1.2)
        };
        let facing = self.chart.look.view.as_ref().and_then(Facing::of);
        let level = across && facing.is_none_or(|facing| facing.labels(true, false) == Out::Below);
        let room = Room {
            length: if across {
                area.right - area.left
            } else {
                area.bottom - area.top
            },
            em: font.em,
            point: ink::PX_PER_PT,
            spacing,
            digit,
            across: level,
            slanted: facing.is_some(),
        };
        let own = self.chart.series.iter();
        let percent = own
            .filter(|series| usize::from(series.secondary) == slot)
            .any(|series| series.stacking == Stacking::Percent);
        scale(low, high, padding, &axis.look.scale, &mut |size, ends| {
            let mut widths = [0.; 2];
            if level && labelled {
                let span = (ends[1] - ends[0]).max(size);
                for (width, value) in widths.iter_mut().zip(ends) {
                    let text = self.value_text(axis, slot, percent, value, span);
                    *width = self.measure(&text, &font)?.0;
                }
            }
            Ok(room.steps(widths))
        })
    }

    /// Width and line spacing of one line in ems.
    pub(super) fn measure(&mut self, text: &str, font: &ink::Font) -> Result<(f64, f64)> {
        let size = font.style.size_emu;
        let mut paragraph = Paragraph::new(MAX_EMU as i64, size);
        paragraph.compress = false;
        paragraph.word_metrics = true;
        let shaped = self.fonts.layout(text, &font.style, &[], &paragraph)?;
        let line = shaped.lines.first().ok_or_else(invalid)?;
        let height = line.metrics.ascent + line.metrics.descent + line.metrics.line_gap;
        Ok((
            line.advance as f64 / size as f64,
            height as f64 / size as f64,
        ))
    }

    /// Takes the space for labels and titles from the plot. The result is the room for the steps.
    /// Outer labels may stick out by a fixed distance, and the plot leaves room for the rest.
    fn surround(&mut self) -> Result<Rect> {
        let chart = self.chart;
        let outer = self.plot;
        let mut room = outer;
        let facing = chart.look.view.as_ref().and_then(Facing::of);
        let mut ends = Vec::new();
        self.grid = None;
        if let Some(axes) = self.axes[0].filter(|_| chart.look.table.is_some()) {
            let upright = !axes.horizontal;
            let axis = if upright {
                &chart.primary.x
            } else {
                &chart.primary.y
            };
            let labels = self.tick_labels(0, axes, axis, upright)?;
            self.grid = self.measure_table(axes, outer, labels)?;
        }
        for (i, axes) in self.axes.into_iter().enumerate() {
            let Some(axes) = axes else {
                continue;
            };
            let settings = if i == 0 {
                &chart.primary
            } else {
                &chart.secondary
            };
            let field = self.fields[i].as_ref();
            let scattered = field.is_some_and(|field| matches!(field.domain, Domain::Numbers));
            for (x, axis) in [(true, &settings.x), (false, &settings.y)] {
                if axis.hidden {
                    continue;
                }
                let mut labels = self.tick_labels(i, axes, axis, x)?;
                let mut tiers = self.tiers(i, axes, axis, x);
                let tabled = i == 0 && self.grid.is_some();
                let named = x != axes.horizontal;
                if tabled && named && x {
                    labels.clear();
                    tiers.clear();
                }
                let far = side(axes, axis, x, i != 0, scattered).far;
                let edge = facing.map(|facing| facing.labels(x, !x && far));
                let below = edge.map_or(x, |out| out == Out::Below);
                let reach = self.reach(axis, below, &labels, tiers.len())?;
                let out = if tiers.is_empty() { OVERHANG } else { 6. } * self.pt();
                let mut extent = (reach.end - out).max(0.);
                let mut below = 0.;
                if let Some(grid) = self.grid.as_mut().filter(|_| tabled) {
                    // The column of names lies where the labels on the left are.
                    if !x && !far {
                        extent = 0.;
                    }
                    if x && !named {
                        extent = reach.end + table::BELOW_VALUES * ink::PX_PER_PT;
                        grid.gap = extent;
                    }
                    if x {
                        below = extent + grid.height() + out;
                    }
                }
                let title = if !axis.title.is_empty() && !axis.look.title.overlay {
                    let font = self.font(&axis.look.title.text, self.em);
                    self.title_height(&axis.title, &font)?
                } else {
                    0.
                };
                let beside = x && edge.is_some_and(|out| out != Out::Below);
                if reach.level && !labels.is_empty() && !beside {
                    for (place, half) in reach.halves {
                        ends.push((x, axes.fraction(x, place), half));
                    }
                }
                if let Some(field) = &mut self.fields[i] {
                    field.inner[usize::from(!x)] = reach.inner;
                    field.titles[usize::from(!x)] = title;
                    if x != axes.horizontal {
                        field.tiers = tiers;
                    }
                    field.labels[usize::from(!x)] = labels;
                    field.extents[usize::from(!x)] = reach.end.max(below);
                }
                let place = side(axes, axis, x, i != 0, scattered);
                // Labels inside the plot take no space, but Excel's steps count them.
                let taken = place
                    .labels
                    .filter(|&at| at_edge(at))
                    .map_or(0., |_| extent);
                let counted = place.labels.map_or(0., |_| extent);
                if let Some(out) = edge {
                    if let Some((out, size)) = self.edge_space(axis, x, out, counted) {
                        edges::beside_box(out, size + title, outer, &mut self.plot);
                        edges::beside_box(out, size + title, outer, &mut room);
                    }
                    continue;
                }
                for (area, size) in [(&mut self.plot, taken), (&mut room, counted)] {
                    match (x, place.far) {
                        (true, false) => area.bottom -= size + title,
                        (true, true) => area.top += size + title,
                        (false, false) => area.left += size + title,
                        (false, true) => area.right -= size + title,
                    }
                }
            }
        }
        let names = self.row_names_space()?;
        let sticks = ENDS * self.pt();
        let lead = table::LEAD * self.pt();
        for area in [&mut self.plot, &mut room] {
            match names {
                Some((out, size)) if facing.is_some() => edges::beside_box(out, size, outer, area),
                Some((_, size)) => area.right -= size,
                None => {}
            }
            // The lower edge of a table stays where it is, however large the labels of the axis are.
            if let Some((axes, grid)) = self.axes[0].zip(self.grid.as_ref()) {
                place_table(axes, outer, grid, lead, area);
            }
            let (wide, high) = (area.right - area.left, area.bottom - area.top);
            for &(x, at, half) in &ends {
                if x {
                    area.left = area.left.max(outer.left + half - at * wide);
                    area.right = area.right.min(outer.right - half + (1. - at) * wide);
                } else {
                    area.top = area.top.max(outer.top - sticks + half - (1. - at) * high);
                    area.bottom = area.bottom.min(outer.bottom + sticks - half + at * high);
                }
            }
        }
        Ok(room)
    }

    pub(super) fn scales(&mut self, series: &[Prepared]) -> Result<()> {
        let chart = self.chart;
        let whole = self.plot;
        let mut room = whole;
        // The labels of the first pass show how long the axes really are.
        for _ in 0..2 {
            self.plot = whole;
            self.choose(series, room)?;
            room = self.surround()?;
            // The steps follow the front of a box, which is smaller than its room.
            if let Some((front, depth)) = self.boxed_plot()? {
                room = front;
                if let Some(facing) = depth.facing() {
                    let [wide, high] =
                        [true, false].map(|x| depth.span(depth.edge(facing, front, x, false)));
                    room.right = room.left + wide;
                    room.bottom = room.top + high;
                }
            }
        }
        self.plot.validate()?;
        self.panel(self.plot, &chart.look.plot, 0.)?;
        self.deepen()?;
        for (i, axes) in self.axes.into_iter().enumerate() {
            let Some(axes) = axes else {
                continue;
            };
            let settings = if i == 0 {
                &chart.primary
            } else {
                &chart.secondary
            };
            for (x, axis) in [(true, &settings.x), (false, &settings.y)] {
                self.grid(i, axes, axis, x)?;
            }
        }
        for (i, axes) in self.axes.into_iter().enumerate() {
            let Some(axes) = axes else {
                continue;
            };
            let settings = if i == 0 {
                &chart.primary
            } else {
                &chart.secondary
            };
            for (x, axis) in [(true, &settings.x), (false, &settings.y)] {
                if !axis.hidden {
                    self.axis(i, axes, axis, x)?;
                }
            }
        }
        self.row_names()?;
        if let Some((axes, grid)) = self.axes[0].zip(self.grid.take()) {
            self.table(axes, &grid)?;
        }
        Ok(())
    }

    /// The levels above the labels of a category axis.
    fn tiers(
        &self,
        slot: usize,
        axes: ChartAxes,
        axis: &Axis,
        x: bool,
    ) -> Vec<Vec<(Range<usize>, String)>> {
        let named = axis.look.labels != TickLabels::None && !axis.look.flat_levels;
        let named = named && x != axes.horizontal;
        let Some(field) = self.fields[slot].as_ref().filter(|_| named) else {
            return Vec::new();
        };
        if !matches!(field.domain, Domain::Ordinal) {
            return Vec::new();
        }
        let row = &self.data.series[field.category_series];
        let named = |(places, text): (Range<usize>, &str)| (places, text.to_owned());
        let levels = row.outer.iter().map(|level| row.shown_spans(level));
        levels
            .map(|spans| spans.into_iter().map(named).collect())
            .collect()
    }

    /// The height of one level of categories below or beside the axis.
    fn tier(&self, axis: &Axis, x: bool) -> f64 {
        let font = self.font(&axis.look.text, self.em * 0.8);
        if x { LEVEL * font.em } else { 2.231 * font.em }
    }

    /// How far tick labels reach away from the axis.
    fn reach(
        &mut self,
        axis: &Axis,
        x: bool,
        labels: &[(f64, String)],
        tiers: usize,
    ) -> Result<Reach> {
        let font = self.font(&axis.look.text, self.em * 0.8);
        let level = !font.angle.is_some_and(|angle| angle.abs() > 20.);
        let (Some(first), Some(last)) = (labels.first(), labels.last()) else {
            return Ok(Reach {
                inner: 0.,
                end: 0.,
                level,
                halves: [(0., 0.); 2],
            });
        };
        // The longest texts by characters hold the widest one. Shaping all of them would be slow.
        let mut order: Vec<_> = (0..labels.len()).collect();
        order.sort_by_key(|&index| std::cmp::Reverse(labels[index].1.chars().count()));
        order.truncate(16);
        order.extend(labels.iter().position(|(_, text)| !text.is_ascii()));
        let (mut wide, mut line) = (0_f64, 0_f64);
        for index in order {
            for text in labels[index].1.split('\n') {
                let (width, height) = self.measure(text, &font)?;
                wide = wide.max(width * font.em);
                line = line.max(height * font.em);
            }
        }
        let rows = labels.iter().map(|(_, text)| text.split('\n').count());
        let rows = rows.max().unwrap_or(1) as f64;
        let size = if x && level {
            rows * line
        } else if x {
            wide.min((self.plot.bottom - self.plot.top) * 0.35)
        } else {
            wide.min((self.plot.right - self.plot.left) * 0.35)
        };
        let gap = if x { BELOW } else { BESIDE } * font.em;
        let tier = self.tier(axis, x);
        let inner = if x && tiers > 0 { tier } else { gap + size };
        // A label is never larger than its part of the axis.
        let along = if x {
            self.plot.right - self.plot.left
        } else {
            self.plot.bottom - self.plot.top
        };
        let most = along / labels.len() as f64;
        let mut half = |(place, text): &(f64, String)| -> Result<(f64, f64)> {
            let size = if x {
                self.measure(text, &font)?.0 * font.em
            } else {
                line
            };
            Ok((*place, 0.5 * size.min(most)))
        };
        Ok(Reach {
            inner,
            end: inner + tiers as f64 * tier,
            level,
            halves: [half(first)?, half(last)?],
        })
    }

    /// The labels of all levels, as Excel names a point in a legend.
    pub(super) fn category_text(&self, series: usize, point: usize) -> String {
        let own = self.label_text(series, point);
        let mut parts: Vec<_> = self.data.series[series].outer_labels(point).collect();
        parts.push(&own);
        parts.retain(|part| !part.is_empty());
        parts.join(" ")
    }

    /// The text of a category with the number format of its axis or its cells.
    fn label_text(&self, series: usize, point: usize) -> String {
        let row = &self.data.series[series];
        let source = &self.chart.series[series];
        let axes = if source.secondary {
            &self.chart.secondary
        } else {
            &self.chart.primary
        };
        let axis = if source.kind == ChartKind::Bar {
            &axes.y
        } else {
            &axes.x
        };
        let number = row.category_numbers.as_ref().and_then(|v| *v.get(point)?);
        let stored = axis.look.number_format.as_ref();
        let code = match stored {
            Some(format) if !format.linked => Some(format.code.as_str()),
            _ => row
                .category_format
                .as_deref()
                .or(stored.map(|format| format.code.as_str())),
        };
        number
            .zip(code.filter(|&code| code != "General"))
            .and_then(|(value, code)| ink::formatted(value, code, self.locale, self.system))
            .unwrap_or_else(|| text::category(row, point))
    }

    /// A value as the axis writes it, where the axis is `span` long.
    fn value_text(&self, axis: &Axis, slot: usize, percent: bool, value: f64, span: f64) -> String {
        let stored = axis.look.number_format.as_ref();
        let source = self.data.series.iter().zip(&self.chart.series);
        let mut own = source.filter(|(_, s)| usize::from(s.secondary) == slot);
        let from_cells = own.find_map(|(row, _)| row.value_format.as_deref());
        let code = match stored {
            Some(format) if !format.linked => Some(format.code.as_str()),
            _ if percent => Some("0%"),
            _ => from_cells.or(stored.map(|format| format.code.as_str())),
        }
        .filter(|&code| code != "General");
        let unit = axis.look.scale.unit.map_or(1., |v| v.get());
        let (shown, span) = (value / unit, span / unit);
        let clean = if shown.abs() < span * 1e-12 {
            0.
        } else {
            shown
        };
        code.and_then(|code| ink::formatted(clean, code, self.locale, self.system))
            .unwrap_or_else(|| number(shown, span))
    }

    fn tick_labels(
        &mut self,
        slot: usize,
        axes: ChartAxes,
        axis: &Axis,
        x: bool,
    ) -> Result<Vec<(f64, String)>> {
        let field = self.fields[slot].as_ref().ok_or_else(invalid)?;
        let (domain, owner) = (field.domain, field.category_series);
        let numeric = x == axes.horizontal || matches!(domain, Domain::Numbers);
        if axis.look.labels == TickLabels::None {
            return Ok(Vec::new());
        }
        let stored = axis.look.number_format.as_ref();
        if numeric {
            let (low, high) = if x {
                (axes.x_min, axes.x_max)
            } else {
                (axes.y_min, axes.y_max)
            };
            let text = |value| self.value_text(axis, slot, field.percent, value, high - low);
            return Ok(field.major[usize::from(!x)]
                .iter()
                .map(|&value| (value, text(value)))
                .collect());
        }
        let row = &self.data.series[owner];
        if matches!(domain, Domain::Dates { .. }) {
            let code = match stored {
                Some(format) if !format.linked => format.code.as_str(),
                _ => row
                    .category_format
                    .as_deref()
                    .or(stored.map(|format| format.code.as_str()))
                    .filter(|&code| code != "General")
                    .unwrap_or(self.locale.short_date()),
            };
            return Ok(field.major[usize::from(!x)]
                .iter()
                .filter_map(|&at| {
                    let serial = domain.serial(at)?;
                    let text = ink::formatted(serial, code, self.locale, self.system)?;
                    Some((at, text))
                })
                .collect());
        }
        let count = self
            .chart
            .series
            .iter()
            .zip(&self.data.series)
            .filter(|(s, _)| usize::from(s.secondary) == slot && s.kind != ChartKind::Scatter)
            .map(|(_, row)| (0..row.values.len()).filter(|&i| !row.is_hidden(i)).count())
            .max()
            .unwrap_or(0);
        let shown = (0..row.values.len()).filter(|&i| !row.is_hidden(i));
        let sources: Vec<_> = shown.chain(row.values.len()..).take(count).collect();
        let named = sources.into_iter().enumerate();
        let mut labels: Vec<_> = named
            .map(|(rank, point)| (rank as f64 + 1., self.label_text(owner, point)))
            .collect();
        if axis.look.flat_levels {
            // Each level adds a line below the first point that it names.
            for (places, text) in row.outer.iter().flat_map(|level| row.shown_spans(level)) {
                if let Some((_, label)) = labels.get_mut(places.start) {
                    label.push('\n');
                    label.push_str(text);
                }
            }
        }
        Ok(labels)
    }

    fn grid(&mut self, slot: usize, axes: ChartAxes, axis: &Axis, x: bool) -> Result<()> {
        let field = self.fields[slot].as_mut().ok_or_else(invalid)?;
        let place = usize::from(!x);
        let minor = std::mem::take(&mut field.minor[place]);
        let major = field.major[place].clone();
        let plot = self.plot;
        for (line, values, rgba) in [
            (&axis.look.minor_grid, &minor, MINOR_GRID),
            (&axis.look.major_grid, &major, GRID),
        ] {
            let Some(line) = line else {
                continue;
            };
            let Some(mut pen) = self.pen(Some(line), 1., Some(rgba)) else {
                continue;
            };
            if self.depth.is_some() && self.form == super::ChartForm::Print {
                // Excel 16.0.20625 prints the lines of a scene thinner, but never below this.
                pen.width = (pen.width * SCENE).max(SCENE * ink::PX_PER_PT);
            }
            for &value in values {
                let points = self.across(axes, plot, x, value);
                if let Some(depth) = self.depth {
                    // Along the floor or the side first, and then over the back.
                    let [mut a, mut b] = points;
                    if !x && depth.turned() {
                        std::mem::swap(&mut a, &mut b);
                    }
                    let [near, wall] = depth.ends();
                    let mut line = vec![depth.at(a, near), depth.at(a, wall), depth.at(b, wall)];
                    if x && depth.below() {
                        line.remove(0);
                    }
                    self.stroke(line, false, &pen, None, None)?;
                } else if pen.dash.is_empty() {
                    let [a, b] = points;
                    self.mark(Shape::Line(a, b, pen.width), pen.rgba, None)?;
                } else {
                    self.stroke(points.to_vec(), false, &pen, None, None)?;
                }
            }
        }
        if let Some(field) = &mut self.fields[slot] {
            field.minor[place] = minor;
        }
        Ok(())
    }

    /// The line through the whole plot area at a value of the x or the y axis.
    fn across(&self, axes: ChartAxes, plot: Rect, x: bool, value: f64) -> [Point; 2] {
        let at = axes.fraction(x, value);
        if x {
            let x = plot.left + (plot.right - plot.left) * at;
            [plot.bottom, plot.top].map(|y| Point { x, y })
        } else {
            let y = plot.bottom - (plot.bottom - plot.top) * at;
            [plot.left, plot.right].map(|x| Point { x, y })
        }
    }

    fn axis(&mut self, slot: usize, axes: ChartAxes, axis: &Axis, x: bool) -> Result<()> {
        let mut plot = self.plot;
        if let Some(depth) = self.depth {
            if let Some(facing) = depth.facing() {
                return self.edge_axis(slot, (axes, axis, x), (depth, facing));
            }
            if x && depth.below() {
                return Ok(());
            }
            if !x && depth.turned() {
                let corner = |x, y| depth.at(Point { x, y }, 1.);
                let (a, b) = (corner(plot.left, plot.top), corner(plot.right, plot.bottom));
                plot = Rect {
                    left: a.x,
                    top: a.y,
                    right: b.x,
                    bottom: b.y,
                };
            }
        }
        let secondary = slot != 0;
        let field = self.fields[slot].as_ref().ok_or_else(invalid)?;
        let scattered = matches!(field.domain, Domain::Numbers);
        let place = side(axes, axis, x, secondary, scattered);
        let sign = if x == place.far { -1. } else { 1. };
        let (from, to) = if x {
            (plot.left, plot.right)
        } else {
            (plot.top, plot.bottom)
        };
        let edge = |fraction: f64| {
            if x {
                plot.bottom - (plot.bottom - plot.top) * fraction
            } else {
                plot.left + (plot.right - plot.left) * fraction
            }
        };
        let at = |u, v| {
            if x {
                Point { x: u, y: v }
            } else {
                Point { x: v, y: u }
            }
        };
        let line = edge(place.line);
        let pen = self.pen(axis.look.line.as_ref(), 1., Some(LINE));
        let field = self.fields[slot].as_mut().ok_or_else(invalid)?;
        let valued = x == axes.horizontal || matches!(field.domain, Domain::Numbers);
        let index = usize::from(!x);
        let labels = std::mem::take(&mut field.labels[index]);
        let (extent, inner, title) = (
            field.extents[index],
            field.inner[index],
            field.titles[index],
        );
        let tiers = if x == axes.horizontal {
            Vec::new()
        } else {
            std::mem::take(&mut field.tiers)
        };
        let ticks = [
            (
                axis.look.minor_tick,
                std::mem::take(&mut field.minor[index]),
                0.2,
            ),
            (
                axis.look.major_tick,
                std::mem::take(&mut field.major[index]),
                0.35,
            ),
        ];
        let along = |value: f64| {
            let fraction = axes.fraction(x, value);
            if x {
                plot.left + (plot.right - plot.left) * fraction
            } else {
                plot.bottom - (plot.bottom - plot.top) * fraction
            }
        };
        if let Some(pen) = &pen {
            if pen.dash.is_empty() {
                let shape = Shape::Line(at(from, line), at(to, line), pen.width);
                self.mark(shape, pen.rgba, None)?;
            } else {
                self.stroke(vec![at(from, line), at(to, line)], false, pen, None, None)?;
            }
            for (kind, values, length) in &ticks {
                let length = length * self.em * sign;
                let (inner, outer) = match kind {
                    TickMark::None => continue,
                    TickMark::Inside => (-length, 0.),
                    TickMark::Outside => (0., length),
                    TickMark::Cross => (-length, length),
                };
                for &value in values {
                    let u = along(value);
                    let shape = Shape::Line(at(u, line + inner), at(u, line + outer), pen.width);
                    self.mark(shape, pen.rgba, None)?;
                }
            }
        }
        let base = place.labels.map_or(line, edge);
        if !axis.title.is_empty() {
            let mut font = self.font(&axis.look.title.text, self.em);
            let out = if tiers.is_empty() { OVERHANG } else { 6. } * self.pt();
            let reach = if place.labels.is_some_and(at_edge) {
                (extent - out).max(0.)
            } else {
                0.
            };
            let high = if title > 0. { title } else { 1.5 * font.em };
            let center = at(from.midpoint(to), base + sign * (reach + 0.5 * high));
            let turn = font.angle.take().unwrap_or(if x { 0. } else { -90. });
            let slot = if turn.abs() < 45. && !x {
                (extent.max(font.em * 4.), 1.3 * high)
            } else if x {
                (to - from, 1.3 * high)
            } else {
                (1.3 * high, to - from)
            };
            let kind = LabelKind::AxisTitle { secondary, x };
            self.boxed(
                kind,
                axis.title.clone(),
                center,
                slot,
                &font,
                turn,
                &axis.look.title.shape,
            )?;
        }
        if labels.is_empty() {
            return Ok(());
        }
        let mut font = self.font(&axis.look.text, self.em * 0.8);
        let em = font.em / 0.8;
        let tier = self.tier(axis, x);
        let gap = if x { BELOW } else { BESIDE } * font.em;
        let layered = !tiers.is_empty();
        let extent = inner;
        let mut dividers = Vec::new();
        if !tiers.is_empty() && matches!(axis.look.major_tick, TickMark::Outside | TickMark::Cross)
        {
            dividers.extend(ticks[1].1.iter().map(|&value| (value, extent)));
        }
        let count = labels.len();
        for (index, level) in tiers.into_iter().enumerate() {
            let near = extent + index as f64 * tier;
            let (low, high) = if x {
                (axes.x_min, axes.x_max)
            } else {
                (axes.y_min, axes.y_max)
            };
            let edge = |place: usize| (place as f64 + 0.5).clamp(low, high);
            let starts = level.iter().map(|(places, _)| places.start);
            let mut edges: Vec<_> = starts.chain([0, count]).collect();
            edges.sort_unstable();
            edges.dedup();
            dividers.extend(edges.into_iter().map(|place| (edge(place), near + tier)));
            for (places, text) in level {
                let ends = [places.start, places.end].map(|place| along(edge(place)));
                let wide = (ends[1] - ends[0]).abs() * 0.96;
                let middle = if x { 0.66 } else { 0.5 } * tier;
                let center = at(ends[0].midpoint(ends[1]), base + sign * (near + middle));
                let (slot, turn) = if x {
                    ((wide, em), 0.)
                } else {
                    ((em, wide), -90.)
                };
                let kind = LabelKind::Tick { secondary, x };
                self.label(kind, text, center, slot, &font, turn)?;
            }
        }
        if let Some(pen) = &pen {
            for (value, length) in dividers {
                let line = [0., length].map(|length| at(along(value), base + sign * length));
                self.stroke(line.to_vec(), false, pen, None, None)?;
            }
        }
        let turn = font.angle.take().unwrap_or(0.);
        let turned = turn.abs() > 20.;
        let room = em * if x && !turned { 2.5 } else { 1.15 };
        let most = ((to - from) / room).floor().max(1.) as usize;
        // Labels of values stand at both ends of the axis, those of categories between them.
        let mut wide = 0_f64;
        let gaps = labels.len().saturating_sub(1).max(1) as f64;
        if valued && x && !turned {
            for (_, text) in &labels {
                wide = wide.max(self.measure(text, &font)?.0 * font.em);
            }
        }
        let skip = match axis.look.label_step {
            Some(step) => step.max(1) as usize,
            None if valued && !(x && turned) => {
                let need = if x { wide } else { font.em };
                (need * gaps / (to - from)).ceil().max(1.) as usize
            }
            None => labels.len().div_ceil(most),
        };
        let spacing = if valued {
            (to - from) * skip as f64 / gaps
        } else {
            (to - from) / labels.len().div_ceil(skip) as f64
        };
        for (value, label) in labels.into_iter().step_by(skip) {
            let size = extent - gap;
            let slot = match (x, turned) {
                (true, false) => ((spacing * 0.96).max(wide), 1.5 * size),
                (true, true) => (size.max(spacing * 0.96), size),
                (false, _) => (size, spacing * 0.96),
            };
            // Labels beside an axis end at the same distance from it.
            let out = if x && layered {
                0.585 * tier
            } else if x {
                gap + 0.5 * size
            } else {
                gap + 0.5 * (self.measure(&label, &font)?.0 * font.em).min(size)
            };
            let center = at(along(value), base + sign * out);
            self.label(
                LabelKind::Tick { secondary, x },
                label,
                center,
                slot,
                &font,
                turn,
            )?;
        }
        Ok(())
    }
}

/// The range and the ticks of a date axis, in units of its base.
fn dates(domain: Domain, stored: &AxisScale, [left, right]: [f64; 2], between: bool) -> Scale {
    let Domain::Dates { unit, system } = domain else {
        return Scale {
            low: 0.5,
            high: 1.5,
            major: Vec::new(),
            minor: Vec::new(),
        };
    };
    let fixed = [stored.minimum, stored.maximum].map(|v| domain.place(0, v.map(|v| v.get())));
    let (left, right) = if left > right {
        (1., 1.)
    } else {
        (left, right)
    };
    let from = fixed[0].unwrap_or(left);
    let to = fixed[1].unwrap_or(right).max(from);
    let settings = stored.dates.unwrap_or_default();
    let ticks = |step: Option<f64>, step_unit: Option<TimeUnit>| -> Vec<f64> {
        let step_unit = step_unit.unwrap_or(unit).max(unit);
        let count = step.unwrap_or(1.).max(1.).round();
        let months = match (unit, step_unit) {
            (TimeUnit::Days, TimeUnit::Months) => count,
            (TimeUnit::Days, TimeUnit::Years) => count * 12.,
            (TimeUnit::Months, TimeUnit::Years) => return steps(from, to, count * 12.),
            _ => return steps(from, to, count),
        };
        let Ok((year, month, day)) = system.date(from as i64) else {
            return Vec::new();
        };
        let first = i64::from(year) * 12 + i64::from(month) - 1;
        (0..TICKS as i64)
            .map_while(|i| {
                let place = first + i * months as i64;
                let year = i32::try_from(place.div_euclid(12)).ok()?;
                let month = place.rem_euclid(12) as u8 + 1;
                // The last day stands in for a day that the month does not have.
                let serial = (0..4)
                    .find_map(|back| system.serial(year, month, day.saturating_sub(back)).ok())?;
                Some(serial as f64).filter(|&at| at <= to)
            })
            .collect()
    };
    let half = if between || from == to { 0.5 } else { 0. };
    Scale {
        low: from - half,
        high: to + half,
        major: ticks(stored.major.map(|v| v.get()), settings.major),
        minor: ticks(stored.minor.map(|v| v.get()), settings.minor),
    }
}

mod edges;
mod radar;
#[cfg(test)]
mod tests;
