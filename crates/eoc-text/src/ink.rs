use ttf_parser::{Face, GlyphId, Tag};

use crate::shape::scale_metric;
use crate::{Fonts, LayoutError, LineBox};

impl Fonts {
    /// How far a line's glyphs are painted above and below its baseline, in EMU.
    /// Font-wide metrics can be far larger. A line without visible glyphs yields None.
    pub fn line_ink(&self, line: &LineBox) -> Result<Option<(i64, i64)>, LayoutError> {
        let mut extent: Option<(i64, i64)> = None;
        let mut include = |above: i64, below: i64| {
            let (a, b) = extent.unwrap_or((above, below));
            extent = Some((a.max(above), b.max(below)));
        };
        for run in line
            .clusters
            .chunk_by(|a, b| a.font == b.font && a.axes == b.axes)
        {
            let first = &run[0];
            if run.iter().all(|cluster| cluster.glyphs.is_empty()) {
                continue;
            }
            let mut face = Face::parse(self.bytes(first.font)?, first.font.index)
                .map_err(|_| LayoutError::InvalidFont)?;
            for axis in first.axes.iter() {
                face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
                    .ok_or(LayoutError::InvalidFont)?;
            }
            let units = i32::from(face.units_per_em());
            for cluster in run {
                let mut y = 0;
                for glyph in &cluster.glyphs {
                    let id = GlyphId(glyph.id);
                    let rise = y + glyph.y_offset;
                    if let Some(ink) = face.glyph_bounding_box(id) {
                        let scale = |n: i16| scale_metric(i32::from(n), cluster.size_emu, units);
                        include(rise + scale(ink.y_max)?, -rise - scale(ink.y_min)?);
                    } else if face.glyph_raster_image(id, u16::MAX).is_some()
                        || face.glyph_svg_image(id).is_some()
                    {
                        include(line.metrics.ascent, line.metrics.descent);
                    }
                    y += glyph.y_advance;
                }
            }
        }
        Ok(extent)
    }
}
