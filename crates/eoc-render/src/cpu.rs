use std::ops::Range;

use eoc_model::memory::{Category, Charge, Scope, on_behalf, vector};

use crate::graphic::Area;
use crate::{DeviceRect, DisplayList, FrameKey, RenderError, Target, Viewport, simd::Kernels};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    #[default]
    All,
    Content,
    Overlay,
}

impl Layer {
    fn includes(self, target: Target) -> bool {
        match self {
            Self::All => true,
            Self::Content => matches!(target, Target::Drawing(_)),
            Self::Overlay => matches!(target, Target::Overlay(..)),
        }
    }
}

#[derive(Debug)]
pub struct CpuTile {
    key: FrameKey,
    area: DeviceRect,
    overlay: Option<Target>,
    pixels: Vec<[u8; 4]>,
    room: Charge,
}

impl CpuTile {
    pub const FORMAT: &'static str = "RGBA8";
    pub const COLOR_SPACE: &'static str = "sRGB";
    pub const PREMULTIPLIED: bool = true;

    pub fn key(&self) -> FrameKey {
        self.key
    }

    /// Move the charge for the pixels to a token that is released separately.
    pub fn take_charge(&mut self) -> Charge {
        std::mem::take(&mut self.room)
    }

    pub fn area(&self) -> DeviceRect {
        self.area
    }

    /// The first editing or review mark in the painted list, whether or not it reached this area.
    pub fn overlay(&self) -> Option<Target> {
        self.overlay
    }

    pub fn stride(&self) -> usize {
        self.area.width as usize * 4
    }

    pub fn pixels(&self) -> &[u8] {
        self.pixels.as_flattened()
    }
}

fn allocate(
    area: DeviceRect,
    width: u32,
    height: u32,
    byte_limit: usize,
    scope: Option<&Scope>,
) -> Result<(Vec<[u8; 4]>, Charge), RenderError> {
    if area.width == 0
        || area.height == 0
        || area.x.checked_add(area.width).is_none_or(|x| x > width)
        || area.y.checked_add(area.height).is_none_or(|y| y > height)
    {
        return Err(RenderError::InvalidTile);
    }
    let count = (area.width as usize)
        .checked_mul(area.height as usize)
        .filter(|&n| n <= byte_limit / 4)
        .ok_or(RenderError::ResourceLimit)?;
    let (mut pixels, room) = on_behalf(scope, || vector(Category::Tiles, count))?;
    pixels.resize(count, [0; 4]);
    Ok((pixels, room))
}

fn clip(area: DeviceRect, bounds: DeviceRect) -> Option<(Range<u32>, Range<u32>)> {
    let x = area.x.max(bounds.x)..(area.x + area.width).min(bounds.x + bounds.width);
    let y = area.y.max(bounds.y)..(area.y + area.height).min(bounds.y + bounds.height);
    if x.is_empty() || y.is_empty() {
        return None;
    }
    Some((x, y))
}

impl DisplayList {
    /// Bind premultiplied RGBA8 pixels drawn elsewhere to this frame, so they compose with its tiles.
    pub fn tile(&self, area: DeviceRect, source: &[u8]) -> Result<CpuTile, RenderError> {
        let viewport = self.key.viewport;
        let (mut pixels, room) = allocate(
            area,
            viewport.width(),
            viewport.height(),
            source.len(),
            self.scope.as_ref(),
        )?;
        if pixels.as_flattened().len() != source.len() {
            return Err(RenderError::InvalidTile);
        }
        pixels.as_flattened_mut().copy_from_slice(source);
        Ok(CpuTile {
            key: self.key,
            area,
            overlay: self.overlay(),
            pixels,
            room,
        })
    }

    fn overlay(&self) -> Option<Target> {
        self.commands
            .iter()
            .map(|command| command.target)
            .find(|target| matches!(target, Target::Overlay(..)))
    }

    pub fn paint(&self, area: DeviceRect, byte_limit: usize) -> Result<CpuTile, RenderError> {
        self.paint_layer(area, byte_limit, Layer::All)
    }

    pub fn paint_layer(
        &self,
        area: DeviceRect,
        byte_limit: usize,
        layer: Layer,
    ) -> Result<CpuTile, RenderError> {
        let viewport = self.key.viewport;
        let (mut pixels, room) = allocate(
            area,
            viewport.width(),
            viewport.height(),
            byte_limit,
            self.scope.as_ref(),
        )?;
        let commands =
            (0..self.commands.len()).filter(|&i| layer.includes(self.commands[i].target));
        self.blend(viewport, area, commands, &mut pixels);
        Ok(CpuTile {
            key: self.key,
            area,
            overlay: self.overlay(),
            pixels,
            room,
        })
    }

    pub(crate) fn blend(
        &self,
        viewport: Viewport,
        area: DeviceRect,
        commands: impl Iterator<Item = usize>,
        pixels: &mut [[u8; 4]],
    ) {
        let kernels = Kernels::active();
        for index in commands {
            let (command, ink) = (&self.commands[index], &self.inks[index]);
            let Some(bounds) = command.device_bounds(viewport) else {
                continue;
            };
            let Some((columns, rows)) = clip(area, bounds) else {
                continue;
            };
            if command.rgba()[3] == 0 {
                continue;
            }
            let within = |range: Range<u32>, from: u32| {
                (range.start - from) as usize..(range.end - from) as usize
            };
            let part = Area {
                stride: area.width as usize,
                columns: within(columns, area.x),
                rows: within(rows, area.y),
            };
            let upright = !viewport.is_rotated();
            ink.paint_area(&kernels, command, pixels, &part, upright, |x, y| {
                let center = |index: usize, from: u32| f64::from(from + index as u32) + 0.5;
                viewport.sample(center(x, area.x), center(y, area.y))
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> DeviceRect {
        DeviceRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn straight_rgba_layers_composite_into_premultiplied_channels() {
        let source_over = |pixel: &mut [u8; 4], ink: [u8; 4]| Kernels::active().cover(pixel, &ink);
        let mut pixel = [0; 4];
        source_over(&mut pixel, [255, 127, 1, 128]);
        assert_eq!(pixel, [128, 64, 1, 128]);
        source_over(&mut pixel, [0, 255, 0, 128]);
        assert_eq!(pixel, [64, 160, 0, 192]);
        source_over(&mut pixel, [255, 0, 255, 0]);
        assert_eq!(pixel, [64, 160, 0, 192]);
        source_over(&mut pixel, [255, 17, 23, 255]);
        assert_eq!(pixel, [255, 17, 23, 255]);
    }

    #[test]
    fn outside_pixels_must_fill_their_tile_exactly() {
        let document = eoc_model::Document::new(eoc_model::Model::default()).unwrap();
        let side = std::num::NonZeroU64::new(1).unwrap();
        let layout = crate::Layout {
            content_width_emu: side,
            content_height_emu: side,
        };
        let viewport = crate::Viewport::new(4, 2, 1., 1.).unwrap();
        let snapshot = document.snapshot().unwrap();
        let list = DisplayList::new(&snapshot, 0, layout, viewport, &[]).unwrap();
        let area = rect(2, 0, 2, 1);
        let tile = list.tile(area, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!((tile.key(), tile.area()), (list.key(), area));
        assert_eq!(tile.pixels(), [1, 2, 3, 4, 5, 6, 7, 8]);
        for (area, bytes) in [(area, 12), (area, 9), (rect(3, 0, 2, 1), 8)] {
            let error = list.tile(area, &vec![0; bytes]).unwrap_err();
            assert_eq!(error, RenderError::InvalidTile);
        }
        let short = list.tile(area, &[0; 4]).unwrap_err();
        assert_eq!(short, RenderError::ResourceLimit);
    }

    #[test]
    fn transparent_storage_uses_only_the_requested_pixels() {
        let area = rect(7, 3, 3, 2);
        let (pixels, _) = allocate(area, 10, 5, 24, None).unwrap();
        assert_eq!(pixels.as_flattened(), &[0; 24]);
        assert!(matches!(
            allocate(area, 10, 5, 23, None),
            Err(RenderError::ResourceLimit)
        ));
        let max = u32::MAX;
        assert!(matches!(
            allocate(rect(0, 0, max, max), max, max, usize::MAX, None),
            Err(RenderError::ResourceLimit)
        ));
    }

    #[test]
    fn empty_outside_and_wrapped_tiles_are_invalid_before_allocation() {
        for area in [
            rect(0, 0, 0, 1),
            rect(0, 0, 1, 0),
            rect(9, 1, 2, 1),
            rect(0, 4, 1, 2),
            rect(u32::MAX, 0, 1, 1),
            rect(0, u32::MAX, 1, 1),
        ] {
            assert!(matches!(
                allocate(area, 10, 5, 0, None),
                Err(RenderError::InvalidTile)
            ));
        }
    }

    #[test]
    fn clipping_keeps_global_coordinates_and_excludes_touching_edges() {
        let area = rect(10, 20, 5, 7);
        assert_eq!(clip(area, rect(8, 22, 4, 9)), Some((10..12, 22..27)));
        assert_eq!(clip(area, rect(13, 18, 7, 3)), Some((13..15, 20..21)));
        assert_eq!(clip(area, rect(15, 20, 5, 7)), None);
        assert_eq!(clip(area, rect(10, 16, 5, 4)), None);
    }
}
