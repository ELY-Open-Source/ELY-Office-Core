#![forbid(unsafe_code)]

mod caret;
mod cpu;
mod display;
mod geometry;
mod grid;
mod viewport;

use eoc_model::{ModelError, ObjectId};
use std::num::NonZeroU64;

pub use caret::{CaretLine, Flow};
pub use cpu::CpuTile;
pub use display::{Command, DisplayList, Draw, FrameKey, Overlay, Target};
pub use geometry::{
    DEFAULT_TILE_TWIPS, DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, EMU_PER_PT, EMU_PER_TWIP,
    MAX_EMU, Point, Rect, TWIPS_PER_INCH, TWIPS_PER_LOGICAL_PX,
};
pub use grid::Grid;
pub use viewport::Viewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub content_width_emu: NonZeroU64,
    pub content_height_emu: NonZeroU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderError {
    Model(ModelError),
    InvalidGeometry,
    InvalidGrid,
    InvalidSelection,
    InvalidTile,
    UnsupportedObject(ObjectId),
    StaleFrame,
    ResourceLimit,
}

impl From<ModelError> for RenderError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
