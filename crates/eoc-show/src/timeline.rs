use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    AnimationBranch, AnimationClock, AnimationEffect, AnimationEnd, AnimationStart, MediaCall,
    MediaTrack, Model, ModelError, Object, ObjectId, SlideAnimation, SlideId, SlideRect, SlideSize,
    Snapshot, VectorPath, Version,
};

pub use eoc_render::Part;

mod activate;
mod behavior;
mod calls;
mod hit;
mod mark;
mod mask;
mod motion;
mod sample;
mod steps;
mod targets;

pub use activate::Action;
use behavior::Script;
pub(crate) use mark::{Mark, Step};
pub use mask::Mask;
use motion::Motion;
use sample::Mix;
pub use sample::Pose;
use steps::Group;
pub(crate) use steps::Passes;
pub use targets::Steps;

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub version: Version,
    pub slide: SlideId,
    pub elapsed_ms: u64,
    pub size: SlideSize,
    pub display: eoc_model::SlideDisplay,
    pub fields: Arc<[(SlideRect, eoc_model::ResolvedBox)]>,
    pub layers: BTreeMap<(ObjectId, Part), Pose>,
    pub steps: Steps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger<'a> {
    Advance,
    Object(ObjectId),
    Bookmark { media: ObjectId, name: &'a str },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Model(ModelError),
    InvalidTime,
    Cancelled,
    Limit,
    MissingSize,
    WrongFrame,
    InvalidPoint,
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone)]
struct Cue {
    group: usize,
    offset: Option<u64>,
    span: Option<u64>,
    /// How long an automatic page turn waits for it. Sound across slides holds back none.
    holds: Option<u64>,
    units: Vec<Part>,
    bounds: SlideRect,
    /// The object's own rotation in degrees, along which it is stretched.
    tilt: f64,
    motion: Option<Motion>,
    script: Option<Script>,
}

#[derive(Clone)]
pub struct Timeline {
    source: Snapshot,
    slide: SlideId,
    size: SlideSize,
    display: eoc_model::SlideDisplay,
    fields: Arc<[(SlideRect, eoc_model::ResolvedBox)]>,
    items: Arc<[SlideAnimation]>,
    groups: Vec<Group>,
    cues: Vec<Cue>,
    /// How often each media call was handed out since its step began.
    fired: Vec<u64>,
    calls: Vec<calls::Due>,
    steps: Steps,
    time: u64,
}

fn placed(error: ModelError) -> Error {
    match error {
        ModelError::ResourceLimit => Error::Limit,
        other => Error::Model(other),
    }
}

/// The list with every start at a bookmark as a start at its offset.
fn started(model: &Model, mut items: Arc<[SlideAnimation]>) -> Result<Arc<[SlideAnimation]>> {
    for index in 0..items.len() {
        if let AnimationEffect::PlayBookmark(name) = &items[index].effect {
            let media = model.slide_media(items[index].target)?;
            let from = media
                .and_then(|media| media.bookmark_ms(name))
                .ok_or(ModelError::InvalidAnimation)?;
            Arc::make_mut(&mut items)[index].effect =
                AnimationEffect::Media(MediaCall::PlayFrom(from));
        }
    }
    Ok(items)
}

impl Timeline {
    pub fn new(snapshot: &Snapshot, slide: SlideId) -> Result<Self> {
        Self::build(
            snapshot,
            slide,
            snapshot.model().slide_animations(slide)?.into(),
        )
    }

    /// Leaves out effects or narration as the show options ask, and calls of hidden clips.
    /// Other media keeps its calls.
    pub(crate) fn playing(
        snapshot: &Snapshot,
        slide: SlideId,
        animations: bool,
        narration: bool,
    ) -> Result<Self> {
        let model = snapshot.model();
        let mut silent = BTreeSet::new();
        for item in model.slide_animations(slide)? {
            if item.effect.calls_media() {
                let media = model.slide_media(item.target)?;
                let speech = media.is_some_and(|m| m.track == MediaTrack::Narration);
                if speech && !narration || !model.slide_object_visible(item.target)? {
                    silent.insert(item.target);
                }
            }
        }
        let skip = |item: &SlideAnimation| match item.effect.calls_media() {
            true => silent.contains(&item.target),
            false => !animations,
        };
        if !model.slide_animations(slide)?.iter().any(skip) {
            return Self::new(snapshot, slide);
        }
        let items = model.animations_without(slide, |_, item| skip(item))?;
        Self::build(snapshot, slide, items.into())
    }

    fn build(snapshot: &Snapshot, slide: SlideId, items: Arc<[SlideAnimation]>) -> Result<Self> {
        let model = snapshot.model();
        let items = started(model, items)?;
        let animations = &*items;
        let size = model.slide_size().ok_or(Error::MissingSize)?;
        let mut groups = Vec::new();
        let mut open = None;
        let mut cues = Vec::with_capacity(animations.len());
        let mut clock = AnimationClock::default();
        let mut bounds = BTreeMap::new();
        let mut remaining = 1_000_000;
        for (index, item) in animations.iter().enumerate() {
            item.validate(model, slide)?;
            let units = targets::units(snapshot, item, &mut remaining)?;
            let cue = clock.place(item, units.len()).map_err(placed)?;
            if cue.step == groups.len() {
                let step = groups.len();
                let head = match open {
                    Some(head) if item.branch == AnimationBranch::Continued => head,
                    _ => step,
                };
                if !item.start.main() {
                    open = Some(head);
                }
                groups.push(Group::new(index, head, &item.start));
            }
            let (rect, tilt) = match bounds.entry(item.target) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    if !matches!(model.object(item.target)?, Object::Drawing(_)) {
                        model
                            .slide_frame(item.target)?
                            .ok_or(ModelError::InvalidAnimation)?;
                    }
                    // Strokes, shadows and overhanging members move with the object.
                    let geometry = model.slide_geometry(item.target)?;
                    let rect = geometry.visible_bounds.unwrap_or(geometry.bounds);
                    let [origin, right, ..] = geometry.corners_emu;
                    let tilt = (right[1] - origin[1]).atan2(right[0] - origin[0]);
                    *entry.insert((rect, tilt.to_degrees().rem_euclid(180.)))
                }
            };
            let carried = item.effect.media_call().is_some()
                && model
                    .slide_media(item.target)?
                    .is_some_and(|media| matches!(media.track, MediaTrack::Across(_)));
            let motion = match &item.effect {
                AnimationEffect::Path(path) => Some(Motion::new(
                    VectorPath::motion(path, size)?,
                    model.motion_offset(item.target, item.motion.origin)?,
                    size,
                )?),
                _ => None,
            };
            let script = match &item.effect {
                AnimationEffect::Custom(effect) => {
                    let origin = |from| model.motion_offset(item.target, from).map_err(Error::from);
                    Some(Script::new(effect, size, origin)?)
                }
                _ => None,
            };
            cues.push(Cue {
                group: cue.step,
                offset: cue.begin_ms(),
                span: cue.span_ms,
                holds: if carried { Some(0) } else { cue.span_ms },
                units,
                bounds: rect,
                tilt,
                motion,
                script,
            });
        }
        let steps = Steps::new(snapshot, animations, &cues, &mut remaining)?;
        Ok(Self {
            source: snapshot.clone(),
            slide,
            size,
            display: model.slide_display(slide)?,
            fields: model.slide_fields(slide)?.into(),
            fired: vec![0; cues.len()],
            calls: Vec::new(),
            items,
            groups,
            cues,
            steps,
            time: 0,
        })
    }

    /// Shows the page as authored when playback leaves animations out.
    pub fn still(snapshot: &Snapshot, slide: SlideId) -> Result<Self> {
        let model = snapshot.model();
        Ok(Self {
            source: snapshot.clone(),
            slide,
            size: model.slide_size().ok_or(Error::MissingSize)?,
            display: model.slide_display(slide)?,
            fields: model.slide_fields(slide)?.into(),
            items: Arc::default(),
            groups: Vec::new(),
            cues: Vec::new(),
            fired: Vec::new(),
            calls: Vec::new(),
            steps: Steps::default(),
            time: 0,
        })
    }

    pub fn version(&self) -> Version {
        self.source.version()
    }
    pub fn page(&self) -> SlideId {
        self.slide
    }

    /// Started and total click groups of the main sequence.
    pub fn click_groups(&self) -> Result<(usize, usize)> {
        let items = Arc::clone(&self.items);
        let clicks = self
            .groups
            .iter()
            .filter(|group| items[group.first].start == AnimationStart::Click);
        Ok(clicks.fold((0, 0), |(started, total), group| {
            (started + usize::from(group.at_ms.is_some()), total + 1)
        }))
    }

    pub fn sample(&self, elapsed_ms: u64) -> Result<Frame> {
        self.sample_until(elapsed_ms, &mut || false)
    }

    pub fn sample_until(
        &self,
        elapsed_ms: u64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Frame> {
        self.sample_groups(&self.groups, elapsed_ms, cancel)
    }

    /// The page as it appears before any click, however early that click came.
    pub fn opening(&self) -> Result<Frame> {
        let items = Arc::clone(&self.items);
        let groups: Vec<_> = self
            .groups
            .iter()
            .map(|group| Group::new(group.first, group.head, &items[group.first].start))
            .collect();
        self.sample_groups(&groups, 0, &mut || false)
    }

    fn sample_groups(
        &self,
        groups: &[Group],
        elapsed_ms: u64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Frame> {
        if cancel() {
            return Err(Error::Cancelled);
        }
        let items = Arc::clone(&self.items);
        let mut mixes = BTreeMap::new();
        let mut active = Vec::new();
        for (index, (cue, item)) in self.cues.iter().zip(&*items).enumerate() {
            for (i, unit) in cue.units.iter().enumerate() {
                if i % 256 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                mixes
                    .entry((item.target, *unit))
                    .or_insert_with(Mix::default)
                    .prepare(&item.effect);
            }
            if let Some(phase) = groups[cue.group].phase(cue, item, elapsed_ms) {
                active.push((phase.stamp(cue.offset), index, phase));
            }
        }
        active.sort_unstable_by_key(|&(stamp, index, _)| (stamp, index));
        for (turn, (_, index, phase)) in active.into_iter().enumerate() {
            let (cue, item) = (&self.cues[index], &items[index]);
            for (i, unit) in cue.units.iter().enumerate() {
                if i % 256 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let shift = i as u64 * u64::from(item.interval_ms);
                let Some((progress, done)) = phase.progress(item, shift) else {
                    continue;
                };
                let key = (item.target, *unit);
                let mix = mixes.entry(key).or_insert_with(Mix::default);
                mix.turn = turn;
                let begin = cue.offset.map(|at| at.saturating_add(shift));
                let end = begin
                    .zip(item.active_ms())
                    .map(|(a, b)| a.saturating_add(b));
                if !(done && item.exit == AnimationEnd::Reset) {
                    let bounds = self.steps.bounds(key).unwrap_or(cue.bounds);
                    mix.apply(
                        item,
                        cue,
                        (bounds, self.size),
                        (progress, done),
                        [phase.stamp(begin), phase.stamp(end)],
                    );
                }
                if let Some(stamp) = phase.hidden {
                    mix.show(false, stamp);
                }
            }
        }
        let visibility = mixes
            .iter()
            .map(|(&key, mix)| (key, mix.visibility()))
            .collect();
        let layers = mixes
            .into_iter()
            .map(|(key, mix)| (key, mix.pose()))
            .collect();
        Ok(Frame {
            version: self.version(),
            slide: self.slide,
            elapsed_ms,
            size: self.size,
            display: self.display,
            fields: self.fields.clone(),
            layers,
            steps: self.steps.resolve(&visibility),
        })
    }
}
