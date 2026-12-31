use eoc_model::{
    AnimationDirection, AnimationEffect, AnimationEnd, SlideAnimation, SlideRect, SlideSize,
};

use super::{Cue, one_span};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub visible: bool,
    pub opacity: f64,
    pub scale: f64,
    pub offset_emu: [f64; 2],
    /// Fractions of the frame in left, top, right, bottom order.
    pub clip: [f64; 4],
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
    let done = finish || one_span(item).is_some_and(|span| elapsed >= span);
    let period = u64::from(item.duration_ms) * if item.auto_reverse { 2 } else { 1 };
    let mut t = if done || period == 0 {
        let part = item.repeat.unwrap_or(1.).fract();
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

    pub(super) fn apply(
        &mut self,
        item: &SlideAnimation,
        cue: &Cue,
        size: SlideSize,
        t: f64,
        end: bool,
    ) {
        use AnimationEffect::*;
        let entering = item.effect.entrance();
        if entering {
            self.visible = true;
        }
        let extent = if entering { t } else { 1. - t };
        let [x, y] = direction(item.direction);
        match item.effect {
            Appear => {}
            Disappear => self.visible = false,
            FadeIn | FadeOut => self.opacity = extent,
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
                    self.opacity = extent;
                }
                let page = [size.width_emu as f64, size.height_emu as f64];
                let xy = [cue.bounds.left_emu as f64, cue.bounds.top_emu as f64];
                let wh = [cue.bounds.width_emu as f64, cue.bounds.height_emu as f64];
                for (axis, dir) in [x, y].into_iter().enumerate() {
                    if dir == 0. {
                        continue;
                    }
                    let sign = if entering { -dir } else { dir };
                    let delta = if float {
                        0.1 * page[axis] * sign
                    } else if sign > 0. {
                        (page[axis] - xy[axis]).max(0.)
                    } else {
                        -(xy[axis] + wh[axis]).max(0.)
                    };
                    self.offset_emu[axis] += delta * (1. - extent);
                }
            }
            ZoomIn | ZoomOut => self.scale = extent,
            GrowShrink => self.scale = 1. + 0.5 * t,
            Blink => self.opacity = if (0.25..0.75).contains(&t) { 0. } else { 1. },
            Path(_) => {
                if let Some(path) = &cue.motion {
                    let delta = path.position(t);
                    self.offset_emu[0] += delta[0];
                    self.offset_emu[1] += delta[1];
                }
            }
        }
        if end && (item.exit == AnimationEnd::Hide || item.effect.exit() && t == 1.) {
            self.visible = false;
        }
    }

    /// Converts a current slide point to the object's original coordinate system.
    pub fn unproject(&self, bounds: SlideRect, point: [f64; 2]) -> Option<[f64; 2]> {
        if !self.visible || self.opacity <= 0. || self.scale <= 0. {
            return None;
        }
        let low = [bounds.left_emu as f64, bounds.top_emu as f64];
        let span = [bounds.width_emu as f64, bounds.height_emu as f64];
        let mut projected = [0., 0.];
        for axis in 0..2 {
            let center = low[axis] + 0.5 * span[axis];
            let value = (point[axis] - self.offset_emu[axis] - center) / self.scale + center;
            if !value.is_finite()
                || value < low[axis] + self.clip[axis] * span[axis]
                || value >= low[axis] + self.clip[2 + axis] * span[axis]
            {
                return None;
            }
            projected[axis] = value;
        }
        Some(projected)
    }
}
