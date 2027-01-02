//! Text frames and drop caps, ECMA-376-1 §17.3.1.11.

use crate::{AnchorAlign, HorizontalOrigin, VerticalOrigin};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DropCap {
    #[default]
    None,
    /// Inside the text of the paragraph that follows.
    Text,
    /// Beside that text, in the margin.
    Margin,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameHeight {
    #[default]
    Content,
    /// Twips.
    AtLeast(u32),
    Exact(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameWrap {
    /// Decided by the program. Word wraps the text around.
    #[default]
    Automatic,
    Around,
    Tight,
    Through,
    /// Text stands above and below only.
    NotBeside,
    None,
}

/// Paragraphs in a row with equal frames share one frame. Distances are twips.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextFrame {
    pub drop_cap: DropCap,
    /// Height of a drop cap in lines of the text beside it.
    pub lines: u8,
    /// Without one the longest line decides.
    pub width: Option<u32>,
    pub height: FrameHeight,
    pub horizontal_space: u32,
    pub vertical_space: u32,
    pub wrap: FrameWrap,
    pub horizontal: HorizontalOrigin,
    pub vertical: VerticalOrigin,
    pub x: i32,
    pub y: i32,
    pub align_x: Option<AnchorAlign>,
    pub align_y: Option<AnchorAlign>,
    pub locked: bool,
}
