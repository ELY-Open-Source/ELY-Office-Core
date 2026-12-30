use super::{SlideId, SlideRect};
use crate::{EditTarget, Model, ModelError, Object, ObjectId, Transaction};

impl Model {
    /// A table used solely as an embedded chart source has no visible frame.
    pub fn slide_frame(&self, id: ObjectId) -> Result<Option<SlideRect>, ModelError> {
        Ok(self.entry(id)?.slide_frame)
    }

    pub fn insert_slide_structure(
        &mut self,
        page: SlideId,
        bounds: SlideRect,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        self.slide_settings(page)?;
        bounds.validate()?;
        if !matches!(object, Object::Table(_) | Object::Chart(_)) {
            return Err(ModelError::InvalidLocation);
        }
        self.check_document_input()?;
        let id = self.insert_slide_object(page, object)?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .slide_frame = Some(bounds);
        Ok(id)
    }

    pub fn set_slide_frame(&mut self, id: ObjectId, rect: SlideRect) -> Result<(), ModelError> {
        let entry = self.entry(id)?;
        if entry.slide.is_none()
            || !matches!(entry.object.as_ref(), Object::Table(_) | Object::Chart(_))
        {
            return Err(ModelError::InvalidLocation);
        }
        rect.validate()?;
        let old = entry.slide_frame;
        if old == Some(rect) {
            return Ok(());
        }
        self.check_edit_target(EditTarget::Object(id))?;
        self.check_locks(
            id,
            old.is_none_or(|old| (old.left_emu, old.top_emu) != (rect.left_emu, rect.top_emu)),
            old.is_none_or(|old| {
                (old.width_emu, old.height_emu) != (rect.width_emu, rect.height_emu)
            }),
        )?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .slide_frame = Some(rect);
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn insert_slide_structure(
        &mut self,
        page: SlideId,
        bounds: SlideRect,
        object: Object,
    ) -> Result<ObjectId, ModelError> {
        self.0.insert_slide_structure(page, bounds, object)
    }

    pub fn set_slide_frame(&mut self, id: ObjectId, rect: SlideRect) -> Result<(), ModelError> {
        self.0.set_slide_frame(id, rect)
    }
}
