use eoc_model::{
    AnimationDirection, AnimationEffect, AnimationEnd, SlideAnimation, SlideRect, SlideSize,
};

use super::{Cue, steps::Stamp};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub visible: bool,
    pub opacity: f64,
    pub scale: f64,
    pub offset_emu: [f64; 2],
    /// Fractions of the frame in left, top, right, bottom order.
    pub clip: [f64; 4],
}

/// The instant of a change, and the effect that made it among all that act at that instant.
pub(super) type Change = (Stamp, usize);

/// One value per animated property. A later effect replaces the value of the same property.
pub(super) struct Mix {
    before: Option<bool>,
    visible: Option<bool>,
    changed: Change,
    /// The position of the effect that is being applied.
    pub(super) turn: usize,
    fade: f64,
    blink: bool,
    zoom: f64,
    grow: f64,
    travel: [f64; 2],
    path: [f64; 2],
    clip: [f64; 4],
}

impl Default for Mix {
    fn default() -> Self {
        Self {
            before: None,
            visible: None,
            changed: ((0, 0, 0), 0),
            turn: 0,
            fade: 1.,
            blink: false,
            zoom: 1.,
            grow: 1.,
            travel: [0.; 2],
            path: [0.; 2],
            clip: [0., 0., 1., 1.],
        }
    }
}

fn ease(t: f64, a: f64, b: f64) -> f64 {
    let speed = 1. / (1. - 0.5 * (a + b));
    if t < a {
        0.5 * speed * t * t / a
    } else if 1. - t < b {
        1. - 0.5 * speed * (1. - t) * (1. - t) / b
    } else {
        speed * (t - 0.5 * a)
    }
}

pub(super) fn progress(item: &SlideAnimation, elapsed: u64, finish: bool) -> (f64, bool) {
    let active = item.active_ms();
    let done = finish || active.is_some_and(|span| elapsed >= span);
    let period = u64::from(item.duration_ms) * if item.auto_reverse { 2 } else { 1 };
    let mut t = if done || period == 0 {
        let part = match (active, item.repeat_for_ms.map(u64::from)) {
            (Some(span), Some(limit)) if span == limit && period != 0 => {
                (limit % period) as f64 / period as f64
            }
            _ => item.repeat.unwrap_or(1.).fract(),
        };
        if part == 0. { 1. } else { part }
    } else {
        (elapsed % period) as f64 / period as f64
    };
    if item.auto_reverse {
        t = 2. * t.min(1. - t)
    }
    (
        ease(t, item.accelerate, item.decelerate).clamp(0., 1.),
        done,
    )
}

fn direction(d: Option<AnimationDirection>) -> [f64; 2] {
    use AnimationDirection::*;
    match d.unwrap_or(Up) {
        Up => [0., -1.],
        Down => [0., 1.],
        Left => [-1., 0.],
        Right => [1., 0.],
        UpLeft => [-1., -1.],
        UpRight => [1., -1.],
        DownLeft => [-1., 1.],
        DownRight => [1., 1.],
    }
}

impl Mix {
    /// Content is hidden from the start when its first visibility change is an entrance.
    pub(super) fn prepare(&mut self, effect: &AnimationEffect) {
        if self.before.is_none() && (effect.entrance() || effect.exit()) {
            self.before = Some(effect.exit());
        }
    }

    pub(super) fn show(&mut self, visible: bool, stamp: Stamp) {
        if stamp >= self.changed.0 {
            self.visible = Some(visible);
            self.changed = (stamp, self.turn);
        }
    }

    /// Whether the content starts visible, and the last change of that.
    pub(super) fn visibility(&self) -> (bool, Option<(Change, bool)>) {
        let last = self.visible.map(|visible| (self.changed, visible));
        (self.before.unwrap_or(true), last)
    }

    pub(super) fn pose(self) -> Pose {
        Pose {
            visible: self.visible.or(self.before).unwrap_or(true),
            opacity: if self.blink { 0. } else { self.fade },
            scale: self.zoom * self.grow,
            offset_emu: std::array::from_fn(|axis| self.travel[axis] + self.path[axis]),
            clip: self.clip,
        }
    }

    pub(super) fn apply(
        &mut self,
        item: &SlideAnimation,
        cue: &Cue,
        (bounds, size): (SlideRect, SlideSize),
        (t, done): (f64, bool),
        [begin, end]: [Stamp; 2],
    ) {
        use AnimationEffect::*;
        let entering = item.effect.entrance();
        if entering {
            self.show(true, begin);
        }
        let gone = item.effect.exit() && done && t == 1.;
        // A finished exit only hides, so that a later entrance starts from the original pose.
        let extent = if entering {
            t
        } else if gone {
            1.
        } else {
            1. - t
        };
        let [x, y] = direction(item.direction);
        match item.effect {
            Appear | Media(_) => {}
            Disappear => self.show(false, begin),
            FadeIn | FadeOut => self.fade = extent,
            WipeIn | WipeOut => {
                self.clip = if (entering && x > 0.) || (!entering && x < 0.) {
                    [0., 0., extent, 1.]
                } else if x != 0. {
                    [1. - extent, 0., 1., 1.]
                } else if (entering && y > 0.) || (!entering && y < 0.) {
                    [0., 0., 1., extent]
                } else {
                    [0., 1. - extent, 1., 1.]
                };
            }
            FlyIn | FlyOut | FloatIn | FloatOut => {
                let float = matches!(item.effect, FloatIn | FloatOut);
                if float {
                    self.fade = extent;
                }
                let page = [size.width_emu as f64, size.height_emu as f64];
                let xy = [bounds.left_emu as f64, bounds.top_emu as f64];
                let wh = [bounds.width_emu as f64, bounds.height_emu as f64];
                for (axis, dir) in [x, y].into_iter().enumerate() {
                    let sign = if entering { -dir } else { dir };
                    let delta = if dir == 0. {
                        0.
                    } else if float {
                        0.1 * page[axis] * sign
                    } else if sign > 0. {
                        (page[axis] - xy[axis]).max(0.)
                    } else {
                        -(xy[axis] + wh[axis]).max(0.)
                    };
                    self.travel[axis] = delta * (1. - extent);
                }
            }
            ZoomIn | ZoomOut => self.zoom = extent,
            GrowShrink => self.grow *= 1. + 0.5 * t,
            Blink => self.blink = !done && t <= 0.5,
            Path(_) => {
                if let Some(path) = &cue.motion {
                    self.path = path.position(t);
                }
            }
        }
        if done && item.exit == AnimationEnd::Hide || gone && item.effect != Disappear {
            self.show(false, end);
        }
    }
}

impl Pose {
    pub(crate) fn initial(hidden: bool) -> Self {
        Self {
            visible: !hidden,
            opacity: 1.,
            scale: 1.,
            offset_emu: [0., 0.],
            clip: [0., 0., 1., 1.],
        }
    }

    /// Like `unproject`, but only a partial clip limits the result.
    /// Members of an unclipped group can move outside its resting bounds.
    pub(crate) fn reach(&self, bounds: SlideRect, point: [f64; 2]) -> Option<[f64; 2]> {
        if self.clip == [0., 0., 1., 1.] {
            self.locate(bounds, point)
        } else {
            self.unproject(bounds, point)
        }
    }

    fn locate(&self, bounds: SlideRect, point: [f64; 2]) -> Option<[f64; 2]> {
        if !self.visible || self.opacity <= 0. || self.scale <= 0. {
            return None;
        }
        let low = [bounds.left_emu as f64, bounds.top_emu as f64];
        let span = [bounds.width_emu as f64, bounds.height_emu as f64];
        let mut projected = [0., 0.];
        for axis in 0..2 {
            let center = low[axis] + 0.5 * span[axis];
            let value = (point[axis] - self.offset_emu[axis] - center) / self.scale + center;
            if !value.is_finite() {
                return None;
            }
            projected[axis] = value;
        }
        Some(projected)
    }

    /// Converts a current slide point to the object's original coordinate system.
    pub fn unproject(&self, bounds: SlideRect, point: [f64; 2]) -> Option<[f64; 2]> {
        let low = [bounds.left_emu as f64, bounds.top_emu as f64];
        let span = [bounds.width_emu as f64, bounds.height_emu as f64];
        self.locate(bounds, point).filter(|at| {
            (0..2).all(|axis| {
                (low[axis] + self.clip[axis] * span[axis]
                    ..low[axis] + self.clip[2 + axis] * span[axis])
                    .contains(&at[axis])
            })
        })
    }
}
