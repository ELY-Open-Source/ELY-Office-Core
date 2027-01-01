use eoc_model::{
    AnimationDirection, AnimationEffect, AnimationEnd, BehaviorChange, RevealPattern,
    SlideAnimation, SlideRect, SlideSize,
};

use super::{
    Cue, Mask,
    behavior::{Look, Script},
    steps::Stamp,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub visible: bool,
    pub opacity: f64,
    pub scale: f64,
    /// On top of `scale`, along the object's own width and height. Negative values mirror it.
    pub stretch: [f64; 2],
    /// Clockwise degrees around the middle, on top of the object's own rotation.
    pub turn: f64,
    /// The object's own rotation, which gives `stretch` its direction.
    pub tilt: f64,
    /// Moves a point to the right by this share of its distance below the middle.
    pub shear: f64,
    pub offset_emu: [f64; 2],
    /// Covers a part of the object as it rests, before the other values move it.
    pub mask: Option<Mask>,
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
    stretch: [f64; 2],
    turned: f64,
    tilt: f64,
    shear: f64,
    mask: Option<Mask>,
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
            stretch: [1.; 2],
            turned: 0.,
            tilt: 0.,
            shear: 0.,
            mask: None,
        }
    }
}

/// The way covered while the speed rises from nothing to one along half a cosine wave.
fn ramp(t: f64) -> f64 {
    let pi = std::f64::consts::PI;
    0.5 * (t - (pi * t).sin() / pi)
}

/// PowerPoint 16.0.20625 speeds up and slows down along a cosine, measured on films of paths.
/// The shares of both and the full speed between them are those of ECMA-376 Part 1 §19.5.33.
pub(super) fn ease(t: f64, a: f64, b: f64) -> f64 {
    let speed = 1. / (1. - 0.5 * (a + b));
    if t < a {
        speed * a * ramp(t / a)
    } else if 1. - t < b {
        1. - speed * b * ramp((1. - t) / b)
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
        if self.before.is_some() {
            return;
        }
        self.before = match effect {
            // Only a behavior that shows the content can bring it back.
            AnimationEffect::Custom(custom) => {
                custom.behaviors.iter().find_map(|item| match item.change {
                    BehaviorChange::Visible(shown) => Some(!shown),
                    _ => None,
                })
            }
            effect if effect.entrance() || effect.exit() => Some(effect.exit()),
            _ => None,
        };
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
            stretch: self.stretch,
            turn: self.turned,
            tilt: self.tilt,
            shear: self.shear,
            offset_emu: std::array::from_fn(|axis| self.travel[axis] + self.path[axis]),
            mask: self.mask,
        }
    }

    /// Behaviors build on everything that earlier effects left, so its parts are joined first.
    fn perform(
        &mut self,
        script: &Script,
        at_ms: f64,
        area: (SlideRect, SlideSize),
        [begin, end]: [Stamp; 2],
    ) {
        let scale = self.zoom * self.grow;
        let mut look = Look {
            offset_emu: std::array::from_fn(|axis| self.travel[axis] + self.path[axis]),
            stretch: self.stretch.map(|value| value * scale),
            turn: self.turned,
            opacity: self.fade,
            shear: self.shear,
            mask: self.mask,
        };
        if let Some((visible, since)) = script.apply(at_ms, area, &mut look) {
            // A click that moves the effect to its end also limits when this happened.
            let (at, group, local) = begin;
            let stamp = (at.saturating_add(since), group, local.saturating_add(since));
            self.show(visible, stamp.min(end));
        }
        (self.zoom, self.grow) = (1., 1.);
        self.travel = [0.; 2];
        self.path = look.offset_emu;
        self.stretch = look.stretch;
        self.turned = look.turn;
        self.fade = look.opacity;
        self.shear = look.shear;
        self.mask = look.mask;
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
        if let Some(script) = &cue.script {
            // A share of the duration must not miss a whole millisecond by rounding.
            let at_ms = (t * f64::from(item.duration_ms) * 1e6).round() / 1e6;
            self.perform(script, at_ms, (bounds, size), [begin, end]);
            self.tilt = cue.tilt;
            if done && item.exit == AnimationEnd::Hide {
                self.show(false, end);
            }
            return;
        }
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
            Appear | Media(_) | PlayBookmark(_) | Custom(_) => {}
            Disappear => self.show(false, begin),
            FadeIn | FadeOut => self.fade = extent,
            WipeIn | WipeOut => {
                use AnimationDirection::*;
                // The direction is the way the edge runs, so the wipe begins on the other side.
                let edge = match [x, y] {
                    [x, _] if x > 0. => Left,
                    [x, _] if x < 0. => Right,
                    [_, y] if y > 0. => Up,
                    _ => Down,
                };
                let passed = if entering { extent } else { 1. - extent };
                self.mask = Mask::new(RevealPattern::Wipe(edge), entering, passed);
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

fn middle(bounds: SlideRect) -> [f64; 2] {
    [
        bounds.left_emu as f64 + 0.5 * bounds.width_emu as f64,
        bounds.top_emu as f64 + 0.5 * bounds.height_emu as f64,
    ]
}

/// Clockwise on a page whose vertical axis points down.
fn rotated([x, y]: [f64; 2], degrees: f64) -> [f64; 2] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [x * cos - y * sin, x * sin + y * cos]
}

impl Pose {
    pub(crate) fn initial(hidden: bool) -> Self {
        Self {
            visible: !hidden,
            opacity: 1.,
            scale: 1.,
            stretch: [1.; 2],
            turn: 0.,
            tilt: 0.,
            shear: 0.,
            offset_emu: [0., 0.],
            mask: None,
        }
    }

    /// Whether nothing of the object can be seen.
    pub(crate) fn hidden(&self) -> bool {
        !self.visible
            || self.opacity <= 0.
            || self.scale <= 0.
            || self.stretch.contains(&0.)
            || self.mask.is_some_and(|mask| mask.covers())
    }

    /// Whether columns stay columns and rows stay rows.
    pub(crate) fn upright(&self) -> bool {
        self.turn == 0.
            && self.shear == 0.
            && (self.tilt == 0. || self.stretch[0] == self.stretch[1])
    }

    /// Where a point of the resting object is shown.
    pub(crate) fn place(&self, bounds: SlideRect, point: [f64; 2]) -> [f64; 2] {
        let center = middle(bounds);
        let from: [f64; 2] = std::array::from_fn(|axis| point[axis] - center[axis]);
        let sized = |v: [f64; 2]| -> [f64; 2] {
            let [x, y] = std::array::from_fn(|axis| v[axis] * self.scale * self.stretch[axis]);
            [x + self.shear * y, y]
        };
        let shown = if self.upright() {
            sized(from)
        } else {
            rotated(sized(rotated(from, -self.tilt)), self.tilt + self.turn)
        };
        std::array::from_fn(|axis| shown[axis] + center[axis] + self.offset_emu[axis])
    }

    /// Like `unproject`, with the share that the mask leaves of the point. Only a mask limits
    /// the result, as members of a group can move outside its resting bounds.
    pub(crate) fn reach(&self, bounds: SlideRect, point: [f64; 2]) -> Option<([f64; 2], f64)> {
        let at = self.locate(bounds, point)?;
        let share = self.share(bounds, at);
        (share > 0.).then_some((at, share))
    }

    fn share(&self, bounds: SlideRect, [x, y]: [f64; 2]) -> f64 {
        self.mask.map_or(1., |mask| {
            mask.share([
                (x - bounds.left_emu as f64) / bounds.width_emu as f64,
                (y - bounds.top_emu as f64) / bounds.height_emu as f64,
            ])
        })
    }

    fn locate(&self, bounds: SlideRect, point: [f64; 2]) -> Option<[f64; 2]> {
        if self.hidden() {
            return None;
        }
        let center = middle(bounds);
        let from: [f64; 2] =
            std::array::from_fn(|axis| point[axis] - self.offset_emu[axis] - center[axis]);
        let sized = |[x, y]: [f64; 2]| -> [f64; 2] {
            let v = [x - self.shear * y, y];
            std::array::from_fn(|axis| v[axis] / (self.scale * self.stretch[axis]))
        };
        let resting = if self.upright() {
            sized(from)
        } else {
            rotated(sized(rotated(from, -self.tilt - self.turn)), self.tilt)
        };
        let projected: [f64; 2] = std::array::from_fn(|axis| resting[axis] + center[axis]);
        projected
            .into_iter()
            .all(f64::is_finite)
            .then_some(projected)
    }

    /// Converts a current slide point to the object's original coordinate system.
    pub fn unproject(&self, bounds: SlideRect, point: [f64; 2]) -> Option<[f64; 2]> {
        let low = [bounds.left_emu as f64, bounds.top_emu as f64];
        let span = [bounds.width_emu as f64, bounds.height_emu as f64];
        self.reach(bounds, point)
            .map(|(at, _)| at)
            .filter(|at| (0..2).all(|axis| (low[axis]..low[axis] + span[axis]).contains(&at[axis])))
    }
}
