//! Labels, ticks and titles along the edges of a box in perspective.
use super::*;
use crate::chart::depth::{Depth, Edge, Out};

/// From an upright edge to its labels, in ems. Excel 16.0.20625.
const APART: f64 = 0.86;
/// Names of categories beside the floor take this much more space than values, in ems.
const WIDER: f64 = 0.195;

fn moved(p: Point, out: Out, distance: f64) -> Point {
    let (dx, dy) = match out {
        Out::Left => (-1., 0.),
        Out::Right => (1., 0.),
        Out::Below => (0., 1.),
    };
    Point {
        x: p.x + dx * distance,
        y: p.y + dy * distance,
    }
}

/// Takes the space for labels on one side. Labels of two axes on one side share it.
pub(super) fn beside_box(out: Out, taken: f64, outer: Rect, area: &mut Rect) {
    match out {
        Out::Left => area.left = area.left.max(outer.left + taken),
        Out::Right => area.right = area.right.min(outer.right - taken),
        Out::Below => area.bottom = area.bottom.min(outer.bottom - taken),
    }
}

impl Builder<'_> {
    /// The side and the size of the space that the labels of an axis take. Excel takes none for the
    /// labels of the upright edge on the right.
    pub(super) fn edge_space(
        &self,
        axis: &Axis,
        x: bool,
        out: Out,
        extent: f64,
    ) -> Option<(Out, f64)> {
        let font = self.font(&axis.look.text, self.em * 0.8);
        match (x, out) {
            (_, Out::Below) | (false, Out::Left) => Some((out, extent)),
            (false, Out::Right) => None,
            (true, _) if extent > 0. => Some((out, extent + WIDER * font.em)),
            (true, _) => Some((out, extent)),
        }
    }

    fn edge_label(
        &mut self,
        text: String,
        (p, out): (Point, Out),
        font: &ink::Font,
        turn: f64,
        kind: LabelKind,
        spacing: f64,
    ) -> Result<()> {
        let mut size = (0_f64, 0_f64);
        for line in text.split('\n') {
            let (wide, high) = self.measure(line, font)?;
            size = (size.0.max(wide * font.em), size.1 + high * font.em);
        }
        let (center, slot) = if out == Out::Below {
            let center = moved(p, out, BELOW * font.em + 0.5 * size.1);
            (center, (spacing.max(font.em), 1.5 * size.1))
        } else {
            let center = moved(p, out, APART * font.em + 0.5 * size.0);
            (center, (1.01 * size.0, 1.5 * size.1))
        };
        self.label(kind, text, center, slot, font, turn)
    }

    pub(super) fn edge_axis(
        &mut self,
        slot: usize,
        (axes, axis, x): (ChartAxes, &Axis, bool),
        (depth, facing): (Depth, Facing),
    ) -> Result<()> {
        if x && depth.below() {
            return Ok(());
        }
        let secondary = slot != 0;
        let field = self.fields[slot].as_ref().ok_or_else(invalid)?;
        let scattered = matches!(field.domain, Domain::Numbers);
        let far = !x && side(axes, axis, x, secondary, scattered).far;
        let edge = depth.edge(facing, self.plot, x, far);
        let index = usize::from(!x);
        let field = self.fields[slot].as_mut().ok_or_else(invalid)?;
        let valued = x == axes.horizontal || matches!(field.domain, Domain::Numbers);
        let labels = std::mem::take(&mut field.labels[index]);
        let (extent, title) = (field.extents[index], field.titles[index]);
        let inner = field.inner[index];
        let tiers = if x == axes.horizontal {
            Vec::new()
        } else {
            std::mem::take(&mut field.tiers)
        };
        let ticks = [
            (axis.look.minor_tick, &mut field.minor, 0.2),
            (axis.look.major_tick, &mut field.major, 0.35),
        ]
        .map(|(kind, values, length)| (kind, std::mem::take(&mut values[index]), length));
        let place = |value: f64| depth.along(edge, axes.fraction(x, value));
        if let Some(pen) = self.pen(axis.look.line.as_ref(), 1., Some(LINE)) {
            let ends = [0., 1.].map(|at| depth.along(edge, at));
            self.stroke(ends.to_vec(), false, &pen, None, None)?;
            for (kind, values, length) in &ticks {
                let length = length * self.em;
                let (inner, outer) = match kind {
                    TickMark::None => continue,
                    TickMark::Inside => (-length, 0.),
                    TickMark::Outside => (0., length),
                    TickMark::Cross => (-length, length),
                };
                for &value in values {
                    let line = [inner, outer].map(|at| moved(place(value), edge.out, at));
                    self.stroke(line.to_vec(), false, &pen, None, None)?;
                }
            }
        }
        if !axis.title.is_empty() {
            self.edge_title(
                axis,
                (depth, edge),
                LabelKind::AxisTitle { secondary, x },
                [extent, title],
            )?;
        }
        let kind = LabelKind::Tick { secondary, x };
        let mut font = self.font(&axis.look.text, self.em * 0.8);
        let turn = font.angle.take().unwrap_or(0.);
        let tier = self.tier(axis, edge.out == Out::Below);
        for (index, level) in tiers.into_iter().enumerate() {
            let near = inner + index as f64 * tier;
            for (places, text) in level {
                let middle = place((places.start + places.end) as f64 * 0.5 + 0.5);
                let center = moved(middle, edge.out, near + 0.5 * tier);
                let share = places.len() as f64 / labels.len().max(1) as f64;
                let wide = (depth.span(edge) * share).max(font.em);
                self.label(kind, text, center, (wide, tier), &font, 0.)?;
            }
        }
        if labels.is_empty() || axis.look.labels == TickLabels::None {
            return Ok(());
        }
        let span = depth.span(edge);
        let gaps = labels.len().saturating_sub(1).max(1) as f64;
        let level = edge.out == Out::Below;
        let skip = match axis.look.label_step {
            Some(step) => step.max(1) as usize,
            None if valued => {
                let mut need = font.em;
                for (_, text) in labels.iter().filter(|_| level) {
                    need = need.max(self.measure(text, &font)?.0 * font.em);
                }
                (need * gaps / span).ceil().clamp(1., labels.len() as f64) as usize
            }
            None => {
                let room = font.em / 0.8 * if level { 2.5 } else { 1.15 };
                labels
                    .len()
                    .div_ceil((span / room).floor().max(1.) as usize)
            }
        };
        let spacing = span * skip as f64 / labels.len() as f64;
        for (value, text) in labels.into_iter().step_by(skip) {
            self.edge_label(text, (place(value), edge.out), &font, turn, kind, spacing)?;
        }
        Ok(())
    }

    fn edge_title(
        &mut self,
        axis: &Axis,
        (depth, edge): (Depth, Edge),
        kind: LabelKind,
        [extent, title]: [f64; 2],
    ) -> Result<()> {
        let mut font = self.font(&axis.look.title.text, self.em);
        let high = if title > 0. { title } else { 1.5 * font.em };
        let level = edge.out == Out::Below;
        let middle = depth.along(edge, 0.5);
        let center = moved(middle, edge.out, extent + 0.5 * high);
        let turn = font.angle.take().unwrap_or(if level { 0. } else { -90. });
        let long = depth.span(edge).max(font.em);
        let slot = if turn.abs() < 45. {
            (long.max(4. * font.em), 1.3 * high)
        } else {
            (1.3 * high, long)
        };
        let shape = &axis.look.title.shape;
        self.boxed(kind, axis.title.clone(), center, slot, &font, turn, shape)
    }

    /// The names of series that stand behind each other, along the floor.
    pub(in crate::chart) fn edge_names(
        &mut self,
        axis: &Axis,
        depth: Depth,
        facing: Facing,
    ) -> Result<()> {
        let edge = depth.names_edge(facing, self.plot);
        let mut font = self.font(&axis.look.text, self.em * 0.8);
        let turn = font.angle.take().unwrap_or(0.);
        let data = self.data;
        let count = data.series.len().max(1);
        let mut need = self.measure("0", &font)?.1 * font.em;
        if edge.out == Out::Below {
            for row in &data.series {
                need = need.max(self.measure(&row.name, &font)?.0 * font.em);
            }
        }
        let step = depth.span(edge) / count as f64;
        let skip = (need / step).ceil().clamp(1., count as f64) as usize;
        let kind = LabelKind::Tick {
            secondary: false,
            x: true,
        };
        for (row, series) in data.series.iter().enumerate().step_by(skip) {
            let at = depth.along(edge, depth.row(row)[0] / depth.length);
            let spacing = step * skip as f64;
            self.edge_label(
                series.name.clone(),
                (at, edge.out),
                &font,
                turn,
                kind,
                spacing,
            )?;
        }
        Ok(())
    }
}
