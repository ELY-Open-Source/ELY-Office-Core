use super::{FontId, Fonts};
use crate::{Axis, Glyph, LayoutError, is_picture};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

#[derive(Default)]
struct Outline {
    start: [f64; 2],
    direction: [f64; 2],
    visible: bool,
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = [f64::from(x), f64::from(y)];
        self.direction = [0.0; 2];
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let dx = f64::from(x) - self.start[0];
        let dy = f64::from(y) - self.start[1];
        if self.direction == [0.0; 2] {
            self.direction = [dx, dy];
        } else {
            // Collinear contour points cannot enclose any ink.
            self.visible |= self.direction[0] * dy != self.direction[1] * dx;
        }
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.line_to(cx, cy);
        self.line_to(x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.line_to(x1, y1);
        self.line_to(x2, y2);
        self.line_to(x, y);
    }

    fn close(&mut self) {}
}

impl Fonts {
    /// Whether one of these glyphs is a picture, for which only a box can be drawn.
    pub(crate) fn has_picture(&self, font: FontId, glyphs: &[Glyph]) -> Result<bool, LayoutError> {
        if !self.info(font)?.pictures {
            return Ok(false);
        }
        let face =
            Face::parse(self.bytes(font)?, font.index).map_err(|_| LayoutError::InvalidFont)?;
        Ok(glyphs.iter().any(|g| is_picture(&face, GlyphId(g.id))))
    }

    /// Probe the actual glyph-zero outline at the supplied design coordinates.
    pub fn has_notdef(&self, font: FontId, axes: &[Axis]) -> Result<bool, LayoutError> {
        let info = self.info(font)?;
        if axes.len() > info.axes.len() {
            return Err(LayoutError::InvalidStyle);
        }
        let mut face =
            Face::parse(self.bytes(font)?, font.index).map_err(|_| LayoutError::InvalidFont)?;
        for (index, axis) in axes.iter().enumerate() {
            if !info
                .axes
                .iter()
                .any(|a| a.tag == axis.tag && (a.min..=a.max).contains(&axis.value))
                || axes[..index].iter().any(|a| a.tag == axis.tag)
            {
                return Err(LayoutError::InvalidStyle);
            }
            face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
                .ok_or(LayoutError::InvalidFont)?;
        }
        let mut outline = Outline::default();
        let bounds = face.outline_glyph(GlyphId(0), &mut outline);
        Ok(outline.visible && bounds.is_some_and(|r| r.x_min < r.x_max && r.y_min < r.y_max))
    }
}
