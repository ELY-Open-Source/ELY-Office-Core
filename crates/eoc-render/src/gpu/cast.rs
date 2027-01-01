//! Turns the marks of a plate into quads on a sheet.
use super::engine::{Bind, Engine, Pipe, Taken, Work, pictured};
use super::patch::{Quad, split};
use super::sheets::Cell;
use super::store::CHUNK;
use super::{GpuError, Resource};
use crate::graphic::Raster;
use crate::plate::Affine;
use crate::scene::{ImageFrame, Placement};
use crate::{Contour, DeviceRect, Ink, Join, Mark, Picture, Plate};

/// Marks a word that lies in the buffer of the current frame.
const PASSING: u32 = 1 << 31;

/// A plate read as `frame` places it on the screen or on another plate.
pub(super) fn celled(
    cell: Cell,
    frame: &ImageFrame,
    placement: &Placement,
    area: DeviceRect,
) -> Quad {
    let start = frame.locate(placement.source(0, area.x), placement.source(1, area.y));
    let slopes = frame.slopes();
    let axes = [0, 1].map(|axis| {
        let size = f64::from(cell.size[axis]);
        let (whole, rest) = split(start[axis] * size);
        let [x, y] = slopes[axis].map(|n| (n * size / placement.scale) as f32);
        (whole, [x, y, rest])
    });
    let [(x, [xx, xy, x0]), (y, [yx, yy, y0])] = axes;
    let [left, top] = cell.origin.map(|n| n as i32);
    Quad {
        area: [area.x, area.y, area.width, area.height].map(|n| n as i32),
        place: [left, top, x, y],
        column: [xx, xy, x0, area.x as f32],
        row: [yx, yy, y0, area.y as f32],
        data: [cell.size[0], cell.size[1], 0, (!frame.is_aligned()).into()],
        tint: [0, (placement.opacity as f32).to_bits(), 0, 0],
    }
}

/// Moves a quad from its plate to the plate's cell.
fn moved(mut quad: Quad, cell: Cell) -> Quad {
    for axis in 0..2 {
        quad.area[axis] += cell.origin[axis] as i32;
    }
    quad.column[3] += cell.origin[0] as f32;
    quad.row[3] += cell.origin[1] as f32;
    quad
}

/// The pixels of its plate that a mark can touch.
fn touched(mark: &Mark, plate: &Plate) -> Option<DeviceRect> {
    let bounds = mark.bounds();
    let axes = [0, 1].map(|axis| {
        let edge = |v: f64| {
            let inside = v - f64::from(plate.origin()[axis]);
            inside.clamp(0., f64::from(plate.size()[axis])) as u32
        };
        (edge(bounds[axis].floor()), edge(bounds[axis + 2].ceil()))
    });
    let [(x0, x1), (y0, y1)] = axes;
    (x0 < x1 && y0 < y1).then_some(DeviceRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

fn push(bytes: &mut Vec<u8>, words: impl IntoIterator<Item = u32>) {
    for word in words {
        bytes.extend_from_slice(&word.to_ne_bytes());
    }
}

/// Writes a paint in the order that `painted` in the shader reads, and returns its kind and place.
fn ink(ink: &Ink, passing: &mut Vec<u8>) -> (u32, u32) {
    let at = (passing.len() / 4) as u32 | PASSING;
    let real = |v: f64| (v as f32).to_bits();
    let (kind, rows, stops) = match ink {
        Ink::Solid(_) => return (0, 0),
        Ink::Linear { amount, stops } => (1, [*amount, [0.; 3]], stops),
        Ink::Radial { place, stops } => (2, *place, stops),
        Ink::Pattern {
            place,
            rows,
            foreground,
            background,
        } => {
            push(passing, place.as_flattened().iter().map(|v| real(*v)));
            let (cells, _) = rows.as_chunks::<4>();
            push(passing, cells.iter().map(|c| u32::from_le_bytes(*c)));
            let colors = [*foreground, *background];
            push(passing, colors.map(u32::from_le_bytes));
            return (3, at);
        }
    };
    push(passing, rows.as_flattened().iter().map(|v| real(*v)));
    push(passing, [stops.len() as u32]);
    for stop in stops {
        let offset = f64::from(stop.offset) / 100_000.;
        push(passing, [real(offset), u32::from_le_bytes(stop.rgba)]);
    }
    (kind, at)
}

impl Engine {
    /// Draws a plate once per frame and level, after the plates that it shows.
    pub(super) fn cast(
        &mut self,
        plate: &Plate,
        level: u32,
        work: &mut Work,
    ) -> Result<Cell, GpuError> {
        let key = (*plate.digest(), level);
        if let Some(cell) = work.cells.get(&key) {
            return Ok(*cell);
        }
        let mut parts = Vec::with_capacity(plate.marks().len());
        for mark in plate.marks() {
            if let Some((pipe, bind, quad)) = self.mark(plate, mark, level, work)? {
                parts.push((pipe, bind, quad));
            }
        }
        let cell = self.scratch(level, plate.size(), work)?;
        let size = self.sheet_size(cell.sheet)?;
        let batches = work.sheets.entry((std::cmp::Reverse(level), cell.sheet));
        let batches = batches.or_default();
        for (pipe, bind, quad) in parts {
            let quad = moved(quad, cell).on(size);
            work.quads.push(batches, pipe, bind, quad);
        }
        work.cells.insert(key, cell);
        Ok(cell)
    }

    fn mark(
        &mut self,
        plate: &Plate,
        mark: &Mark,
        level: u32,
        work: &mut Work,
    ) -> Result<Option<(Pipe, Bind, Quad)>, GpuError> {
        let whole = DeviceRect {
            x: 0,
            y: 0,
            width: plate.size()[0],
            height: plate.size()[1],
        };
        Ok(match mark {
            Mark::Figure {
                contour,
                place,
                ink: paint,
            } => {
                let Some(area) = touched(mark, plate) else {
                    return Ok(None);
                };
                let (bind, mut quad) = self.outline(contour, place, plate, area, work)?;
                let (kind, at) = ink(paint, &mut work.passing);
                quad.data[1] |= kind << 1;
                quad.data[2] = at;
                if let Ink::Solid(rgba) = paint {
                    quad.tint[0] = u32::from_le_bytes(*rgba);
                }
                Some((Pipe::Figure, bind, quad))
            }
            Mark::Clip { contour, place } => {
                let (bind, quad) = self.outline(contour, place, plate, whole, work)?;
                Some((Pipe::Clip, bind, quad))
            }
            Mark::Layer {
                picture,
                frame,
                window,
                opacity,
                join,
            } => {
                let Some((frame, [columns, rows])) = plate.reach(frame) else {
                    return Ok(None);
                };
                let area = DeviceRect {
                    x: columns.start,
                    y: rows.start,
                    width: columns.end - columns.start,
                    height: rows.end - rows.start,
                };
                let placement = Placement {
                    opacity: *opacity,
                    ..Placement::default()
                };
                let (taken, bind, quad) = match picture {
                    Picture::Image(image) => {
                        let at = self.upload_image(image, work)?;
                        let mut quad = pictured(image, &frame, &placement, area);
                        if let Some([left, top, right, bottom]) = window {
                            const WINDOW: u32 = 8;
                            let x = |v: &f64| (v + 0.5 - f64::from(quad.place[2])) as f32;
                            let y = |v: &f64| (v + 0.5 - f64::from(quad.place[3])) as f32;
                            let limits = [x(left), y(top), x(right), y(bottom)];
                            let [x0, y0, x1, y1] = limits.map(f32::to_bits);
                            quad.data = [x0, y0, 0, quad.data[3] | WINDOW];
                            quad.tint[0] = x1;
                            quad.tint[3] = y1;
                        }
                        (Taken::Image, Bind::Picture(at), quad)
                    }
                    Picture::Plate(inner) => {
                        let cell = self.cast(inner, level + 1, work)?;
                        let quad = celled(cell, &frame, &placement, area);
                        (Taken::Plate, Bind::Sheet(cell.sheet), quad)
                    }
                };
                let pipe = match join {
                    Join::Over => Pipe::Over(taken),
                    Join::Add => Pipe::Add(taken),
                };
                Some((pipe, bind, quad))
            }
            Mark::Blur {
                plate: inner,
                radius,
                vertical,
                tint,
            } => {
                let cell = self.cast(inner, level + 1, work)?;
                let start = [0, 1].map(|i| plate.origin()[i] - inner.origin()[i]);
                let [left, top] = cell.origin.map(|n| n as i32);
                let flags = u32::from(*vertical) | u32::from(tint.is_some()) << 1;
                let quad = Quad {
                    area: [0, 0, whole.width as i32, whole.height as i32],
                    place: [left, top, start[0], start[1]],
                    data: [cell.size[0], cell.size[1], *radius, flags],
                    tint: [u32::from_le_bytes(tint.unwrap_or_default()), 0, 0, 0],
                    ..Quad::default()
                };
                Some((Pipe::Blur, Bind::Sheet(cell.sheet), quad))
            }
        })
    }

    fn outline(
        &mut self,
        contour: &Contour,
        place: &Affine,
        plate: &Plate,
        area: DeviceRect,
        work: &mut Work,
    ) -> Result<(Bind, Quad), GpuError> {
        let start = [
            f64::from(plate.origin()[0]) + f64::from(area.x),
            f64::from(plate.origin()[1]) + f64::from(area.y),
        ];
        let [column, row] = place.map(|[a, b, c]| {
            let from = a * start[0] + b * start[1] + c;
            [a as f32, b as f32, from as f32]
        });
        let mut found = None;
        if !contour.is_passing() {
            let key = (*contour.digest(), false);
            found = match self.kept(key) {
                Some(span) => Some(span),
                None => {
                    let bytes = contour.words();
                    let raster = Raster {
                        bytes: &bytes,
                        width: 0,
                        height: 0,
                    };
                    self.keep(key, &raster, work)?
                }
            };
        }
        let (bind, at) = match found {
            Some((chunk, at)) => (Bind::Chunk(chunk), at),
            None => {
                let at = (work.passing.len() / 4) as u32 | PASSING;
                work.passing.extend(contour.words());
                if work.passing.len() as u64 > CHUNK {
                    return Err(GpuError::Limit(Resource::Upload));
                }
                (Bind::Chunk(0), at)
            }
        };
        let quad = Quad {
            area: [area.x, area.y, area.width, area.height].map(|n| n as i32),
            place: [0, 0, start[0] as i32, start[1] as i32],
            column: [column[0], column[1], column[2], area.x as f32],
            row: [row[0], row[1], row[2], area.y as f32],
            data: [at, contour.is_even_odd().into(), 0, 0],
            tint: [0; 4],
        };
        Ok((bind, quad))
    }
}
