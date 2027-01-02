//! Pictures as fills, drawn as PowerPoint 16.0.20625 does. Its window shows all of them with the
//! curve of a picture. In its picture files only a rectangle has that, while any other outline and
//! every tile mixes four pixels.
use std::ops::Range;

use super::scaling::{self, Edge, Medium, Source, curve};
use super::{Result, multiply};
use crate::{ImageFormat, decode_image_with_fonts, simd::Kernels};
use eoc_model::memory::{self, Category};
use eoc_model::{PictureCover, PictureFill};
use eoc_text::Fonts;

/// Where the picture lies along one axis of the area, in pixels.
struct Axis {
    start: f64,
    cell: f64,
    /// The part of a cell that is not clear.
    shown: Range<f64>,
    /// The place of that part in the kept pixels.
    kept: Range<f64>,
    pixels: usize,
    tiled: bool,
    mirrored: bool,
    edge: Edge,
    /// The curve of a window instead of a straight mix.
    curved: bool,
}

/// Up to four pixels around a place with their shares. One in the clear has no number.
type Around = [(Option<usize>, f32); 4];

impl Axis {
    /// What lies around a place. None outside the picture.
    fn at(&self, place: f64) -> Option<Around> {
        let mut part = (place - self.start) / self.cell;
        if self.tiled {
            let tile = part.floor();
            part -= tile;
            if self.mirrored && tile.rem_euclid(2.) == 1. {
                part = 1. - part;
            }
        }
        if part < self.shown.start || part > self.shown.end || !self.tiled && part == self.shown.end
        {
            return None;
        }
        let along = (part - self.shown.start) / (self.shown.end - self.shown.start);
        let at = self.kept.start + along * (self.kept.end - self.kept.start) - 0.5;
        let first = at.floor();
        Some(std::array::from_fn(|index| {
            let step = index as f64 - 1.;
            let off = at - first - step;
            let share = if self.curved {
                curve(off)
            } else {
                (1. - off.abs()).max(0.)
            };
            let pixel = self.edge.index((first + step) as i64, self.pixels);
            (pixel, share as f32)
        }))
    }
}

/// Moves the pixels that hold these parts to the front, and gives their number.
fn cut(pixels: &mut [[u8; 4]], size: [usize; 2], parts: &mut [Range<f64>; 2]) -> [usize; 2] {
    let [columns, rows] = [0, 1].map(|axis| {
        let part = &mut parts[axis];
        let first = (part.start as usize).min(size[axis] - 1);
        let last = (part.end.ceil() as usize).clamp(first + 1, size[axis]);
        *part = part.start - first as f64..part.end - first as f64;
        first..last
    });
    let width = columns.len();
    for (to, from) in rows.clone().enumerate() {
        let start = from * size[0] + columns.start;
        pixels.copy_within(start..start + width, to * width);
    }
    [width, rows.len()]
}

/// A picture fill made ready for an area of a given size.
pub struct FillPicture {
    pixels: Vec<[u8; 4]>,
    axes: [Axis; 2],
    alpha: u8,
    _room: memory::Charge,
}

impl FillPicture {
    /// `area` is the size in pixels, `unit` the pixels of one EMU. `straight` stands for an area
    /// that lies along the pixels. None when a crop leaves nothing.
    pub fn new(
        fill: &PictureFill,
        [area, unit]: [[f64; 2]; 2],
        [straight, rectangle]: [bool; 2],
        fonts: &Fonts,
        medium: Medium,
    ) -> Result<Option<Self>> {
        let bytes = fill.data.bytes();
        let mut image = decode_image_with_fonts(bytes, 0, fonts)?;
        let format = ImageFormat::detect(bytes)?;
        if format != ImageFormat::Jpeg {
            Kernels::active().premultiply(&mut image.page.rgba);
        }
        let mut size = [image.page.width, image.page.height].map(|side| side as usize);
        let tiled = matches!(fill.cover, PictureCover::Tiled(_));
        let margin = match fill.cover {
            PictureCover::Stretched(insets) => {
                insets.iter().any(|&side| side > 0) || fill.crop.iter().any(|&side| side < 0)
            }
            PictureCover::Tiled(_) => false,
        };
        let pixels = !matches!(
            format,
            ImageFormat::Emf | ImageFormat::Wmf | ImageFormat::Svg
        );
        let window = pixels && medium.is_window();
        let whole = pixels && straight && !tiled && (window || rectangle);
        let mut parts = [0. ..0., 0. ..0.];
        let mut targets = [1; 2];
        let mut axes = Vec::with_capacity(2);
        for i in 0..2 {
            let [cut, end] = PictureFill::span(fill.crop, i);
            let length = size[i] as f64;
            let crop = cut * length..(1. - end) * length;
            let mut part = crop.start.max(0.)..crop.end.min(length);
            if part.start >= part.end {
                return Ok(None);
            }
            let wide = crop.end - crop.start;
            let mut shown = (part.start - crop.start) / wide..(part.end - crop.start) / wide;
            let (mut start, mut cell, mirrored) = match fill.cover {
                PictureCover::Stretched(insets) => {
                    let [low, high] = PictureFill::span(insets, i);
                    (low * area[i], (1. - low - high) * area[i], false)
                }
                PictureCover::Tiled(tiles) => {
                    let cell = tiles.size_emu[i] as f64 * unit[i];
                    let free = f64::from(tiles.anchor[i]) / 2. * (area[i] - cell);
                    let start = free + tiles.offset_emu[i] as f64 * unit[i];
                    (start, cell, tiles.mirrored[i])
                }
            };
            if whole {
                let mut low = start + shown.start * cell;
                let mut high = start + shown.end * cell;
                let edges = [low, high].map(f64::round);
                // Like a picture it lies on whole pixels. Beside clear room it is only cut there.
                if !margin {
                    [low, high] = [edges[0], edges[1].max(edges[0] + 1.)];
                }
                let first = edges[0].max(0.);
                let last = edges[1].min(area[i].round()).max(first + 1.);
                let pixels = (part.end - part.start) / (high - low);
                part = part.start + (first - low) * pixels..part.start + (last - low) * pixels;
                (start, cell, shown) = (first, last - first, 0. ..1.);
            }
            targets[i] = (((shown.end - shown.start) * cell).round() as usize).max(1);
            parts[i] = part;
            let edge = if !tiled && margin && !whole && !window {
                Edge::Clear
            } else if tiled && mirrored && window {
                Edge::Mirror
            } else if tiled && !mirrored && shown == (0. ..1.) {
                Edge::Wrap
            } else {
                Edge::Last
            };
            axes.push(Axis {
                start,
                cell,
                shown,
                kept: 0. ..0.,
                pixels: 0,
                tiled,
                mirrored,
                edge,
                curved: window,
            });
        }
        let source = image.page.rgba.as_chunks_mut::<4>().0;
        if tiled {
            // A cut tile goes on with its own other side, not with what is cut off.
            size = cut(source, size, &mut parts);
        }
        let shrinks = (0..2).any(|i| parts[i].end - parts[i].start > targets[i] as f64);
        let made = whole || window && shrinks;
        let wanted = if made {
            targets
        } else if window {
            size
        } else {
            [0, 1].map(|i| targets[i].min(size[i]))
        };
        let bytes = (wanted[0] as u64)
            .checked_mul(wanted[1] as u64 * 4)
            .filter(|&bytes| bytes <= super::MAX_PIXEL_BYTES as u64)
            .ok_or(crate::RenderError::ResourceLimit)?;
        let room = memory::reserve(Category::Scratch, bytes)?;
        let mut kept = Vec::with_capacity(wanted[0] * wanted[1]);
        let source = Source {
            pixels: source,
            size,
        };
        let places = if made {
            let edge = match (window, margin) {
                (true, _) => axes[0].edge,
                (false, true) => Edge::Clear,
                (false, false) => Edge::Mirror,
            };
            scaling::scale(source, parts, targets, (medium, edge), |pixel| {
                kept.push(pixel);
            })?;
            targets.map(|side| (0. ..side as f64, side))
        } else if window {
            // The curve also reads what a crop cuts off, so all pixels stay.
            kept.extend_from_slice(&source.pixels[..size[0] * size[1]]);
            [0, 1].map(|i| (parts[i].clone(), size[i]))
        } else {
            scaling::shrink(source, parts, targets, |pixel| kept.push(pixel))?
        };
        for (axis, (place, side)) in axes.iter_mut().zip(places) {
            (axis.kept, axis.pixels) = (place, side);
        }
        image.recycle();
        let Ok(axes) = <[Axis; 2]>::try_from(axes) else {
            return Ok(None);
        };
        Ok(Some(Self {
            pixels: kept,
            axes,
            alpha: fill.alpha,
            _room: room,
        }))
    }

    /// The premultiplied color at a place, in pixels from the corner of the area.
    pub fn at(&self, [x, y]: [f64; 2]) -> [u8; 4] {
        let [Some(columns), Some(rows)] = [self.axes[0].at(x), self.axes[1].at(y)] else {
            return [0; 4];
        };
        let width = self.axes[0].pixels;
        let mut sum = [0.5f32; 4];
        for (row, low) in rows.iter().filter(|(_, share)| *share != 0.) {
            let Some(row) = row else { continue };
            for (column, right) in columns.iter().filter(|(_, share)| *share != 0.) {
                let Some(column) = column else { continue };
                let pixel = self.pixels[row * width + column];
                for (sum, channel) in sum.iter_mut().zip(pixel) {
                    *sum += f32::from(channel) * low * right;
                }
            }
        }
        let [r, g, b, a] = sum.map(|channel| channel.clamp(0., 255.) as u8);
        [r.min(a), g.min(a), b.min(a), a].map(|channel| multiply(channel, self.alpha))
    }
}
