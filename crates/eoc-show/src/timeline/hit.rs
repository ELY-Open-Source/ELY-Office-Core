use eoc_model::{ObjectId, SlideRect};
use eoc_render::{SlideHit, SlideHitMap, SlideRegion};

use super::{Error, Frame, Part, Result};

impl Frame {
    /// The topmost visible object at a slide position in this sampled state.
    pub fn hit(
        &self,
        map: &SlideHitMap,
        point_emu: [f64; 2],
        tolerance_emu: f64,
    ) -> Result<Option<SlideHit>> {
        if map.version() != self.version || map.slide() != self.slide {
            return Err(Error::WrongFrame);
        }
        map.hit_with(point_emu, tolerance_emu, |id, region, bounds, at| {
            self.unproject(id, region, bounds, at)
        })
        .map_err(|_| Error::InvalidPoint)
    }

    fn unproject(
        &self,
        id: ObjectId,
        region: &SlideRegion,
        bounds: SlideRect,
        at: [f64; 2],
    ) -> Option<[f64; 2]> {
        let through = |part: Part| {
            let around = self.steps.around(&self.layers, (id, part))?;
            around.into_iter().try_fold(at, |at, (_, pose, own)| {
                let (at, _) = pose.reach(own.unwrap_or(bounds), at)?;
                Some(at)
            })
        };
        let parts = self.steps.parts(id).collect::<Vec<_>>();
        match (region, parts.as_slice()) {
            (_, []) => Some(at),
            // An object in one piece carries its members along and moves its regions only once.
            (SlideRegion::Object, &[part]) => through(part),
            (_, [_]) | (SlideRegion::Object, _) => Some(at),
            (SlideRegion::Body, _) if parts.contains(&Part::Background) => {
                through(Part::Background)
            }
            (SlideRegion::Body, _) => parts.into_iter().find_map(through),
            (SlideRegion::Text(bytes), _) => {
                let empty = Part::from(bytes.start..bytes.start);
                if parts.contains(&empty) {
                    return through(empty);
                }
                parts
                    .into_iter()
                    .filter(|part| {
                        matches!(*part, Part::Text { start, end } if start < bytes.end && end > bytes.start)
                    })
                    .find_map(through)
            }
        }
    }
}
