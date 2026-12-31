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
        let single = |part| match self.layers.get(&(id, part)) {
            Some(pose) => pose.reach(bounds, at),
            None => Some(at),
        };
        match region {
            SlideRegion::Object => single(Part::Object),
            SlideRegion::Body => single(Part::Background),
            SlideRegion::Text(bytes) => {
                let mut parts = self
                    .layers
                    .range((id, Part::from(0..0))..(id, Part::from(bytes.end..0)))
                    .filter(|((_, part), _)| {
                        matches!(part, Part::Text { end, .. } if *end > bytes.start)
                    })
                    .peekable();
                if parts.peek().is_none() {
                    return Some(at);
                }
                parts.find_map(|(_, pose)| pose.reach(bounds, at))
            }
        }
    }
}
