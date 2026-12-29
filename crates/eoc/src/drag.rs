#[cfg(test)]
mod tests;

use std::collections::HashSet;

use crate::model::{Drawing, ModelError, Object, ObjectId, Snapshot};
use crate::render::{
    DevicePoint, DisplayList, FrameKey, Overlay, Point, Rect, RenderError, Target,
};
use crate::{EditTarget, Session, View};

/// Drop this value to cancel the drag without editing the document.
#[must_use]
pub struct DrawingDrag {
    key: FrameKey,
    origin: Point,
    selection: Vec<EditTarget>,
    originals: Vec<(ObjectId, Drawing)>,
}

fn translated(drawing: &Drawing, dx: i64, dy: i64) -> Result<Drawing, RenderError> {
    let left_emu = drawing
        .left_emu
        .checked_add(dx)
        .ok_or(RenderError::InvalidGeometry)?;
    let top_emu = drawing
        .top_emu
        .checked_add(dy)
        .ok_or(RenderError::InvalidGeometry)?;
    Rect::from_emu(left_emu, top_emu, drawing.width_emu, drawing.height_emu)?;
    Ok(Drawing {
        left_emu,
        top_emu,
        ..drawing.clone()
    })
}

impl Session<'_> {
    pub fn begin_drag(
        &self,
        view: &View,
        frame: &DisplayList,
        point: DevicePoint,
    ) -> Result<DrawingDrag, RenderError> {
        let hit = match self.hit_test(view, frame, point)? {
            Some(Target::Drawing(id) | Target::Overlay(id, Overlay::DragHandle(_))) => id,
            _ => return Err(RenderError::InvalidSelection),
        };
        let key = frame.key();
        let document = self.document(view.document())?;
        let snapshot = document.snapshot()?;
        if snapshot.version() != key.version {
            return Err(RenderError::StaleFrame);
        }
        if document.is_read_only() {
            return Err(ModelError::ReadOnly.into());
        }
        let selection = view.selected_targets();
        let mut ids = HashSet::new();
        ids.try_reserve(selection.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        for &target in &selection {
            let EditTarget::Object(id) = target else {
                return Err(RenderError::InvalidSelection);
            };
            ids.insert(id);
        }
        if !ids.contains(&hit) {
            return Err(RenderError::InvalidSelection);
        }
        let model = snapshot.model();
        let mut originals = Vec::new();
        originals
            .try_reserve_exact(selection.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        for &id in model.order() {
            if !ids.contains(&id) {
                continue;
            }
            let Object::Drawing(drawing) = model.object(id)? else {
                return Err(RenderError::UnsupportedObject(id));
            };
            model.check_edit_target(EditTarget::Object(id))?;
            originals.push((id, translated(drawing, 0, 0)?));
            if originals.len() == selection.len() {
                break;
            }
        }
        if originals.len() != selection.len() {
            return Err(RenderError::InvalidSelection);
        }
        Ok(DrawingDrag {
            key,
            origin: key.viewport.unproject(point)?,
            selection,
            originals,
        })
    }

    /// Return the translated drawings in document layer order.
    pub fn drag_preview(
        &self,
        view: &View,
        drag: &DrawingDrag,
        point: DevicePoint,
    ) -> Result<Vec<(ObjectId, Drawing)>, RenderError> {
        self.check_frame(view, drag.key)?;
        if view.selected_targets() != drag.selection {
            return Err(RenderError::InvalidSelection);
        }
        let at = drag.key.viewport.unproject(point)?;
        let dx = (at.x - drag.origin.x).round() as i64;
        let dy = (at.y - drag.origin.y).round() as i64;
        let mut moved = Vec::new();
        moved
            .try_reserve_exact(drag.originals.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        for (id, drawing) in &drag.originals {
            moved.push((*id, translated(drawing, dx, dy)?));
        }
        Ok(moved)
    }

    pub fn drop_drawings(
        &self,
        view: &mut View,
        drag: DrawingDrag,
        point: DevicePoint,
    ) -> Result<Snapshot, RenderError> {
        let moved = self.drag_preview(view, &drag, point)?;
        let document = self.document(view.document())?;
        let snapshot = if moved == drag.originals {
            let current = document.snapshot()?;
            if current.version() != drag.key.version {
                return Err(RenderError::StaleFrame);
            }
            current
        } else {
            document.edit(drag.key.version, |draft| {
                for (id, drawing) in moved {
                    draft.replace(id, Object::Drawing(drawing))?;
                }
                Ok(())
            })?
        };
        view.frame = None;
        Ok(snapshot)
    }
}
