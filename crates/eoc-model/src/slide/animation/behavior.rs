//! Effects that are described by their own behaviors, ECMA-376 Part 1 §19.5 and SMIL 2.0 §3.
use super::formula::{AnimatedBox, AnimationFormula, FormulaInput};
use super::{AnimationDirection, MotionGuide, Result};
use crate::{ModelError, SlideSize, VectorPath};

/// One whole in the parts that shares, scales and paces are counted in.
pub const BEHAVIOR_SCALE: u32 = 100_000;
/// One degree in the parts that turns are counted in.
pub const TURN_SCALE: i32 = 60_000;
const MAX_BEHAVIORS: usize = 1024;
const MAX_KEYS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectClass {
    Entrance,
    Exit,
    Emphasis,
    Path,
}

/// An effect without a preset of its own here. Its behaviors say all that it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomEffect {
    pub class: EffectClass,
    /// The name or number and the variant under which the file knows the preset.
    pub preset: Option<String>,
    pub variant: Option<String>,
    pub behaviors: Vec<Behavior>,
}

/// The shapes in which a filter uncovers or covers an object, ECMA-376 Part 1 §19.5.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevealPattern {
    /// Begins at this edge.
    Wipe(AnimationDirection),
    Barn {
        vertical: bool,
        out: bool,
    },
    Blinds {
        vertical: bool,
    },
    Box {
        out: bool,
    },
    Checkerboard {
        down: bool,
    },
    Circle {
        out: bool,
    },
    Diamond {
        out: bool,
    },
    Dissolve,
    Plus {
        out: bool,
    },
    RandomBars {
        vertical: bool,
    },
    /// Steps run towards this corner.
    Strips(AnimationDirection),
    Wedge,
    Wheel {
        spokes: u32,
    },
}

impl RevealPattern {
    pub const SPOKES: [u32; 5] = [1, 2, 3, 4, 8];

    pub(crate) fn valid(self) -> bool {
        use AnimationDirection::{Down, Left, Right, Up};
        match self {
            Self::Wipe(edge) => matches!(edge, Left | Right | Up | Down),
            Self::Strips(corner) => !matches!(corner, Left | Right | Up | Down),
            Self::Wheel { spokes } => Self::SPOKES.contains(&spokes),
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimatedProperty {
    /// The center, as fractions of the page.
    X,
    Y,
    /// The size, as fractions of the page.
    Width,
    Height,
    /// Degrees on top of the object's own rotation.
    Angle,
    /// From 0 to 1.
    Opacity,
    /// How far a point moves to the right for each unit that it lies below the center.
    Shear,
}

/// A value at one moment of a behavior.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BehaviorKey {
    /// In hundred-thousandths of the duration.
    pub at: u32,
    /// A number or a formula.
    pub value: String,
    /// Turns the value between this key and the next into the one that applies.
    pub formula: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BehaviorChange {
    Visible(bool),
    Fade {
        entering: bool,
    },
    Reveal {
        entering: bool,
        pattern: RevealPattern,
    },
    /// An image filter for browsers. PowerPoint 16.0.20625 keeps it and plays nothing.
    Browser,
    /// Shows or hides from each of these shares of the duration on.
    Flash(Vec<(u32, bool)>),
    Keys {
        property: AnimatedProperty,
        keys: Vec<BehaviorKey>,
        /// Values jump from key to key.
        discrete: bool,
    },
    /// Numbers or formulas. Without `from` it starts at the present value.
    Between {
        property: AnimatedProperty,
        from: Option<String>,
        to: Option<String>,
        by: Option<String>,
    },
    Move {
        path: String,
        guide: MotionGuide,
    },
    /// Horizontal and vertical size in hundred-thousandths. `by` counts only without `to`.
    Scale {
        from: Option<[u32; 2]>,
        to: Option<[u32; 2]>,
        by: Option<[u32; 2]>,
    },
    /// Clockwise, in sixty-thousandths of a degree.
    Turn {
        from: Option<i32>,
        to: Option<i32>,
        by: Option<i32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Behavior {
    pub change: BehaviorChange,
    pub delay_ms: u32,
    /// None lasts as long as the effect shows.
    pub duration_ms: Option<u32>,
    /// In thousandths.
    pub repeat: u32,
    pub auto_reverse: bool,
    /// Hundred-thousandths of the duration.
    pub accelerate: u32,
    pub decelerate: u32,
    /// Keeps its last value until the effect itself ends.
    pub hold: bool,
    /// Adds to the present value instead of replacing it.
    pub adds: bool,
    /// Asks for repetitions that start where the one before ended. PowerPoint 16.0.20625 keeps
    /// the request and plays every repetition alike.
    pub accumulates: bool,
    /// Maps time to progress, in hundred-thousandths, with straight lines between the points.
    pub pace: Vec<[u32; 2]>,
    /// The program that the file means the behavior for, kept as it was read.
    pub context: Option<String>,
    /// Settings of a filter, which change nothing in PowerPoint 16.0.20625.
    pub settings: Option<String>,
}

/// Whether shares of the duration never go back and never pass its end.
fn rising(points: impl Iterator<Item = u32>) -> bool {
    let mut last = 0;
    let mut kept = points.map(|at| std::mem::replace(&mut last, at) <= at && at <= BEHAVIOR_SCALE);
    kept.all(|fits| fits)
}

impl Behavior {
    pub fn new(change: BehaviorChange, duration_ms: u32) -> Self {
        Self {
            change,
            delay_ms: 0,
            duration_ms: Some(duration_ms),
            repeat: 1000,
            auto_reverse: false,
            accelerate: 0,
            decelerate: 0,
            hold: true,
            adds: false,
            accumulates: false,
            pace: Vec::new(),
            context: None,
            settings: None,
        }
    }

    /// When it ends by itself, measured from the start of the effect.
    pub fn end_ms(&self) -> Option<u64> {
        let laps = if self.auto_reverse { 2 } else { 1 };
        self.duration_ms.map(|ms| {
            let active = u64::from(ms) * laps * u64::from(self.repeat) / 1000;
            u64::from(self.delay_ms) + active
        })
    }

    fn validate(&self, size: SlideSize) -> Result<()> {
        let paced = self.pace.is_empty()
            || self.pace.len() >= 2
                && self.pace[0][0] == 0
                && self.pace[self.pace.len() - 1][0] == BEHAVIOR_SCALE
                && self.pace.iter().all(|point| point[1] <= BEHAVIOR_SCALE)
                && rising(self.pace.iter().map(|point| point[0]));
        let summed = matches!(
            self.change,
            BehaviorChange::Keys { .. }
                | BehaviorChange::Between { .. }
                | BehaviorChange::Move { .. }
                | BehaviorChange::Turn { .. }
        );
        if !paced
            || self.repeat == 0
            || self.accelerate.saturating_add(self.decelerate) > BEHAVIOR_SCALE
            || (self.adds || self.accumulates) && !summed
            || self.duration_ms.is_none() && (self.repeat != 1000 || self.auto_reverse)
        {
            return Err(ModelError::InvalidAnimation);
        }
        let known = |text: &Option<String>| {
            text.as_deref()
                .map(AnimationFormula::parse)
                .transpose()
                .map(drop)
        };
        match &self.change {
            BehaviorChange::Visible(_) | BehaviorChange::Fade { .. } | BehaviorChange::Browser => {
                Ok(())
            }
            BehaviorChange::Reveal { pattern, .. } => pattern
                .valid()
                .then_some(())
                .ok_or(ModelError::InvalidAnimation),
            BehaviorChange::Flash(keys) => {
                if keys.len() > MAX_KEYS {
                    return Err(ModelError::ResourceLimit);
                }
                (!keys.is_empty() && rising(keys.iter().map(|key| key.0)))
                    .then_some(())
                    .ok_or(ModelError::InvalidAnimation)
            }
            BehaviorChange::Keys { keys, .. } => {
                if keys.is_empty() || !rising(keys.iter().map(|key| key.at)) {
                    return Err(ModelError::InvalidAnimation);
                }
                if keys.len() > MAX_KEYS {
                    return Err(ModelError::ResourceLimit);
                }
                for key in keys {
                    AnimationFormula::parse(&key.value)?;
                    known(&key.formula)?;
                }
                Ok(())
            }
            BehaviorChange::Between { from, to, by, .. } => {
                if to.is_none() && by.is_none() {
                    return Err(ModelError::InvalidAnimation);
                }
                known(from)?;
                known(to)?;
                known(by)
            }
            BehaviorChange::Move { path, .. } => VectorPath::motion(path, size).map(drop),
            // MS-OI29500 §19.5.6 lists the combinations that Office accepts.
            BehaviorChange::Scale { to, by, .. } => (to.is_some() || by.is_some())
                .then_some(())
                .ok_or(ModelError::InvalidAnimation),
            BehaviorChange::Turn { to, by, .. } => (to.is_some() || by.is_some())
                .then_some(())
                .ok_or(ModelError::InvalidAnimation),
        }
    }
}

impl CustomEffect {
    pub(super) fn validate(&self, size: SlideSize) -> Result<()> {
        if self.behaviors.is_empty() {
            return Err(ModelError::InvalidAnimation);
        }
        if self.behaviors.len() > MAX_BEHAVIORS {
            return Err(ModelError::ResourceLimit);
        }
        self.behaviors
            .iter()
            .try_for_each(|item| item.validate(size))
    }

    /// The last end among the behaviors that end by themselves.
    pub fn length_ms(&self) -> u64 {
        let ends = self.behaviors.iter().filter_map(Behavior::end_ms);
        ends.max().unwrap_or(0)
    }
}

/// A parsed key, with the formula for the stretch that follows it.
#[derive(Clone, Debug)]
struct Knot {
    at: f64,
    value: AnimationFormula,
    formula: Option<AnimationFormula>,
}

#[derive(Clone, Debug)]
enum Course {
    Keys {
        knots: Vec<Knot>,
        discrete: bool,
    },
    Between {
        from: Option<AnimationFormula>,
        to: Option<AnimationFormula>,
        by: Option<AnimationFormula>,
    },
}

/// The course of one property, ready to be sampled.
#[derive(Clone, Debug)]
pub struct PropertyCourse {
    pub property: AnimatedProperty,
    course: Course,
}

/// The object while a behavior runs: as the page lays it out, and as earlier ones left it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedState {
    pub resting: AnimatedBox,
    pub current: AnimatedBox,
    pub opacity: f64,
    pub shear: f64,
}

impl AnimatedState {
    pub fn value(&self, property: AnimatedProperty) -> f64 {
        match property {
            AnimatedProperty::X => self.current.x,
            AnimatedProperty::Y => self.current.y,
            AnimatedProperty::Width => self.current.width,
            AnimatedProperty::Height => self.current.height,
            AnimatedProperty::Angle => self.current.angle,
            AnimatedProperty::Opacity => self.opacity,
            AnimatedProperty::Shear => self.shear,
        }
    }

    fn calculate(&self, formula: &AnimationFormula, value: f64) -> Option<f64> {
        formula.evaluate(&FormulaInput {
            value,
            resting: self.resting,
            current: self.current,
        })
    }
}

fn along(knots: &[Knot], discrete: bool, progress: f64, state: &AnimatedState) -> Option<f64> {
    let next = knots
        .partition_point(|knot| knot.at <= progress)
        .clamp(1, knots.len());
    let first = &knots[next - 1];
    let mut value = state.calculate(&first.value, progress)?;
    let mut formula = first.formula.as_ref();
    if let Some(knot) = knots.get(next) {
        if !discrete && knot.at > first.at {
            let share = ((progress - first.at) / (knot.at - first.at)).max(0.);
            value += (state.calculate(&knot.value, progress)? - value) * share;
        }
    } else if formula.is_none() && next > 1 {
        // The formula of the last stretch also gives the value at its very end.
        formula = knots[next - 2].formula.as_ref();
    }
    match formula {
        Some(formula) => state.calculate(formula, value),
        None => Some(value),
    }
}

impl PropertyCourse {
    /// None for a behavior that changes no single property.
    pub fn new(change: &BehaviorChange) -> Result<Option<Self>> {
        let parse =
            |text: &Option<String>| text.as_deref().map(AnimationFormula::parse).transpose();
        Ok(match change {
            BehaviorChange::Keys {
                property,
                keys,
                discrete,
            } => {
                let knots = keys
                    .iter()
                    .map(|key| {
                        Ok(Knot {
                            at: f64::from(key.at) / f64::from(BEHAVIOR_SCALE),
                            value: AnimationFormula::parse(&key.value)?,
                            formula: parse(&key.formula)?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                if knots.is_empty() {
                    return Err(ModelError::InvalidAnimation);
                }
                Some(Self {
                    property: *property,
                    course: Course::Keys {
                        knots,
                        discrete: *discrete,
                    },
                })
            }
            BehaviorChange::Between {
                property,
                from,
                to,
                by,
            } => Some(Self {
                property: *property,
                course: Course::Between {
                    from: parse(from)?,
                    to: parse(to)?,
                    by: parse(by)?,
                },
            }),
            _ => None,
        })
    }

    /// The value at a progress from 0 to 1. None where a formula has no value.
    pub fn at(&self, progress: f64, state: &AnimatedState) -> Option<f64> {
        match &self.course {
            Course::Keys { knots, discrete } => along(knots, *discrete, progress, state),
            Course::Between { from, to, by } => {
                let start = match from {
                    Some(from) => state.calculate(from, progress)?,
                    None => state.value(self.property),
                };
                let end = match (to, by) {
                    (Some(to), _) => state.calculate(to, progress)?,
                    (None, Some(by)) => start + state.calculate(by, progress)?,
                    (None, None) => return None,
                };
                Some(start + (end - start) * progress)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESTING: AnimatedBox = AnimatedBox {
        x: 0.5,
        y: 0.4,
        width: 0.2,
        height: 0.1,
        angle: 0.,
    };
    const STATE: AnimatedState = AnimatedState {
        resting: RESTING,
        current: AnimatedBox { x: 0.75, ..RESTING },
        opacity: 1.,
        shear: 0.,
    };

    fn key(at: u32, value: &str, formula: Option<&str>) -> BehaviorKey {
        BehaviorKey {
            at,
            value: value.into(),
            formula: formula.map(Into::into),
        }
    }

    fn course(change: BehaviorChange) -> PropertyCourse {
        PropertyCourse::new(&change).unwrap().unwrap()
    }

    fn values(course: &PropertyCourse, at: &[f64]) -> Vec<f64> {
        at.iter().map(|&t| course.at(t, &STATE).unwrap()).collect()
    }

    fn close(found: &[f64], expected: &[f64]) {
        let near = |(a, b): (&f64, &f64)| (a - b).abs() < 1e-12;
        assert!(
            found.len() == expected.len() && found.iter().zip(expected).all(near),
            "{found:?} {expected:?}"
        );
    }

    #[test]
    fn keys_run_in_straight_lines_or_jump_and_their_formula_covers_the_stretch() {
        let flown = |discrete| {
            course(BehaviorChange::Keys {
                property: AnimatedProperty::Y,
                keys: vec![key(0, "1+#ppt_h/2", None), key(100_000, "#ppt_y", None)],
                discrete,
            })
        };
        close(&values(&flown(false), &[0., 0.5, 1.]), &[1.05, 0.725, 0.4]);
        close(&values(&flown(true), &[0., 0.99, 1.]), &[1.05, 1.05, 0.4]);
        let bounce = course(BehaviorChange::Keys {
            property: AnimatedProperty::Y,
            keys: vec![
                key(0, "0.5", Some("#ppt_y-sin(pi*$)/3")),
                key(100_000, "1", None),
            ],
            discrete: false,
        });
        let height = |t: f64| 0.4 - (std::f64::consts::PI * t).sin() / 3.;
        close(
            &values(&bounce, &[0., 0.5, 1.]),
            &[height(0.5), height(0.75), height(1.)],
        );
    }

    #[test]
    fn a_missing_start_is_the_present_value_and_a_distance_counts_from_it() {
        let between = |from: Option<&str>, to: Option<&str>, by: Option<&str>| {
            course(BehaviorChange::Between {
                property: AnimatedProperty::X,
                from: from.map(Into::into),
                to: to.map(Into::into),
                by: by.map(Into::into),
            })
        };
        let at = [0., 0.5, 1.];
        close(
            &values(&between(None, Some("(#ppt_x)"), None), &at),
            &[0.75, 0.625, 0.5],
        );
        close(
            &values(&between(None, None, Some("0.1")), &at),
            &[0.75, 0.8, 0.85],
        );
        close(
            &values(&between(Some("0.2"), None, Some("0.1")), &at),
            &[0.2, 0.25, 0.3],
        );
    }

    #[test]
    fn a_behavior_that_cannot_be_calculated_is_not_accepted() {
        let size = SlideSize {
            width_emu: 1000,
            height_emu: 1000,
        };
        let keys = |keys| BehaviorChange::Keys {
            property: AnimatedProperty::X,
            keys,
            discrete: false,
        };
        let reveal = |pattern| {
            let entering = true;
            Behavior::new(BehaviorChange::Reveal { entering, pattern }, 1)
        };
        let turn = BehaviorChange::Turn {
            from: None,
            to: None,
            by: Some(TURN_SCALE),
        };
        let good = Behavior::new(turn.clone(), 500);
        assert_eq!(good.validate(size), Ok(()));
        assert_eq!(good.end_ms(), Some(500));
        for bad in [
            Behavior::new(keys(vec![]), 1),
            Behavior::new(keys(vec![key(5, "0", None), key(4, "0", None)]), 1),
            Behavior::new(keys(vec![key(0, "rand(1)", None)]), 1),
            Behavior::new(BehaviorChange::Flash(vec![(5, true), (4, false)]), 1),
            reveal(RevealPattern::Wipe(AnimationDirection::UpLeft)),
            reveal(RevealPattern::Strips(AnimationDirection::Left)),
            reveal(RevealPattern::Wheel { spokes: 5 }),
            Behavior {
                pace: vec![[0, 0], [50_000, 1]],
                ..good.clone()
            },
            Behavior {
                duration_ms: None,
                auto_reverse: true,
                ..good.clone()
            },
            Behavior {
                adds: true,
                ..Behavior::new(BehaviorChange::Visible(true), 1)
            },
            Behavior {
                accelerate: 60_000,
                decelerate: 60_000,
                ..good
            },
        ] {
            assert_eq!(
                bad.validate(size),
                Err(ModelError::InvalidAnimation),
                "{bad:?}"
            );
        }
    }
}
