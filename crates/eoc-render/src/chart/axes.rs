use super::{
    Builder, ChartKind, LabelKind, Point, Rect, RenderError, Result, Shape, ink, invalid,
    series::Prepared, text,
};
use eoc_model::format::DateSystem;
use std::mem::size_of;

use eoc_model::{Axis, AxisScale, Crossing, SeriesData, Stacking, TickLabels, TickMark, TimeUnit};

const LINE: [u8; 4] = [117, 132, 151, 255];
const GRID: [u8; 4] = [223, 229, 236, 255];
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
    pub category_series: usize,
}

fn range(mut lo: f64, mut hi: f64, zero: bool) -> Result<(f64, f64, usize)> {
    if lo > hi {
        return Ok((0., 1., 0));
    }
    if zero {
        lo = lo.min(0.);
        hi = hi.max(0.);
    }
    if lo == hi {
        let padding = if lo == 0. { 1. } else { lo.abs() * 0.1 };
        lo -= padding;
        hi += padding;
    }
    let step = (hi - lo) / 5.;
    if !step.is_finite() || step <= 0. {
        return Err(RenderError::InvalidGeometry);
    }
    let unit = 10_f64.powf(step.log10().floor());
    let spacing = [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|n| n * unit)
        .find(|&n| n >= step)
        .ok_or(RenderError::InvalidGeometry)?;
    let min = (lo / spacing).floor() * spacing;
    let max = (hi / spacing).ceil() * spacing;
    let count = ((max - min) / spacing).round() as usize;
    if !(1..=10).contains(&count) || !(max - min).is_finite() {
        return Err(RenderError::InvalidGeometry);
    }
    Ok((min, max, count))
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

fn nice(span: f64) -> Result<f64> {
    let (_, _, count) = range(0., span, true)?;
    let (_, high, _) = range(0., span, true)?;
    Ok(high / count as f64)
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

fn scale(low: f64, high: f64, zero: bool, stored: &AxisScale) -> Result<Scale> {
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
    let step = stored.major.map(|v| v.get());
    let (mut from, mut to, count) = range(low, high, zero)?;
    let mut size = (to - from) / count.max(1) as f64;
    let major = if fixed == [None; 2] && step.is_none() {
        (0..=count)
            .filter(|_| count > 0)
            .map(|i| from + (to - from) * (i as f64 / count as f64))
            .collect()
    } else {
        from = fixed[0].unwrap_or(from);
        to = fixed[1].unwrap_or(to);
        if to <= from {
            to = from + size;
        }
        size = match step {
            Some(step) => step,
            None => nice(to - from)?,
        };
        while (to - from) / size > 200. {
            size *= 10.;
        }
        if fixed[0].is_none() {
            from = (from / size + 1e-9).floor() * size;
        }
        if fixed[1].is_none() {
            to = from + ((to - from) / size - 1e-9).ceil() * size;
        }
        steps(from, to, size)
    };
    if !(to - from).is_finite() || to <= from {
        return Err(RenderError::InvalidGeometry);
    }
    let small = stored.minor.map_or(size / 5., |v| v.get());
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

fn side(axes: ChartAxes, axis: &Axis, x: bool, secondary: bool) -> Side {
    let (low, high) = if x {
        (axes.y_min, axes.y_max)
    } else {
        (axes.x_min, axes.x_max)
    };
    let numeric = x != axes.horizontal;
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

    pub(super) fn scales(&mut self, series: &[Prepared]) -> Result<()> {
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
            let values = scale(low, high, categories != 0, &along.look.scale)?;
            let place = match domain {
                Domain::Numbers => scale(left, right, false, &across.look.scale)?,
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
                category_series,
            });
            self.reserve(size_of::<Field>())?;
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
                if axis.hidden {
                    continue;
                }
                let labels = self.tick_labels(i, axes, axis, x)?;
                let extent = self.extent(axis, x, &labels);
                if let Some(field) = &mut self.fields[i] {
                    field.labels[usize::from(!x)] = labels;
                    field.extents[usize::from(!x)] = extent;
                }
                let place = side(axes, axis, x, i != 0);
                let mut size = if place.labels.is_some_and(at_edge) {
                    extent
                } else {
                    0.
                };
                if !axis.title.is_empty() && !axis.look.title.overlay {
                    size += 1.25 * self.font(&axis.look.title.text, self.em).em;
                }
                match (x, place.far) {
                    (true, false) => self.plot.bottom -= size,
                    (true, true) => self.plot.top += size,
                    (false, false) => self.plot.left += size,
                    (false, true) => self.plot.right -= size,
                }
            }
        }
        self.plot.validate()?;
        self.panel(self.plot, &chart.look.plot, 0.)?;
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
        Ok(())
    }

    /// How far tick labels reach away from the axis.
    fn extent(&self, axis: &Axis, x: bool, labels: &[(f64, String)]) -> f64 {
        let font = self.font(&axis.look.text, self.em * 0.8);
        let em = font.em / 0.8;
        let longest = labels.iter().map(|(_, text)| text.chars().count()).max();
        let wide = longest.unwrap_or(0) as f64 * 0.55 * font.em + 0.6 * em;
        let turned = font.angle.is_some_and(|angle| angle.abs() > 20.);
        if x && !turned {
            1.35 * em
        } else if x {
            wide.clamp(1.35 * em, (self.plot.bottom - self.plot.top) * 0.35)
        } else {
            let most = (self.plot.right - self.plot.left) * 0.3;
            wide.max(3.4 * em).min(most.max(3.4 * em))
        }
    }

    /// The text of a category with the number format of its axis or its cells.
    pub(super) fn category_text(&self, series: usize, point: usize) -> String {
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
            let source = self.data.series.iter().zip(&self.chart.series);
            let mut own = source.filter(|(_, s)| usize::from(s.secondary) == slot);
            let from_cells = own.find_map(|(row, _)| row.value_format.as_deref());
            let code = match stored {
                Some(format) if !format.linked => Some(format.code.as_str()),
                _ if field.percent => Some("0%"),
                _ => from_cells.or(stored.map(|format| format.code.as_str())),
            }
            .filter(|&code| code != "General");
            let unit = axis.look.scale.unit.map_or(1., |v| v.get());
            return Ok(field.major[usize::from(!x)]
                .iter()
                .map(|&value| {
                    let shown = value / unit;
                    let text = code
                        .and_then(|code| {
                            let clean = if shown.abs() < (high - low) / unit * 1e-12 {
                                0.
                            } else {
                                shown
                            };
                            ink::formatted(clean, code, self.locale, self.system)
                        })
                        .unwrap_or_else(|| number(shown, (high - low) / unit));
                    (value, text)
                })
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
        Ok(sources
            .into_iter()
            .enumerate()
            .map(|(rank, point)| (rank as f64 + 1., self.category_text(owner, point)))
            .collect())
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
            let Some(pen) = self.pen(Some(line), 1., Some(rgba)) else {
                continue;
            };
            for &value in values {
                let points = self.across(axes, plot, x, value);
                if pen.dash.is_empty() {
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
        let plot = self.plot;
        let secondary = slot != 0;
        let place = side(axes, axis, x, secondary);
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
        let index = usize::from(!x);
        let labels = std::mem::take(&mut field.labels[index]);
        let extent = field.extents[index];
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
            let reach = if place.labels.is_some_and(at_edge) {
                extent
            } else {
                0.
            };
            let center = at(from.midpoint(to), base + sign * (reach + 0.55 * font.em));
            let turn = font.angle.take().unwrap_or(if x { 0. } else { -90. });
            let slot = if turn.abs() < 45. && !x {
                (extent.max(font.em * 4.), font.em * 1.1)
            } else if x {
                (to - from, font.em * 1.1)
            } else {
                (font.em * 1.1, to - from)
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
        let turn = font.angle.take().unwrap_or(0.);
        let turned = turn.abs() > 20.;
        let room = em * if x && !turned { 2.5 } else { 1.15 };
        let most = ((to - from) / room).floor().max(1.) as usize;
        let skip = match axis.look.label_step {
            Some(step) => step.max(1) as usize,
            None => labels.len().div_ceil(most),
        };
        let spacing = (to - from) / labels.len().div_ceil(skip) as f64;
        for (value, label) in labels.into_iter().step_by(skip) {
            let slot = match (x, turned) {
                (true, false) => (spacing * 0.96, em),
                (true, true) => (extent.max(spacing * 0.96), extent - 0.3 * em),
                (false, _) => (extent - 0.4 * em, spacing * 0.96),
            };
            let center = at(along(value), base + sign * extent * 0.5);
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
