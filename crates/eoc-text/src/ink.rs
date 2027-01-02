use ttf_parser::{Face, GlyphId, Tag};

use crate::shape::scale_metric;
use crate::{Fonts, LayoutError, LineBox, is_picture};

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
            .chunk_by(|a, b| a.font == b.font && a.axes == b.axes && a.synthesis == b.synthesis)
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
                    if let Some([_, bottom, _, top]) = first.synthesis.bounds(&face, id) {
                        let scale = |n: f32| scale_metric(n as i32, cluster.size_emu, units);
                        include(rise + scale(top.ceil())?, -rise - scale(bottom.floor())?);
                    } else if is_picture(&face, id) {
                        include(line.metrics.ascent, line.metrics.descent);
                    }
                    y += glyph.y_advance;
                }
            }
        }
        Ok(extent)
    }
}
