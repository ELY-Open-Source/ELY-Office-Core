use super::{FontId, MathLayout, Node};
use tiny_skia::{Path, PathSegment};
use ttf_parser::OutlineBuilder;

/// A nonzero-winding path from the already positioned equation.
pub struct MathPath<'a> {
    path: &'a Path,
    /// The actual face and glyph, or None for a constructed rule or symbol.
    pub glyph: Option<(FontId, u16)>,
    /// Translation from the top left of the equation, positive down.
    pub origin_emu: [f64; 2],
    /// Signed EMUs per local unit. Apply before translation.
    pub scale_emu: [f64; 2],
}

impl MathPath<'_> {
    /// Replay the exact local coordinates used for raster painting.
    pub fn outline(&self, sink: &mut impl OutlineBuilder) {
        for segment in self.path.segments() {
            match segment {
                PathSegment::MoveTo(p) => sink.move_to(p.x, p.y),
                PathSegment::LineTo(p) => sink.line_to(p.x, p.y),
                PathSegment::QuadTo(a, b) => sink.quad_to(a.x, a.y, b.x, b.y),
                PathSegment::CubicTo(a, b, c) => sink.curve_to(a.x, a.y, b.x, b.y, c.x, c.y),
                PathSegment::Close => sink.close(),
            }
        }
    }
}

impl MathLayout {
    /// Visit ink in paint order, stopping immediately on cancellation or an export error.
    pub fn try_for_each_path<E>(
        &self,
        mut visit: impl FnMut(MathPath<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        self.root.paths(0, self.baseline_emu(), &mut visit)
    }
}

impl Node {
    fn paths<E>(
        &self,
        left: i64,
        baseline: i64,
        visit: &mut impl FnMut(MathPath<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        for ink in &self.ink {
            visit(MathPath {
                path: &ink.path,
                glyph: ink.glyph,
                origin_emu: [left as f64 + ink.x, baseline as f64 + ink.y],
                scale_emu: [ink.sx, ink.sy],
            })?;
        }
        for child in &self.children {
            child.paths(left + child.x, baseline + child.y, visit)?;
        }
        Ok(())
    }
}
