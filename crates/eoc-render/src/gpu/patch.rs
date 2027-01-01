use crate::display::Command;
use crate::graphic::Raster;
use crate::tiles::{Tile, UNIT};
use crate::{DeviceRect, DisplayList, Point, Rect, Viewport};

/// One quad, in the order of the shader inputs.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Quad {
    pub(super) area: [i32; 4],
    pub(super) place: [i32; 4],
    pub(super) column: [f32; 4],
    pub(super) row: [f32; 4],
    pub(super) data: [u32; 4],
    pub(super) tint: [u32; 4],
}

impl Quad {
    pub(super) const SIZE: u64 = 96;

    pub(super) fn write(&self, bytes: &mut Vec<u8>) {
        for value in self.area.iter().chain(&self.place) {
            bytes.extend_from_slice(&value.to_ne_bytes());
        }
        for value in self.column.iter().chain(&self.row) {
            bytes.extend_from_slice(&value.to_ne_bytes());
        }
        for value in self.data.iter().chain(&self.tint) {
            bytes.extend_from_slice(&value.to_ne_bytes());
        }
    }

    pub(super) fn on(mut self, [width, height]: [u32; 2]) -> Self {
        self.tint[2] = width | height << 16;
        self
    }

    pub(super) fn fill(area: DeviceRect, rgba: [u8; 4]) -> Self {
        Self {
            area: [area.x, area.y, area.width, area.height].map(|n| n as i32),
            data: [1, 1, 0, SOLID],
            tint: [u32::from_le_bytes(rgba), 0, 0, 0],
            ..Self::default()
        }
    }
}

const SOLID: u32 = 0;
const ELLIPSE: u32 = 1;
const RASTER: u32 = 2;
const MASK: u32 = 3;
const TEST: u32 = 4;
const FLIP_X: u32 = 8;
const FLIP_Y: u32 = 16;
/// Finer steps than this do not change a 32-bit coordinate inside one tile.
const MAX_STEPS: f64 = (1 << 20) as f64;

/// Splits a coordinate so that its fraction keeps full precision in the shader.
pub(super) fn split(value: f64) -> (i32, f32) {
    let whole = value.floor();
    (whole as i32, (value - whole) as f32)
}

struct Shape {
    rect: Rect,
    size: [u32; 2],
    kind: u32,
}

fn turned(command: &Command, rect: Rect) -> Rect {
    Command {
        coverage: rect,
        ..*command
    }
    .rotated_bounds()
}

/// Change of the local x and y for one step along the document's x and y.
fn slopes(command: &Command) -> [[f64; 2]; 2] {
    let Some([_, inverse]) = command.place else {
        let (cos, sin) = command.rotation.apply(1., 0., 0., 0.);
        return [[cos, sin], [-sin, cos]];
    };
    let [origin, x, y] = [[0., 0.], [UNIT, 0.], [0., UNIT]].map(|at| inverse.apply(at));
    [0, 1].map(|axis| [x, y].map(|end| (end[axis] - origin[axis]) / UNIT))
}

fn quad(command: &Command, shape: &Shape, view: Viewport) -> Option<Quad> {
    let rect = shape.rect;
    let mut area = view.device_bounds(turned(command, rect))?;
    let [column, row] = slopes(command);
    let straight = column[1] == 0. && row[0] == 0.;
    let aligned = straight || column[0] == 0. && row[1] == 0.;
    if aligned {
        // The same predicate as the CPU painter decides which pixel centers are covered.
        let (x, y) = (area.x + area.width / 2, area.y + area.height / 2);
        let inside = |x: u32, y: u32, first: bool| {
            let at = command.local(view.sample(f64::from(x) + 0.5, f64::from(y) + 0.5));
            if first {
                (rect.left..rect.right).contains(&at.x)
            } else {
                (rect.top..rect.bottom).contains(&at.y)
            }
        };
        let columns = trim(area.x, area.width, |x| inside(x, y, straight))?;
        let rows = trim(area.y, area.height, |y| inside(x, y, !straight))?;
        area = DeviceRect {
            x: columns.0,
            y: rows.0,
            width: columns.1,
            height: rows.1,
        };
    }
    let step = view.emu_per_pixel();
    let scroll = view.scroll();
    let start = command.local(Point {
        x: scroll.x + (f64::from(area.x) + 0.5) * step,
        y: scroll.y + (f64::from(area.y) + 0.5) * step,
    });
    let across = f64::from(shape.size[0]) / (rect.right - rect.left);
    let down = f64::from(shape.size[1]) / (rect.bottom - rect.top);
    let (left, part_x) = split((start.x - rect.left) * across);
    let (top, part_y) = split((start.y - rect.top) * down);
    let [column_x, column_y] = column.map(|n| (n * step * across) as f32);
    let [row_x, row_y] = row.map(|n| (n * step * down) as f32);
    Some(Quad {
        area: [area.x, area.y, area.width, area.height].map(|n| n as i32),
        place: [0, 0, left, top],
        column: [column_x, column_y, part_x, area.x as f32],
        row: [row_x, row_y, part_y, area.y as f32],
        data: [
            shape.size[0],
            shape.size[1],
            0,
            shape.kind | if aligned { 0 } else { TEST },
        ],
        tint: [0; 4],
    })
}

fn trim(start: u32, length: u32, inside: impl Fn(u32) -> bool) -> Option<(u32, u32)> {
    let mut low = start;
    let mut high = start + length;
    while low < high && !inside(low) {
        low += 1;
    }
    while high > low && !inside(high - 1) {
        high -= 1;
    }
    (low < high).then_some((low, high - low))
}

pub(super) enum Texels<'a> {
    None,
    Color(Raster<'a>, &'a [u8; 32]),
    Mask(Raster<'a>, &'a [u8; 32]),
}

/// Quads of one tile in paint order, positioned from the tile's top left corner.
pub(super) fn quads<'a>(
    list: &'a DisplayList,
    tile: &Tile,
    mut emit: impl FnMut(Quad, Texels<'a>),
) {
    for &index in &tile.commands {
        let (command, ink) = (&list.commands[index], &list.inks[index]);
        let [r, g, b, opacity] = command.rgba();
        let flips = ink.flips();
        let flags = if flips[0] { FLIP_X } else { 0 } | if flips[1] { FLIP_Y } else { 0 };
        if let Some((rect, raster, color)) = ink.shadow() {
            let shape = Shape {
                rect,
                size: [raster.width, raster.height],
                kind: MASK | flags,
            };
            if let Some(mut quad) = quad(command, &shape, tile.view) {
                quad.tint = [u32::from_le_bytes(color), opacity.into(), 0, 0];
                emit(quad, Texels::Mask(raster, ink.digest()));
            }
        }
        let raster = ink.raster();
        let shape = match &raster {
            Some((rect, raster)) => Shape {
                rect: *rect,
                size: [raster.width, raster.height],
                kind: RASTER | flags,
            },
            None => {
                let rect = command.bounds;
                let step = tile.view.emu_per_pixel();
                Shape {
                    rect,
                    size: [rect.right - rect.left, rect.bottom - rect.top]
                        .map(|n| (n / step).ceil().clamp(1., MAX_STEPS) as u32),
                    kind: if command.ellipse { ELLIPSE } else { SOLID },
                }
            }
        };
        if let Some(mut quad) = quad(command, &shape, tile.view) {
            quad.tint = [u32::from_le_bytes([r, g, b, opacity]), opacity.into(), 0, 0];
            let texels = raster.map_or(Texels::None, |(_, r)| Texels::Color(r, ink.digest()));
            emit(quad, texels);
        }
    }
}
