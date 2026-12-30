use super::{Ink, Metrics, Node, Result};
use crate::{MAX_EMU, RenderError};
use eoc_model::Equation;
use tiny_skia::{PathBuilder, Rect};

fn advance(position: &mut i64, step: i64) -> Result<()> {
    *position += step;
    if position.unsigned_abs() > MAX_EMU {
        return Err(RenderError::ResourceLimit);
    }
    Ok(())
}

impl Node {
    pub(super) fn rule(&mut self, x: i64, y: i64, width: i64, height: i64) -> Result<()> {
        let rect = Rect::from_xywh(0., 0., 1., 1.).ok_or(RenderError::InvalidGeometry)?;
        self.ink.push(Ink {
            path: PathBuilder::from_rect(rect),
            glyph: None,
            x: x as f64,
            y: y as f64,
            sx: width as f64,
            sy: height as f64,
        });
        self.width = self.width.max(x + width);
        self.ascent = self.ascent.max(-y);
        self.descent = self.descent.max(y + height);
        Ok(())
    }

    pub(super) fn row(&mut self, m: Metrics, values: &[Equation]) -> Result<()> {
        let mut x = 0;
        let mut previous_space = 0;
        for (child, value) in self.children.iter_mut().zip(values) {
            let space = match value {
                Equation::Atom(op) => match op.as_str() {
                    "=" | "<" | ">" | "≤" | "≥" | "≠" | "≈" | "∈" => m.em * 5 / 18,
                    "+" | "-" | "−" | "×" | "÷" | "±" | "⋅" if x != 0 => m.em * 4 / 18,
                    _ => 0,
                },
                _ => 0,
            };
            if x != 0 {
                advance(&mut x, space.max(previous_space))?;
            }
            child.x = x;
            advance(&mut x, child.width)?;
            previous_space = space;
        }
        Ok(())
    }

    pub(super) fn fraction(&mut self, m: Metrics) -> Result<()> {
        let width = self.children[0].width.max(self.children[1].width) + m.space * 2;
        let top = -m.axis - m.rule / 2;
        let num = &mut self.children[0];
        num.x = (width - num.width) / 2;
        num.y = (-m.numerator_up).min(top - m.numerator_gap - num.descent);
        let den = &mut self.children[1];
        den.x = (width - den.width) / 2;
        den.y = m
            .denominator_down
            .max(top + m.rule + m.denominator_gap + den.ascent);
        self.rule(0, top, width, m.rule)
    }

    pub(super) fn scripts(&mut self, m: Metrics, sub: bool, sup: bool) {
        let (base, scripts) = self.children.split_at_mut(1);
        let base = &base[0];
        let mut down = m.sub_down.max(base.descent + m.rule);
        let mut up = m.sup_up.max(base.ascent - m.x_height / 2);
        if sub {
            down = down.max(scripts[0].ascent - m.sub_top);
        }
        if sup {
            let exponent = &scripts[usize::from(sub)];
            up = up.max(exponent.descent + m.sup_bottom);
            if sub {
                let gap = down + up - exponent.descent - scripts[0].ascent;
                let missing = (m.script_gap - gap).max(0);
                up += missing / 2;
                down += missing - missing / 2;
            }
        }
        for (i, script) in scripts.iter_mut().enumerate() {
            script.x = base.width + m.rule / 2;
            script.y = if sub && i == 0 { down } else { -up };
            self.width = self.width.max(script.x + script.width + m.script_space);
        }
    }

    pub(super) fn matrix(&mut self, m: Metrics, columns: usize) -> Result<()> {
        let mut widths = vec![0; columns];
        for row in self.children.chunks_exact(columns) {
            for (width, cell) in widths.iter_mut().zip(row) {
                *width = cell.width.max(*width);
            }
        }
        let mut height = 0;
        for row in self.children.chunks_exact_mut(columns) {
            if height != 0 {
                advance(&mut height, m.em / 4)?;
            }
            let asc = row.iter().map(|n| n.ascent).max().unwrap_or(0);
            let desc = row.iter().map(|n| n.descent).max().unwrap_or(0);
            let mut left = 0;
            for (&width, cell) in widths.iter().zip(row) {
                if left != 0 {
                    advance(&mut left, m.em / 2)?;
                }
                cell.x = left + (width - cell.width) / 2;
                cell.y = height + asc;
                advance(&mut left, width)?;
            }
            advance(&mut height, asc + desc)?;
            self.width = left;
        }
        let baseline = height / 2 + m.axis;
        for child in &mut self.children {
            child.y -= baseline;
        }
        Ok(())
    }
}
