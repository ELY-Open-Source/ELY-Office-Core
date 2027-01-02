use super::{
    Builder, ChartAxes, ChartHit, ChartKind, ChartPoint, LabelKind, Point, Rect, RenderError,
    Result, Shape,
    axes::Domain,
    fit,
    fit::{Rim, Slice},
    ink,
    ink::Ink,
    invalid,
    paint::polar,
    solid, text, trend,
};
use eoc_model::{
    BarShape, Blanks, ChartFill, ChartMarker, ChartShape, DataLabels, LabelLook, LabelPosition,
    MarkerSymbol, PointLook, Series, SeriesData, Stacking,
};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::mem::{size_of, size_of_val};

pub(super) struct Prepared {
    /// Place and upper end of every source point.
    pub values: Vec<Option<Point>>,
    /// Where stacked bars and areas start.
    pub floors: Vec<f64>,
    /// What one is worth on the axis. Less than one where a stack is shown in percent.
    pub units: Vec<f64>,
    pub trends: Vec<Vec<Point>>,
    /// Places of the points among those that are not hidden.
    pub ranks: Vec<usize>,
    /// How many points are not hidden.
    pub shown: usize,
}

const WHITE: [u8; 4] = [255; 4];
/// The area below a line when the chart names no fill.
const AREA_ALPHA: u8 = 118;
/// The space around the text of a data label, beside and above it, and the usual size of a marker,
/// in points. Excel 16.0.20625.
const MARGINS: [f64; 2] = [6.05, 4.5];
const MARKER: u8 = 5;

/// A slice before it is drawn, with its ends clockwise from the first one.
#[derive(Clone, Copy, Debug)]
pub(super) struct Share {
    pub point: usize,
    pub value: f64,
    pub fraction: f64,
    pub ends: [f64; 2],
}

pub(super) fn shares(row: &SeriesData) -> Result<Vec<Share>> {
    let shown = |i: usize| row.values[i].filter(|_| !row.is_hidden(i));
    let all = || (0..row.values.len()).filter_map(shown);
    if all().any(|v| v < 0.) {
        return Err(invalid());
    }
    let max = all().fold(0., f64::max);
    if max == 0. {
        return Ok(Vec::new());
    }
    let sum = all().map(|v| v / max).sum::<f64>();
    let mut total = 0.;
    let mut shares = Vec::new();
    for point in 0..row.values.len() {
        let Some(value) = shown(point).filter(|&v| v != 0.) else {
            continue;
        };
        let start = total / sum * TAU;
        total += value / max;
        let end = total / sum * TAU;
        if end <= start {
            return Err(RenderError::InvalidGeometry);
        }
        shares.push(Share {
            point,
            value,
            fraction: value / max / sum,
            ends: [start, end],
        });
    }
    Ok(shares)
}

/// How far a slice stands from the middle, in parts of the radius.
pub(super) fn exploded(series: &Series, point: usize) -> f64 {
    let own = series.look.points.get(&(point as u32));
    let own = own.and_then(|look| look.explosion);
    f64::from(own.or(series.look.explosion).unwrap_or(0).min(400)) / 100.
}

fn is_bar(kind: ChartKind) -> bool {
    matches!(kind, ChartKind::Bar | ChartKind::Column)
}

pub(super) fn coordinates(
    series: &Series,
    data: &SeriesData,
    domain: Domain,
    blanks: Blanks,
) -> Result<Prepared> {
    let mut rank = 0;
    let mut values = Vec::with_capacity(data.values.len());
    let mut ranks = Vec::with_capacity(data.values.len());
    let joined = !is_bar(series.kind);
    for (i, value) in data.values.iter().enumerate() {
        ranks.push(rank);
        if data.is_hidden(i) {
            values.push(None);
            continue;
        }
        let place = if series.kind == ChartKind::Scatter {
            // A text among the places lets Excel count the points.
            match &data.category_numbers {
                Some(numbers) => numbers.get(i).copied().flatten(),
                None => Some(rank as f64 + 1.),
            }
        } else {
            let number = data.category_numbers.as_ref().and_then(|v| *v.get(i)?);
            domain.place(rank, number)
        };
        rank += 1;
        let zero = (joined && blanks == Blanks::Zero).then_some(0.);
        values.push(place.zip(value.or(zero)).map(|(x, y)| Point { x, y }));
    }
    Ok(Prepared {
        floors: vec![0.; values.len()],
        units: vec![1.; values.len()],
        values,
        trends: Vec::new(),
        ranks,
        shown: rank,
    })
}

/// Put every series of a stack on top of the ones before it.
fn stack(series: &[Series], prepared: &mut [Prepared]) -> Result<()> {
    let mut groups: BTreeMap<(ChartKind, bool), Vec<usize>> = BTreeMap::new();
    for (i, item) in series.iter().enumerate() {
        if item.stacking != Stacking::None {
            groups
                .entry((item.kind, item.secondary))
                .or_default()
                .push(i);
        }
    }
    for ((kind, _), members) in groups {
        let percent = series[members[0]].stacking == Stacking::Percent;
        // Places are finite, so their bits tell them apart.
        let mut totals: BTreeMap<u64, f64> = BTreeMap::new();
        for &i in &members {
            for p in prepared[i].values.iter().flatten() {
                *totals.entry(p.x.to_bits()).or_default() += p.y.abs();
            }
        }
        let mut tops: BTreeMap<(u64, bool), f64> = BTreeMap::new();
        for &i in &members {
            let Prepared {
                values,
                floors,
                units,
                ..
            } = &mut prepared[i];
            for ((value, floor), unit) in values.iter_mut().zip(floors).zip(units) {
                let Some(p) = value else {
                    continue;
                };
                let mut own = p.y;
                if percent {
                    let total = totals[&p.x.to_bits()];
                    *unit = if total > 0. { 1. / total } else { 0. };
                    own *= *unit;
                }
                // Bars below zero grow downwards on their own.
                let top = tops
                    .entry((p.x.to_bits(), is_bar(kind) && own < 0.))
                    .or_default();
                *floor = *top;
                *top += own;
                p.y = *top;
                if !p.y.is_finite() {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

/// Bars of one axis pair that share a category.
#[derive(Clone, Copy)]
pub(super) struct Bars {
    count: u32,
    step: f64,
    pub width: f64,
}

fn bars(plot: Rect, axes: ChartAxes, count: u32, gap: Option<u16>, overlap: f64) -> Bars {
    let span = if axes.horizontal {
        plot.bottom - plot.top
    } else {
        plot.right - plot.left
    };
    let slot = span / axes.category_span();
    let units = f64::from(count) - f64::from(count.saturating_sub(1)) * overlap;
    match gap {
        Some(gap) => {
            let width = slot / (units + f64::from(gap) / 100.);
            Bars {
                count,
                step: width * (1. - overlap),
                width,
            }
        }
        None => {
            let width = slot * 0.76 / units;
            Bars {
                count,
                step: width * (1. - overlap),
                width: width * 0.92,
            }
        }
    }
}

/// The ends of stacks, where cones and pyramids have their tips.
struct Tips {
    stacks: BTreeMap<(u64, bool), f64>,
    highest: f64,
}

impl Tips {
    fn of(&self, source: &Series, place: f64, down: bool) -> Option<f64> {
        match source.look.solid? {
            BarShape::ConeToMax | BarShape::PyramidToMax => Some(self.highest),
            _ if source.stacking == Stacking::None => None,
            _ => self.stacks.get(&(place.to_bits(), down)).copied(),
        }
    }
}

fn tips(series: &[Series], prepared: &[Prepared]) -> Tips {
    let mut tips = Tips {
        stacks: BTreeMap::new(),
        highest: 0.,
    };
    for (source, row) in series.iter().zip(prepared) {
        for (p, &floor) in row.values.iter().zip(&row.floors) {
            let Some(p) = p else {
                continue;
            };
            tips.highest = tips.highest.max(p.y);
            if source.stacking != Stacking::None {
                let end = tips
                    .stacks
                    .entry((p.x.to_bits(), p.y < floor))
                    .or_insert(p.y);
                *end = if p.y < floor {
                    end.min(p.y)
                } else {
                    end.max(p.y)
                };
            }
        }
    }
    tips
}

/// The part of a line inside the plot area.
pub(super) fn clipped(area: Rect, a: Point, b: Point) -> Option<[Point; 2]> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut from, mut to) = (0_f64, 1_f64);
    for (step, room) in [
        (-dx, a.x - area.left),
        (dx, area.right - a.x),
        (-dy, a.y - area.top),
        (dy, area.bottom - a.y),
    ] {
        if step == 0. {
            // Rounding may put an end on the edge a little outside.
            if room < -1e-6 {
                return None;
            }
        } else if step < 0. {
            from = from.max(room / step);
        } else {
            to = to.min(room / step);
        }
    }
    let at = |t: f64| Point {
        x: a.x + dx * t,
        y: a.y + dy * t,
    };
    (from <= to).then(|| [at(from), at(to)])
}

pub(super) fn covers(area: Rect, p: Point) -> bool {
    (area.left - 1e-6..=area.right + 1e-6).contains(&p.x)
        && (area.top - 1e-6..=area.bottom + 1e-6).contains(&p.y)
}

/// A curve through the points, straight where neighbours are missing.
fn smooth(points: &[Point], i: usize) -> Vec<Point> {
    let (b, c) = (points[i], points[i + 1]);
    let a = if i > 0 { points[i - 1] } else { b };
    let d = points.get(i + 2).copied().unwrap_or(c);
    (0..=12)
        .map(|step| {
            let t = f64::from(step) / 12.;
            let mix = |a: f64, b: f64, c: f64, d: f64| {
                0.5 * (2. * b
                    + (c - a) * t
                    + (2. * a - 5. * b + 4. * c - d) * t * t
                    + (3. * b - a - 3. * c + d) * t * t * t)
            };
            Point {
                x: mix(a.x, b.x, c.x, d.x),
                y: mix(a.y, b.y, c.y, d.y),
            }
        })
        .collect()
}

impl Builder<'_> {
    /// The series in the order of a legend or a table. Each group of one kind on one axis pair is
    /// listed as it is seen: lying bars from the top, and stacks too where the names stand in a column.
    pub(super) fn listed(&self, column: bool) -> Vec<usize> {
        let chart = self.chart;
        let all: Vec<_> = (0..chart.series.len()).collect();
        let group = |&i: &usize| {
            let series = &chart.series[i];
            (series.kind, series.secondary)
        };
        let mut order = Vec::with_capacity(all.len());
        for own in all.chunk_by(|a, b| group(a) == group(b)) {
            let first = &chart.series[own[0]];
            let axes = if first.secondary {
                &chart.secondary
            } else {
                &chart.primary
            };
            let stacked = first.stacking != Stacking::None;
            let reversed = match first.kind {
                ChartKind::Bar => !stacked && !axes.y.reversed,
                ChartKind::Column | ChartKind::Line | ChartKind::Area => stacked && column,
                _ => false,
            };
            if reversed {
                order.extend(own.iter().rev());
            } else {
                order.extend(own);
            }
        }
        order
    }

    fn varied(&self) -> bool {
        let chart = self.chart;
        let round = chart.series.iter().any(|s| super::circular(s.kind));
        chart.look.vary_colors.unwrap_or(round) && (round || chart.series.len() == 1)
    }

    /// The fill of a point, from its own settings, its series and the automatic colors.
    pub(super) fn point_ink(&self, series: usize, point: Option<usize>) -> Ink {
        let source = &self.chart.series[series];
        let look = point.and_then(|i| source.look.points.get(&(i as u32)));
        let line = matches!(
            source.kind,
            ChartKind::Line | ChartKind::Scatter | ChartKind::Radar
        );
        let fill = |shape: &ChartShape| -> Option<ChartFill> {
            if line {
                shape.line.as_ref()?.fill.clone()
            } else {
                shape.fill.clone()
            }
        };
        let index = match point {
            Some(point) if self.varied() => point,
            _ => self.colors[series] as usize,
        };
        let otherwise = Ink::Solid(self.automatic(index));
        let own = self.ink(fill(&source.look.shape).as_ref(), otherwise);
        match look.and_then(|look| fill(&look.shape)) {
            Some(fill) => self.ink(Some(&fill), own),
            None => own,
        }
    }

    pub(super) fn cartesian(&mut self) -> Result<()> {
        let chart = self.chart;
        let data = self.data;
        let blanks = chart.look.blanks;
        let mut prepared = Vec::new();
        for (s, row) in chart.series.iter().zip(&data.series) {
            self.reserve(
                size_of::<Prepared>()
                    + row.values.len()
                        * (size_of::<Option<Point>>() + size_of::<f64>() + size_of::<usize>()),
            )?;
            let (domain, _) = self.category_field(s.secondary)?;
            let mut ready = coordinates(s, row, domain, blanks)?;
            if let Some(kind) = s.trendline {
                ready.trends = trend::samples(kind, &ready.values)?;
            }
            for run in &ready.trends {
                self.reserve(size_of_val(run.as_slice()))?;
            }
            prepared.push(ready);
        }
        stack(&chart.series, &mut prepared)?;
        self.scales(&prepared)?;
        let groups = self.bar_groups()?;
        let bodies = self.place_points(&prepared, groups)?;
        // Areas come before columns and lines, so that they hide neither.
        for series in 0..chart.series.len() {
            if chart.series[series].kind == ChartKind::Area {
                self.area(series, &prepared[series])?;
            }
        }
        for i in 0..self.points.len() {
            let p = self.points[i];
            if is_bar(p.kind) && self.depth.is_none() {
                let slot = usize::from(chart.series[p.series].secondary);
                let axes = self.axes[slot].ok_or_else(invalid)?;
                let group = groups[slot].ok_or_else(invalid)?;
                self.column(p, axes, group.width * 0.5)?;
            }
        }
        self.bodies(bodies)?;
        // Excel draws error bars above bars and areas, and below lines and markers.
        for (series, row) in prepared.iter().enumerate() {
            self.errors(series, row)?;
        }
        for (series, row) in prepared.iter().enumerate() {
            let source = &chart.series[series];
            if matches!(source.kind, ChartKind::Line | ChartKind::Area)
                || source.kind == ChartKind::Scatter && source.look.connected
            {
                self.line(series, row)?;
            }
            self.trends(series, row)?;
        }
        for i in 0..self.points.len() {
            let p = self.points[i];
            let hit = ChartHit {
                series: p.series,
                point: Some(p.point),
            };
            if !is_bar(p.kind) && covers(self.plot, p.anchor) {
                self.marker(p, hit)?;
            }
            let value = data.series[p.series].values[p.point].unwrap_or(0.);
            let mut labelled = p;
            if p.kind == ChartKind::Area {
                // The label stands between the value and its floor.
                let axes = self.axes[usize::from(chart.series[p.series].secondary)];
                let axes = axes.ok_or_else(invalid)?;
                let (low, high) = axes.values();
                let y = prepared[p.series].floors[p.point].clamp(low, high);
                let floor = axes.observation(self.plot, Point { x: 0., y });
                labelled.position.y = floor.y.midpoint(p.anchor.y);
            }
            self.data_label(labelled, hit, value, None)?;
        }
        Ok(())
    }

    /// Without a stored gap both axis pairs share the space of a category.
    pub(super) fn bar_groups(&self) -> Result<[Option<Bars>; 2]> {
        let chart = self.chart;
        let stored = chart.look.gap_width.iter().any(Option::is_some);
        let mut counts = [0; 2];
        let mut stacked = [false; 2];
        for s in chart.series.iter().filter(|s| is_bar(s.kind)) {
            counts[usize::from(s.secondary)] += 1;
            stacked[usize::from(s.secondary)] |= s.stacking != Stacking::None;
        }
        let view = chart.look.view;
        if view.is_some_and(|view| view.rows) {
            counts = counts.map(|count| count.min(1));
        }
        let mut groups = [None; 2];
        for slot in 0..2 {
            if counts[slot] == 0 {
                continue;
            }
            let axes = self.axes[slot].ok_or_else(invalid)?;
            let usual = if stacked[slot] { 100 } else { 0 };
            let overlap = f64::from(chart.look.overlap[slot].unwrap_or(usual)) / 100.;
            let count = if stored || stacked.contains(&true) {
                counts[slot]
            } else {
                counts[0] + counts[1]
            };
            let gap = chart.look.gap_width[slot].or(view.map(|_| solid::GAP));
            groups[slot] = Some(bars(self.plot, axes, count, gap, overlap));
        }
        Ok(groups)
    }

    /// The result are the bars of a chart with depth, which are drawn in an order of their own.
    fn place_points(
        &mut self,
        prepared: &[Prepared],
        groups: [Option<Bars>; 2],
    ) -> Result<Vec<solid::Body>> {
        let chart = self.chart;
        let plot = self.plot;
        let shared = groups[0].is_some_and(|g| {
            let own = |s: &&Series| is_bar(s.kind) && !s.secondary;
            g.count as usize != chart.series.iter().filter(own).count()
        });
        let tips = self.depth.map(|_| tips(&chart.series, prepared));
        let rows = chart.look.view.is_some_and(|view| view.rows);
        let mut bodies = Vec::new();
        // The first bar of a group stands where the category axis starts. A group of both axis
        // pairs follows the first one, or bars of opposite axes would stand on one place.
        let forth = |axes: ChartAxes| {
            if axes.horizontal {
                axes.y_reversed
            } else {
                !axes.x_reversed
            }
        };
        let mut rank = [0; 2];
        for (series, source) in chart.series.iter().enumerate() {
            let slot = usize::from(source.secondary);
            let axes = self.axes[slot].ok_or_else(invalid)?;
            let (low, high) = axes.values();
            let place = if shared { 0 } else { slot };
            let leading = self.axes[place].ok_or_else(invalid)?;
            for (point, value) in prepared[series].values.iter().enumerate() {
                let Some(raw) = *value else {
                    continue;
                };
                let mut anchor = axes.observation(plot, raw);
                let mut position = anchor;
                if let Some(group) = groups[slot].filter(|_| is_bar(source.kind)) {
                    let middle = (f64::from(group.count) - 1.) * 0.5;
                    let beside = if rows { 0 } else { rank[place] };
                    let side = if forth(leading) { 1. } else { -1. };
                    let offset = side * group.step * (f64::from(beside) - middle);
                    let ends = [raw.y, prepared[series].floors[point].max(f64::MIN)];
                    let [end, floor] = ends.map(|y| {
                        let y = y.clamp(low, high);
                        axes.observation(plot, Point { x: raw.x, y })
                    });
                    anchor = end;
                    if axes.horizontal {
                        anchor.y += offset;
                        position = Point {
                            x: floor.x.midpoint(anchor.x),
                            y: anchor.y,
                        };
                    } else {
                        anchor.x += offset;
                        position = Point {
                            x: anchor.x,
                            y: floor.y.midpoint(anchor.y),
                        };
                    }
                    if let Some((depth, tips)) = self.depth.zip(tips.as_ref()) {
                        let row = if rows { series } else { 0 };
                        let along = |p: Point| if axes.horizontal { p.x } else { p.y };
                        let across = if axes.horizontal { anchor.y } else { anchor.x };
                        let start = if axes.logarithmic() { low } else { 0. };
                        let down = raw.y < prepared[series].floors[point];
                        let tip = tips.of(source, raw.x, down).unwrap_or(raw.y);
                        let taper = [start, tip]
                            .map(|y| along(axes.observation(plot, Point { x: raw.x, y })));
                        self.reserve(size_of::<solid::Body>())?;
                        bodies.push(solid::Body {
                            index: self.points.len(),
                            row,
                            horizontal: axes.horizontal,
                            across: [across, group.width * 0.5],
                            ends: [along(floor), along(anchor)],
                            taper,
                        });
                        anchor = depth.at(anchor, depth.front(row));
                        position = depth.at(position, depth.front(row));
                    }
                }
                let mut rgba = self.point_ink(series, Some(point)).plain();
                if !is_bar(source.kind) {
                    rgba = self.marker_colors(series, point).0.or(rgba);
                }
                self.reserve(size_of::<ChartPoint>())?;
                self.points.push(ChartPoint {
                    series,
                    point,
                    kind: source.kind,
                    position,
                    anchor,
                    rgba: rgba.unwrap_or([0; 4]),
                });
            }
            if is_bar(source.kind) {
                rank[place] += 1;
            }
        }
        Ok(bodies)
    }

    /// Pairs of neighbours that a line joins, with the later source index.
    pub(super) fn joined(&self, row: &Prepared) -> Vec<(usize, usize)> {
        let span = self.chart.look.blanks == Blanks::Span;
        let known: Vec<_> = (0..row.values.len())
            .filter(|&i| row.values[i].is_some())
            .collect();
        known
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .filter(|&(a, b)| span || row.ranks[a] + 1 == row.ranks[b])
            .collect()
    }

    fn area(&mut self, series: usize, row: &Prepared) -> Result<()> {
        let source = &self.chart.series[series];
        let plot = self.plot;
        let axes = self.axes[usize::from(source.secondary)].ok_or_else(invalid)?;
        let stated = source.look.shape.fill.is_some();
        let ink = self.point_ink(series, None);
        let Some(mut rgba) = ink.plain() else {
            return Ok(());
        };
        if !stated && source.stacking == Stacking::None {
            rgba[3] = AREA_ALPHA;
        }
        let gradient = ink.gradient(plot);
        let (low, high) = axes.values();
        let stacked = source.stacking != Stacking::None;
        for (from, to) in self.joined(row) {
            let (Some(a), Some(b)) = (row.values[from], row.values[to]) else {
                continue;
            };
            let floor = |i: usize| if stacked { row.floors[i] } else { axes.floor() };
            let vertices = [
                a,
                b,
                Point {
                    x: b.x,
                    y: floor(to),
                },
                Point {
                    x: a.x,
                    y: floor(from),
                },
            ]
            .map(|p| {
                let y = p.y.clamp(low, high);
                axes.observation(plot, Point { x: p.x, y })
            });
            let hit = Some(ChartHit {
                series,
                point: None,
            });
            self.filled(Shape::Area(vertices), rgba, gradient.clone(), hit, Some(to))?;
        }
        Ok(())
    }

    fn line(&mut self, series: usize, row: &Prepared) -> Result<()> {
        let source = &self.chart.series[series];
        let plot = self.plot;
        let axes = self.axes[usize::from(source.secondary)].ok_or_else(invalid)?;
        let look = &source.look;
        // An area has an outline of its own only when the file asks for one.
        let mut usual = self.point_ink(series, None).plain();
        if source.kind == ChartKind::Area && look.shape != ChartShape::default() {
            usual = None;
        }
        let places: Vec<_> = row
            .values
            .iter()
            .map(|p| p.map(|p| axes.observation(plot, p)))
            .collect();
        let pairs = self.joined(row);
        let run: Vec<Point> = places.iter().flatten().copied().collect();
        let known: Vec<_> = (0..places.len()).filter(|&i| places[i].is_some()).collect();
        for (from, to) in pairs {
            let own = look.points.get(&(to as u32));
            let line = own
                .and_then(|p: &PointLook| p.shape.line.as_ref())
                .or(look.shape.line.as_ref());
            let Some(pen) = self.pen(line, 2., usual) else {
                continue;
            };
            let (Some(a), Some(b)) = (places[from], places[to]) else {
                continue;
            };
            let hit = Some(ChartHit {
                series,
                point: None,
            });
            if look.smooth {
                let at = known.binary_search(&from).map_err(|_| invalid())?;
                let curve = smooth(&run, at);
                let inside: Vec<_> = curve.into_iter().filter(|&p| covers(plot, p)).collect();
                if inside.len() > 1 {
                    self.stroke(inside, false, &pen, hit, Some(to))?;
                }
            } else if let Some([a, b]) = clipped(plot, a, b) {
                if pen.dash.is_empty() {
                    self.segment(Shape::Line(a, b, pen.width), pen.rgba, series, to)?;
                } else {
                    self.stroke(vec![a, b], false, &pen, hit, Some(to))?;
                }
            }
        }
        Ok(())
    }

    fn trends(&mut self, series: usize, row: &Prepared) -> Result<()> {
        let source = &self.chart.series[series];
        let plot = self.plot;
        let axes = self.axes[usize::from(source.secondary)].ok_or_else(invalid)?;
        let hit = Some(ChartHit {
            series,
            point: None,
        });
        let mut rgba = [0; 4];
        if let Some(own) = self.point_ink(series, None).plain() {
            rgba = own;
        }
        for component in &mut rgba[..3] {
            *component = (u16::from(*component) * 3 / 5) as u8;
        }
        for run in &row.trends {
            let points: Vec<_> = run.iter().map(|&p| axes.observation(plot, p)).collect();
            if let [only] = points[..] {
                self.mark(Shape::Dot(only, 2.), rgba, hit)?;
            } else if source.look.trend_line.is_some() {
                if let Some(pen) = self.pen(source.look.trend_line.as_ref(), 2., Some(rgba)) {
                    self.stroke(points, false, &pen, hit, None)?;
                }
            } else {
                self.mark(Shape::Trend(points), rgba, hit)?;
            }
        }
        Ok(())
    }

    /// The fill and the outline of a bar.
    pub(super) fn bar_look(&self, point: ChartPoint) -> (Ink, Option<ink::Pen>) {
        let source = &self.chart.series[point.series];
        let look = source.look.points.get(&(point.point as u32));
        let mut ink = self.point_ink(point.series, Some(point.point));
        let own = look.is_some_and(|look| look.shape.fill.is_some());
        let value = self.data.series[point.series].values[point.point];
        let inverted = source.look.invert_negative && !own && value.is_some_and(|v| v < 0.);
        if inverted {
            ink = Ink::Solid(WHITE);
        }
        let line =
            look.and_then(|look| look.shape.line.as_ref())
                .or(source.look.shape.line.as_ref());
        let pen = self.pen(line, 1., inverted.then_some(point.rgba));
        (ink, pen)
    }

    fn column(&mut self, point: ChartPoint, axes: ChartAxes, half: f64) -> Result<()> {
        let center = point.position;
        let (dx, dy) = if axes.horizontal {
            ((center.x - point.anchor.x).abs(), half)
        } else {
            (half, (center.y - point.anchor.y).abs())
        };
        let area = Rect {
            left: center.x - dx,
            top: center.y - dy,
            right: center.x + dx,
            bottom: center.y + dy,
        };
        let hit = Some(ChartHit {
            series: point.series,
            point: Some(point.point),
        });
        let (ink, pen) = self.bar_look(point);
        let flat = area.left as f32 == area.right as f32 || area.top as f32 == area.bottom as f32;
        if flat {
            let [a, _, b, _] = ink::corners(area);
            return self.mark(Shape::Line(a, b, 1.), point.rgba, hit);
        }
        let rgba = ink.plain().unwrap_or([0; 4]);
        self.filled(
            Shape::Box(area),
            rgba,
            ink.gradient(area),
            hit,
            Some(point.point),
        )?;
        if let Some(pen) = pen {
            let outline = ink::corners(area).to_vec();
            self.stroke(outline, true, &pen, hit, Some(point.point))?;
        }
        Ok(())
    }

    /// The fill and the outline of a marker.
    pub(super) fn marker_colors(
        &self,
        series: usize,
        point: usize,
    ) -> (Option<[u8; 4]>, Option<ink::Pen>) {
        let look = &self.chart.series[series].look;
        let own = look.points.get(&(point as u32)).map(|p| &p.marker.shape);
        let base = self.point_ink(series, Some(point)).plain();
        let fill = own
            .and_then(|shape| shape.fill.as_ref())
            .or(look.marker.shape.fill.as_ref());
        // A line without color still has markers in the color of its series.
        let base = base.unwrap_or_else(|| self.automatic(self.colors[series] as usize));
        let line = own
            .and_then(|shape| shape.line.as_ref())
            .or(look.marker.shape.line.as_ref());
        (
            self.ink(fill, Ink::Solid(base)).plain(),
            self.pen(line, 1., None),
        )
    }

    pub(super) fn marker(&mut self, p: ChartPoint, hit: ChartHit) -> Result<()> {
        let look = &self.chart.series[p.series].look;
        let own = look.points.get(&(p.point as u32)).map(|p| &p.marker);
        let pick = |field: fn(&ChartMarker) -> Option<MarkerSymbol>| {
            own.and_then(field).or(field(&look.marker))
        };
        let symbol = pick(|m| m.symbol);
        let size = own.and_then(|m| m.size).or(look.marker.size);
        let radius = size.map_or((self.em * 0.23).clamp(1., 6.), |size| {
            f64::from(size) * 96. / 72. / 2.
        });
        let (fill, pen) = self.marker_colors(p.series, p.point);
        let fill = fill.unwrap_or([0; 4]);
        if matches!(symbol, Some(MarkerSymbol::None))
            || p.kind == ChartKind::FilledRadar
            || symbol.is_none() && p.kind == ChartKind::Area && look.shape != ChartShape::default()
        {
            // The point can still be picked.
            return self.mark(Shape::Dot(p.anchor, radius), [0; 4], Some(hit));
        }
        self.symbol(
            symbol.unwrap_or(MarkerSymbol::Circle),
            p.anchor,
            radius,
            fill,
            pen,
            hit,
        )
    }

    pub(super) fn symbol(
        &mut self,
        symbol: MarkerSymbol,
        at: Point,
        radius: f64,
        fill: [u8; 4],
        pen: Option<ink::Pen>,
        hit: ChartHit,
    ) -> Result<()> {
        let point = |x: f64, y: f64| Point {
            x: at.x + x * radius,
            y: at.y + y * radius,
        };
        let step = hit.point;
        let hit = Some(hit);
        let shape = match symbol {
            MarkerSymbol::None => return Ok(()),
            MarkerSymbol::Circle => {
                self.mark(Shape::Dot(at, radius), fill, hit)?;
                if let Some(pen) = pen {
                    let ring = (0..24).map(|i| polar(at, radius, f64::from(i) / 24. * TAU));
                    self.stroke(ring.collect(), true, &pen, hit, step)?;
                }
                return Ok(());
            }
            MarkerSymbol::Square => vec![
                point(-1., -1.),
                point(1., -1.),
                point(1., 1.),
                point(-1., 1.),
            ],
            MarkerSymbol::Diamond => {
                vec![point(0., -1.), point(1., 0.), point(0., 1.), point(-1., 0.)]
            }
            MarkerSymbol::Triangle => vec![point(0., -1.), point(1., 1.), point(-1., 1.)],
            MarkerSymbol::Dash | MarkerSymbol::Dot => {
                let left = if symbol == MarkerSymbol::Dash {
                    -1.
                } else {
                    0.
                };
                vec![
                    point(left, -0.2),
                    point(1., -0.2),
                    point(1., 0.2),
                    point(left, 0.2),
                ]
            }
            MarkerSymbol::Cross | MarkerSymbol::Plus | MarkerSymbol::Star => {
                let pen = pen.unwrap_or(ink::Pen {
                    width: 1.,
                    rgba: fill,
                    dash: Vec::new(),
                });
                let slanted = [
                    [point(-1., -1.), point(1., 1.)],
                    [point(-1., 1.), point(1., -1.)],
                ];
                let upright = [
                    [point(-1., 0.), point(1., 0.)],
                    [point(0., -1.), point(0., 1.)],
                ];
                let lines = match symbol {
                    MarkerSymbol::Cross => slanted.to_vec(),
                    MarkerSymbol::Plus => upright.to_vec(),
                    _ => [&slanted[..], &upright[1..]].concat(),
                };
                for [a, b] in lines {
                    self.filled(Shape::Line(a, b, pen.width), pen.rgba, None, hit, step)?;
                }
                return Ok(());
            }
        };
        self.filled(Shape::Polygon(shape.clone()), fill, None, hit, step)?;
        if let Some(pen) = pen {
            self.stroke(shape, true, &pen, hit, step)?;
        }
        Ok(())
    }

    pub(super) fn data_label(
        &mut self,
        point: ChartPoint,
        hit: ChartHit,
        value: f64,
        slice: Option<Slice>,
    ) -> Result<()> {
        let source = &self.chart.series[point.series];
        let own = source.look.points.get(&(point.point as u32));
        let own = own.and_then(|look| look.label.as_ref());
        if own.is_some_and(|label| label.deleted) {
            return Ok(());
        }
        let look = own.map_or(&source.look.labels, |label| &label.look);
        let shown = own.map_or(source.labels, |label| label.shown);
        let mut text = match own.and_then(|label| label.text.as_ref()) {
            Some(text) => text.clone(),
            None => {
                let row = &self.data.series[point.series];
                let name = if shown.category {
                    self.category_text(point.series, point.point)
                } else {
                    String::new()
                };
                let format =
                    look.number_format
                        .as_ref()
                        .or(source.look.labels.number_format.as_ref());
                let cells = row.value_format.as_deref();
                let code = match format {
                    Some(format) if !format.linked => Some(format.code.as_str()),
                    _ => cells.or(format.map(|format| format.code.as_str())),
                }
                .filter(|&code| code != "General");
                let number = |value: f64, code: Option<&str>| {
                    ink::formatted(value, code?, self.locale, self.system)
                };
                let parts = text::Parts {
                    series: &row.name,
                    category: &name,
                    value: number(value, code).unwrap_or_else(|| value.to_string()),
                    // A format of the cells says nothing about shares.
                    percent: slice.as_ref().map(|&Slice { fraction, .. }| {
                        let own = format.filter(|format| !format.linked && !shown.value);
                        number(fraction, own.map(|format| format.code.as_str()))
                            .unwrap_or_else(|| text::percent(fraction))
                    }),
                };
                let separator =
                    look.separator
                        .as_deref()
                        .or(source.look.labels.separator.as_deref());
                // Excel 16.0.20625 puts only a name and its share on lines of their own.
                let share = DataLabels {
                    category: true,
                    percent: true,
                    ..Default::default()
                };
                let usual = if shown == share && slice.is_some() {
                    "\n"
                } else {
                    ", "
                };
                text::data_text(shown, parts, separator.unwrap_or(usual))
            }
        };
        // Bars with depth end inside the axis, although their rows leave the plot area.
        let deep = self.depth.is_some() && slice.is_none();
        if text.is_empty() || slice.is_none() && !deep && !covers(self.plot, point.anchor) {
            return Ok(());
        }
        let mut font = self.font(&look.text.within(&source.look.labels.text), self.em * 0.82);
        let turn = font.angle.take().unwrap_or(0.);
        let shape = if look.shape == ChartShape::default() {
            &source.look.labels.shape
        } else {
            &look.shape
        };
        let plot = self.plot;
        let height = (plot.bottom - plot.top).min(font.em * 1.28 * text.lines().count() as f64);
        let width = (plot.right - plot.left).min(font.em * 8.54);
        let stored = look.position.or(source.look.labels.position);
        let stacked = source.stacking != Stacking::None;
        let usual = match point.kind {
            _ if slice.is_some() => None,
            _ if stacked => Some(LabelPosition::Center),
            ChartKind::Line | ChartKind::Scatter => Some(LabelPosition::Right),
            _ => Some(LabelPosition::OutsideEnd),
        };
        let position = stored.or(usual);
        let mut center = point.anchor;
        let horizontal = point.kind == ChartKind::Bar;
        let flat = !deep && turn == 0.;
        let whole = text.clone();
        if flat || !deep && turn.abs() == 90. {
            text = self.label_lines(&whole, &font, !flat)?;
        }
        let text_size = self.text_size(&text, &font)?;
        // The box around the text turns with it.
        let pt = ink::PX_PER_PT;
        let (sin, cos) = turn.to_radians().sin_cos();
        let turned = |size: [f64; 2], margins: [f64; 2]| {
            let [along, across] = [0, 1].map(|i| 0.5 * size[i] + margins[i] * pt);
            [
                along * cos.abs() + across * sin.abs(),
                along * sin.abs() + across * cos.abs(),
            ]
        };
        let margins = if slice.is_some() {
            fit::INSETS
        } else {
            MARGINS
        };
        let mut half = turned(text_size, margins);
        let reach = if deep && horizontal {
            font.em * 0.66 + 0.5 * text_size[0]
        } else if deep {
            font.em * 1.13
        } else {
            half[usize::from(!horizontal)]
        };
        if let Some(slice) = slice {
            center = match position {
                _ if point.kind == ChartKind::Doughnut => slice.center,
                Some(LabelPosition::Center) => slice.center,
                Some(LabelPosition::InsideEnd) => slice.beside(half, Rim::Inside),
                Some(LabelPosition::OutsideEnd) => slice.beside(half, Rim::Outside),
                _ => {
                    let mut lines = text.clone();
                    let mut size = text_size;
                    // The text alone has to fit in, and its box keeps a point from the rim.
                    let inside = loop {
                        if slice.holds(turned(size, [0.; 2])) {
                            break true;
                        }
                        let next = if flat {
                            self.narrower(&whole, &font, size[0])?
                        } else {
                            None
                        };
                        let Some(next) = next else {
                            break false;
                        };
                        size = self.text_size(&next, &font)?;
                        lines = next;
                    };
                    let own = turned(size, margins);
                    let (place, _) = slice.inside(own, 1.);
                    // Excel moves a label outside that would cover another one.
                    let covered = self.labels.iter().any(|label| {
                        let other = label.bounds;
                        matches!(label.kind, LabelKind::Data(_))
                            && (place.x - other.center().x).abs()
                                < 0.5 * (size[0] + other.right - other.left)
                            && (place.y - other.center().y).abs()
                                < 0.5 * (size[1] + other.bottom - other.top)
                    });
                    if inside && !covered {
                        (text, half) = (lines, own);
                        place
                    } else {
                        slice.beside(half, Rim::Touching)
                    }
                }
            };
        } else if is_bar(point.kind)
            && let Some(position) = position
        {
            // From the floor of the bar to its end.
            let sign = if horizontal {
                (point.anchor.x - point.position.x).signum()
            } else {
                (point.anchor.y - point.position.y).signum()
            };
            let end = if horizontal {
                point.anchor.x
            } else {
                point.anchor.y
            };
            let middle = if horizontal {
                point.position.x
            } else {
                point.position.y
            };
            let at = match position {
                LabelPosition::InsideEnd => end - sign * reach,
                LabelPosition::InsideBase => 2. * middle - end + sign * reach,
                LabelPosition::OutsideEnd => end + sign * reach,
                _ => middle,
            };
            if horizontal {
                center.x = at;
            } else {
                center.y = at;
            }
        } else if point.kind == ChartKind::Area || point.kind.is_radar() {
            center = point.position;
        } else {
            // A point without a marker keeps the distance of its size.
            let own = source.look.points.get(&(point.point as u32));
            let size = own.and_then(|own| own.marker.size);
            let size = size.or(source.look.marker.size).unwrap_or(MARKER);
            let apart = half.map(|half| half + 0.5 * f64::from(size) * pt);
            match position {
                Some(LabelPosition::Left) => center.x -= apart[0],
                Some(LabelPosition::Center) => {}
                Some(LabelPosition::Above) => center.y -= apart[1],
                Some(LabelPosition::Below) => center.y += apart[1],
                _ => center.x += apart[0],
            }
        }
        let area = self.whole;
        let (limit, high) = if deep {
            let dx = (center.x - area.left).min(area.right - center.x).max(0.);
            let limit = width.min((dx * 2.).max(self.em).min(area.right - area.left));
            (limit, height)
        } else {
            // Only the edge of the chart moves a label.
            (2. * half[0], 2. * half[1])
        };
        let inside = |at: f64, size: f64, [low, high]: [f64; 2]| {
            at.max(low + 0.5 * size).min(high - 0.5 * size)
        };
        center.x = inside(center.x, limit, [area.left, area.right]);
        center.y = inside(center.y, high, [area.top, area.bottom]);
        let before = self.labels.len();
        let slot = (limit, high);
        self.boxed(LabelKind::Data(hit), text, center, slot, &font, turn, shape)?;
        if look.legend_key
            && let Some(bounds) = self.labels.get(before).map(|label| label.bounds)
        {
            let size = font.em * 0.6;
            let key = Rect {
                left: bounds.left - size * 1.4,
                right: bounds.left - size * 0.4,
                top: center.y - size * 0.5,
                bottom: center.y + size * 0.5,
            };
            self.mark(Shape::Box(key), point.rgba, Some(hit))?;
        }
        Ok(())
    }

    pub(super) fn sectors(&mut self) -> Result<()> {
        self.plot.validate()?;
        self.panel(self.plot, &self.chart.look.plot, 0.)?;
        let chart = self.chart;
        let data = self.data;
        let rings = chart.series.iter().all(|s| s.kind == ChartKind::Doughnut);
        let count = chart.series.len();
        // A pie shows its first series, as in Excel. The others stay in the chart.
        let pie = chart.series.iter().position(|s| s.kind == ChartKind::Pie);
        let shown =
            |series: usize| chart.series[series].kind != ChartKind::Pie || pie == Some(series);
        let panels = if rings {
            1
        } else {
            (0..count).filter(|&series| shown(series)).count()
        };
        let cols = (panels as f64).sqrt().ceil() as usize;
        let rows = panels.div_ceil(cols);
        let w = (self.plot.right - self.plot.left) / cols as f64;
        let h = (self.plot.bottom - self.plot.top) / rows as f64;
        let hole = chart.look.hole_size.map_or(0.45, |n| f64::from(n) / 100.);
        let first = f64::from(chart.look.first_angle).to_radians();
        // Labels shrink the circle unless they are told to stand in it. Excel 16.0.20625.
        let shrunk = chart.series.iter().any(|s| {
            let usual = &s.look.labels;
            let within = |look: &LabelLook| {
                matches!(
                    look.position.or(usual.position),
                    Some(
                        LabelPosition::InsideEnd
                            | LabelPosition::Center
                            | LabelPosition::InsideBase
                    )
                )
            };
            let own = s
                .look
                .points
                .values()
                .filter_map(|look| look.label.as_ref());
            let mut own = own.filter(|label| {
                !label.deleted && (label.text.is_some() || label.shown != DataLabels::default())
            });
            own.any(|label| !within(&label.look))
                || s.labels != DataLabels::default() && !within(usual)
        });
        if let (Some(view), Some(series)) = (&chart.look.view, pie) {
            return self.disc(view, series, shrunk);
        }
        let drawn = data.series.iter().enumerate();
        for (place, (series, row)) in drawn.filter(|(i, _)| shown(*i)).enumerate() {
            let source = &chart.series[series];
            let distance = |point: usize| exploded(source, point);
            let furthest = (0..row.values.len()).map(distance).fold(0., f64::max);
            let free = w.min(h);
            let across = if shrunk {
                (0.875 * free - 2.68 * ink::PX_PER_PT).max(0.5 * free)
            } else {
                free
            };
            let radius = 0.5 * across / (1. + furthest);
            let panel = if rings { 0 } else { place };
            let middle = Point {
                x: self.plot.left + w * ((panel % cols) as f64 + 0.5),
                y: self.plot.top + h * ((panel / cols) as f64 + 0.5),
            };
            let (inner, outer) = if rings {
                let step = radius * (1. - hole) / count as f64;
                let start = radius * hole + step * series as f64;
                (start, start + step)
            } else if source.kind == ChartKind::Doughnut {
                (radius * hole, radius)
            } else {
                (0., radius)
            };
            for share in shares(row)? {
                let Share {
                    point,
                    value,
                    fraction,
                    ends: [start, end],
                } = share;
                let (start, end) = (start + first, end + first);
                let center = polar(middle, radius * distance(point), start.midpoint(end));
                let position = polar(center, inner * 0.4 + outer * 0.6, start.midpoint(end));
                let hit = ChartHit {
                    series,
                    point: Some(point),
                };
                let ink = self.point_ink(series, Some(point));
                let rgba = ink.plain().unwrap_or([0; 4]);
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
                let area = Rect {
                    left: center.x - outer,
                    right: center.x + outer,
                    top: center.y - outer,
                    bottom: center.y + outer,
                };
                self.filled(
                    Shape::Sector {
                        center,
                        inner,
                        outer,
                        start,
                        end,
                    },
                    rgba,
                    ink.gradient(area),
                    Some(hit),
                    Some(point),
                )?;
                let own = source.look.points.get(&(point as u32));
                let line = own.and_then(|look| look.shape.line.as_ref()).or(source
                    .look
                    .shape
                    .line
                    .as_ref());
                if let Some(pen) = self.pen(line, 1., None) {
                    let parts = ((end - start) / 0.05).ceil().max(1.);
                    let arc = |radius: f64, from: f64, to: f64| {
                        (0..=parts as u32).map(move |i| {
                            let at = from + (to - from) * f64::from(i) / parts;
                            polar(center, radius, at)
                        })
                    };
                    let mut outline: Vec<_> = arc(outer, start, end).collect();
                    if inner > 0. {
                        outline.extend(arc(inner, end, start));
                    } else if end - start < TAU - 1e-9 {
                        outline.push(center);
                    }
                    self.stroke(outline, true, &pen, Some(hit), Some(point))?;
                }
                let angle = start.midpoint(end);
                let arc = polar(center, outer, angle);
                let slice = Slice {
                    fraction,
                    tip: center,
                    arc,
                    ends: fit::sides(angle, fraction).map(|side| polar(center, outer, side)),
                    center: polar(center, inner.midpoint(outer), angle),
                    outside: [center, arc],
                    angle,
                    radii: [outer; 2],
                    rim: Vec::new(),
                };
                self.data_label(p, hit, value, Some(slice))?;
            }
        }
        Ok(())
    }
}
