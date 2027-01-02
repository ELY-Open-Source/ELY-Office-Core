//! A picture as a fill, ECMA-376 Part 1 §20.1.8.14. The rules are measured in
//! PowerPoint 16.0.20625.
use crate::{ModelError, PictureData};

const WHOLE: i32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureFill {
    pub data: PictureData,
    /// What is cut off at left, top, right and bottom, in parts of 100000. A negative share adds
    /// clear room.
    pub crop: [i32; 4],
    pub alpha: u8,
    /// Covers the box around a turned object and stays upright in it.
    pub upright: bool,
    pub cover: PictureCover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureCover {
    /// Insets from the edges of the area, in the same parts. Nothing lies outside the picture.
    Stretched([i32; 4]),
    Tiled(PictureTiles),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureTiles {
    pub size_emu: [u64; 2],
    pub offset_emu: [i64; 2],
    /// Where the first tile lies in the area: 0 at the start, 1 in the middle, 2 at the end.
    pub anchor: [u8; 2],
    /// Every second tile is mirrored.
    pub mirrored: [bool; 2],
}

impl PictureFill {
    /// The part of 1 that lies between two opposite insets, with its start.
    pub fn span(insets: [i32; 4], axis: usize) -> [f64; 2] {
        [insets[axis], insets[axis + 2]].map(|inset| f64::from(inset) / f64::from(WHOLE))
    }

    pub(crate) fn validate(&self) -> Result<(), ModelError> {
        let open = |insets: [i32; 4]| {
            (0..2).all(|axis| insets[axis].saturating_add(insets[axis + 2]) < WHOLE)
        };
        let valid = open(self.crop)
            && match self.cover {
                PictureCover::Stretched(insets) => open(insets),
                PictureCover::Tiled(tiles) => {
                    tiles.size_emu.iter().all(|&side| side > 0)
                        && tiles.anchor.iter().all(|&place| place <= 2)
                }
            };
        valid.then_some(()).ok_or(ModelError::InvalidLocation)
    }
}
