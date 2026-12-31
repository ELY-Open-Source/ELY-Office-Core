use std::ops::Range;

use eoc_model::ResolvedParagraph;
use eoc_text::Cluster;
use tiny_skia::{FillRule, Mask, PathBuilder, Pixmap, PixmapPaint, Rect, Transform};

use super::{PositionedSlideLine, RenderError, Result, Scale};

/// A shaped cluster that also holds neighbouring graphemes, with the share that belongs to the part.
pub(super) struct Shared {
    pub(super) cluster: Cluster,
    slots: Range<usize>,
    count: usize,
}

/// Leaves the clusters wholly inside the byte range and returns the ones on its edges.
pub(super) fn select(
    row: &mut PositionedSlideLine,
    paragraph: &ResolvedParagraph,
    text: &str,
    range: &Range<usize>,
) -> Vec<Shared> {
    let origin = paragraph.bytes.start;
    if row.label {
        let owned = if paragraph.bytes.is_empty() {
            *range == paragraph.bytes
        } else {
            range.contains(&origin)
        };
        if !owned {
            row.line.clusters.clear();
        }
        return Vec::new();
    }
    let mut shared = Vec::new();
    row.line.clusters.retain(|cluster| {
        let start = origin + cluster.bytes.start;
        let end = origin + cluster.bytes.end;
        if start == end {
            return range.start < start && start <= range.end;
        }
        if range.start <= start && end <= range.end {
            return true;
        }
        if range.start < end && start < range.end {
            let count = cluster.graphemes.len().max(1);
            let owned = eoc_text::boundaries(&text[cluster.bytes.clone()])
                .take(count)
                .map(|edge| range.contains(&(start + edge.utf8)));
            let slots = owned
                .enumerate()
                .filter_map(|(slot, owned)| owned.then_some(slot))
                .collect::<Vec<_>>();
            if let (Some(&first), Some(&last)) = (slots.first(), slots.last()) {
                let slots = if cluster.rtl {
                    count - 1 - last..count - first
                } else {
                    first..last + 1
                };
                shared.push(Shared {
                    cluster: cluster.clone(),
                    slots,
                    count,
                });
            }
        }
        false
    });
    shared
}

impl Shared {
    /// Copies the owned slots. The outer slots keep any ink that overhangs the cluster.
    pub(super) fn copy(
        &self,
        source: &Pixmap,
        target: &mut Pixmap,
        scale: Scale,
        transform: Transform,
    ) -> Result<()> {
        let reach = (source.width() + source.height()) as f32 * 2.;
        let slot = self.cluster.advance as f64 * scale.x / self.count as f64;
        let start = self.cluster.start as f64 * scale.x;
        let left = if self.slots.start == 0 {
            start as f32 - reach
        } else {
            (start + self.slots.start as f64 * slot) as f32
        };
        let right = if self.slots.end == self.count {
            (start + self.count as f64 * slot) as f32 + reach
        } else {
            (start + self.slots.end as f64 * slot) as f32
        };
        let Some(area) = Rect::from_ltrb(left, -reach, right, reach) else {
            return Ok(());
        };
        let mut mask =
            Mask::new(source.width(), source.height()).ok_or(RenderError::ResourceLimit)?;
        mask.fill_path(
            &PathBuilder::from_rect(area),
            FillRule::Winding,
            false,
            transform,
        );
        target.draw_pixmap(
            0,
            0,
            source.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            Some(&mask),
        );
        Ok(())
    }
}
