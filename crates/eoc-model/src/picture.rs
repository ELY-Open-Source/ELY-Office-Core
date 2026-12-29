use std::fmt;
use std::sync::Arc;

use crate::{Drawing, EditTarget, ModelError, Object, ObjectId, Shape, Transaction};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub data: PictureData,
    pub crop: Crop,
    pub alt_text: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PictureData {
    bytes: Arc<[u8]>,
    width_px: u32,
    height_px: u32,
}

impl fmt::Debug for PictureData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PictureData")
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .finish_non_exhaustive()
    }
}

impl PictureData {
    /// The caller supplies the encoded original and its verified, uncropped pixel dimensions.
    pub fn new(bytes: Arc<[u8]>, width_px: u32, height_px: u32) -> Result<Self, ModelError> {
        if bytes.is_empty() || width_px == 0 || height_px == 0 {
            return Err(ModelError::InvalidLocation);
        }
        Ok(Self {
            bytes,
            width_px,
            height_px,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn width_px(&self) -> u32 {
        self.width_px
    }

    pub fn height_px(&self) -> u32 {
        self.height_px
    }
}

/// Insets from the uncropped edges in thousandths of one percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Crop {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Crop {
    pub const SCALE: u32 = 100_000;

    pub fn new(left: u32, top: u32, right: u32, bottom: u32) -> Result<Self, ModelError> {
        if left.saturating_add(right) >= Self::SCALE || top.saturating_add(bottom) >= Self::SCALE {
            return Err(ModelError::InvalidLocation);
        }
        Ok(Self {
            left,
            top,
            right,
            bottom,
        })
    }

    pub fn left(self) -> u32 {
        self.left
    }

    pub fn top(self) -> u32 {
        self.top
    }

    pub fn right(self) -> u32 {
        self.right
    }

    pub fn bottom(self) -> u32 {
        self.bottom
    }
}

impl Transaction<'_> {
    pub fn replace_picture(&mut self, id: ObjectId, data: PictureData) -> Result<(), ModelError> {
        self.edit_picture(id, |picture| picture.data = data)
    }

    pub fn crop_picture(&mut self, id: ObjectId, crop: Crop) -> Result<(), ModelError> {
        self.edit_picture(id, |picture| picture.crop = crop)
    }

    fn edit_picture(
        &mut self,
        id: ObjectId,
        edit: impl FnOnce(&mut Picture),
    ) -> Result<(), ModelError> {
        let Object::Drawing(drawing) = self.model().object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let Shape::Picture(picture) = &drawing.shape else {
            return Err(ModelError::InvalidLocation);
        };
        self.model().check_edit_target(EditTarget::Object(id))?;
        let mut next = picture.clone();
        edit(&mut next);
        self.replace(
            id,
            Object::Drawing(Drawing {
                shape: Shape::Picture(next),
                ..*drawing
            }),
        )
    }
}
