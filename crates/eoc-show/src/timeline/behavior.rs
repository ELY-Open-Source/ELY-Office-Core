//! Plays the behaviors of effects that have no preset, one after the other in file order.
use eoc_model::{
    AnimatedBox, AnimatedProperty, AnimatedState, BEHAVIOR_SCALE, Behavior, BehaviorChange,
    CustomEffect, MotionOrigin, PropertyCourse, SlideRect, SlideSize, TURN_SCALE, VectorPath,
};

use super::motion::Motion;
use super::sample::ease;
use super::{Mask, Result};

/// What an object looks like while behaviors run. Later ones build on what earlier ones left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    pub offset_emu: [f64; 2],
    pub stretch: [f64; 2],
    /// Clockwise degrees on top of the object's own rotation.
    pub turn: f64,
    pub opacity: f64,
    pub shear: f64,
    pub mask: Option<Mask>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            offset_emu: [0.; 2],
            stretch: [1.; 2],
            turn: 0.,
            opacity: 1.,
            shear: 0.,
            mask: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Origin {
    /// The behavior names its own start.
    Given,
    /// The value when the behavior begins.
    Start,
    /// The value at each moment.
    Present,
}

#[derive(Clone)]
enum Course {
    Visible(bool),
    Property(PropertyCourse, Origin),
    Move(Motion),
    /// The other changes need no preparation.
    Plain,
}

#[derive(Clone)]
struct Act {
    behavior: Behavior,
    course: Course,
}

#[derive(Clone)]
pub(super) struct Script {
    acts: Vec<Act>,
}

struct Moment {
    progress: f64,
    /// Since the start of the repetition, from 0 to 1, whatever the pace is.
    passed: f64,
}

fn share(value: u32) -> f64 {
    f64::from(value) / f64::from(BEHAVIOR_SCALE)
}

fn paced(points: &[[u32; 2]], t: f64) -> f64 {
    let next = points
        .partition_point(|point| share(point[0]) <= t)
        .clamp(1, points.len().max(1));
    match (points.get(next - 1), points.get(next)) {
        (Some(&[from, a]), Some(&[to, b])) => {
            let part = ((t - share(from)) / share(to - from)).clamp(0., 1.);
            share(a) + (share(b) - share(a)) * part
        }
        (Some(&[_, a]), None) => share(a),
        _ => t,
    }
}

/// `closing` still counts a behavior at the very moment when it ends.
fn moment(item: &Behavior, at_ms: f64, closing: bool) -> Option<Moment> {
    let local = at_ms - f64::from(item.delay_ms);
    if local < 0. {
        return None;
    }
    let Some(duration) = item.duration_ms.map(f64::from) else {
        return Some(Moment {
            progress: 1.,
            passed: 1.,
        });
    };
    let period = duration * if item.auto_reverse { 2. } else { 1. };
    let count = f64::from(item.repeat) / 1000.;
    let ended = local >= period * count;
    if ended && !item.hold && !(closing && local == period * count) {
        return None;
    }
    let passed = if ended { count } else { local / period };
    let mut t = passed.fract();
    if ended && t == 0. {
        t = 1.;
    }
    if item.auto_reverse {
        t = 2. * t.min(1. - t);
    }
    let eased = ease(t, share(item.accelerate), share(item.decelerate)).clamp(0., 1.);
    Some(Moment {
        progress: paced(&item.pace, eased),
        passed: t,
    })
}

struct Page {
    center: [f64; 2],
    extent: [f64; 2],
    size: [f64; 2],
}

impl Page {
    fn new(bounds: SlideRect, size: SlideSize) -> Self {
        let extent = [bounds.width_emu as f64, bounds.height_emu as f64];
        Self {
            center: [
                bounds.left_emu as f64 + extent[0] / 2.,
                bounds.top_emu as f64 + extent[1] / 2.,
            ],
            extent,
            size: [size.width_emu as f64, size.height_emu as f64],
        }
    }

    fn placed(&self, look: &Look) -> AnimatedBox {
        let center = |axis: usize| (self.center[axis] + look.offset_emu[axis]) / self.size[axis];
        let extent = |axis: usize| self.extent[axis] * look.stretch[axis] / self.size[axis];
        AnimatedBox {
            x: center(0),
            y: center(1),
            width: extent(0),
            height: extent(1),
            angle: look.turn,
        }
    }

    fn put(&self, property: AnimatedProperty, value: f64, look: &mut Look) {
        use AnimatedProperty::*;
        let axis = usize::from(matches!(property, Y | Height));
        match property {
            X | Y => look.offset_emu[axis] = value * self.size[axis] - self.center[axis],
            // A line has no extent across its direction, so nothing there can grow.
            Width | Height if self.extent[axis] > 0. => {
                look.stretch[axis] = value * self.size[axis] / self.extent[axis];
            }
            Width | Height => {}
            Angle => look.turn = value,
            Opacity => look.opacity = value.clamp(0., 1.),
            Shear => look.shear = value,
        }
    }
}

/// PowerPoint 16.0.20625 starts at the present size, though MS-OI29500 names zero for a lone end.
fn scaled(change: &BehaviorChange, present: [f64; 2], t: f64) -> Option<[f64; 2]> {
    let BehaviorChange::Scale { from, to, by } = change else {
        return None;
    };
    let start = from.map_or(present, |pair| pair.map(share));
    // Office ignores the distance as soon as there is an end.
    let end = match (to, by) {
        (Some(to), _) => to.map(share),
        (None, Some(by)) => std::array::from_fn(|axis| start[axis] * share(by[axis])),
        (None, None) => return None,
    };
    Some(std::array::from_fn(|axis| {
        start[axis] + (end[axis] - start[axis]) * t
    }))
}

/// A lone angle adds to the present turn, and a lone end is reached from the turn at the start.
fn turned(change: &BehaviorChange, [begun, present]: [f64; 2], t: f64, adds: bool) -> Option<f64> {
    let BehaviorChange::Turn { from, to, by } = change else {
        return None;
    };
    let degrees = |value: i32| f64::from(value) / f64::from(TURN_SCALE);
    let other = if to.is_some() { begun } else { present };
    let start = from.map_or(other, degrees);
    let end = match (to, by) {
        (Some(to), _) => degrees(*to),
        (None, Some(by)) => start + degrees(*by),
        (None, None) => return None,
    };
    let value = start + (end - start) * t;
    let sums = adds && from.is_some();
    Some(if sums { present + value } else { value })
}

impl Script {
    /// `origin` gives the displacement that a path's coordinates start from.
    pub(super) fn new(
        effect: &CustomEffect,
        size: SlideSize,
        origin: impl Fn(MotionOrigin) -> Result<[f64; 2]>,
    ) -> Result<Self> {
        let acts = effect
            .behaviors
            .iter()
            .map(|item| {
                let course = match &item.change {
                    BehaviorChange::Visible(shown) => Course::Visible(*shown),
                    BehaviorChange::Move { path, guide } => Course::Move(Motion::new(
                        VectorPath::motion(path, size)?,
                        origin(guide.origin)?,
                        size,
                    )?),
                    change => {
                        let origin = match change {
                            BehaviorChange::Between {
                                from: None,
                                to: None,
                                ..
                            } => Origin::Present,
                            BehaviorChange::Between { from: None, .. } => Origin::Start,
                            _ => Origin::Given,
                        };
                        PropertyCourse::new(change)?
                            .map_or(Course::Plain, |course| Course::Property(course, origin))
                    }
                };
                Ok(Act {
                    behavior: item.clone(),
                    course,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { acts })
    }

    /// Applies every behavior that shows at this time of the effect. Returns the last change
    /// of visibility with its time, if there was one.
    pub(super) fn apply(
        &self,
        at_ms: f64,
        (bounds, size): (SlideRect, SlideSize),
        look: &mut Look,
    ) -> Option<(bool, u64)> {
        let page = Page::new(bounds, size);
        let mut delays: Vec<_> = self.acts.iter().map(|act| act.behavior.delay_ms).collect();
        delays.sort_unstable();
        delays.dedup();
        let mut starts = Vec::with_capacity(delays.len());
        for delay in delays.into_iter().take_while(|&ms| f64::from(ms) <= at_ms) {
            let mut start = *look;
            self.play(delay.into(), Some(delay), &page, &starts, &mut start);
            starts.push((delay, start));
        }
        self.play(at_ms, None, &page, &starts, look)
    }

    /// `before` leaves out the behaviors that start then or later. What ends then still counts.
    /// `starts` holds the look at each delay, from which PowerPoint 16.0.20625 takes missing
    /// starts and the values that formulas name without a hash mark.
    fn play(
        &self,
        at_ms: f64,
        before: Option<u32>,
        page: &Page,
        starts: &[(u32, Look)],
        look: &mut Look,
    ) -> Option<(bool, u64)> {
        let resting = page.placed(&Look::default());
        let mut visible: Option<(bool, u64)> = None;
        for act in &self.acts {
            let item = &act.behavior;
            if before.is_some_and(|ms| item.delay_ms >= ms) {
                continue;
            }
            let Some(Moment {
                progress: t,
                passed,
            }) = moment(item, at_ms, before.is_some())
            else {
                continue;
            };
            let Ok(at) = starts.binary_search_by_key(&item.delay_ms, |start| start.0) else {
                continue;
            };
            let start = starts[at].1;
            match &act.course {
                Course::Visible(shown) => {
                    let since = u64::from(item.delay_ms);
                    if visible.is_none_or(|(_, before)| before <= since) {
                        visible = Some((*shown, since));
                    }
                }
                Course::Property(course, origin) => {
                    let state = |look: &Look| AnimatedState {
                        resting,
                        current: page.placed(look),
                        opacity: look.opacity,
                        shear: look.shear,
                    };
                    let (begun, present) = (state(&start), state(look).value(course.property));
                    // A formula without a value leaves the property as it is.
                    let Some(mut value) = course.at(t, &begun) else {
                        continue;
                    };
                    match origin {
                        Origin::Given if item.adds => value += present,
                        Origin::Given | Origin::Start => {}
                        // A distance alone adds to what other behaviors do meanwhile.
                        Origin::Present => value += present - begun.value(course.property),
                    }
                    page.put(course.property, value, look);
                }
                Course::Move(motion) => {
                    let at = motion.position(t);
                    for axis in 0..2 {
                        let present = if item.adds { look.offset_emu[axis] } else { 0. };
                        look.offset_emu[axis] = present + at[axis];
                    }
                }
                Course::Plain => match &item.change {
                    BehaviorChange::Fade { entering } => {
                        look.opacity = if *entering { t } else { 1. - t };
                    }
                    BehaviorChange::Browser => {}
                    BehaviorChange::Reveal { entering, pattern } => {
                        look.mask = Mask::new(*pattern, *entering, t);
                    }
                    BehaviorChange::Flash(keys) => {
                        let begun = keys.partition_point(|key| share(key.0) <= passed);
                        if let Some((at, shown)) = begun.checked_sub(1).map(|last| keys[last]) {
                            let length = f64::from(item.duration_ms.unwrap_or(0));
                            let since = u64::from(item.delay_ms) + (share(at) * length) as u64;
                            if visible.is_none_or(|(_, before)| before <= since) {
                                visible = Some((shown, since));
                            }
                        }
                    }
                    change => {
                        if let Some(size) = scaled(change, start.stretch, t) {
                            look.stretch = size;
                        } else if let Some(turn) =
                            turned(change, [start.turn, look.turn], t, item.adds)
                        {
                            look.turn = turn;
                        }
                    }
                },
            }
        }
        visible
    }
}
