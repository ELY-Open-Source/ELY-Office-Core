use super::*;
use crate::show::gradient::{Axis, Gradient};
use crate::show::structured::{Content, Grid, Plot, Structured};
use crate::structure::Role;
use eoc_model::Object;
use eoc_render::{
    Point,
    chart::{Mark, Shape, arc_segments},
};
use std::f64::consts::TAU;
use std::sync::Arc;

fn point(p: Point) -> String {
    format!("{} {}", real(p.x), real(p.y))
}

fn arc(
    page: &mut Page,
    center: Point,
    radius: f64,
    start: f64,
    end: f64,
    first: &str,
) -> Result<()> {
    for (i, [a, b, c, d]) in arc_segments(center, radius, start, end).enumerate() {
        if i == 0 {
            writeln!(page.content, "{} {first}", point(a))?;
        }
        writeln!(page.content, "{} {} {} c", point(b), point(c), point(d))?;
    }
    Ok(())
}

impl Painter<'_, '_> {
    pub(super) fn structured(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        item: &Item,
        data: &Structured,
        parent: Node,
        bounds: [i64; 4],
    ) -> Result<()> {
        let rect = item.bounds;
        writeln!(
            page.content,
            "q 1 0 0 1 {} {} cm\n0 0 {} {} re W n",
            pt(rect.left_emu),
            pt(rect.top_emu),
            pt(rect.width_emu as i64),
            pt(rect.height_emu as i64)
        )?;
        match &data.0 {
            Content::Table(grid) => {
                let cells = self.cells(parent, source, item.id, grid)?;
                self.table(page, grid, &cells)?;
            }
            Content::Chart(plot) => {
                let [w, h] = plot.size;
                writeln!(
                    page.content,
                    "{} 0 0 {} 0 0 cm",
                    points(rect.width_emu as f64 / f64::from(w)),
                    points(rect.height_emu as f64 / f64::from(h))
                )?;
                let key = self.next_key();
                let figure = self.tags.tree.add(parent, Role::Figure, key)?;
                let Object::Chart(chart) = source.snapshot.model().object(item.id)? else {
                    return Err(PdfError::Unsupported(item.id));
                };
                if chart.title.trim().is_empty() {
                    self.missing.push(item.id);
                } else {
                    self.tags.tree.get_mut(figure).alt = Some(chart.title.clone());
                }
                self.tags.bounds(figure, page.height, bounds);
                self.chart(page, plot, figure)?;
            }
        }
        page.content.push_str("Q\n");
        Ok(())
    }

    fn table(
        &mut self,
        page: &mut Page,
        grid: &Grid,
        cells: &BTreeMap<(u32, u32), Node>,
    ) -> Result<()> {
        let mut current = None;
        if !grid.bands.is_empty() {
            page.content.push_str("/Artifact BMC\n");
            for (i, band) in grid.bands.iter().enumerate() {
                if i.is_multiple_of(128) {
                    self.out.check()?;
                }
                let [x1, y1, x2, y2] = band.rect;
                writeln!(
                    page.content,
                    "{}{} {} {} {} re f",
                    color(band.color),
                    pt(x1),
                    pt(y1),
                    pt(x2 - x1),
                    pt(y2 - y1)
                )?;
            }
            page.content.push_str("EMC\n");
        }
        for label in &grid.labels {
            let row = &label.line;
            let cell = *cells.get(&label.cell).ok_or(PdfError::InvalidStructure)?;
            let node = match current {
                Some((owner, node)) if owner == cell => node,
                _ => {
                    let key = self.next_key();
                    self.tags.tree.add(cell, Role::Paragraph, key)?
                }
            };
            current = Some((cell, node));
            if label.angle == 0 {
                self.line(page, row, &[], Some(node))?;
            } else {
                let s = label.angle.signum();
                writeln!(
                    page.content,
                    "q 0 {s} {} 0 {} {} cm",
                    -s,
                    pt(row.x),
                    pt(row.baseline)
                )?;
                let local = Line {
                    x: 0,
                    baseline: 0,
                    color: row.color,
                    text: row.text.clone(),
                    line: row.line.clone(),
                };
                self.line(page, &local, &[], Some(node))?;
                page.content.push_str("Q\n");
            }
        }
        Ok(())
    }

    fn chart(&mut self, page: &mut Page, plot: &Plot, figure: Node) -> Result<()> {
        let [w, h] = plot.size;
        page.begin(&mut self.out, &mut self.tags, figure, (0, 0))?;
        if plot.layout.white() {
            writeln!(page.content, "1 1 1 rg 0 0 {w} {h} re f")?;
        }
        for (i, mark) in plot.layout.marks().iter().enumerate() {
            if i.is_multiple_of(64) {
                self.out.check()?;
            }
            self.chart_mark(page, mark)?;
        }
        page.content.push_str("EMC\n");
        for label in plot.layout.labels() {
            let text: Arc<str> = label.text.as_str().into();
            let key = self.next_key();
            let node = self.tags.tree.add(figure, Role::Paragraph, key)?;
            let [r, g, b, a] = label.rgba;
            for (line, origin, scale) in label.lines() {
                if line.clusters.is_empty() {
                    continue;
                }
                let size = scale * EMU_PER_PT as f64;
                let s = real(size);
                let pos = point(origin);
                if label.vertical {
                    writeln!(page.content, "q 0 -{s} {s} 0 {pos} cm")?;
                } else if label.angle == 0. {
                    writeln!(page.content, "q {s} 0 0 {s} {pos} cm")?;
                } else {
                    let (sin, cos) = label.angle.to_radians().sin_cos();
                    let [c, s, back] = [cos, sin, -sin].map(|v| real(v * size));
                    writeln!(page.content, "q {c} {s} {back} {c} {pos} cm")?;
                }
                self.opacity(page, a)?;
                let local = Line {
                    x: 0,
                    baseline: 0,
                    color: [r, g, b],
                    text: text.clone(),
                    line: line.clone(),
                };
                self.line(page, &local, &[], Some(node))?;
                page.content.push_str("Q\n");
            }
        }
        Ok(())
    }

    fn chart_mark(&mut self, page: &mut Page, mark: &Mark) -> Result<()> {
        let [r, g, b, a] = mark.rgba;
        if a == 0 && mark.gradient.is_none() {
            return Ok(());
        }
        page.content.push_str("q\n");
        if mark.gradient.is_none() {
            self.opacity(page, a)?;
        }
        if matches!(
            mark.shape,
            Shape::Line(..) | Shape::Trend(_) | Shape::Stroke { .. }
        ) {
            let [r, g, b] = [r, g, b].map(|v| real(f64::from(v) / 255.));
            writeln!(page.content, "{r} {g} {b} RG")?;
        } else {
            page.content.push_str(&color([r, g, b]));
        }
        let (fill, even) = if mark.gradient.is_some() {
            ("W n", "W* n")
        } else {
            ("f", "f*")
        };
        match mark.shape {
            Shape::Box(b) => writeln!(
                page.content,
                "{} {} {} {} re {fill}",
                real(b.left),
                real(b.top),
                real(b.right - b.left),
                real(b.bottom - b.top)
            )?,
            Shape::Line(p, q, width) => writeln!(
                page.content,
                "{} w {} m {} l S",
                real(width),
                point(p),
                point(q)
            )?,
            Shape::Dot(center, radius) => {
                arc(page, center, radius, 0., TAU, "m")?;
                writeln!(page.content, "h {fill}")?;
            }
            Shape::Area([a, b, c, d]) => {
                writeln!(
                    page.content,
                    "{} m {} l {} l {} l h {even}",
                    point(a),
                    point(b),
                    point(c),
                    point(d)
                )?;
            }
            Shape::Polygon(ref points) => {
                self.path(page, points)?;
                writeln!(page.content, "h {even}")?;
            }
            Shape::Stroke {
                ref points,
                closed,
                width,
                ref dash,
            } => {
                let dash: Vec<_> = dash.iter().map(|&n| real(n)).collect();
                writeln!(
                    page.content,
                    "{} w 1 j [{}] 0 d",
                    real(width),
                    dash.join(" ")
                )?;
                self.path(page, points)?;
                page.content.push_str(if closed { "s\n" } else { "S\n" });
            }
            Shape::Trend(ref points) => {
                let (&first, rest) = points.split_first().ok_or(PdfError::InvalidStructure)?;
                writeln!(page.content, "2 w 1 j [6 3.5] 0 d {} m", point(first))?;
                for (i, &p) in rest.iter().enumerate() {
                    if i.is_multiple_of(128) {
                        self.out.check()?;
                    }
                    writeln!(page.content, "{} l", point(p))?;
                }
                page.content.push_str("S\n");
            }
            Shape::Sector {
                center,
                inner,
                outer,
                start,
                end,
            } => {
                arc(page, center, outer, start, end, "m")?;
                if inner > 0. {
                    arc(page, center, inner, end, start, "l")?;
                } else {
                    writeln!(page.content, "{} l", point(center))?;
                }
                writeln!(page.content, "h {even}")?;
            }
        }
        if let Some(gradient) = &mark.gradient {
            // The shape has become the clip, and the gradient fills it.
            let at = |p: Point| [p.x, p.y].map(|v| v * EMU_PER_PT as f64);
            let paint = Gradient {
                axis: Axis::Linear {
                    start: at(gradient.start),
                    end: at(gradient.end),
                },
                stops: &gradient.stops,
            };
            self.gradient(page, paint, 255, PdfError::InvalidStructure)?;
        }
        page.content.push_str("Q\n");
        Ok(())
    }

    fn path(&mut self, page: &mut Page, points: &[Point]) -> Result<()> {
        let (&first, rest) = points.split_first().ok_or(PdfError::InvalidStructure)?;
        writeln!(page.content, "{} m", point(first))?;
        for (i, &p) in rest.iter().enumerate() {
            if i.is_multiple_of(128) {
                self.out.check()?;
            }
            writeln!(page.content, "{} l", point(p))?;
        }
        Ok(())
    }
}
