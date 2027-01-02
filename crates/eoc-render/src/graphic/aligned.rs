//! Paints unturned commands row by row, mapping each device column and row only once.
use std::ops::Range;

use super::{Ink, PAINT_BATCH, multiply, pixel};
use crate::geometry::Rotation;
use crate::simd::Kernels;
use crate::{Command, Point, Rect};

/// A rectangle of an RGBA8 surface with rows of `stride` pixels.
pub(crate) struct Area {
    pub stride: usize,
    pub columns: Range<usize>,
    pub rows: Range<usize>,
}

/// The device pixels of one axis that lie inside an extent, with the texel each one samples.
struct Axis {
    first: usize,
    texels: Vec<usize>,
}

impl Axis {
    /// None when the covered pixels are not one run, which the caller paints pixel by pixel.
    fn new(at: &[f64], low: f64, high: f64, size: u32, flip: bool) -> Option<Self> {
        let inside = |v: &f64| (low..high).contains(v);
        let first = at.iter().position(inside).unwrap_or(at.len());
        let end = at.iter().rposition(inside).map_or(first, |last| last + 1);
        let run = &at[first..end];
        run.iter().all(inside).then(|| Self {
            first,
            texels: run
                .iter()
                .map(|v| pixel((v - low) / (high - low), size, flip))
                .collect(),
        })
    }

    fn consecutive(&self) -> bool {
        self.texels.windows(2).all(|pair| pair[1] == pair[0] + 1)
    }
}

struct Centers {
    x: Vec<f64>,
    y: Vec<f64>,
}

impl Centers {
    fn axes(&self, area: Rect, [width, height]: [u32; 2], flips: [bool; 2]) -> Option<[Axis; 2]> {
        Some([
            Axis::new(&self.x, area.left, area.right, width, flips[0])?,
            Axis::new(&self.y, area.top, area.bottom, height, flips[1])?,
        ])
    }
}

fn lay(
    kernels: &Kernels,
    [columns, rows]: [&Axis; 2],
    pixels: &mut [[u8; 4]],
    area: &Area,
    color: impl Fn(usize, usize) -> [u8; 4],
) {
    let mut colors = [[0; 4]; PAINT_BATCH];
    for (index, &row) in rows.texels.iter().enumerate() {
        let start = (area.rows.start + rows.first + index) * area.stride
            + area.columns.start
            + columns.first;
        let line = &mut pixels[start..start + columns.texels.len()];
        for (dst, texels) in line
            .chunks_mut(PAINT_BATCH)
            .zip(columns.texels.chunks(PAINT_BATCH))
        {
            let colors = &mut colors[..dst.len()];
            for (out, &column) in colors.iter_mut().zip(texels) {
                *out = color(column, row);
            }
            kernels.cover(dst.as_flattened_mut(), colors.as_flattened());
        }
    }
}

impl Ink {
    /// Composite the command onto part of a surface. `point` gives the document position of a pixel
    /// center, and with `upright` its x depends on the column alone and its y on the row alone.
    pub(crate) fn paint_area(
        &self,
        kernels: &Kernels,
        command: &Command,
        pixels: &mut [[u8; 4]],
        area: &Area,
        upright: bool,
        point: impl Fn(usize, usize) -> Point,
    ) {
        if area.columns.is_empty() || area.rows.is_empty() {
            return;
        }
        let turned = command.place.is_some() || command.rotation != Rotation::new(0);
        if upright
            && !turned
            && self
                .paint_upright(kernels, command, pixels, area, &point)
                .is_some()
        {
            return;
        }
        for y in area.rows.clone() {
            let line = &mut pixels[y * area.stride..(y + 1) * area.stride];
            let row = &mut line[area.columns.clone()];
            self.paint(kernels, command, row, |index| {
                point(area.columns.start + index, y)
            });
        }
    }

    fn paint_upright(
        &self,
        kernels: &Kernels,
        command: &Command,
        pixels: &mut [[u8; 4]],
        area: &Area,
        point: &impl Fn(usize, usize) -> Point,
    ) -> Option<()> {
        if self.texture.is_none() && command.ellipse {
            return None;
        }
        let opacity = command.rgba[3];
        let centers = Centers {
            x: area
                .columns
                .clone()
                .map(|x| point(x, area.rows.start).x)
                .collect(),
            y: area
                .rows
                .clone()
                .map(|y| point(area.columns.start, y).y)
                .collect(),
        };
        // Every axis is checked before the first pixel changes.
        let shade = match &self.shadow {
            Some(mask) => Some((mask, centers.axes(mask.bounds, mask.size(), self.flips)?)),
            None => None,
        };
        let (frame, size) = match &self.texture {
            Some(_) => (self.area, [self.width, self.height]),
            None => (command.bounds, [1; 2]),
        };
        let [columns, rows] = centers.axes(frame, size, self.flips)?;
        if let Some((mask, [columns, rows])) = &shade {
            lay(kernels, [columns, rows], pixels, area, |x, y| {
                mask.texel(x, y, opacity)
            });
        }
        let Some(texture) = &self.texture else {
            lay(kernels, [&columns, &rows], pixels, area, |_, _| {
                command.rgba
            });
            return Some(());
        };
        let texels = texture.as_chunks::<4>().0;
        let width = self.width as usize;
        if opacity != 255 || !columns.consecutive() {
            lay(kernels, [&columns, &rows], pixels, area, |x, y| {
                let [r, g, b, a] = texels[y * width + x];
                [r, g, b, multiply(a, opacity)]
            });
            return Some(());
        }
        let Some(&left) = columns.texels.first() else {
            return Some(());
        };
        let count = columns.texels.len();
        for (index, &row) in rows.texels.iter().enumerate() {
            let start = (area.rows.start + rows.first + index) * area.stride
                + area.columns.start
                + columns.first;
            let from = row * width + left;
            kernels.cover(
                pixels[start..start + count].as_flattened_mut(),
                texels[from..from + count].as_flattened(),
            );
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use eoc_model::{
        Document, Drawing, DrawingStyle, Fill, Model, Object, Shadow, Shape, Snapshot, Stroke,
    };

    use super::*;
    use crate::{DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Viewport};

    fn scene() -> (Snapshot, Vec<Draw>) {
        let mut model = Model::default();
        let mut draws = Vec::new();
        let mut add = |shape: Shape, [x, y, w, h]: [i64; 4], style: DrawingStyle, alpha: u8| {
            let drawing = Drawing {
                left_emu: x * PX / 2,
                top_emu: y * PX / 2,
                width_emu: (w * PX / 2) as u64,
                height_emu: (h * PX / 2) as u64,
                shape,
            };
            let id = model.insert(Object::Drawing(drawing)).unwrap();
            model.set_drawing_style(id, style).unwrap();
            draws.push(Draw::Drawing {
                id,
                angle: 0,
                rgba: [200, 90, 30, alpha],
            });
        };
        add(
            Shape::Rectangle,
            [3, 5, 61, 43],
            DrawingStyle::default(),
            170,
        );
        for (index, flips) in [[false; 2], [true, false], [false, true], [true; 2]]
            .into_iter()
            .enumerate()
        {
            let style = DrawingStyle {
                fill: Some(Fill::Solid([20, 140, 220, 190])),
                stroke: Some(Stroke {
                    width_emu: 2 * PX as u64,
                    rgba: [250, 10, 60, 255],
                }),
                shadow: Some(Shadow {
                    offset_emu: [3 * PX, 2 * PX],
                    blur_emu: 2 * PX as u64,
                    rgba: [0, 0, 0, 120],
                    ..Shadow::default()
                }),
                flip_x: flips[0],
                flip_y: flips[1],
                opacity: 255 - 40 * index as u8,
                ..DrawingStyle::default()
            };
            let at = 21 * index as i64;
            add(Shape::Ellipse, [9 + at, 7 + at, 57, 39], style, 255);
        }
        (Document::new(model).unwrap().snapshot().unwrap(), draws)
    }

    #[test]
    fn upright_painting_equals_painting_every_pixel_on_its_own() {
        let (snapshot, draws) = scene();
        let side = NonZeroU64::new(400 * PX as u64).unwrap();
        let layout = Layout {
            content_width_emu: side,
            content_height_emu: side,
        };
        let at = |x: f64, y: f64| Point {
            x: x * PX as f64,
            y: y * PX as f64,
        };
        let plain = |zoom| Viewport::new(97, 83, zoom, 1.).unwrap();
        let views = [
            plain(1.),
            plain(1.37),
            plain(0.41).with_rtl(true),
            plain(2.6).with_scroll(at(7.3, 4.9)).unwrap(),
            plain(1.)
                .with_frozen(at(11.5, 9.25))
                .unwrap()
                .with_scroll(at(6.5, 13.))
                .unwrap(),
        ];
        let kernels = Kernels::active();
        for view in views {
            let list = DisplayList::new(&snapshot, 0, layout, view, &draws).unwrap();
            for (command, ink) in list.commands.iter().zip(&list.inks) {
                let mut painted = Vec::new();
                for upright in [true, false] {
                    let mut pixels = vec![[40, 50, 60, 70]; 97 * 83];
                    let area = Area {
                        stride: 97,
                        columns: 0..97,
                        rows: 0..83,
                    };
                    ink.paint_area(&kernels, command, &mut pixels, &area, upright, |x, y| {
                        view.sample(x as f64 + 0.5, y as f64 + 0.5)
                    });
                    painted.push(pixels);
                }
                assert!(
                    painted[0].iter().any(|&p| p != [40, 50, 60, 70]),
                    "{view:?}"
                );
                assert!(painted[0] == painted[1], "{view:?} {command:?}");
            }
        }
    }
}
