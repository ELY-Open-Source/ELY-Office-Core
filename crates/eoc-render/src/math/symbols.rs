use super::{Builder, Ink, Metrics, Node, Result, font};
use crate::{MAX_EMU, RenderError};
use eoc_model::MathOperator;
use eoc_text::Paragraph;
use tiny_skia::{Path, PathBuilder, Rect};
use ttf_parser::GlyphId;

impl Builder<'_> {
    fn stretch(&mut self, level: usize, mark: char, top: i64, height: i64) -> Result<(Ink, i64)> {
        let style = &self.styles[level];
        let em = style.size_emu;
        let mut bytes = [0; 4];
        let text = self.fonts.layout(
            mark.encode_utf8(&mut bytes),
            style,
            &[],
            &Paragraph::new(MAX_EMU as i64, em),
        )?;
        let cluster = text.lines.first().and_then(|line| line.clusters.first());
        if let Some(cluster) = cluster
            && let [glyph] = &cluster.glyphs[..]
            && glyph.id != 0
        {
            let face = font::face(self.fonts, cluster)?;
            let unit = em as f64 / f64::from(face.units_per_em());
            let mut id = glyph.id;
            if let Some(construction) = face
                .tables()
                .math
                .and_then(|table| table.variants)
                .and_then(|variants| variants.vertical_constructions.get(GlyphId(id)))
            {
                for variant in construction.variants {
                    id = variant.variant_glyph.0;
                    if f64::from(variant.advance_measurement) * unit >= height as f64 {
                        break;
                    }
                }
            }
            if let Ok(path) = font::outline(&face, id) {
                let bounds = path.compute_tight_bounds().unwrap_or_else(|| path.bounds());
                if bounds.width() <= 0. || bounds.height() <= 0. {
                    return Err(RenderError::UnsupportedGlyph(id));
                }
                let ratio = height as f64 / (f64::from(bounds.height()) * unit);
                let width =
                    (f64::from(bounds.width()) * unit * ratio.clamp(0.8, 1.3)).ceil() as i64;
                let sx = width as f64 / f64::from(bounds.width());
                let sy = -(height as f64) / f64::from(bounds.height());
                let x = -f64::from(bounds.left()) * sx;
                let y = top as f64 - f64::from(bounds.bottom()) * sy;
                self.reserve(font::path_bytes(&path))?;
                for issue in text.issues {
                    self.issues.push((self.path.clone(), issue));
                }
                return Ok((
                    Ink {
                        path,
                        glyph: Some((cluster.font, id)),
                        x,
                        y,
                        sx,
                        sy,
                    },
                    width,
                ));
            }
        }
        let (path, width) = geometry(mark, self.metrics[level])?;
        self.reserve(font::path_bytes(&path))?;
        Ok((
            Ink {
                path,
                glyph: None,
                x: 0.,
                y: top as f64,
                sx: width as f64,
                sy: height as f64,
            },
            width,
        ))
    }

    pub(super) fn radical(&mut self, node: &mut Node, level: usize) -> Result<()> {
        let m = self.metrics[level];
        let index = node.children.len() - 1;
        let base = &node.children[index];
        let top = -base.ascent - m.root_gap - m.root_rule;
        let height = base.descent - top;
        let (mut radical, width) = self.stretch(level, '√', top, height)?;
        let mut left = 0;
        if index != 0 {
            let degree = &mut node.children[0];
            left = (degree.width + m.root_rule - width / 3).max(0);
            degree.x = left + width / 3 - m.root_rule - degree.width;
            degree.y = top + height * (100 - m.degree_raise) / 100 - degree.descent;
        }
        radical.x += left as f64;
        node.ink.push(radical);
        let base = &mut node.children[index];
        base.x = left + width + m.root_rule;
        let bar_x = left + width - m.root_rule.min(width) / 2;
        let bar_width = base.x + base.width + m.root_rule - bar_x;
        node.rule(bar_x, top, bar_width, m.root_rule)
    }

    pub(super) fn nary(
        &mut self,
        node: &mut Node,
        level: usize,
        operator: MathOperator,
        lower: bool,
        upper: bool,
    ) -> Result<()> {
        let m = self.metrics[level];
        let (body, limits) = node
            .children
            .split_last_mut()
            .ok_or(RenderError::InvalidGeometry)?;
        let radius = (body.ascent - m.axis)
            .max(body.descent + m.axis)
            .max(m.operator_height / 2);
        let top = -m.axis - radius;
        let bottom = radius - m.axis;
        let mark = match operator {
            MathOperator::Integral => '∫',
            MathOperator::Sum => '∑',
        };
        let (mut ink, width) = self.stretch(level, mark, top, radius * 2)?;
        let widest = limits.iter().map(|n| n.width).max().unwrap_or(0);
        if operator == MathOperator::Sum {
            let column = width.max(widest);
            ink.x += ((column - width) / 2) as f64;
            for (i, limit) in limits.iter_mut().enumerate() {
                limit.x = (column - limit.width) / 2;
                limit.y = if lower && i == 0 {
                    bottom + m.lower_gap + limit.ascent
                } else {
                    top - m.upper_gap - limit.descent
                };
            }
            body.x = column + m.space;
        } else {
            // Inline integral limits occupy the right side of the integral sign.
            for limit in limits.iter_mut() {
                limit.x = width + m.rule / 2;
            }
            if lower {
                limits[0].y = bottom + m.lower_gap;
            }
            if upper {
                let limit = &mut limits[usize::from(lower)];
                limit.y = top + limit.ascent - m.upper_gap;
            }
            if lower && upper {
                let gap = limits[0].y - limits[0].ascent - limits[1].y - limits[1].descent;
                let extra = (m.script_gap - gap).max(0);
                limits[0].y += extra / 2;
                limits[1].y -= extra - extra / 2;
            }
            body.x = width + widest + m.space + m.rule / 2;
        }
        node.ink.push(ink);
        node.ascent = -top;
        node.descent = bottom;
        Ok(())
    }

    pub(super) fn delimiter(
        &mut self,
        node: &mut Node,
        level: usize,
        open: &str,
        close: &str,
    ) -> Result<()> {
        let m = self.metrics[level];
        let body = &mut node.children[0];
        let radius = (body.ascent - m.axis)
            .max(body.descent + m.axis)
            .max(m.em * 2 / 5)
            + m.rule;
        node.ascent = radius + m.axis;
        node.descent = radius - m.axis;
        let mut x = 0;
        for (side, text) in [open, close].into_iter().enumerate() {
            if side == 1 {
                body.x = x;
                x += body.width;
                if !close.is_empty() {
                    x += m.rule;
                }
            }
            for mark in text.chars() {
                let (mut ink, width) = self.stretch(level, mark, -node.ascent, radius * 2)?;
                ink.x += x as f64;
                node.ink.push(ink);
                x += width + m.rule;
                if x > MAX_EMU as i64 {
                    return Err(RenderError::ResourceLimit);
                }
            }
        }
        node.width = x - if close.is_empty() { 0 } else { m.rule };
        Ok(())
    }
}

// Structural marks have vector constructions for fonts that lack math coverage.
fn geometry(mark: char, m: Metrics) -> Result<(Path, i64)> {
    let mut p = PathBuilder::new();
    let width = match mark {
        '√' => {
            p.move_to(0., 0.61);
            p.line_to(0.22, 0.53);
            p.line_to(0.43, 0.84);
            p.line_to(0.91, 0.);
            p.line_to(1., 0.);
            p.line_to(0.48, 1.);
            p.line_to(0.39, 1.);
            p.line_to(0.16, 0.61);
            p.line_to(0.02, 0.65);
            m.em * 2 / 3
        }
        '∑' => {
            p.move_to(0., 0.);
            p.line_to(0.95, 0.);
            p.line_to(0.98, 0.19);
            p.line_to(0.92, 0.19);
            p.quad_to(0.89, 0.07, 0.77, 0.07);
            p.line_to(0.22, 0.07);
            p.line_to(0.61, 0.49);
            p.line_to(0.19, 0.91);
            p.line_to(0.77, 0.91);
            p.quad_to(0.9, 0.91, 0.94, 0.79);
            p.line_to(1., 0.79);
            p.line_to(0.95, 1.);
            p.line_to(0., 1.);
            p.line_to(0., 0.95);
            p.line_to(0.48, 0.5);
            p.line_to(0., 0.05);
            m.em * 4 / 5
        }
        '∫' => {
            p.move_to(1., 0.068);
            p.cubic_to(1., 0.018, 0.9, 0., 0.79, 0.);
            p.cubic_to(0.4, 0., 0.45, 0.34, 0.34, 0.75);
            p.cubic_to(0.31, 0.9, 0.26, 0.97, 0.18, 0.96);
            p.cubic_to(0.27, 0.88, 0., 0.88, 0., 0.932);
            p.cubic_to(0., 0.982, 0.1, 1., 0.21, 1.);
            p.cubic_to(0.6, 1., 0.55, 0.66, 0.66, 0.25);
            p.cubic_to(0.69, 0.1, 0.74, 0.03, 0.82, 0.04);
            p.cubic_to(0.73, 0.12, 1., 0.12, 1., 0.068);
            m.em * 5 / 12
        }
        '|' | '‖' => {
            let unit = if mark == '|' { 1. } else { 0.3 };
            p.push_rect(Rect::from_xywh(0., 0., unit, 1.).ok_or(RenderError::InvalidGeometry)?);
            if mark == '‖' {
                p.push_rect(
                    Rect::from_xywh(0.7, 0., unit, 1.).ok_or(RenderError::InvalidGeometry)?,
                );
            }
            if mark == '|' { m.rule } else { m.rule * 3 }
        }
        '⟨' | '⟩' | '〈' | '〉' => {
            let x = |v| {
                if matches!(mark, '⟨' | '〈') {
                    v
                } else {
                    1. - v
                }
            };
            p.move_to(x(1.), 0.02);
            p.line_to(x(0.2), 0.5);
            p.line_to(x(1.), 0.98);
            p.line_to(x(0.82), 1.);
            p.line_to(x(0.), 0.5);
            p.line_to(x(0.82), 0.);
            m.em / 3
        }
        '⌈' | '⌉' | '⌊' | '⌋' => {
            let x = if matches!(mark, '⌈' | '⌊') {
                0.
            } else {
                0.8
            };
            let y = if matches!(mark, '⌈' | '⌉') {
                0.
            } else {
                0.94
            };
            p.push_rect(Rect::from_xywh(x, 0., 0.2, 1.).ok_or(RenderError::InvalidGeometry)?);
            p.push_rect(Rect::from_xywh(0., y, 1., 0.06).ok_or(RenderError::InvalidGeometry)?);
            m.em / 4
        }
        _ => return Err(RenderError::UnsupportedGlyph(0)),
    };
    p.close();
    Ok((
        p.finish().ok_or(RenderError::InvalidGeometry)?,
        width.max(1),
    ))
}
