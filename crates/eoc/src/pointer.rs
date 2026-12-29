#[cfg(test)]
mod tests;

use crate::render::{CaretLine, DevicePoint, DisplayList, EMU_PER_LOGICAL_PX, RenderError};
use crate::{CompositionId, EditTarget, Position, SelectMode, Session, View, model};

/// A laid-out line with one stop per grapheme boundary, in logical order.
#[derive(Clone, Copy, Debug)]
pub struct TextLine<'a> {
    pub target: EditTarget,
    /// Grapheme index of stop zero within the target.
    pub first: usize,
    pub line: &'a CaretLine,
}

impl TextLine<'_> {
    fn checked_end(
        self,
        document: &model::Document,
        version: model::Version,
    ) -> Result<usize, RenderError> {
        // Even an empty line has its initial stop.
        let end = self
            .first
            .checked_add(self.line.stop_count() - 1)
            .ok_or(RenderError::InvalidGeometry)?;
        let snapshot = document.checked_snapshot(version)?;
        let text = self.target.text(snapshot.model())?;
        crate::text::boundary(text, Position::Grapheme(end)).ok_or(RenderError::InvalidGeometry)?;
        Ok(end)
    }
}

impl Session<'_> {
    /// Start a selection with Replace or Add, then Extend it on each redrawn frame.
    pub fn point_text(
        &self,
        view: &mut View,
        frame: &DisplayList,
        line: TextLine<'_>,
        point: DevicePoint,
        mode: SelectMode,
    ) -> Result<(), RenderError> {
        let key = frame.key();
        self.check_frame(view, key)?;
        let at = key.viewport.unproject(point)?;
        if !(0.0..f64::from(key.viewport.width())).contains(&point.x)
            || !(0.0..f64::from(key.viewport.height())).contains(&point.y)
        {
            return Err(RenderError::InvalidSelection);
        }
        let stop = line.line.hit(at).ok_or(RenderError::InvalidSelection)?;
        line.checked_end(self.document(view.document())?, key.version)?;
        let position = Position::Grapheme(line.first + stop);
        self.select_text(view, key.version, line.target, position, mode)?;
        Ok(())
    }

    /// Project a one-logical-pixel caret at the active composition's insertion point.
    pub fn candidate_rect(
        &self,
        view: &View,
        frame: &DisplayList,
        line: TextLine<'_>,
        ime: CompositionId,
    ) -> Result<Option<[DevicePoint; 4]>, RenderError> {
        let key = frame.key();
        self.check_frame(view, key)?;
        let (target, anchor) = self.ime_anchor(view, ime)?;
        if target != line.target {
            return Err(RenderError::InvalidSelection);
        }
        let end = line.checked_end(self.document(view.document())?, key.version)?;
        if !(line.first..=end).contains(&anchor.grapheme) {
            return Err(RenderError::InvalidSelection);
        }
        let stop = anchor.grapheme - line.first;
        let rect = line.line.caret(stop, EMU_PER_LOGICAL_PX as f64)?;
        key.viewport.project_rect(rect)
    }
}
