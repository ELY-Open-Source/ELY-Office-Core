//! Scales pictures as the programs of Office 16.0.20625 do. Their windows share one cubic curve. The
//! picture files of PowerPoint have another one.
use std::ops::Range;

use super::{RenderError, Result};
use eoc_model::memory::{self, Category};

type Pixel = [u8; 4];

/// A picture is not halved when a side has fewer pixels.
const HALVED: usize = 64;

/// What a picture is drawn for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Medium {
    /// What Excel and PowerPoint show.
    #[default]
    Window,
    /// What Word shows. It halves large pictures first.
    DocumentWindow,
    /// A slide that is saved as a picture file.
    PictureFile,
    /// Print and the pictures in a PDF, which are not compared with Office yet.
    Paper,
}

impl Medium {
    pub(super) fn is_window(self) -> bool {
        matches!(self, Self::Window | Self::DocumentWindow)
    }
}

/// Premultiplied pixels, row by row. What is scaled is written over them.
pub(super) struct Source<'a> {
    pub pixels: &'a mut [Pixel],
    pub size: [usize; 2],
}

/// What a curve reads beyond the edge of a picture.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edge {
    Last,
    Mirror,
    Wrap,
    Clear,
}

impl Edge {
    /// None for a place in the clear.
    pub fn index(self, at: i64, length: usize) -> Option<usize> {
        let length = length as i64;
        let index = match self {
            Self::Last => at.clamp(0, length - 1),
            Self::Mirror => {
                let turn = at.rem_euclid(2 * length);
                turn.min(2 * length - 1 - turn)
            }
            Self::Wrap => at.rem_euclid(length),
            Self::Clear if (0..length).contains(&at) => at,
            Self::Clear => return None,
        };
        Some(index as usize)
    }
}

/// The pixels of the source that make one drawn pixel, beginning at the first.
struct Share {
    first: usize,
    weights: Vec<f32>,
}

impl Share {
    fn end(&self) -> usize {
        self.first + self.weights.len()
    }
}

/// Fant's method: a pixel that is used up in part is mixed with its successor.
fn reduced(part: Range<f64>, source: usize, drawn: usize) -> Vec<Share> {
    let step = (part.end - part.start) / drawn as f64;
    let mut at = (part.start as usize).min(source - 1);
    let mut left = 1. - (part.start - at as f64);
    let mut next = || {
        let first = at;
        let mut weights = Vec::new();
        let mut need = step;
        while need > 1e-9 && at < source {
            let part = f64::min(left, need);
            weights.resize(weights.len().max(at - first + 2), 0.);
            weights[at - first] += part * left;
            weights[at - first + 1] += part * (1. - left);
            need -= part;
            left -= part;
            if left <= 1e-9 {
                (at, left) = (at + 1, 1.);
            }
        }
        // Beyond the last pixel it counts again.
        if first + weights.len() > source
            && let Some(beyond) = weights.pop()
            && let Some(last) = weights.last_mut()
        {
            *last += beyond;
        }
        Share {
            first,
            weights: weights.iter().map(|w| (w / step) as f32).collect(),
        }
    };
    (0..drawn).map(|_| next()).collect()
}

/// The area from 0 to `t` under the cubic curve with the parameter -1.
fn area(t: f64) -> f64 {
    let x = t.abs();
    let area = if x < 1. {
        x * (1. + x * x * (x / 4. - 2. / 3.))
    } else if x < 2. {
        x * (4. + x * (-4. + x * (5. / 3. - x / 4.))) - 5. / 6.
    } else {
        0.5
    };
    area.copysign(t)
}

/// The cubic curve with the parameter -0.5.
pub(super) fn curve(t: f64) -> f64 {
    let x = t.abs();
    if x < 1. {
        1. + x * x * (1.5 * x - 2.5)
    } else if x < 2. {
        2. + x * (-4. + x * (2.5 - 0.5 * x))
    } else {
        0.
    }
}

/// The shares under a curve that is as wide as a drawn pixel when shrinking. `part` is what the
/// picture shows. Near a cut the curve reads what is cut off. In a window it is taken at the middle
/// of a source pixel, in a picture file averaged over it.
fn curved(
    part: Range<f64>,
    source: usize,
    drawn: usize,
    edge: Edge,
    window: bool,
) -> Result<Vec<Share>> {
    let step = (part.end - part.start) / drawn as f64;
    let wide = step.max(1.);
    let weight = |off: f64| {
        if window {
            curve(off / wide)
        } else {
            area((off + 0.5) / wide) - area((off - 0.5) / wide)
        }
    };
    let reach = 2. * wide + if window { 0. } else { 0.5 };
    (0..drawn)
        .map(|index| {
            let center = part.start + (index as f64 + 0.5) * step - 0.5;
            let taps = (center - reach).ceil() as i64..=(center + reach).floor() as i64;
            let places = || taps.clone().filter_map(|tap| edge.index(tap, source));
            let first = places().min().ok_or(RenderError::InvalidGeometry)?;
            let last = places().max().unwrap_or(first);
            let mut weights = vec![0f64; last - first + 1];
            let mut sum = 0.;
            for tap in taps.clone() {
                let weight = weight(tap as f64 - center);
                sum += weight;
                if let Some(place) = edge.index(tap, source) {
                    weights[place - first] += weight;
                }
            }
            Ok(Share {
                first,
                weights: weights.iter().map(|w| (w / sum) as f32).collect(),
            })
        })
        .collect()
}

/// These pixels as they are.
fn copied(pixels: Range<usize>) -> Vec<Share> {
    let one = |first| Share {
        first,
        weights: vec![1.],
    };
    pixels.map(one).collect()
}

type Sum = [f32; 4];

fn summed(parts: impl Iterator<Item = (Sum, f32)>) -> Sum {
    let mut sum = [0.; 4];
    for (pixel, share) in parts {
        for (sum, channel) in sum.iter_mut().zip(pixel) {
            *sum += channel * share;
        }
    }
    sum
}

fn clipped(sum: Sum) -> Pixel {
    sum.map(|channel| (channel + 0.5).clamp(0., 255.) as u8)
}

fn opened(pixel: Pixel) -> Sum {
    pixel.map(f32::from)
}

/// No color is stronger than its own coverage.
fn finished(sum: Sum) -> Pixel {
    let [r, g, b, a] = clipped(sum);
    [r.min(a), g.min(a), b.min(a), a]
}

/// The sum of pixels with their shares, clipped and rounded.
fn mixed<'a>(parts: impl Iterator<Item = (&'a Pixel, f32)>) -> Pixel {
    clipped(summed(parts.map(|(pixel, share)| (opened(*pixel), share))))
}

/// Halves a picture in its own pixels. A pixel is only written when nothing reads it any more.
fn halve(pixels: &mut [Pixel], [width, height]: [usize; 2], small: [usize; 2]) {
    let across = reduced(0. ..width as f64, width, small[0]);
    let down = reduced(0. ..height as f64, height, small[1]);
    let mut out = 0;
    for row in &down {
        for column in &across {
            let lines = row.weights.iter().enumerate().flat_map(|(y, high)| {
                let start = (row.first + y) * width + column.first;
                let line = &pixels[start..start + column.weights.len()];
                line.iter()
                    .zip(column.weights.iter().map(move |wide| wide * high))
            });
            pixels[out] = mixed(lines);
            out += 1;
        }
    }
}

/// Runs across into `room`, which holds the last `deep` rows, then down. `needed` comes from
/// `windows`. `draw` takes each finished pixel in reading order.
fn run(
    source: &[Pixel],
    width: usize,
    [across, down]: [&[Share]; 2],
    (needed, deep): (&[usize], usize),
    room: &mut [Pixel],
    mut draw: impl FnMut(Pixel),
) {
    let wide = across.len();
    let mut ready = 0;
    for (row, &first) in down.iter().zip(needed) {
        for y in ready.max(first)..row.end() {
            let line = &source[y * width..(y + 1) * width];
            let start = y % deep * wide;
            for (out, share) in room[start..start + wide].iter_mut().zip(across) {
                let pixels = &line[share.first..share.end()];
                *out = mixed(pixels.iter().zip(share.weights.iter().copied()));
            }
        }
        ready = ready.max(row.end());
        for x in 0..wide {
            let column = (row.first..row.end()).map(|y| &room[y % deep * wide + x]);
            let parts = column.zip(row.weights.iter().copied());
            draw(finished(summed(
                parts.map(|(pixel, share)| (opened(*pixel), share)),
            )));
        }
    }
}

/// How a sum waits between the runs, and how it comes back.
type Held<T> = (fn(Sum) -> T, fn(T) -> Sum);

/// Runs down into `line`, one place for each source column, then across.
fn run_down<T: Copy>(
    source: &[Pixel],
    [across, down]: [&[Share]; 2],
    line: &mut [T],
    (kept, given): Held<T>,
    mut draw: impl FnMut(Pixel),
) {
    let width = line.len();
    for row in down {
        for (x, out) in line.iter_mut().enumerate() {
            let column = (row.first..row.end()).map(|y| opened(source[y * width + x]));
            *out = kept(summed(column.zip(row.weights.iter().copied())));
        }
        for share in across {
            let pixels = line[share.first..share.end()]
                .iter()
                .map(|kept| given(*kept));
            draw(finished(summed(pixels.zip(share.weights.iter().copied()))));
        }
    }
}

/// For each row the first source row that it or a later one reads, and the most rows that are
/// needed at once.
fn windows(down: &[Share]) -> (Vec<usize>, usize) {
    let mut first = usize::MAX;
    let mut deep = 1;
    let mut needed: Vec<_> = (down.iter().rev())
        .map(|row| {
            first = first.min(row.first);
            deep = deep.max(row.end() - first);
            first
        })
        .collect();
    needed.reverse();
    (needed, deep)
}

/// Draws the part of a picture on `size` pixels.
pub(super) fn scale(
    source: Source<'_>,
    [columns, rows]: [Range<f64>; 2],
    size: [usize; 2],
    (medium, edge): (Medium, Edge),
    mut draw: impl FnMut(Pixel),
) -> Result<()> {
    let shown = [&columns, &rows].map(|part| part.end - part.start);
    let mut small = source.size;
    let large = |small: [usize; 2]| {
        let large = [0, 1].map(|i| {
            let left = shown[i] * small[i] as f64 / source.size[i] as f64;
            left >= (2 * size[i]) as f64
        });
        match medium {
            Medium::Window => false,
            Medium::DocumentWindow => large[0] || large[1],
            Medium::PictureFile | Medium::Paper => large[0] && large[1],
        }
    };
    while small.iter().all(|&side| side >= HALVED) && large(small) {
        small = small.map(|side| side.div_ceil(2));
    }
    if small != source.size {
        halve(source.pixels, source.size, small);
    }
    let parts = [(columns, 0), (rows, 1)].map(|(part, axis)| {
        let share = small[axis] as f64 / source.size[axis] as f64;
        part.start * share..part.end * share
    });
    if (0..2)
        .all(|i| parts[i].start.fract() == 0. && parts[i].end - parts[i].start == size[i] as f64)
    {
        let [across, down] = [0, 1].map(|axis| {
            let first = parts[axis].start as usize;
            copied(first..first + size[axis])
        });
        return finish(source.pixels, small, [across, down], draw);
    }
    let window = medium.is_window();
    let steps = [0, 1].map(|i| (parts[i].end - parts[i].start) / size[i] as f64);
    let [columns, rows] = parts;
    let across = curved(columns, small[0], size[0], edge, window)?;
    let down = curved(rows, small[1], size[1], edge, window)?;
    // A window begins with the direction that shrinks more.
    if !window || steps[0] > steps[1] && steps[0] > 1. {
        return finish(source.pixels, small, [across, down], draw);
    }
    let sides = [across.as_slice(), down.as_slice()];
    let (pixels, free) = source.pixels.split_at_mut(small[0] * small[1]);
    if steps.iter().all(|&step| step <= 1.) {
        // Nothing is clipped between the runs when both directions grow.
        let bytes = small[0] * size_of::<Sum>();
        let _room = memory::reserve(Category::Scratch, bytes as u64)?;
        let mut line = vec![[0.; 4]; small[0]];
        run_down(pixels, sides, &mut line, (|sum| sum, |sum| sum), &mut draw);
    } else if let Some(line) = free.get_mut(..small[0]) {
        run_down(pixels, sides, line, (clipped, opened), draw);
    } else {
        let bytes = small[0] * size_of::<Pixel>();
        let _room = memory::reserve(Category::Scratch, bytes as u64)?;
        let mut line = vec![[0; 4]; small[0]];
        run_down(pixels, sides, &mut line, (clipped, opened), draw);
    }
    Ok(())
}

/// Runs over the picture at the beginning of `pixels`. What is free behind it holds the rows
/// between the two runs.
fn finish(
    pixels: &mut [Pixel],
    size: [usize; 2],
    [across, down]: [Vec<Share>; 2],
    draw: impl FnMut(Pixel),
) -> Result<()> {
    let (needed, deep) = windows(&down);
    let length = deep * across.len();
    let rows = (needed.as_slice(), deep);
    let (pixels, free) = pixels.split_at_mut(size[0] * size[1]);
    let sides = [across.as_slice(), down.as_slice()];
    if let Some(room) = free.get_mut(..length) {
        run(pixels, size[0], sides, rows, room, draw);
    } else {
        let _room = memory::reserve(Category::Scratch, (length * size_of::<Pixel>()) as u64)?;
        let mut room = vec![[0; 4]; length];
        run(pixels, size[0], sides, rows, &mut room, draw);
    }
    Ok(())
}

/// Shrinks each direction in which the part is larger than `size`, and cuts out the other. Gives
/// the place of the part in the pixels that are left, and their number.
pub(super) fn shrink(
    source: Source<'_>,
    parts: [Range<f64>; 2],
    size: [usize; 2],
    draw: impl FnMut(Pixel),
) -> Result<[(Range<f64>, usize); 2]> {
    let [(across, x), (down, y)] = [0, 1].map(|axis| {
        let (part, side) = (parts[axis].clone(), source.size[axis]);
        if part.end - part.start > size[axis] as f64 {
            let place = (0. ..size[axis] as f64, size[axis]);
            return (reduced(part, side, size[axis]), place);
        }
        let first = (part.start as usize).min(side - 1);
        let last = (part.end.ceil() as usize).clamp(first + 1, side);
        let place = part.start - first as f64..part.end - first as f64;
        (copied(first..last), (place, last - first))
    });
    finish(source.pixels, source.size, [across, down], draw)?;
    Ok([x, y])
}

#[cfg(test)]
mod tests;
