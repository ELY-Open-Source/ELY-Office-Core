//! Page transitions as PowerPoint 16.0.20625 plays them, measured on films that it rendered.
use eoc_model::{AnimationDirection, PageMove, RevealPattern, TransitionEffect};

use crate::simd::Kernels;

const CANCEL_BATCH: usize = 4096;
const BLACK: [u8; 4] = [0, 0, 0, 255];
/// The weight of a page that shows alone.
const WHOLE: u32 = 1 << 12;
/// Positions and orders of a pattern run from 0 to this.
const SPAN: u32 = 1 << 16;
/// How far a page has come over its way at every twentieth of the time.
const COVER: [f64; 21] = [
    0., 0., 0., 0.001, 0.022, 0.049, 0.085, 0.139, 0.228, 0.359, 0.512, 0.668, 0.794, 0.879, 0.929,
    0.956, 0.976, 0.989, 0.995, 0.999, 1.,
];
const UNCOVER: [f64; 21] = [
    0., 0., 0.005, 0.018, 0.037, 0.065, 0.1, 0.155, 0.243, 0.368, 0.515, 0.662, 0.787, 0.87, 0.924,
    0.954, 0.976, 0.993, 1., 1., 1.,
];
const COVER_CORNER: [f64; 21] = [
    0., 0.01, 0.077, 0.173, 0.29, 0.415, 0.545, 0.663, 0.765, 0.837, 0.884, 0.912, 0.939, 0.958,
    0.972, 0.984, 0.991, 0.994, 0.997, 1., 1.,
];
const UNCOVER_CORNER: [f64; 21] = [
    0., 0.005, 0.036, 0.091, 0.234, 0.504, 0.759, 0.89, 0.955, 0.99, 1., 1., 1., 1., 1., 1., 1.,
    1., 1., 1., 1.,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub(crate) enum Motion {
    Old,
    New,
    Black,
    Mix,
    Dim,
    Light,
    Push,
    Cover,
    Uncover,
    Reveal,
}

/// The value of a position that the order of a pattern is built from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub(crate) enum Order {
    Across,
    Down,
    FromMiddle,
    FromLine,
    Both,
    Round,
    Rhombus,
    Nearest,
    Farthest,
    Turn,
    Wedge,
    Columns,
    Rows,
    Cells,
}

/// One moment of a transition between two finished pages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Passage {
    effect: TransitionEffect,
    /// From 0 to 1.
    at: f64,
}

/// One moment in whole numbers, which the CPU painter and the shader read alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Steps {
    pub motion: Motion,
    /// The share of the second page or of a dimmed one, up to `WHOLE`.
    pub weight: u32,
    /// Where a moving page is read, relative to the pixel: the old one, then the new one.
    pub shift: [[i32; 2]; 2],
    pub order: Order,
    /// Bit 0 reads columns from the right, bit 1 rows from below, and bit 2 reverses the order.
    pub flip: u32,
    /// How far the order has passed, and the width of its soft edge.
    pub sweep: [u32; 2],
    pub spokes: u32,
    /// Both sides of the page as shares of its diagonal, in 32768ths.
    pub sides: [u32; 2],
}

/// Mixes premultiplied pixels as `a` to `b` at `at` of `total`, rounded once.
pub fn blend(a: [u8; 4], b: [u8; 4], at: u64, total: u64) -> [u8; 4] {
    std::array::from_fn(|i| {
        ((u64::from(a[i]) * (total - at) + u64::from(b[i]) * at + total / 2) / total) as u8
    })
}

fn mixed(a: [u8; 4], b: [u8; 4], weight: u32) -> [u8; 4] {
    blend(a, b, weight.into(), WHOLE.into())
}

/// A stable permutation makes noise independent of frame cadence and playback order.
fn grain(index: u32) -> u32 {
    let mut state = index.wrapping_add(0x9e37_79b9);
    state = (state ^ (state >> 16)).wrapping_mul(0x7feb_352d);
    state = (state ^ (state >> 15)).wrapping_mul(0x846c_a68b);
    (state ^ (state >> 16)) >> 16
}

/// Half a cosine wave from 0 to `WHOLE`, in whole numbers that a shader repeats exactly.
fn smooth(value: u32) -> u32 {
    let low = value.min(WHOLE - value);
    let square = low * low;
    let rise = ((5 * square) >> 4) * (WHOLE / 2) / ((WHOLE * WHOLE + square) >> 4);
    if value > WHOLE / 2 {
        WHOLE - rise
    } else {
        rise
    }
}

fn root(value: u32) -> u32 {
    let mut result = 0;
    for bit in (0..16).rev() {
        let next = result | 1 << bit;
        if next * next <= value {
            result = next;
        }
    }
    result
}

/// Clockwise from the top in 65536ths of a circle, for a page drawn as a square.
fn turn(x: u32, y: u32) -> u32 {
    let middle = SPAN / 2;
    let (across, down) = (x.abs_diff(middle), y.abs_diff(middle));
    let ratio = across.min(down) * 32768 / across.max(down).max(1);
    let part = (ratio * (8192 + ((2847 * (32768 - ratio)) >> 15))) >> 15;
    let from_axis = if across <= down { part } else { 16384 - part };
    let angle = match (x >= middle, y <= middle) {
        (true, true) => from_axis,
        (true, false) => 32768 - from_axis,
        (false, false) => 32768 + from_axis,
        (false, true) => 65536 - from_axis,
    };
    angle & 0xffff
}

fn curve(points: &[f64; 21], at: f64) -> f64 {
    let place = at * 20.;
    let first = (place as usize).min(19);
    points[first] + (points[first + 1] - points[first]) * (place - first as f64)
}

fn unit(direction: AnimationDirection) -> [i32; 2] {
    use AnimationDirection::*;
    match direction {
        Left => [-1, 0],
        Right => [1, 0],
        Up => [0, -1],
        Down => [0, 1],
        UpLeft => [-1, -1],
        UpRight => [1, -1],
        DownLeft => [-1, 1],
        DownRight => [1, 1],
    }
}

/// The order of a pattern with its flips, and how many edge widths fit into its way.
fn shape(pattern: RevealPattern) -> (Order, u32, u32) {
    use AnimationDirection::*;
    use RevealPattern::*;
    let inward = |out: bool| if out { 0 } else { 4 };
    match pattern {
        Wipe(Left) => (Order::Across, 0, 1),
        Wipe(Right) => (Order::Across, 1, 1),
        Wipe(Down) => (Order::Down, 2, 1),
        Wipe(_) => (Order::Down, 0, 1),
        Barn { vertical, out } => {
            let order = if vertical {
                Order::FromMiddle
            } else {
                Order::FromLine
            };
            (order, inward(out), 1)
        }
        Strips(corner) => {
            let left = matches!(corner, DownLeft | UpLeft);
            let up = matches!(corner, UpLeft | UpRight);
            (Order::Both, u32::from(left) + 2 * u32::from(up), 1)
        }
        Circle { out } => (Order::Round, inward(out), 3),
        Diamond { out } => (Order::Rhombus, inward(out), 3),
        Plus { out } => (Order::Nearest, inward(out), 3),
        // The edge of a box is hard.
        Box { out } => (Order::Farthest, inward(out), 1024),
        Wedge => (Order::Wedge, 0, 3),
        Wheel { .. } => (Order::Turn, 0, 9),
        RandomBars { vertical: true } => (Order::Columns, 0, 1),
        RandomBars { vertical: false } => (Order::Rows, 0, 1),
        Dissolve | Blinds { .. } | Checkerboard { .. } => (Order::Cells, 0, 7),
    }
}

impl Steps {
    /// When a pixel shows the new page, from 0 for the first to 65535 for the last.
    fn order(&self, [x, y]: [u32; 2], [width, height]: [u32; 2]) -> u32 {
        // Textures are small enough for the shader to do without the wider numbers.
        let middle = |at: u32, size: u32| {
            ((2 * u64::from(at) + 1) * u64::from(SPAN / 2) / u64::from(size)) as u32
        };
        let flipped = |value: u32, bit: u32| {
            if self.flip & bit == 0 {
                value
            } else {
                SPAN - 1 - value
            }
        };
        let (x, y) = (middle(x, width), middle(y, height));
        let (u, v) = (flipped(x, 1), flipped(y, 2));
        let a = (2 * x).abs_diff(SPAN).min(SPAN - 1);
        let b = (2 * y).abs_diff(SPAN).min(SPAN - 1);
        let value = match self.order {
            Order::Across => u,
            Order::Down => v,
            Order::FromMiddle => a,
            Order::FromLine => b,
            Order::Both => (u + v) / 2,
            Order::Round => {
                let [across, down] = [(a * self.sides[0]) >> 16, (b * self.sides[1]) >> 16];
                2 * root(across * across + down * down)
            }
            Order::Rhombus => (a + b) / 2,
            Order::Nearest => a.min(b),
            Order::Farthest => a.max(b),
            Order::Turn => (turn(x, y) * self.spokes) & 0xffff,
            Order::Wedge => {
                let angle = turn(x, y);
                2 * angle.min(SPAN - angle)
            }
            Order::Columns => grain(x * 480 / SPAN),
            Order::Rows => grain(y * 270 / SPAN),
            Order::Cells => grain((y * 42 / SPAN) * 54 + x * 54 / SPAN),
        };
        flipped(value.min(SPAN - 1), 4)
    }

    fn weight(&self, at: [u32; 2], size: [u32; 2]) -> u32 {
        let [sweep, edge] = self.sweep;
        let passed = sweep.saturating_sub(self.order(at, size)).min(edge);
        smooth(passed * WHOLE / edge)
    }
}

impl Passage {
    /// `None` for Morph, which moves objects instead of pages, and for unknown effects.
    pub fn new(effect: TransitionEffect, elapsed_ms: u32, duration_ms: u32) -> Option<Self> {
        if matches!(
            effect,
            TransitionEffect::Morph(_) | TransitionEffect::Unknown
        ) {
            return None;
        }
        let at = if elapsed_ms >= duration_ms {
            1.
        } else {
            f64::from(elapsed_ms) / f64::from(duration_ms)
        };
        Some(Self {
            effect: effect.parts(),
            at,
        })
    }

    pub(crate) fn steps(&self, [width, height]: [u32; 2]) -> Steps {
        use TransitionEffect as Effect;
        let at = self.at;
        let diagonal = f64::from(width).hypot(f64::from(height));
        let mut steps = Steps {
            motion: Motion::Old,
            weight: 0,
            shift: [[0; 2]; 2],
            order: Order::Across,
            flip: 0,
            sweep: [0, 1],
            spokes: 1,
            sides: [width, height].map(|side| (f64::from(side) / diagonal * 32768.) as u32),
        };
        if at >= 1. || self.effect == Effect::None {
            steps.motion = Motion::New;
            return steps;
        }
        if at <= 0. {
            return steps;
        }
        let eased = |share: f64| smooth((share * f64::from(WHOLE)).round() as u32);
        match self.effect {
            Effect::FadeThroughBlack => {
                steps.motion = if at <= 0.5 {
                    Motion::Dim
                } else {
                    Motion::Light
                };
                steps.weight = eased((1. - 2. * at).abs());
            }
            Effect::CutThroughBlack if at >= 0.5 => steps.motion = Motion::Black,
            Effect::CutThroughBlack => {}
            Effect::Move(kind, direction) => {
                let way = unit(direction);
                let corner = way[0] != 0 && way[1] != 0;
                let passed = match (kind, corner) {
                    (PageMove::Push, _) if at < 0.5 => 2. * at * at,
                    (PageMove::Push, _) => 1. - 2. * (1. - at) * (1. - at),
                    (PageMove::Cover, true) => curve(&COVER_CORNER, at),
                    (PageMove::Uncover, true) => curve(&UNCOVER_CORNER, at),
                    (PageMove::Cover, false) => curve(&COVER, at),
                    (PageMove::Uncover, false) => curve(&UNCOVER, at),
                };
                steps.motion = match kind {
                    PageMove::Push => Motion::Push,
                    PageMove::Cover => Motion::Cover,
                    PageMove::Uncover => Motion::Uncover,
                };
                for (axis, size) in [width, height].into_iter().enumerate() {
                    let moved = (f64::from(size) * passed).round() as i32;
                    steps.shift[0][axis] = -way[axis] * moved;
                    steps.shift[1][axis] = way[axis] * (size as i32 - moved);
                }
            }
            Effect::Reveal(pattern) => {
                let (order, flip, edges) = shape(pattern);
                let edge = SPAN / edges;
                // A box only moves in the half of the time in which it is smaller than the page.
                let at = match pattern {
                    RevealPattern::Box { out: true } => (2. * at - 1.).max(0.),
                    RevealPattern::Box { out: false } => (2. * at).min(1.),
                    _ => at,
                };
                steps.motion = Motion::Reveal;
                (steps.order, steps.flip) = (order, flip);
                steps.sweep = [(f64::from(SPAN + edge) * at).round() as u32, edge];
                if let RevealPattern::Wheel { spokes } = pattern {
                    steps.spokes = spokes;
                }
            }
            _ => {
                steps.motion = Motion::Mix;
                steps.weight = eased(at);
            }
        }
        steps
    }

    /// Appends the mixed page of premultiplied pixels. False means the callback cancelled it.
    pub fn paint(
        &self,
        old: &[[u8; 4]],
        new: &[[u8; 4]],
        width: usize,
        out: &mut Vec<[u8; 4]>,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> bool {
        let count = old.len().min(new.len());
        let size = [width as u32, (count / width) as u32];
        let steps = self.steps(size);
        let first = out.len();
        for i in 0..count {
            if i.is_multiple_of(CANCEL_BATCH) && cancelled() {
                return false;
            }
            out.push(match steps.motion {
                Motion::Old | Motion::Cover => old[i],
                Motion::New | Motion::Uncover => new[i],
                Motion::Black | Motion::Push => BLACK,
                Motion::Mix => mixed(old[i], new[i], steps.weight),
                Motion::Dim => mixed(BLACK, old[i], steps.weight),
                Motion::Light => mixed(BLACK, new[i], steps.weight),
                Motion::Reveal => {
                    let at = [(i % width) as u32, (i / width) as u32];
                    mixed(old[i], new[i], steps.weight(at, size))
                }
            });
        }
        let out = &mut out[first..];
        let slides = match steps.motion {
            Motion::Push => [true, true],
            Motion::Cover => [false, true],
            Motion::Uncover => [true, false],
            _ => [false, false],
        };
        let over = steps.motion != Motion::Push;
        for side in (0..2).filter(|&side| slides[side]) {
            let page = [old, new][side];
            if !slide(page, steps.shift[side], width, over, out, cancelled) {
                return false;
            }
        }
        !cancelled()
    }
}

/// Puts the part of a moved page that is still in view over the picture, or in its place.
fn slide(
    page: &[[u8; 4]],
    [dx, dy]: [i32; 2],
    width: usize,
    over: bool,
    out: &mut [[u8; 4]],
    cancelled: &mut dyn FnMut() -> bool,
) -> bool {
    let kernels = Kernels::active();
    let rows = out.len() / width;
    let seen = |shift: i32, size: usize| {
        let size = size as i32;
        (-shift).clamp(0, size) as usize..(size - shift).clamp(0, size) as usize
    };
    let columns = seen(dx, width);
    for (index, y) in seen(dy, rows).enumerate() {
        if index.is_multiple_of(64) && cancelled() {
            return false;
        }
        if columns.is_empty() {
            break;
        }
        let from = (y as i32 + dy) as usize * width + (columns.start as i32 + dx) as usize;
        let front = &page[from..from + columns.len()];
        let back = &mut out[y * width..][columns.clone()];
        if over {
            kernels.blend(back.as_flattened_mut(), front.as_flattened());
        } else {
            back.copy_from_slice(front);
        }
    }
    true
}
