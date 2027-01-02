//! Box and whisker charts.
use eoc_model::{BoxParts, BoxSummary, ExtendedData, ExtendedKind, LabelPosition, summarize};

use super::super::ink::{Font, Pen, formatted};
use super::super::{ChartHit, ChartKind, ChartPoint, LabelKind, Point, Rect, Result, Shape};
use super::axes::Axes;
use super::plan::Key;
use super::{Painter, merged};

/// Half the width of the caps and the mean mark, and the radius of a point.
const CAP: f64 = 0.15;
const MARK: f64 = 3.6;
const DOT: f64 = 2.4;

struct Row<'a> {
    names: &'a [String],
    series: usize,
    parts: BoxParts,
    boxes: Vec<Option<BoxSummary>>,
}

/// Every name once, in the order in which it comes first. Without names all values are one group.
fn groups(data: &[&ExtendedData]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for cells in data {
        let Some(list) = &cells.categories else {
            continue;
        };
        for name in list {
            let name = name.clone().unwrap_or_default();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        names.push("1".to_owned());
    }
    names
}

fn rows<'a>(
    chart: &eoc_model::ExtendedChart,
    data: &[ExtendedData],
    names: &'a [String],
) -> Vec<Row<'a>> {
    let mut rows = Vec::new();
    for (series, item) in chart.series.iter().enumerate() {
        let ExtendedKind::BoxWhisker(parts) = item.kind else {
            continue;
        };
        if item.hidden {
            continue;
        }
        let cells = &data[series];
        let boxes = names.iter().map(|name| {
            let values = cells.values.iter().enumerate().filter(|(index, _)| {
                cells.categories.as_ref().is_none_or(|list| {
                    let own = list.get(*index).and_then(|name| name.as_deref());
                    own.unwrap_or_default() == name
                })
            });
            let values: Vec<f64> = values.filter_map(|(_, value)| *value).collect();
            summarize(&values, parts.quartiles)
        });
        rows.push(Row {
            names,
            series,
            parts,
            boxes: boxes.collect(),
        });
    }
    rows
}

impl Painter<'_, '_> {
    pub(super) fn box_keys(&self, data: &[ExtendedData]) -> Vec<Key> {
        let series = self.chart.series.iter().enumerate();
        series
            .filter(|(_, item)| !item.hidden)
            .map(|(index, _)| Key::series(data[index].name.clone(), index))
            .collect()
    }

    pub(super) fn boxes(&mut self, outer: Rect, data: &[ExtendedData]) -> Result<()> {
        let names = groups(&data.iter().collect::<Vec<_>>());
        let rows = rows(self.chart, data, &names);
        let Some(first) = rows.first() else {
            return Err(super::invalid());
        };
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for row in &rows {
            for item in row.boxes.iter().flatten() {
                let far = item.outliers.iter().filter(|_| row.parts.outliers);
                for value in far.chain([&item.low, &item.high]) {
                    low = low.min(*value);
                    high = high.max(*value);
                }
            }
        }
        // When all values are the same the axis runs from 0 to 1, and marks beyond it are not seen.
        let empty = low >= high;
        let range = if empty { [0., 0.] } else { [low, high] };
        let texts: Vec<&str> = names.iter().map(String::as_str).collect();
        let code = data[first.series].value_format.as_deref();
        let code = code.unwrap_or("General");
        let Some(axes) = self.axes(first.series, None, &texts, range, code, outer)? else {
            return Ok(());
        };
        let count = rows.len() as f64;
        let whole = axes.slot / (1. + axes.gap());
        // Neighbours keep a tenth of a box between them, and half of that follows the last.
        let width = if rows.len() > 1 {
            whole / (1.1 * count - 0.05)
        } else {
            whole
        };
        for (place, row) in rows.iter().enumerate() {
            let x =
                |group: usize| axes.center(group) - whole / 2. + (place as f64 * 1.1 + 0.5) * width;
            self.box_row(row, &axes, x, width / 2., &data[row.series], code)?;
        }
        self.axis_lines(&axes)?;
        self.axis_texts(&axes)
    }

    fn box_row(
        &mut self,
        row: &Row<'_>,
        axes: &Axes<'_>,
        x: impl Fn(usize) -> f64,
        half: f64,
        cells: &ExtendedData,
        code: &str,
    ) -> Result<()> {
        let chart = self.chart;
        let series = &chart.series[row.series];
        let style = &chart.look.style;
        let y = |value: f64| axes.y(&axes.main.scale, value);
        let own = [Some(&series.shape)];
        let (ink, pen) = self.mark_look(&own, &style.point, row.series);
        let rgba = ink.plain().unwrap_or([0; 4]);
        let whole = ChartHit {
            series: row.series,
            point: None,
        };
        for (group, item) in row.boxes.iter().enumerate() {
            let Some(item) = item else { continue };
            let middle = x(group);
            let hit = ChartHit {
                series: row.series,
                point: Some(group),
            };
            let area = Rect {
                left: middle - half,
                right: middle + half,
                top: y(item.third),
                bottom: y(item.first),
            };
            let scale = &axes.main.scale;
            let seen = (scale.low..=scale.high).contains(&item.median);
            if !seen && item.low == item.high {
                continue;
            }
            self.bar(area, &own, row.series, hit)?;
            self.builder.points.push(ChartPoint {
                series: row.series,
                point: group,
                kind: ChartKind::Column,
                position: area.center(),
                anchor: Point {
                    x: middle,
                    y: y(item.median),
                },
                rgba,
            });
            if let Some(pen) = &pen {
                self.whiskers(item, pen, middle, half, &y, hit)?;
                if row.parts.mean_mark {
                    let at = y(item.mean);
                    for side in [-MARK, MARK] {
                        let ends = [[-MARK, side], [MARK, -side]];
                        self.segment(pen, ends.map(|[dx, dy]| [middle + dx, at + dy]), hit)?;
                    }
                }
            }
            let inner = item.inner.iter().filter(|_| row.parts.inner_points);
            let far = item.outliers.iter().filter(|_| row.parts.outliers);
            for value in inner.chain(far) {
                let at = Point {
                    x: middle,
                    y: y(*value),
                };
                self.builder.mark(Shape::Dot(at, DOT), rgba, Some(hit))?;
            }
        }
        if row.parts.mean_line
            && let Some(pen) = &pen
        {
            let means = row.boxes.iter().enumerate();
            let points: Vec<Point> = means
                .filter_map(|(group, item)| {
                    let scale = &axes.main.scale;
                    let item = item.as_ref()?;
                    (scale.low..=scale.high)
                        .contains(&item.mean)
                        .then(|| Point {
                            x: x(group),
                            y: y(item.mean),
                        })
                })
                .collect();
            if points.len() > 1 {
                self.builder.stroke(points, false, pen, Some(whole), None)?;
            }
        }
        let Some(labels) = &series.labels else {
            return Ok(());
        };
        let font = self.font(&labels.look.text, &style.labels);
        let stated = labels.look.number_format.as_ref();
        let stated = stated.filter(|format| !format.linked);
        let code = stated.map_or(code, |format| format.code.as_str());
        let left = labels.look.position == Some(LabelPosition::Left);
        for (group, item) in row.boxes.iter().enumerate() {
            let Some(item) = item else { continue };
            let mut numbers = vec![
                (item.first, half),
                (item.median, half),
                (item.third, half),
                (item.low, half * CAP * 2.),
                (item.high, half * CAP * 2.),
            ];
            if row.parts.mean_mark {
                numbers.push((item.mean, MARK));
            }
            if row.parts.inner_points {
                numbers.extend(item.inner.iter().map(|value| (*value, DOT)));
            }
            if row.parts.outliers {
                numbers.extend(item.outliers.iter().map(|value| (*value, DOT)));
            }
            let hit = ChartHit {
                series: row.series,
                point: Some(group),
            };
            for (value, reach) in numbers {
                let parts = super::text::Parts {
                    series: &cells.name,
                    category: &super::text::name_or_number(&row.names[group], group),
                    value: formatted(value, code, self.builder.locale, self.builder.system)
                        .unwrap_or_else(|| value.to_string()),
                    percent: None,
                };
                let separator = labels.look.separator.as_deref().unwrap_or(", ");
                let text = super::text::data_text(labels.shown, parts, separator);
                let side = if left { -1. } else { 1. };
                self.box_label(&text, [x(group), y(value)], side, reach, &font, hit)?;
            }
        }
        Ok(())
    }

    fn box_label(
        &mut self,
        text: &str,
        [x, y]: [f64; 2],
        side: f64,
        reach: f64,
        font: &Font,
        hit: ChartHit,
    ) -> Result<()> {
        let chart = self.chart;
        let [width, height] = self.size(text, font)?;
        let plot = self.builder.plot;
        let middle = (x + side * (reach + width / 2.))
            .min(plot.right - width / 2.)
            .max(plot.left + width / 2.);
        let y = (y.min(plot.bottom - height / 2.)).max(plot.top + height / 2.);
        let area = Rect {
            left: middle - width / 2.,
            right: middle + width / 2.,
            top: y - height / 2.,
            bottom: y + height / 2.,
        };
        if let Some(labels) = &chart.series[hit.series].labels {
            let look = merged(&labels.look.shape, &chart.look.style.labels.shape);
            self.builder.panel(area, &look, 0.)?;
        }
        self.write(LabelKind::Data(hit), text, [middle, y], font, 0.)
    }

    fn segment(&mut self, pen: &Pen, ends: [[f64; 2]; 2], hit: ChartHit) -> Result<()> {
        let points = ends.map(|[x, y]| Point { x, y }).to_vec();
        self.builder
            .stroke(points, false, pen, Some(hit), hit.point)
    }

    fn whiskers(
        &mut self,
        item: &BoxSummary,
        pen: &Pen,
        x: f64,
        half: f64,
        y: &impl Fn(f64) -> f64,
        hit: ChartHit,
    ) -> Result<()> {
        let at = y(item.median);
        self.segment(pen, [[x - half, at], [x + half, at]], hit)?;
        let cap = half * CAP * 2.;
        for (from, to) in [(item.first, item.low), (item.third, item.high)] {
            if from == to {
                continue;
            }
            let (from, to) = (y(from), y(to));
            self.segment(pen, [[x, from], [x, to]], hit)?;
            self.segment(pen, [[x - cap, to], [x + cap, to]], hit)?;
        }
        Ok(())
    }
}
