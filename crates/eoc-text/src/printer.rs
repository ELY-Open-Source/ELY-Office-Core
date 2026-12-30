use std::collections::BTreeMap;
use std::num::NonZeroU64;

use crate::{Axis, Cluster, FontId, LayoutError, LineMetrics};

/// Signed EMU differences from the same face, variation and size in document metrics.
#[derive(Debug, Clone, PartialEq)]
pub struct PrinterFace {
    pub font: FontId,
    pub axes: Vec<Axis>,
    pub size_emu: i64,
    pub x_size_emu: i64,
    pub line_delta: LineMetrics,
    pub advance_deltas: BTreeMap<u16, i64>,
}

impl PrinterFace {
    pub(crate) fn adjust_line(&self, metrics: LineMetrics) -> Result<LineMetrics, LayoutError> {
        let adjust = |current: i64, delta: i64| {
            current
                .checked_add(delta)
                .filter(|&value| value >= 0)
                .ok_or(LayoutError::InvalidMetric)
        };
        let line = LineMetrics {
            ascent: adjust(metrics.ascent, self.line_delta.ascent)?,
            descent: adjust(metrics.descent, self.line_delta.descent)?,
            line_gap: adjust(metrics.line_gap, self.line_delta.line_gap)?,
        };
        line.ascent
            .checked_add(line.descent)
            .and_then(|h| h.checked_add(line.line_gap))
            .ok_or(LayoutError::InvalidMetric)?;
        Ok(line)
    }
}

#[derive(Debug, PartialEq)]
pub struct PrinterMetrics {
    version: NonZeroU64,
    faces: BTreeMap<(FontId, i64, i64), Vec<PrinterFace>>,
}

impl PrinterMetrics {
    pub fn new(version: NonZeroU64, faces: Vec<PrinterFace>) -> Result<Self, LayoutError> {
        let mut result = Self {
            version,
            faces: BTreeMap::new(),
        };
        for face in faces {
            if face.size_emu <= 0
                || face.x_size_emu <= 0
                || face.axes.iter().any(|axis| !axis.value.is_finite())
                || face.axes.windows(2).any(|p| p[0].tag >= p[1].tag)
            {
                return Err(LayoutError::InvalidMetric);
            }
            let sizes = result
                .faces
                .entry((face.font, face.size_emu, face.x_size_emu))
                .or_default();
            if sizes.iter().any(|old| old.axes == face.axes) {
                return Err(LayoutError::InvalidMetric);
            }
            sizes.push(face);
        }
        Ok(result)
    }

    pub fn version(&self) -> NonZeroU64 {
        self.version
    }

    pub(crate) fn face(
        &self,
        font: FontId,
        size: i64,
        x_size: i64,
        axes: &[Axis],
    ) -> Option<&PrinterFace> {
        self.faces
            .get(&(font, size, x_size))?
            .iter()
            .find(|face| face.axes == axes)
    }

    pub(crate) fn apply(
        &self,
        cluster: &mut Cluster,
        metrics: &mut LineMetrics,
    ) -> Result<(), LayoutError> {
        let face = self.face(
            cluster.font,
            cluster.size_emu,
            cluster.x_size_emu,
            &cluster.axes,
        );
        let Some(face) = face.filter(|f| {
            cluster
                .glyphs
                .iter()
                .all(|g| g.y_advance == 0 && f.advance_deltas.contains_key(&g.id))
        }) else {
            cluster.printer_fallback = true;
            return Ok(());
        };
        let adjust =
            |current: i64, delta: i64| current.checked_add(delta).ok_or(LayoutError::InvalidMetric);
        *metrics = face.adjust_line(*metrics)?;
        for glyph in &mut cluster.glyphs {
            let delta = face.advance_deltas[&glyph.id];
            glyph.x_advance = adjust(glyph.x_advance, delta)?;
            cluster.advance = adjust(cluster.advance, delta)?;
        }
        Ok(())
    }
}
