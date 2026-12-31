use std::ops::Range;

use eoc_model::memory::{Category, Charge, Scope, on_behalf, vector};

use crate::{DeviceRect, DisplayList, FrameKey, RenderError, Target, simd::Kernels};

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
        let kernels = Kernels::active();
        for (command, ink) in self.commands.iter().zip(&self.inks) {
            if !layer.includes(command.target) {
                continue;
            }
            let Some(bounds) = command.device_bounds(viewport) else {
                continue;
            };
            let Some((columns, rows)) = clip(area, bounds) else {
                continue;
            };
            if command.rgba()[3] == 0 {
                continue;
            }
            let left = (columns.start - area.x) as usize;
            for y in rows {
                let offset = (y - area.y) as usize * area.width as usize + left;
                let row = &mut pixels[offset..offset + columns.len()];
                let center_y = f64::from(y) + 0.5;
                ink.paint(&kernels, command, row, |index| {
                    let x = columns.start + index as u32;
                    viewport.sample(f64::from(x) + 0.5, center_y)
                });
            }
        }
        Ok(CpuTile {
            key: self.key,
            area,
            overlay: self
                .commands
                .iter()
                .map(|command| command.target)
                .find(|target| matches!(target, Target::Overlay(..))),
            pixels,
            room,
        })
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
