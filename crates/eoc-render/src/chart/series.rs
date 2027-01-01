use super::{
    Builder, ChartAxes, ChartHit, ChartKind, ChartPoint, LabelKind, Point, Rect, RenderError,
    Result, Shape, invalid, paint::polar, palette, text, trend,
};
use eoc_model::{Series, SeriesData};
use std::f64::consts::TAU;
use std::mem::{size_of, size_of_val};

pub(super) struct Prepared {
    pub values: Vec<Option<Point>>,
    pub trends: Vec<Vec<Point>>,
}

fn coordinates(series: &Series, data: &SeriesData, i: usize) -> Result<Option<Point>> {
    let Some(y) = data.values[i] else {
        return Ok(None);
    };
    let x = if series.kind == ChartKind::Scatter {
        let Some(category) = data.categories.as_ref().and_then(|v| v[i].as_ref()) else {
            return Ok(None);
        };
        category.trim().parse::<f64>().map_err(|_| invalid())?
    } else {
        i as f64 + 1.
    };
    Ok(Some(Point { x, y }))
}

// The step between bars of one group and the painted width of each bar.
fn bar_widths(plot: Rect, axes: ChartAxes, count: u32, gap: Option<u16>) -> [f64; 2] {
    let span = if axes.horizontal {
        plot.bottom - plot.top
    } else {
        plot.right - plot.left
    };
    let slot = span / axes.category_span();
    match gap {
        Some(gap) => [slot / (f64::from(count) + f64::from(gap) / 100.); 2],
        None => {
            let step = slot * 0.76 / f64::from(count);
            [step, step * 0.92]
        }
    }
}

impl Builder<'_> {
    pub(super) fn cartesian(&mut self) -> Result<()> {
        let chart = self.chart;
        let data = self.data;
        let mut prepared = Vec::new();
        let mut counts = [0; 2];
        for (s, row) in chart.series.iter().zip(&data.series) {
            self.reserve(size_of::<Prepared>() + row.values.len() * size_of::<Option<Point>>())?;
            let values = (0..row.values.len())
                .map(|i| coordinates(s, row, i))
                .collect::<Result<Vec<_>>>()?;
            let trends = if let Some(kind) = s.trendline {
                trend::samples(kind, &values)?
            } else {
                Vec::new()
            };
            for run in &trends {
                self.reserve(size_of_val(run.as_slice()))?;
            }
            if matches!(s.kind, ChartKind::Bar | ChartKind::Column) {
                counts[usize::from(s.kind == ChartKind::Bar)] += 1;
            }
            prepared.push(Prepared { values, trends });
        }
        self.scales(&prepared)?;
        let plot = self.plot;
        let mut rank = [0; 2];
        for (series, source) in chart.series.iter().enumerate() {
            let group = usize::from(source.secondary);
            let axes = self.axes[group].ok_or_else(invalid)?;
            let bar = matches!(source.kind, ChartKind::Bar | ChartKind::Column);
            let band = usize::from(axes.horizontal);
            for (point, value) in prepared[series].values.iter().enumerate() {
                let Some(raw) = value else {
                    continue;
                };
                let mut anchor = axes.observation(plot, *raw);
                let mut position = anchor;
                if bar {
                    let total = f64::from(counts[band]);
                    let gap = chart.look.gap_width[group];
                    let [width, _] = bar_widths(plot, axes, counts[band], gap);
                    let offset = width * (f64::from(rank[band]) - (total - 1.) * 0.5);
                    let zero = axes.observation(plot, Point { x: raw.x, y: 0. });
                    if axes.horizontal {
                        anchor.y += offset;
                        position = Point {
                            x: zero.x.midpoint(anchor.x),
                            y: anchor.y,
                        };
                    } else {
                        anchor.x += offset;
                        position = Point {
                            x: anchor.x,
                            y: zero.y.midpoint(anchor.y),
                        };
                    }
                }
                self.reserve(size_of::<ChartPoint>())?;
                self.points.push(ChartPoint {
                    series,
                    point,
                    kind: source.kind,
                    position,
                    anchor,
                    rgba: palette(series),
                });
            }
            if bar {
                rank[band] += 1;
            }
        }
        // Fill to zero before drawing columns and lines, with a break at each missing observation.
        for (series, source) in chart.series.iter().enumerate() {
            if source.kind != ChartKind::Area {
                continue;
            }
            let axes = self.axes[usize::from(source.secondary)].ok_or_else(invalid)?;
            let mut rgba = palette(series);
            rgba[3] = 118;
            for (at, pair) in prepared[series].values.windows(2).enumerate() {
                if let [Some(a), Some(b)] = pair {
                    let area = [*a, *b, Point { x: b.x, y: 0. }, Point { x: a.x, y: 0. }];
                    let vertices = area.map(|p| axes.observation(plot, p));
                    self.segment(Shape::Area(vertices), rgba, series, at + 1)?;
                }
            }
        }
        for i in 0..self.points.len() {
            let p = self.points[i];
            if matches!(p.kind, ChartKind::Bar | ChartKind::Column) {
                let group = usize::from(chart.series[p.series].secondary);
                let axes = self.axes[group].ok_or_else(invalid)?;
                let gap = chart.look.gap_width[group];
                let count = counts[usize::from(axes.horizontal)];
                let [_, width] = bar_widths(plot, axes, count, gap);
                self.column(p, axes, width * 0.5)?;
            }
        }
        for (series, row) in prepared.into_iter().enumerate() {
            let source = &chart.series[series];
            let axes = self.axes[usize::from(source.secondary)].ok_or_else(invalid)?;
            let hit = Some(ChartHit {
                series,
                point: None,
            });
            let mut rgba = palette(series);
            if matches!(source.kind, ChartKind::Line | ChartKind::Area) {
                for (at, pair) in row.values.windows(2).enumerate() {
                    if let [Some(a), Some(b)] = pair {
                        let segment =
                            Shape::Line(axes.observation(plot, *a), axes.observation(plot, *b), 2.);
                        self.segment(segment, rgba, series, at + 1)?;
                    }
                }
            }
            for component in &mut rgba[..3] {
                *component = (u16::from(*component) * 3 / 5) as u8;
            }
            for mut run in row.trends {
                for point in &mut run {
                    *point = axes.observation(plot, *point);
                }
                if run.len() == 1 {
                    self.mark(Shape::Dot(run[0], 2.), rgba, hit)?;
                } else {
                    self.mark(Shape::Trend(run), rgba, hit)?;
                }
            }
        }
        for i in 0..self.points.len() {
            let p = self.points[i];
            let hit = ChartHit {
                series: p.series,
                point: Some(p.point),
            };
            if matches!(
                p.kind,
                ChartKind::Line | ChartKind::Area | ChartKind::Scatter
            ) {
                self.mark(
                    Shape::Dot(p.anchor, (self.em * 0.23).clamp(1., 6.)),
                    p.rgba,
                    Some(hit),
                )?;
            }
            let source = &chart.series[p.series];
            let row = &data.series[p.series];
            let value = row.values[p.point].ok_or_else(invalid)?;
            let label = text::data_text(source.labels, row, p.point, value, None);
            if !label.is_empty() {
                self.point_label(p, hit, label)?;
            }
        }
        Ok(())
    }

    fn column(&mut self, point: ChartPoint, axes: ChartAxes, half: f64) -> Result<()> {
        let center = point.position;
        let (dx, dy) = if axes.horizontal {
            ((center.x - point.anchor.x).abs(), half)
        } else {
            (half, (center.y - point.anchor.y).abs())
        };
        let a = Point {
            x: center.x - dx,
            y: center.y - dy,
        };
        let b = Point {
            x: center.x + dx,
            y: center.y + dy,
        };
        let mark = if a.x as f32 == b.x as f32 || a.y as f32 == b.y as f32 {
            Shape::Line(a, b, 1.)
        } else {
            Shape::Box(Rect {
                left: a.x,
                right: b.x,
                top: a.y,
                bottom: b.y,
            })
        };
        self.mark(
            mark,
            point.rgba,
            Some(ChartHit {
                series: point.series,
                point: Some(point.point),
            }),
        )
    }

    fn point_label(&mut self, point: ChartPoint, hit: ChartHit, label: String) -> Result<()> {
        let plot = self.plot;
        let width = (plot.right - plot.left).min(self.em * 7.);
        let height = (plot.bottom - plot.top).min(self.em * 1.05);
        let mut center = point.anchor;
        if point.kind == ChartKind::Bar {
            center.x = point.position.x;
            center.y -= height * 0.85;
        } else if !super::circular(point.kind) {
            center.y +=
                if center.y + height * 1.6 < plot.bottom && center.y - height * 1.6 < plot.top {
                    height
                } else {
                    -height
                };
        }
        let dx = (center.x - plot.left).min(plot.right - center.x).max(0.);
        let limit = width.min((dx * 2.).max(self.em).min(plot.right - plot.left));
        center.x = center
            .x
            .max(plot.left + limit * 0.5)
            .min(plot.right - limit * 0.5);
        center.y = center
            .y
            .max(plot.top + height * 0.5)
            .min(plot.bottom - height * 0.5);
        self.label(
            LabelKind::Data(hit),
            label,
            center,
            (limit, height),
            self.em * 0.82,
            false,
        )
    }

    pub(super) fn sectors(&mut self) -> Result<()> {
        self.plot.validate()?;
        let chart = self.chart;
        let data = self.data;
        let rings = chart.series.iter().all(|s| s.kind == ChartKind::Doughnut);
        let count = chart.series.len();
        let panels = if rings { 1 } else { count };
        let cols = (panels as f64).sqrt().ceil() as usize;
        let rows = panels.div_ceil(cols);
        let w = (self.plot.right - self.plot.left) / cols as f64;
        let h = (self.plot.bottom - self.plot.top) / rows as f64;
        let radius = w.min(h) * 0.47;
        for (series, row) in data.series.iter().enumerate() {
            let source = &chart.series[series];
            let panel = if rings { 0 } else { series };
            let center = Point {
                x: self.plot.left + w * ((panel % cols) as f64 + 0.5),
                y: self.plot.top + h * ((panel / cols) as f64 + 0.5),
            };
            let (inner, outer) = if rings {
                let step = radius * 0.55 / count as f64;
                let start = radius * 0.45 + step * series as f64;
                (start, start + step)
            } else {
                (
                    if source.kind == ChartKind::Doughnut {
                        radius * 0.45
                    } else {
                        0.
                    },
                    radius,
                )
            };
            if row.values.iter().flatten().any(|&v| v < 0.) {
                return Err(invalid());
            }
            let max = row.values.iter().flatten().copied().fold(0., f64::max);
            if max == 0. {
                continue;
            }
            let sum = row.values.iter().flatten().map(|v| v / max).sum::<f64>();
            let mut total = 0.;
            for (point, value) in row.values.iter().enumerate() {
                let Some(value) = *value else {
                    continue;
                };
                if value == 0. {
                    continue;
                }
                let start = total / sum * TAU;
                total += value / max;
                let end = total / sum * TAU;
                if end <= start {
                    return Err(RenderError::InvalidGeometry);
                }
                let position = polar(center, inner * 0.4 + outer * 0.6, start.midpoint(end));
                let hit = ChartHit {
                    series,
                    point: Some(point),
                };
                let rgba = palette(point);
                let p = ChartPoint {
                    series,
                    point,
                    kind: source.kind,
                    position,
                    anchor: position,
                    rgba,
                };
                self.reserve(size_of::<ChartPoint>())?;
                self.points.push(p);
                self.mark(
                    Shape::Sector {
                        center,
                        inner,
                        outer,
                        start,
                        end,
                    },
                    rgba,
                    Some(hit),
                )?;
                let label =
                    text::data_text(source.labels, row, point, value, Some(value / max / sum));
                if !label.is_empty() {
                    self.point_label(p, hit, label)?;
                }
            }
        }
        Ok(())
    }
}
