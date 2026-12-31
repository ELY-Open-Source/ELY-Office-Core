use std::ops::Range;

use eoc_text::{Fonts, LayoutError, LineBox};
use ttf_parser::{Face, GlyphId, Tag};

use super::{BoxLayout, ResolvedBox, Result, Rotation, SlideTextLine};
use crate::Point;

/// The painted extent of one cluster, in EMU from the top left corner of the laid out box.
#[derive(Clone, Debug, PartialEq)]
pub struct SlideTextInk {
    /// UTF-8 range in the box text. A list marker has an empty range at its paragraph start.
    pub bytes: Range<usize>,
    pub marker: bool,
    /// Corners in order around the ink, after the writing direction and text rotation.
    pub corners: [Point; 4],
}

struct Extent {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Extent {
    fn include(&mut self, x: [f64; 2], y: [f64; 2]) {
        self.left = self.left.min(x[0]).min(x[1]);
        self.right = self.right.max(x[0]).max(x[1]);
        self.top = self.top.min(y[0]).min(y[1]);
        self.bottom = self.bottom.max(y[0]).max(y[1]);
    }
}

/// Glyph extents relative to the line origin on the baseline, with y pointing down.
fn measure(fonts: &Fonts, line: &LineBox, index: usize) -> Result<Option<Extent>> {
    let cluster = &line.clusters[index];
    if cluster.glyphs.is_empty() {
        return Ok(None);
    }
    let mut face = Face::parse(fonts.bytes(cluster.font)?, cluster.font.index)
        .map_err(|_| LayoutError::InvalidFont)?;
    for axis in cluster.axes.iter() {
        face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
            .ok_or(LayoutError::InvalidStyle)?;
    }
    let units = f64::from(face.units_per_em());
    let horizontal = cluster.x_size_emu as f64 / units;
    let vertical = cluster.size_emu as f64 / units;
    let mut extent = Extent {
        left: f64::INFINITY,
        top: f64::INFINITY,
        right: f64::NEG_INFINITY,
        bottom: f64::NEG_INFINITY,
    };
    let mut x = cluster.start as f64;
    let mut y = 0.;
    for glyph in &cluster.glyphs {
        let id = GlyphId(glyph.id);
        let left = x + glyph.x_offset as f64;
        let base = -(y + glyph.y_offset as f64);
        if let Some(ink) = face.glyph_bounding_box(id) {
            extent.include(
                [ink.x_min, ink.x_max].map(|v| left + f64::from(v) * horizontal),
                [ink.y_max, ink.y_min].map(|v| base - f64::from(v) * vertical),
            );
        } else if face.glyph_raster_image(id, u16::MAX).is_some()
            || face.glyph_svg_image(id).is_some()
        {
            extent.include(
                [left, left + glyph.x_advance as f64],
                [-line.ascent as f64, (line.thickness - line.ascent) as f64],
            );
        }
        x += glyph.x_advance as f64;
        y += glyph.y_advance as f64;
    }
    Ok((extent.left < extent.right && extent.top < extent.bottom).then_some(extent))
}

impl SlideTextLine {
    /// Where each cluster is painted. Clusters without ink, such as spaces, are left out.
    pub fn ink(
        fonts: &Fonts,
        content: &ResolvedBox,
        layout: BoxLayout<Self>,
    ) -> Result<Vec<SlideTextInk>> {
        let center = (layout.width as f64 / 2., layout.height as f64 / 2.);
        let mut result = Vec::new();
        for row in Self::positioned(layout, content)? {
            let start = content.paragraphs[row.paragraph].bytes.start;
            let rotation = Rotation::new(row.rotation);
            let baseline = row.y as f64 + row.line.ascent as f64;
            for (index, cluster) in row.line.clusters.iter().enumerate() {
                let Some(extent) = measure(fonts, &row.line, index)? else {
                    continue;
                };
                let corner = |x: f64, y: f64| {
                    let (x, y) = rotation.apply(row.x as f64 + x, baseline + y, center.0, center.1);
                    Point { x, y }
                };
                result.push(SlideTextInk {
                    bytes: if row.label {
                        start..start
                    } else {
                        start + cluster.bytes.start..start + cluster.bytes.end
                    },
                    marker: row.label,
                    corners: [
                        corner(extent.left, extent.top),
                        corner(extent.right, extent.top),
                        corner(extent.right, extent.bottom),
                        corner(extent.left, extent.bottom),
                    ],
                });
            }
        }
        Ok(result)
    }
}
