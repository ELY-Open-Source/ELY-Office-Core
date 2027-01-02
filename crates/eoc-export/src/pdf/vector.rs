//! Vector painting shared by slides and worksheet pages. Coordinates point down.
use super::shaped::Shaped;
use super::*;
use crate::show::gradient::{Axis, Gradient};
use crate::structure::Role;
use eoc_model::{Segment, VectorPath};
use eoc_render::{
    Point,
    chart::{ChartLayout, Mark, Shape, arc_segments},
};
use std::collections::BTreeMap;
use std::f64::consts::TAU;
use std::sync::Arc;

/// Opacities and shadings that the current page has to declare.
#[derive(Default)]
pub(super) struct Paints {
    alpha: BTreeSet<u8>,
    pub(super) shadings: String,
    pub(super) patterns: String,
    /// Scale of the current slide along both axes, then its top left corner in page points.
    pub(super) slide: [f64; 4],
    /// The pictures of fills that are embedded already, by the place of their bytes.
    pub(super) pictures: BTreeMap<(usize, usize), Id>,
}

impl Paints {
    pub(super) fn opacity(&mut self, page: &mut Page, value: u8) -> Result<()> {
        if value != 255 {
            self.alpha.insert(value);
            writeln!(page.content, "/A{value} gs")?;
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, page: &mut Page) -> Result<()> {
        if !self.shadings.is_empty() {
            write!(page.graphics, " /Shading <<{} >>", self.shadings)?;
            self.shadings.clear();
        }
        if !self.patterns.is_empty() {
            write!(page.graphics, " /Pattern <<{} >>", self.patterns)?;
            self.patterns.clear();
        }
        if !self.alpha.is_empty() {
            page.graphics.push_str(" /ExtGState <<");
            for opacity in &self.alpha {
                let v = real(f64::from(*opacity) / 255.);
                write!(
                    page.graphics,
                    " /A{opacity} << /Type /ExtGState /ca {v} /CA {v} >>"
                )?;
            }
            page.graphics.push_str(" >>");
            self.alpha.clear();
        }
        Ok(())
    }
}

pub(super) fn path(page: &mut Page, source: &VectorPath, out: &mut Writer<'_>) -> Result<()> {
    let mut last = [0i64; 2];
    for (i, &segment) in source.segments.iter().enumerate() {
        if i.is_multiple_of(128) {
            out.check()?;
        }
        match segment {
            Segment::Move([x, y]) => {
                writeln!(page.content, "{} {} m", pt(x), pt(y))?;
                last = [x, y];
            }
            Segment::Line([x, y]) => {
                writeln!(page.content, "{} {} l", pt(x), pt(y))?;
                last = [x, y];
            }
            Segment::Quadratic([cx, cy], [x, y]) => {
                let control = |p: i64, q: i64| points((p as f64 + 2. * q as f64) / 3.);
                writeln!(
                    page.content,
                    "{} {} {} {} {} {} c",
                    control(last[0], cx),
                    control(last[1], cy),
                    control(x, cx),
                    control(y, cy),
                    pt(x),
                    pt(y)
                )?;
                last = [x, y];
            }
            Segment::Cubic([a, b], [c, d], [x, y]) => {
                writeln!(
                    page.content,
                    "{} {} {} {} {} {} c",
                    pt(a),
                    pt(b),
                    pt(c),
                    pt(d),
                    pt(x),
                    pt(y)
                )?;
                last = [x, y];
            }
            Segment::Close => page.content.push_str("h\n"),
        }
    }
    Ok(())
}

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

/// What a page painter lends for shared content.
pub(super) struct Brush<'p, 'a, 'f> {
    pub(super) out: &'p mut Writer<'a>,
    pub(super) tags: &'p mut Tags,
    pub(super) subsets: &'p mut Subsets<'f>,
    pub(super) paints: &'p mut Paints,
    pub(super) base: Option<&'p Arc<str>>,
}

impl Brush<'_, '_, '_> {
    /// Content without an element already belongs to another page.
    pub(super) fn open(&mut self, page: &mut Page, node: Option<Node>, key: Key) -> Result<()> {
        match node {
            Some(node) => page.begin(self.out, self.tags, node, key),
            None => {
                page.content.push_str("/Artifact BMC\n");
                Ok(())
            }
        }
    }

    /// Fills the area from 0 to `size`. The output reports characters that print as a box.
    pub(super) fn chart(
        &mut self,
        page: &mut Page,
        layout: &ChartLayout,
        [w, h]: [u32; 2],
        figure: Option<Node>,
    ) -> Result<()> {
        self.open(page, figure, (0, 0))?;
        if layout.white() {
            writeln!(page.content, "1 1 1 rg 0 0 {w} {h} re f")?;
        }
        for (i, mark) in layout.marks().iter().enumerate() {
            if i.is_multiple_of(64) {
                self.out.check()?;
            }
            self.mark(page, mark)?;
        }
        page.content.push_str("EMC\n");
        let mut found = layout.font_issues().peekable();
        for (index, label) in layout.labels().iter().enumerate() {
            let mut issues = Vec::new();
            while let Some((_, issue)) = found.next_if(|(owner, _)| std::ptr::eq(*owner, label)) {
                issues.push(issue.clone());
            }
            let node = figure
                .map(|figure| self.tags.tree.add(figure, Role::Paragraph, (index + 1, 0)))
                .transpose()?;
            let [r, g, b, a] = label.rgba;
            for (part, (line, origin, scale)) in label.lines().enumerate() {
                let shaped = Shaped {
                    text: &label.text,
                    line,
                    x: 0,
                    baseline: 0,
                    color: [r, g, b],
                    formats: &[],
                    rules: eoc_render::LineRules::SLIDE,
                    issues: &issues,
                };
                if line.clusters.is_empty() {
                    continue;
                }
                let Some(value) = shaped.value()? else {
                    continue;
                };
                self.out.check()?;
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
                self.paints.opacity(page, a)?;
                self.open(page, node, (part, 0))?;
                shaped.paint(self.out, self.subsets, page, value, self.base)?;
                page.content.push_str("EMC\nQ\n");
            }
        }
        Ok(())
    }

    fn mark(&mut self, page: &mut Page, mark: &Mark) -> Result<()> {
        let [r, g, b, a] = mark.rgba;
        if a == 0 && mark.gradient.is_none() {
            return Ok(());
        }
        page.content.push_str("q\n");
        if mark.gradient.is_none() {
            self.paints.opacity(page, a)?;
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
                self.line(page, points)?;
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
                self.line(page, points)?;
                page.content.push_str(if closed { "s\n" } else { "S\n" });
            }
            Shape::Trend(ref points) => {
                page.content.push_str("2 w 1 j [6 3.5] 0 d ");
                self.line(page, points)?;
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
                stops: gradient.stops.as_slice().into(),
            };
            let unsupported = PdfError::InvalidStructure;
            self.paints
                .gradient(self.out, page, paint, 255, unsupported)?;
        }
        page.content.push_str("Q\n");
        Ok(())
    }

    fn line(&mut self, page: &mut Page, points: &[Point]) -> Result<()> {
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
