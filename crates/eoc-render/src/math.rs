//! Inline equation layout. All positions are in EMU relative to the top left of the formula.

mod compose;
mod font;
mod letters;
mod path;
mod symbols;
#[cfg(test)]
mod tests;

use crate::{ImagePage, MAX_EMU, RenderError, image};
use eoc_model::Equation;
use eoc_model::memory::{Category, claim};
use eoc_text::{FontId, FontIssue, Fonts, TextStyle};
use font::Metrics;
pub(crate) use font::{GlyphLine, glyph_line};
use letters::Class;
pub use path::MathPath;
use std::mem::size_of;
use tiny_skia::{FillRule, Paint, Path, Pixmap, Transform};

type Result<T> = std::result::Result<T, RenderError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MathBox {
    pub left_emu: i64,
    pub top_emu: i64,
    pub width_emu: i64,
    pub height_emu: i64,
    pub baseline_emu: i64,
}

#[derive(Debug, PartialEq)]
pub struct MathLayout {
    root: Node,
    issues: Vec<(Vec<usize>, FontIssue)>,
}

impl MathLayout {
    pub fn width_emu(&self) -> i64 {
        self.root.width
    }

    pub fn height_emu(&self) -> i64 {
        self.root.height()
    }

    pub fn baseline_emu(&self) -> i64 {
        self.root.ascent
    }

    /// Font substitution diagnostics with their equation paths and atom-local byte ranges.
    pub fn font_issues(&self) -> &[(Vec<usize>, FontIssue)] {
        &self.issues
    }

    /// The empty path selects the entire formula. Child indices follow Equation::children.
    pub fn bounds(&self, path: &[usize]) -> Option<MathBox> {
        let mut node = &self.root;
        let mut left = 0;
        let mut baseline = node.ascent;
        for &index in path {
            node = node.children.get(index)?;
            left += node.x;
            baseline += node.y;
        }
        Some(MathBox {
            left_emu: left,
            top_emu: baseline - node.ascent,
            width_emu: node.width,
            height_emu: node.height(),
            baseline_emu: baseline,
        })
    }

    /// Structural marks such as a fraction rule belong to their enclosing expression.
    pub fn hit_test_emu(&self, mut x: i64, mut y: i64) -> Option<Vec<usize>> {
        let mut node = &self.root;
        if !(0..node.width).contains(&x) || !(0..node.height()).contains(&y) {
            return None;
        }
        y -= node.ascent;
        let mut path = Vec::new();
        while let Some((index, child)) = node.children.iter().enumerate().find(|(_, child)| {
            (child.x..child.x + child.width).contains(&x)
                && (child.y - child.ascent..child.y + child.descent).contains(&y)
        }) {
            x -= child.x;
            y -= child.y;
            node = child;
            path.push(index);
        }
        Some(path)
    }

    /// Fit the formula into the requested canvas, returning straight RGBA8 on transparency.
    pub fn paint(&self, width: u32, height: u32, rgba: [u8; 4]) -> Result<ImagePage> {
        if width == 0 || height == 0 {
            return Err(RenderError::InvalidGeometry);
        }
        let bytes = image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)?;
        claim(Category::Tiles, bytes as u64)?;
        let mut canvas = Pixmap::new(width, height).ok_or(RenderError::ResourceLimit)?;
        let scale = (
            f64::from(width) / self.width_emu() as f64,
            f64::from(height) / self.height_emu() as f64,
        );
        self.root.draw(
            &mut canvas,
            &Paint::default(),
            Transform::identity(),
            scale,
            0,
            self.baseline_emu(),
        );
        // Apply tint once to the combined coverage, including intersections of rules and glyphs.
        let mut bytes = canvas.take();
        for pixel in bytes.as_chunks_mut::<4>().0 {
            let alpha = (u16::from(pixel[3]) * u16::from(rgba[3]) + 127) / 255;
            if alpha != 0 {
                pixel[..3].copy_from_slice(&rgba[..3]);
            }
            pixel[3] = alpha as u8;
        }
        Ok(ImagePage {
            width,
            height,
            rgba: bytes,
        })
    }
}

impl MathLayout {
    pub(crate) fn draw(
        &self,
        canvas: &mut Pixmap,
        paint: &Paint<'_>,
        place: Transform,
        scale: f64,
    ) {
        self.root
            .draw(canvas, paint, place, (scale, scale), 0, self.baseline_emu());
    }
}

// Coordinates in a node are relative to its baseline, with positive y going down.
#[derive(Debug, Default, PartialEq)]
struct Node {
    x: i64,
    y: i64,
    width: i64,
    ascent: i64,
    descent: i64,
    /// How far the last letter leans over what follows. The width contains it.
    lean: i64,
    children: Vec<Node>,
    ink: Vec<Ink>,
}

#[derive(Debug, PartialEq)]
struct Ink {
    path: Path,
    glyph: Option<(FontId, u16)>,
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
}

impl Ink {
    fn draw(&self, canvas: &mut Pixmap, paint: &Paint<'_>, origin: Transform) {
        let transform = Transform::from_row(
            self.sx as f32,
            0.,
            0.,
            self.sy as f32,
            self.x as f32,
            self.y as f32,
        );
        canvas.fill_path(
            &self.path,
            paint,
            FillRule::Winding,
            origin.pre_concat(transform),
            None,
        );
    }
}

impl Node {
    fn height(&self) -> i64 {
        self.ascent + self.descent
    }

    fn draw(
        &self,
        canvas: &mut Pixmap,
        paint: &Paint<'_>,
        place: Transform,
        scale: (f64, f64),
        left: i64,
        baseline: i64,
    ) {
        let origin = place.pre_concat(Transform::from_row(
            scale.0 as f32,
            0.,
            0.,
            scale.1 as f32,
            (left as f64 * scale.0) as f32,
            (baseline as f64 * scale.1) as f32,
        ));
        for ink in &self.ink {
            ink.draw(canvas, paint, origin);
        }
        for child in &self.children {
            child.draw(
                canvas,
                paint,
                place,
                scale,
                left + child.x,
                baseline + child.y,
            );
        }
    }
}

struct Builder<'a> {
    fonts: &'a mut Fonts,
    styles: [TextStyle; 3],
    metrics: [Metrics; 3],
    large: Metrics,
    display: bool,
    remaining: usize,
    path: Vec<usize>,
    issues: Vec<(Vec<usize>, FontIssue)>,
}

impl Builder<'_> {
    fn reserve(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or(RenderError::ResourceLimit)?;
        Ok(())
    }

    /// `display` is set outside of fractions and scripts of an equation that stands alone.
    fn visit(&mut self, eq: &Equation, level: usize, display: bool, before: Class) -> Result<Node> {
        self.reserve(size_of::<Node>())?;
        let m = if display {
            self.large
        } else {
            self.metrics[level]
        };
        let mut last = before;
        let mut node = Node::default();
        for (i, child) in eq.children().enumerate() {
            let reduced = match eq {
                Equation::Fraction { .. } => usize::from(!self.display),
                Equation::Power { .. } | Equation::Subscript { .. } | Equation::Scripts { .. }
                    if i > 0 =>
                {
                    1
                }
                Equation::Radical {
                    degree: Some(_), ..
                } if i == 0 => 2,
                Equation::Nary { lower, upper, .. }
                    if i < usize::from(lower.is_some()) + usize::from(upper.is_some()) =>
                {
                    1
                }
                _ => 0,
            };
            let display = display && reduced == 0 && !matches!(eq, Equation::Fraction { .. });
            let before = match eq {
                Equation::Row(_) => last,
                _ => Class::Start,
            };
            self.path.push(i);
            let level = (level + reduced).min(2);
            node.children
                .push(self.visit(child, level, display, before)?);
            self.path.pop();
            last = letters::ends(child, before).1;
        }
        match eq {
            Equation::Atom(value) => self.atom(&mut node, value, None, level, before)?,
            Equation::Styled { style, text } => {
                self.atom(&mut node, text, Some(*style), level, before)?;
            }
            Equation::Row(values) => node.row(m.em, values, level, before)?,
            Equation::Fraction {
                numerator,
                denominator,
            } => {
                let inner = [numerator, denominator]
                    .into_iter()
                    .any(|part| matches!(**part, Equation::Fraction { .. }));
                node.fraction(m, if inner { m.em / 10 } else { 0 })?;
            }
            Equation::Power { .. } => node.scripts(m, false, true),
            Equation::Subscript { .. } => node.scripts(m, true, false),
            Equation::Scripts { .. } => node.scripts(m, true, true),
            Equation::Matrix(rows) => node.matrix(m, rows[0].len())?,
            Equation::Radical { .. } => self.radical(&mut node, level, m)?,
            Equation::Nary {
                operator,
                lower,
                upper,
                body,
            } => {
                let block = letters::ends(body, Class::Start).0 == Class::Inner;
                self.nary(
                    &mut node,
                    (level, display),
                    m,
                    *operator,
                    [lower.is_some(), upper.is_some(), block],
                )?;
            }
            Equation::Delimiter { open, close, .. } => {
                self.delimiter(&mut node, level, m, open, close)?;
            }
        }
        for child in &node.children {
            node.width = node.width.max(child.x + child.width);
            node.ascent = node.ascent.max(child.ascent - child.y);
            node.descent = node.descent.max(child.descent + child.y);
        }
        // Empty editable slots keep a caret target even before the first atom is entered.
        if node.height() == 0 {
            node.ascent = m.x_height;
        }
        if node.width == 0 {
            node.width = m.space;
        }
        if node.width.unsigned_abs() > MAX_EMU || node.height().unsigned_abs() > MAX_EMU {
            return Err(RenderError::ResourceLimit);
        }
        Ok(node)
    }
}

/// Shape each atom with the same font catalog and style as the surrounding text.
/// An equation beside text, whose fractions are smaller than the text.
pub fn layout(equation: &Equation, fonts: &mut Fonts, style: &TextStyle) -> Result<MathLayout> {
    build(equation, fonts, style, false)
}

/// An equation in a paragraph of its own. Word 16 keeps all its fractions in the size of the place
/// where they stand, also one in another fraction.
pub fn display(equation: &Equation, fonts: &mut Fonts, style: &TextStyle) -> Result<MathLayout> {
    build(equation, fonts, style, true)
}

fn build(
    equation: &Equation,
    fonts: &mut Fonts,
    style: &TextStyle,
    display: bool,
) -> Result<MathLayout> {
    equation.validate()?;
    let (styles, metrics, large) = font::sizes(fonts, style)?;
    let mut builder = Builder {
        fonts,
        styles,
        metrics,
        large,
        display,
        remaining: image::MAX_PIXEL_BYTES,
        path: Vec::new(),
        issues: Vec::new(),
    };
    let root = builder.visit(equation, 0, display, Class::Start)?;
    Ok(MathLayout {
        root,
        issues: builder.issues,
    })
}
