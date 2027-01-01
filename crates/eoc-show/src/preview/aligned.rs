//! Composes a moved or scaled tile whose columns and rows map independently of each other.
use eoc_render::{CpuTile, DevicePoint, DeviceRect, nearest, simd::Kernels};

use super::{Result, check};

/// Points tried on each axis to find one that shows the tile.
const PROBES: u32 = 8;
const BATCH: usize = 1024;

/// The covered output pixels of one axis, each with the tile pixel it shows.
struct Run {
    first: u32,
    pixels: Vec<usize>,
}

fn run(
    (start, length): (u32, u32),
    (low, size): (u32, u32),
    at: impl Fn(u32) -> Result<Option<f64>>,
) -> Result<Option<Run>> {
    let mut found = Run {
        first: start,
        pixels: Vec::with_capacity(length as usize),
    };
    let mut ended = false;
    for pixel in start..start + length {
        let inside = at(pixel)?.filter(|v| (f64::from(low)..f64::from(low + size)).contains(v));
        match inside {
            Some(_) if ended => return Ok(None),
            Some(value) => {
                if found.pixels.is_empty() {
                    found.first = pixel;
                }
                let nearest = (nearest(value) as u32 - low).min(size - 1);
                found.pixels.push(nearest as usize);
            }
            None => ended = !found.pixels.is_empty(),
        }
    }
    Ok(Some(found))
}

/// False when the covered area could not be split into columns and rows. Nothing is painted then.
/// `source` must map each axis on its own, as every pose does on an unrotated viewport.
pub(super) fn paint(
    tile: &CpuTile,
    extent: DeviceRect,
    width: usize,
    opacity: f64,
    output: &mut [[u8; 4]],
    source: impl Fn(u32, u32) -> Result<Option<DevicePoint>>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<bool> {
    let area = tile.area();
    let mut anchor = None;
    'search: for row in 0..PROBES {
        for column in 0..PROBES {
            // The middle comes first, where all but a partly wiped object is visible.
            let step = |index: u32, length: u32| {
                let index = (index + PROBES / 2) % PROBES;
                (u64::from(length) * u64::from(index) / u64::from(PROBES)) as u32
            };
            let x = extent.x + step(column, extent.width);
            let y = extent.y + step(row, extent.height);
            if source(x, y)?.is_some() {
                anchor = Some((x, y));
                break 'search;
            }
        }
    }
    let Some((x0, y0)) = anchor else {
        return Ok(false);
    };
    let columns = run((extent.x, extent.width), (area.x, area.width), |x| {
        Ok(source(x, y0)?.map(|point| point.x))
    })?;
    let rows = run((extent.y, extent.height), (area.y, area.height), |y| {
        Ok(source(x0, y)?.map(|point| point.y))
    })?;
    let (Some(columns), Some(rows)) = (columns, rows) else {
        return Ok(false);
    };
    let Some(&left) = columns.pixels.first() else {
        return Ok(true);
    };
    let pixels = tile.pixels().as_chunks::<4>().0;
    let consecutive = columns.pixels.windows(2).all(|p| p[1] == p[0] + 1);
    let faded: Option<[u8; 256]> =
        (opacity < 1.).then(|| std::array::from_fn(|value| (value as f64 * opacity).round() as u8));
    let kernels = Kernels::active();
    let mut front = [[0; 4]; BATCH];
    for (index, &row) in rows.pixels.iter().enumerate() {
        if index.is_multiple_of(4) {
            check(cancelled)?;
        }
        let start = (rows.first as usize + index) * width + columns.first as usize;
        let line = &mut output[start..start + columns.pixels.len()];
        let texels = &pixels[row * area.width as usize..(row + 1) * area.width as usize];
        if consecutive && faded.is_none() {
            let texels = &texels[left..left + line.len()];
            kernels.blend(line.as_flattened_mut(), texels.as_flattened());
            continue;
        }
        for (dst, from) in line.chunks_mut(BATCH).zip(columns.pixels.chunks(BATCH)) {
            let front = &mut front[..dst.len()];
            for (out, &column) in front.iter_mut().zip(from) {
                *out = texels[column];
                if let Some(faded) = &faded {
                    *out = out.map(|value| faded[usize::from(value)]);
                }
            }
            kernels.blend(dst.as_flattened_mut(), front.as_flattened());
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use eoc_model::{Document, Model, SlideRect};
    use eoc_render::{DisplayList, EMU_PER_LOGICAL_PX as PX, Layout, Viewport};

    use super::*;
    use crate::preview::{Layered, Transform, source_index};
    use crate::timeline::Pose;
    use crate::transition::over;

    #[test]
    fn columns_and_rows_equal_mapping_every_pixel_on_its_own() {
        let snapshot = Document::new(Model::default()).unwrap().snapshot().unwrap();
        let side = NonZeroU64::new(80 * PX as u64).unwrap();
        let layout = Layout {
            content_width_emu: side,
            content_height_emu: side,
        };
        let view = Viewport::new(80, 60, 1., 1.).unwrap();
        let list = DisplayList::new(&snapshot, 0, layout, view, &[]).unwrap();
        let area = DeviceRect {
            x: 12,
            y: 9,
            width: 31,
            height: 27,
        };
        let source: Vec<u8> = (0..31 * 27u32)
            .flat_map(|i| {
                let alpha = [0, 255, 97, 200][i as usize % 4];
                let ink = |by: u32| (i * by % (alpha + 1)) as u8;
                [ink(7), ink(13), ink(29), alpha as u8]
            })
            .collect();
        let tile = list.tile(area, &source).unwrap();
        let bounds = SlideRect {
            left_emu: 12 * PX,
            top_emu: 9 * PX,
            width_emu: 31 * PX as u64,
            height_emu: 27 * PX as u64,
        };
        let pose = |scale: f64, offset: [f64; 2], opacity: f64, clip: [f64; 4]| Pose {
            opacity,
            scale,
            offset_emu: offset.map(|v| v * PX as f64),
            clip,
            ..Pose::initial(false)
        };
        let whole = [0., 0., 1., 1.];
        let cases = [
            vec![pose(1., [0.; 2], 1., whole)],
            vec![pose(1., [5., -3.], 1., whole)],
            vec![pose(1., [5.4, 2.7], 0.37, whole)],
            // Samples just before a pixel border, where every backend takes the later pixel.
            vec![pose(1., [0.5002, 3.5004], 1., whole)],
            vec![pose(2., [0.0004, 0.4998], 0.6, whole)],
            vec![pose(1.7, [-3.2, 8.1], 0.5, whole)],
            vec![pose(0.31, [2., 2.], 1., whole)],
            vec![pose(1., [40.6, 30.2], 1., whole)],
            vec![pose(1., [0.; 2], 1., [0., 0., 0.4, 1.])],
            vec![pose(1.2, [1.5, 0.], 0.8, [0.93, 0.1, 1., 0.2])],
            vec![
                pose(1.3, [4., 1.], 0.9, whole),
                pose(0.8, [-2.5, 3.], 0.7, [0.2, 0., 1., 0.6]),
            ],
        ];
        for poses in cases {
            let label = format!("{poses:?}");
            let transform = Transform {
                poses: poses
                    .into_iter()
                    .map(|pose| Layered { pose, bounds })
                    .collect(),
            };
            let opacity = transform.opacity();
            let extent = DeviceRect {
                x: 0,
                y: 0,
                width: 80,
                height: 60,
            };
            let mut expected = vec![[30, 20, 10, 90]; 80 * 60];
            let pixels = tile.pixels().as_chunks::<4>().0;
            for (index, out) in expected.iter_mut().enumerate() {
                let (x, y) = (index as u32 % 80, index as u32 / 80);
                let found = transform.source(view, x, y).unwrap();
                if let Some(at) = found.and_then(|point| source_index(area, point)) {
                    let front = pixels[at].map(|v| (f64::from(v) * opacity).round() as u8);
                    *out = over(front, *out);
                }
            }
            let mut output = vec![[30, 20, 10, 90]; 80 * 60];
            let painted = paint(
                &tile,
                extent,
                80,
                opacity,
                &mut output,
                |x, y| transform.source(view, x, y),
                &mut || false,
            )
            .unwrap();
            // Without a visible probe nothing is touched and the caller maps each pixel instead.
            if painted {
                assert!(output == expected, "{label}");
            } else {
                assert!(output.iter().all(|&p| p == [30, 20, 10, 90]), "{label}");
            }
            assert!(painted || label.contains("0.93"), "{label}");
        }
    }
}
