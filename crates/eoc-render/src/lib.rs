#![deny(unsafe_code)]

mod caret;
mod cell;
pub mod chart;
mod cpu;
mod display;
mod geometry;
#[cfg(feature = "gpu")]
pub mod gpu;
mod graphic;
mod grid;
mod image;
pub mod math;
mod passage;
mod scene;
#[allow(unsafe_code)]
pub mod simd;
mod tabs;
mod tiles;
mod viewport;
pub use tabs::paragraph_tabs;

use eoc_model::memory::MemoryError;
use eoc_model::{ModelError, ObjectId};
use std::num::NonZeroU64;

pub use caret::{CaretLine, Flow};
pub use cell::{
    CellArea, CellLine, CellScene, CellShape, CellSurface, CellTarget, Dashes, LineRun, dashes,
    pattern_bits, printed_bits, relief,
};
pub use cpu::{CpuTile, Layer};
pub use display::{Command, DisplayList, Draw, FrameKey, Overlay, Part, Target};
pub use geometry::{
    DEFAULT_TILE_TWIPS, DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, EMU_PER_PT, EMU_PER_TWIP,
    MAX_EMU, Point, Rect, Rotation, TWIPS_PER_INCH, TWIPS_PER_LOGICAL_PX, nearest,
};
pub use graphic::{
    AsianText, CastShadow, CenterAxis, EffectPicture, FillPicture, GlyphCanvas, LineRules, Medium,
    Pictured, PositionedSlideLine, SlideHit, SlideHitMap, SlideRegion, SlideTextInk, SlideTextLine,
    TextRule, blended, gradient_color, layout_slide_text, pattern_color, slide_pictures,
    styled_ranges, text_rules, text_style,
};
pub use graphic::{ColorGlyph, color_glyph};
pub use grid::{Grid, MergeIndex};
pub use image::{
    DecodedImage, ImageError, ImageFormat, ImageNotice, ImagePage, MAX_PIXEL_BYTES, check_picture,
    decode_image, decode_image_with_fonts, decode_picture, picture_data, picture_density,
    stored_picture,
};
pub use passage::{Passage, blend};
pub use scene::{
    Alpha, Canvas, Image, ImageFrame, PixelFormat, Placement, Scene, SceneLayer, Source,
};
pub use tiles::{
    CpuTiles, Fill, PixelTile, PlacedTile, Reason, Redraw, TILE, TileFormat, TileFrame, TileId,
};
pub use viewport::Viewport;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub content_width_emu: NonZeroU64,
    pub content_height_emu: NonZeroU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderError {
    Model(ModelError),
    Image(ImageError),
    Layout(eoc_text::LayoutError),
    UnsupportedGlyph(u16),
    InvalidGeometry,
    InvalidGrid,
    InvalidSelection,
    InvalidTile,
    UnsupportedObject(ObjectId),
    StaleFrame,
    ResourceLimit,
    Memory(MemoryError),
}

impl From<MemoryError> for RenderError {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

impl From<eoc_text::LayoutError> for RenderError {
    fn from(error: eoc_text::LayoutError) -> Self {
        Self::Layout(error)
    }
}

impl From<ImageError> for RenderError {
    fn from(error: ImageError) -> Self {
        Self::Image(error)
    }
}

impl From<ModelError> for RenderError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}
