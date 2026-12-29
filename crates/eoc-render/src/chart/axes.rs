use super::{
    Builder, ChartKind, LabelKind, Point, Rect, RenderError, Result, Shape, invalid,
    series::Prepared, text,
};
use eoc_model::Axis;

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
    categories: usize,
    category_series: usize,
    x_steps: usize,
    y_steps: usize,
}

impl ChartAxes {
    pub fn project(self, plot: Rect, value: Point) -> Point {
        let mut x = (value.x - self.x_min) / (self.x_max - self.x_min);
        let mut y = (value.y - self.y_min) / (self.y_max - self.y_min);
        if self.x_reversed {
            x = 1. - x;
        }
        if self.y_reversed {
            y = 1. - y;
        }
        Point {
            x: plot.left + (plot.right - plot.left) * x,
            y: plot.bottom - (plot.bottom - plot.top) * y,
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

fn number(value: f64, span: f64) -> String {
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

impl Builder<'_> {
    pub(super) fn scales(&mut self, series: &[Prepared]) -> Result<()> {
        for secondary in [false, true] {
            let settings = if secondary {
                &self.chart.secondary
            } else {
                &self.chart.primary
            };
            let mut horizontal = false;
            let mut columns = false;
            let mut categories = 0;
            let mut category_series = None;
            let mut used = false;
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
            for (i, source) in self.chart.series.iter().enumerate() {
                if source.secondary != secondary {
                    continue;
                }
                used = true;
                horizontal |= source.kind == ChartKind::Bar;
                columns |= source.kind == ChartKind::Column;
                if source.kind != ChartKind::Scatter {
                    categories = categories.max(series[i].values.len());
                    if category_series.is_none()
                        || (source.categories.is_some()
                            && self.data.series[category_series.unwrap_or(i)]
                                .categories
                                .is_none())
                    {
                        category_series = Some(i);
                    }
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
            let domain = if categories != 0 {
                (left.min(0.5), right.max(categories as f64 + 0.5), 0)
            } else {
                range(left, right, false)?
            };
            let values = range(low, high, categories != 0)?;
            let ((x_min, x_max, x_steps), (y_min, y_max, y_steps)) = if horizontal {
                (values, domain)
            } else {
                (domain, values)
            };
            let axes = ChartAxes {
                horizontal,
                x_min,
                x_max,
                y_min,
                y_max,
                x_reversed: settings.x.reversed,
                y_reversed: settings.y.reversed,
                categories,
                category_series: category_series.unwrap_or(0),
                x_steps,
                y_steps,
            };
            self.axes[usize::from(secondary)] = Some(axes);
            for (x, axis) in [(true, &settings.x), (false, &settings.y)] {
                if axis.hidden {
                    continue;
                }
                let size = self.em
                    * (if x { 1.35 } else { 3.4 } + if axis.title.is_empty() { 0. } else { 1.25 });
                match (x, secondary) {
                    (true, false) => self.plot.bottom -= size,
                    (true, true) => self.plot.top += size,
                    (false, false) => self.plot.left += size,
                    (false, true) => self.plot.right -= size,
                }
            }
        }
        self.plot.validate()?;
        let chart = self.chart;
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
                    self.axis(axes, axis, x, i != 0)?;
                }
            }
        }
        Ok(())
    }

    fn axis(&mut self, axes: ChartAxes, axis: &Axis, x: bool, secondary: bool) -> Result<()> {
        let plot = self.plot;
        let em = self.em;
        let along = x;
        let domain = x != axes.horizontal;
        let (from, to, edge, sign) = match (along, secondary) {
            (true, false) => (plot.left, plot.right, plot.bottom, 1.),
            (true, true) => (plot.left, plot.right, plot.top, -1.),
            (false, false) => (plot.top, plot.bottom, plot.left, -1.),
            (false, true) => (plot.top, plot.bottom, plot.right, 1.),
        };
        let at = |u, v| {
            if along {
                Point { x: u, y: v }
            } else {
                Point { x: v, y: u }
            }
        };
        let tick_extent = if along { 1.35 * em } else { 3.4 * em };
        self.mark(
            Shape::Line(at(from, edge), at(to, edge), 1.),
            [117, 132, 151, 255],
            None,
        )?;
        if !axis.title.is_empty() {
            let center = at(from.midpoint(to), edge + sign * (tick_extent + 0.55 * em));
            let slot = if along {
                (to - from, em * 1.1)
            } else {
                (em * 1.1, to - from)
            };
            self.label(
                LabelKind::AxisTitle { secondary, x },
                axis.title.clone(),
                center,
                slot,
                em,
                !along,
            )?;
        }
        let (low, high, steps) = if x {
            (axes.x_min, axes.x_max, axes.x_steps)
        } else {
            (axes.y_min, axes.y_max, axes.y_steps)
        };
        let count = if domain && axes.categories > 0 {
            axes.categories
        } else if steps > 0 {
            steps + 1
        } else {
            0
        };
        if count == 0 {
            return Ok(());
        }
        let max = ((to - from) / (em * if along { 2.5 } else { 1.15 }))
            .floor()
            .max(1.) as usize;
        let skip = count.div_ceil(max);
        let spacing = (to - from) / count.div_ceil(skip) as f64;
        for i in (0..count).step_by(skip) {
            let (value, label) = if domain && axes.categories != 0 {
                (
                    i as f64 + 1.,
                    text::category(&self.data.series[axes.category_series], i),
                )
            } else {
                let value = low + (high - low) * (i as f64 / steps as f64);
                (value, number(value, high - low))
            };
            let coord = if x {
                Point {
                    x: value,
                    y: axes.y_min,
                }
            } else {
                Point {
                    x: axes.x_min,
                    y: value,
                }
            };
            let p = axes.project(plot, coord);
            let u = if along { p.x } else { p.y };
            if !domain && (!secondary || self.axes[0].is_none()) {
                let far = match (along, secondary) {
                    (true, false) => plot.top,
                    (true, true) => plot.bottom,
                    (false, false) => plot.right,
                    (false, true) => plot.left,
                };
                let color = if value == 0. {
                    [142, 156, 169, 255]
                } else {
                    [223, 229, 236, 255]
                };
                self.mark(Shape::Line(at(u, edge), at(u, far), 1.), color, None)?;
            }
            let slot = if along {
                (spacing * 0.96, em)
            } else {
                (em * 3., spacing * 0.96)
            };
            let center = at(u, edge + sign * tick_extent * 0.5);
            self.label(
                LabelKind::Tick { secondary, x },
                label,
                center,
                slot,
                em * 0.8,
                false,
            )?;
        }
        Ok(())
    }
}
