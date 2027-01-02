//! Error bars as Excel 16.0.20625 places them.

use super::series::{Prepared, clipped, covers};
use super::{Builder, ChartAxes, ChartHit, Point, Result, ink, invalid};
use eoc_model::{ErrorAmount, ErrorBars, ErrorSides};

/// The whole length of the line that closes an end, in points.
const CAP: f64 = 4.5;

/// The values from which to which one bar reaches, and whether its lower and upper part are drawn.
pub(super) struct Reach {
    pub ends: [f64; 2],
    shown: [bool; 2],
}

/// The reach at every point with a value. `own` are the amounts above and below from the chart.
pub(super) fn reaches(
    bars: &ErrorBars,
    row: &Prepared,
    own: Option<&[Vec<Option<f64>>; 2]>,
) -> Vec<Reach> {
    let along = |p: Point| if bars.across { p.x } else { p.y };
    let known: Vec<_> = (0..row.values.len())
        .filter_map(|i| Some((i, row.values[i]?)))
        .collect();
    let count = known.len() as f64;
    let mean = known.iter().map(|&(_, p)| along(p)).sum::<f64>() / count;
    let squares = known.iter().map(|&(_, p)| (along(p) - mean).powi(2));
    let deviation = (squares.sum::<f64>() / (count - 1.)).sqrt();
    let drawn = [
        bars.sides != ErrorSides::Plus,
        bars.sides != ErrorSides::Minus,
    ];
    let reach = |&(i, p): &(usize, Point)| {
        let (value, unit) = if bars.across {
            (p.x, 1.)
        } else {
            (p.y - row.floors[i], row.units[i])
        };
        let both = |size: f64| [Some(size); 2];
        let (center, sizes) = match &bars.amount {
            ErrorAmount::Fixed(n) => (along(p), both(n.get() * unit)),
            ErrorAmount::Percent(n) => (along(p), both(n.get() / 100. * value)),
            ErrorAmount::Deviations(n) => (mean, both(n.get() * deviation)),
            ErrorAmount::Standard => (along(p), both(deviation / count.sqrt())),
            ErrorAmount::Own { .. } => {
                let amount = |side: usize| {
                    // A single amount holds for all points, and a short list for the first ones.
                    let amounts = &own?[side];
                    let place = if amounts.len() == 1 { 0 } else { row.ranks[i] };
                    Some(amounts.get(place).copied()?? * unit)
                };
                (along(p), [amount(1), amount(0)])
            }
        };
        let size = |side: usize| sizes[side].filter(|_| drawn[side]);
        Reach {
            ends: [
                center - size(0).unwrap_or(0.),
                center + size(1).unwrap_or(0.),
            ],
            shown: [size(0).is_some(), size(1).is_some()],
        }
    };
    let mut reaches: Vec<_> = known.iter().map(reach).collect();
    // A single value has no deviation.
    if reaches
        .iter()
        .flat_map(|reach| reach.ends)
        .any(|end| !end.is_finite())
    {
        reaches.clear();
    }
    reaches
}

impl Builder<'_> {
    pub(super) fn errors(&mut self, series: usize, row: &Prepared) -> Result<()> {
        let source = &self.chart.series[series];
        let axes = self.axes[usize::from(source.secondary)].ok_or_else(invalid)?;
        for (place, bars) in source.look.errors.iter().enumerate() {
            let black = Some([0, 0, 0, 255]);
            let Some(pen) = self.pen(bars.line.as_ref(), 0.75 * ink::PX_PER_PT, black) else {
                continue;
            };
            let raw: Vec<_> = row.values.iter().flatten().copied().collect();
            let own = self.points.iter().filter(|p| p.series == series);
            let places: Vec<_> = own.map(|p| (p.point, p.anchor)).collect();
            let own = self.data.series[series].errors.get(place);
            let reaches = reaches(bars, row, own);
            for ((&(point, anchor), raw), reach) in places.iter().zip(raw).zip(reaches) {
                self.error_bar(bars, axes, &pen, (series, point, anchor), raw, reach)?;
            }
        }
        Ok(())
    }

    fn error_bar(
        &mut self,
        bars: &ErrorBars,
        axes: ChartAxes,
        pen: &ink::Pen,
        (series, point, anchor): (usize, usize, Point),
        raw: Point,
        reach: Reach,
    ) -> Result<()> {
        let plot = self.plot;
        let level = bars.across != axes.horizontal;
        if reach.shown == [false; 2] {
            return Ok(());
        }
        let [from, to] = reach.ends.map(|end| {
            let value = if bars.across {
                Point { x: end, y: raw.y }
            } else {
                Point { x: raw.x, y: end }
            };
            let at = axes.observation(plot, value);
            // A bar beside others keeps its own place in the category.
            if level {
                Point {
                    x: at.x,
                    y: anchor.y,
                }
            } else {
                Point {
                    x: anchor.x,
                    y: at.y,
                }
            }
        });
        let hit = Some(ChartHit {
            series,
            point: None,
        });
        if let Some([a, b]) = clipped(plot, from, to)
            && a != b
        {
            self.stroke(vec![a, b], false, pen, hit, Some(point))?;
        }
        if !bars.capped {
            return Ok(());
        }
        let half = 0.5 * CAP * ink::PX_PER_PT;
        let caps = [(from, reach.shown[0]), (to, reach.shown[1])];
        for (at, _) in caps
            .into_iter()
            .filter(|&(at, shown)| shown && covers(plot, at))
        {
            let (dx, dy) = if level { (0., half) } else { (half, 0.) };
            let ends = [-1., 1.].map(|side| Point {
                x: at.x + side * dx,
                y: at.y + side * dy,
            });
            self.stroke(ends.to_vec(), false, pen, hit, Some(point))?;
        }
        Ok(())
    }
}
