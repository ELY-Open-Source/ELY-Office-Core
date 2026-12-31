use super::{ChartHit, ChartLayout, LabelKind, Result, invalid};
use crate::{ImagePage, Part, RenderError};

impl ChartLayout {
    /// Paint one animation part. Only the whole chart and its frame have the white background.
    pub fn paint_part(&self, part: Part, width: u32, height: u32) -> Result<ImagePage> {
        let known = match part {
            Part::Object | Part::ChartFrame => true,
            Part::Background | Part::Text { .. } => false,
            Part::Series(series) | Part::Point { series, .. } => {
                (series as usize) < self.data.series.len()
            }
            Part::Category(category) => (category as usize) < self.categories(),
        };
        if !known {
            return Err(invalid());
        }
        self.paint_selected(part, width, height, || Ok::<_, RenderError>(()))
    }

    fn categories(&self) -> usize {
        self.data
            .series
            .iter()
            .map(|s| s.values.len())
            .max()
            .unwrap_or(0)
    }

    pub(super) fn paints_mark(&self, part: Part, index: usize) -> bool {
        let mark = &self.marks[index];
        let hit = mark.hit.filter(|_| index >= self.frame_marks);
        self.owns(part, hit, mark.step)
    }

    pub(super) fn paints_label(&self, part: Part, kind: LabelKind) -> bool {
        let hit = match kind {
            LabelKind::Data(hit) => Some(hit),
            _ => None,
        };
        self.owns(part, hit, hit.and_then(|hit| hit.point))
    }

    fn owns(&self, part: Part, hit: Option<ChartHit>, step: Option<usize>) -> bool {
        if part == Part::Object {
            return true;
        }
        let Some(hit) = hit else {
            return part == Part::ChartFrame;
        };
        // A trend line depends on all points, so it appears with the last one.
        let point = step.unwrap_or_else(|| self.data.series[hit.series].values.len().max(1) - 1);
        match part {
            Part::Series(series) => series as usize == hit.series,
            Part::Category(category) => category as usize == point,
            Part::Point { series, category } => {
                series as usize == hit.series && category as usize == point
            }
            _ => false,
        }
    }
}
