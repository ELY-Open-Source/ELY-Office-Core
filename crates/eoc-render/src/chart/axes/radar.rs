//! Radar charts: rings around a middle, and a ray for each category. Measured in Excel 16.0.20625.
use std::f64::consts::TAU;
use std::mem::size_of;

use super::*;
use crate::chart::{AROUND, ChartHit, ChartPoint, paint::polar, series::coordinates};
use eoc_model::Blanks;

/// The space of names with one line, from the size of their letters.
const NAMES: [f64; 2] = [1.5383, -5.29];
/// Excel breaks a name that is longer than this part of the plot area.
const LONGEST: f64 = 0.25;
/// From a corner of the web to a name along its ray.
const BESIDE_NAME: f64 = 4.36;
/// Names stand a little above their corner.
const RAISED: f64 = 0.55;
/// From a value to the right end of its text, in ems.
const VALUES: f64 = 1.008;
/// From a point to the middle of its label along the ray.
const LABEL: f64 = 21.55;
/// A ring takes this much of the size of the letters, in half the plot area and a little more.
const RING: f64 = 1.432;
const BEYOND: f64 = 12.45;

/// The web of one chart.
#[derive(Clone, Copy)]
struct Web {
    middle: Point,
    radius: f64,
    rays: usize,
}

impl Web {
    fn angle(&self, ray: usize) -> f64 {
        TAU * ray as f64 / self.rays as f64
    }

    fn at(&self, ray: usize, part: f64) -> Point {
        polar(self.middle, self.radius * part, self.angle(ray))
    }

    fn ring(&self, part: f64) -> Vec<Point> {
        (0..self.rays).map(|ray| self.at(ray, part)).collect()
    }
}

/// The scale of the rays, from the middle outwards.
struct Ray {
    scale: Scale,
    reversed: bool,
    logarithmic: bool,
}

impl Ray {
    fn part(&self, value: f64) -> f64 {
        let Scale { low, high, .. } = self.scale;
        let part = part(value, low, high, self.logarithmic).clamp(0., 1.);
        if self.reversed { 1. - part } else { part }
    }
}

impl Builder<'_> {
    /// The names around the web in their lines.
    fn ray_names(&mut self, font: &ink::Font, count: usize) -> Result<Vec<String>> {
        let axis = &self.chart.primary.x;
        if axis.hidden || axis.look.labels == TickLabels::None {
            return Ok(Vec::new());
        }
        let (_, owner) = self.category_field(false)?;
        let row = &self.data.series[owner];
        let shown = (0..row.values.len()).filter(|&i| !row.is_hidden(i));
        let sources: Vec<_> = shown.chain(row.values.len()..).take(count).collect();
        let limit = LONGEST * (self.plot.right - self.plot.left);
        let mut names = Vec::with_capacity(count);
        for point in sources {
            let name = self.category_text(owner, point);
            self.reserve(size_of::<String>() + name.len())?;
            let mut lines = Vec::new();
            for line in name.split('\n') {
                lines.extend(self.lines_within(line, font, limit)?.0);
            }
            let lines: Vec<_> = lines.iter().map(|line| line.trim_end()).collect();
            names.push(lines.join("\n"));
        }
        Ok(names)
    }

    fn ray(&mut self, slot: usize, rows: &[Prepared], half: f64) -> Result<Ray> {
        let chart = self.chart;
        let axis = [&chart.primary.y, &chart.secondary.y][slot];
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for (source, row) in chart.series.iter().zip(rows) {
            if usize::from(source.secondary) == slot {
                for p in row.values.iter().flatten() {
                    low = low.min(p.y);
                    high = high.max(p.y);
                }
            }
        }
        let font = self.font(&axis.look.text, self.em * 0.8);
        let most = (half + BEYOND * ink::PX_PER_PT) / (RING * font.em);
        // The web ends at the first step that holds all values.
        let look = &axis.look.scale;
        let scale = scale(low, high, Padding::Deep, look, &mut |_, _| Ok(most))?;
        Ok(Ray {
            scale,
            reversed: axis.reversed,
            logarithmic: look.log_base.is_some(),
        })
    }

    pub(in crate::chart) fn web(&mut self) -> Result<()> {
        let chart = self.chart;
        let data = self.data;
        let mut rows = Vec::with_capacity(chart.series.len());
        for (source, row) in chart.series.iter().zip(&data.series) {
            self.reserve(size_of::<Prepared>() + row.values.len() * size_of::<[f64; 5]>())?;
            // A filled web goes through the value zero where it has no other.
            let blanks = match (source.kind, chart.look.blanks) {
                (ChartKind::FilledRadar, Blanks::Gap) => Blanks::Zero,
                (_, blanks) => blanks,
            };
            rows.push(coordinates(source, row, Domain::Ordinal, blanks)?);
        }
        let count = rows.iter().map(|row| row.shown).max().unwrap_or(0);
        // Distances stay the same in small charts.
        let pt = ink::PX_PER_PT;
        let font = self.font(&chart.primary.x.look.text, self.em * 0.8);
        let names = self.ray_names(&font, count)?;
        let mut inset = 0.;
        if !names.is_empty() {
            let more = names.iter().map(|name| name.lines().count());
            let more = more.max().unwrap_or(1).clamp(1, 2) - 1;
            let line = self.measure("0", &font)?.1 * font.em;
            inset = (NAMES[0] * font.em + NAMES[1] * pt).max(0.) + more as f64 * line;
        }
        if chart.series.iter().any(|series| series.secondary) && !names.is_empty() {
            let second = self.font(&chart.secondary.x.look.text, self.em * 0.8);
            inset += NAMES[0] * second.em;
        }
        let space = AROUND * pt;
        let outer = Rect {
            left: self.free.left + space,
            top: self.free.top + space,
            right: self.free.right - space,
            bottom: self.free.bottom - space,
        };
        outer.validate()?;
        let half = 0.5 * (outer.right - outer.left).min(outer.bottom - outer.top);
        let radius = (half - inset).max(0.25 * half);
        let middle = outer.center();
        self.plot = Rect {
            left: middle.x - radius,
            right: middle.x + radius,
            top: middle.y - radius,
            bottom: middle.y + radius,
        };
        let web = Web {
            middle,
            radius,
            rays: count.max(2),
        };
        self.panel(self.plot, &chart.look.plot, 0.)?;
        let used = [false, true].map(|second| chart.series.iter().any(|s| s.secondary == second));
        let mut rays = [None, None];
        for slot in 0..2 {
            if used[slot] {
                rays[slot] = Some(self.ray(slot, &rows, half)?);
            }
        }
        for (slot, ray) in rays.iter().enumerate() {
            if let Some(ray) = ray {
                self.rings(web, ray, [&chart.primary.y, &chart.secondary.y][slot])?;
            }
        }
        let mut places = Vec::with_capacity(rows.len());
        for (source, row) in chart.series.iter().zip(&rows) {
            let ray = rays[usize::from(source.secondary)].as_ref();
            let ray = ray.ok_or_else(invalid)?;
            let at = row.values.iter().zip(&row.ranks);
            let at = at.map(|(p, &rank)| p.map(|p| web.at(rank, ray.part(p.y))));
            places.push(at.collect::<Vec<_>>());
        }
        for (series, places) in places.iter().enumerate() {
            if chart.series[series].kind == ChartKind::FilledRadar {
                self.sheet(series, places)?;
            }
        }
        for (slot, ray) in rays.iter().enumerate() {
            let axis = [&chart.primary.y, &chart.secondary.y][slot];
            if ray.is_some() && !axis.hidden {
                self.spokes(web, axis)?;
            }
        }
        for (series, row) in rows.iter().enumerate() {
            if chart.series[series].kind == ChartKind::Radar {
                self.thread(series, row, &places[series])?;
            }
        }
        for (slot, ray) in rays.iter().enumerate() {
            if let Some(ray) = ray {
                self.ring_values(web, ray, slot)?;
            }
        }
        for (ray, name) in names.into_iter().enumerate() {
            self.ray_name(web, ray, name, &font)?;
        }
        self.ray_points(web, &rows, &places)
    }

    fn rings(&mut self, web: Web, ray: &Ray, axis: &Axis) -> Result<()> {
        for (line, values, rgba) in [
            (&axis.look.minor_grid, &ray.scale.minor, MINOR_GRID),
            (&axis.look.major_grid, &ray.scale.major, GRID),
        ] {
            let Some(pen) = line
                .as_ref()
                .and_then(|line| self.pen(Some(line), 1., Some(rgba)))
            else {
                continue;
            };
            for part in values.iter().map(|&value| ray.part(value)) {
                if part > 1e-9 {
                    self.stroke(web.ring(part), true, &pen, None, None)?;
                }
            }
        }
        Ok(())
    }

    /// The line of the values is drawn along every ray.
    fn spokes(&mut self, web: Web, axis: &Axis) -> Result<()> {
        let Some(pen) = self.pen(axis.look.line.as_ref(), 1., Some(LINE)) else {
            return Ok(());
        };
        for ray in 0..web.rays {
            let ends = vec![web.middle, web.at(ray, 1.)];
            self.stroke(ends, false, &pen, None, None)?;
        }
        Ok(())
    }

    fn sheet(&mut self, series: usize, places: &[Option<Point>]) -> Result<()> {
        let ink = self.point_ink(series, None);
        let hit = Some(ChartHit {
            series,
            point: None,
        });
        let outline: Vec<_> = places.iter().flatten().copied().collect();
        let rgba = ink.plain().unwrap_or([0; 4]);
        let gradient = ink.gradient(self.plot);
        self.filled(Shape::Polygon(outline.clone()), rgba, gradient, hit, None)?;
        let line = self.chart.series[series].look.shape.line.as_ref();
        if let Some(pen) = self.pen(line, 1., None) {
            self.stroke(outline, true, &pen, hit, None)?;
        }
        Ok(())
    }

    /// The line from point to point and back to the first one.
    fn thread(&mut self, series: usize, row: &Prepared, places: &[Option<Point>]) -> Result<()> {
        let look = &self.chart.series[series].look;
        let usual = self.point_ink(series, None).plain();
        let mut pairs = self.joined(row);
        let known = || (0..places.len()).filter(|&i| places[i].is_some());
        if let (Some(first), Some(last)) = (known().next(), known().next_back()) {
            let whole = row.ranks[first] == 0 && row.ranks[last] + 1 == row.shown;
            if first != last && (whole || self.chart.look.blanks == Blanks::Span) {
                pairs.push((last, first));
            }
        }
        let hit = Some(ChartHit {
            series,
            point: None,
        });
        // Segments of the same look form one line, so that their corners are joined.
        let mut run: Vec<Point> = Vec::new();
        let mut before: Option<(usize, ink::Pen)> = None;
        for (from, to) in pairs {
            let own = look.points.get(&(to as u32));
            let line = own.and_then(|own| own.shape.line.as_ref());
            let pen = self.pen(line.or(look.shape.line.as_ref()), 2., usual);
            let (Some(a), Some(b)) = (places[from], places[to]) else {
                continue;
            };
            let goes_on = before
                .as_ref()
                .is_some_and(|(end, old)| *end == from && pen.as_ref() == Some(old));
            if !goes_on {
                if let Some((end, pen)) = before.take() {
                    self.stroke(std::mem::take(&mut run), false, &pen, hit, Some(end))?;
                }
                run.push(a);
            }
            run.push(b);
            match pen {
                Some(pen) => before = Some((to, pen)),
                None => run.clear(),
            }
        }
        if let Some((end, pen)) = before {
            let closed = run.len() > 3 && run.first() == run.last();
            if closed {
                run.pop();
            }
            self.stroke(run, closed, &pen, hit, Some(end))?;
        }
        Ok(())
    }

    fn ring_values(&mut self, web: Web, ray: &Ray, slot: usize) -> Result<()> {
        let axis = [&self.chart.primary.y, &self.chart.secondary.y][slot];
        if axis.hidden || axis.look.labels == TickLabels::None {
            return Ok(());
        }
        let mut font = self.font(&axis.look.text, self.em * 0.8);
        font.angle = None;
        let span = ray.scale.high - ray.scale.low;
        for &value in &ray.scale.major {
            let text = self.value_text(axis, slot, false, value, span);
            let [wide, high] = self.text_size(&text, &font)?;
            let center = Point {
                x: web.middle.x - VALUES * font.em - 0.5 * wide,
                y: web.middle.y - web.radius * ray.part(value),
            };
            let kind = LabelKind::Tick {
                secondary: slot != 0,
                x: false,
            };
            self.label(kind, text, center, (1.1 * wide, 1.5 * high), &font, 0.)?;
        }
        Ok(())
    }

    /// A name begins beside its corner. Those right above and below the middle are centered.
    fn ray_name(&mut self, web: Web, ray: usize, name: String, font: &ink::Font) -> Result<()> {
        let pt = ink::PX_PER_PT;
        let (sin, cos) = web.angle(ray).sin_cos();
        let corner = web.at(ray, 1.);
        let [wide, high] = self.text_size(&name, font)?;
        let gap = BESIDE_NAME * pt;
        let upright = sin.abs() < 1e-9;
        let center = Point {
            x: if upright {
                corner.x
            } else {
                corner.x + gap * sin + 0.5 * wide.copysign(sin)
            },
            y: corner.y - gap * cos - RAISED * pt - if upright { 0.5 * high * cos } else { 0. },
        };
        let kind = LabelKind::Tick {
            secondary: false,
            x: true,
        };
        self.label(kind, name, center, (1.1 * wide, 1.5 * high), font, 0.)
    }

    fn ray_points(
        &mut self,
        web: Web,
        rows: &[Prepared],
        places: &[Vec<Option<Point>>],
    ) -> Result<()> {
        let distance = LABEL * ink::PX_PER_PT;
        for (series, (row, places)) in rows.iter().zip(places).enumerate() {
            let source = &self.chart.series[series];
            for (point, place) in places.iter().enumerate() {
                let Some(anchor) = *place else {
                    continue;
                };
                let value = self.data.series[series].values[point];
                let rgba = self.point_ink(series, Some(point)).plain();
                let p = ChartPoint {
                    series,
                    point,
                    kind: source.kind,
                    position: polar(anchor, distance, web.angle(row.ranks[point])),
                    anchor,
                    rgba: rgba.unwrap_or([0; 4]),
                };
                self.reserve(size_of::<ChartPoint>())?;
                self.points.push(p);
                let hit = ChartHit {
                    series,
                    point: Some(point),
                };
                self.marker(p, hit)?;
                self.data_label(p, hit, value.unwrap_or(0.), None)?;
            }
        }
        Ok(())
    }
}
