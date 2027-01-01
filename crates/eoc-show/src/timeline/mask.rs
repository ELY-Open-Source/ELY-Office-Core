//! Soft masks of filters, measured on films that PowerPoint 16.0.20625 rendered.
use eoc_model::{AnimationDirection, RevealPattern};

/// The width of the soft edge as a share of the way that it travels.
const EDGE: f64 = 1. / 7.;
/// Steps of the noise along each side of the object.
const GRAINS: u32 = 256;
/// Bands of blinds, and fields of a checkerboard in each direction.
const BANDS: f64 = 6.;
const STAIRS: f64 = 16.;

/// How much of an object shows while a filter uncovers or covers it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mask {
    pub pattern: RevealPattern,
    pub entering: bool,
    /// From 0 to 1.
    pub progress: f64,
}

fn grain(column: u32, row: u32) -> f64 {
    let mut state = (row * GRAINS + column).wrapping_add(0x9e37_79b9);
    state = (state ^ (state >> 16)).wrapping_mul(0x7feb_352d);
    state = (state ^ (state >> 15)).wrapping_mul(0x846c_a68b);
    f64::from(state ^ (state >> 16)) / f64::from(u32::MAX)
}

/// The two grains around a position, and the share of the second one.
fn between(at: f64) -> (u32, u32, f64) {
    let at = (at * f64::from(GRAINS) - 0.5).clamp(0., f64::from(GRAINS - 1));
    let first = at.floor();
    let second = (first as u32 + 1).min(GRAINS - 1);
    (first as u32, second, at - first)
}

fn bars(at: f64) -> f64 {
    let (a, b, share) = between(at);
    grain(a, 0) * (1. - share) + grain(b, 0) * share
}

fn specks([x, y]: [f64; 2]) -> f64 {
    let (left, right, across) = between(x);
    let (top, bottom, down) = between(y);
    let row = |row| grain(left, row) * (1. - across) + grain(right, row) * across;
    row(top) * (1. - down) + row(bottom) * down
}

/// Clockwise from the top, as a share of the full circle.
fn angle([x, y]: [f64; 2]) -> f64 {
    ((x - 0.5).atan2(0.5 - y) / std::f64::consts::TAU).rem_euclid(1.)
}

/// When a position shows, from 0 for the first to 1 for the last.
fn order(pattern: RevealPattern, at: [f64; 2]) -> f64 {
    use AnimationDirection as Side;
    use RevealPattern::*;
    let [x, y] = at;
    let [across, down] = at.map(|v| (2. * v - 1.).abs());
    let from_middle = |out: bool, distance: f64| if out { distance } else { 1. - distance };
    match pattern {
        Wipe(Side::Left) => x,
        Wipe(Side::Right) => 1. - x,
        Wipe(Side::Down) => 1. - y,
        Wipe(_) => y,
        Barn { vertical, out } => from_middle(out, if vertical { across } else { down }),
        Blinds { vertical } => (BANDS * if vertical { x } else { y }).fract(),
        Box { out } => from_middle(out, across.max(down)),
        Checkerboard { down } => {
            let (along, other) = if down { (y, x) } else { (x, y) };
            let odd = (BANDS * other).floor().rem_euclid(2.);
            (BANDS * along + 0.5 * odd).fract()
        }
        Circle { out } => from_middle(out, across.hypot(down) / std::f64::consts::SQRT_2),
        Diamond { out } => from_middle(out, (across + down) / 2.),
        Dissolve => specks(at),
        Plus { out } => from_middle(out, across.min(down)),
        RandomBars { vertical } => bars(if vertical { x } else { y }),
        Strips(corner) => {
            let stair = |v: f64| (STAIRS * v).floor().min(STAIRS - 1.);
            let left = matches!(corner, Side::DownLeft | Side::UpLeft);
            let up = matches!(corner, Side::UpLeft | Side::UpRight);
            let column = stair(if left { 1. - x } else { x });
            let row = stair(if up { 1. - y } else { y });
            (column + row) / (2. * (STAIRS - 1.))
        }
        Wedge => {
            let turn = angle(at);
            2. * turn.min(1. - turn)
        }
        Wheel { spokes } => (angle(at) * f64::from(spokes)).fract(),
    }
}

impl Mask {
    /// None when nothing is covered.
    pub(super) fn new(pattern: RevealPattern, entering: bool, progress: f64) -> Option<Self> {
        let whole = if entering {
            progress >= 1.
        } else {
            progress <= 0.
        };
        (!whole).then_some(Self {
            pattern,
            entering,
            progress,
        })
    }

    pub(crate) fn valid(&self) -> bool {
        (0.0..=1.0).contains(&self.progress)
    }

    /// Whether it covers the whole object.
    pub(crate) fn covers(&self) -> bool {
        if self.entering {
            self.progress <= 0.
        } else {
            self.progress >= 1.
        }
    }

    /// Patterns that PowerPoint keeps as pictures leave in the reverse of the order they came in.
    fn reversed(&self) -> bool {
        use RevealPattern::*;
        !self.entering
            && matches!(
                self.pattern,
                Blinds { .. } | Checkerboard { .. } | Dissolve | RandomBars { .. } | Strips(_)
            )
    }

    /// The share that shows of a position, given in fractions of the painted area. What hangs
    /// over its edge shows like the edge.
    pub fn share(&self, at: [f64; 2]) -> f64 {
        let at = at.map(|v| v.clamp(0., 1. - f64::EPSILON));
        let back = self.reversed();
        let t = if back {
            1. - self.progress
        } else {
            self.progress
        };
        let passed = (t * (1. + EDGE) - order(self.pattern, at)) / EDGE;
        let passed = passed.clamp(0., 1.);
        if self.entering || back {
            passed
        } else {
            1. - passed
        }
    }
}
