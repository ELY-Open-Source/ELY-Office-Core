use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    AnimationBranch, AnimationBuild, AnimationClock, AnimationEffect, AnimationEnd, AnimationStart,
    ModelError, Object, ObjectId, SlideAnimation, SlideId, SlideRect, SlideSize, Snapshot,
    VectorPath, Version,
};

mod activate;
mod hit;
mod mark;
mod motion;
mod sample;
mod steps;

pub use activate::Action;
pub(crate) use mark::{Mark, Step};
use motion::Motion;
use sample::Mix;
pub use sample::Pose;
use steps::Group;
pub(crate) use steps::Passes;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Object,
    Background,
    Text { start: usize, end: usize },
    Series(u32),
    Category(u32),
}

impl From<Range<usize>> for Part {
    fn from(bytes: Range<usize>) -> Self {
        Self::Text {
            start: bytes.start,
            end: bytes.end,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub version: Version,
    pub slide: SlideId,
    pub elapsed_ms: u64,
    pub size: SlideSize,
    pub display: eoc_model::SlideDisplay,
    pub fields: Arc<[(SlideRect, eoc_model::ResolvedBox)]>,
    pub layers: BTreeMap<(ObjectId, Part), Pose>,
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
    units: Vec<Part>,
    bounds: SlideRect,
    motion: Option<Motion>,
}

#[derive(Clone)]
pub struct Timeline {
    source: Snapshot,
    slide: SlideId,
    size: SlideSize,
    display: eoc_model::SlideDisplay,
    fields: Arc<[(SlideRect, eoc_model::ResolvedBox)]>,
    groups: Vec<Group>,
    cues: Vec<Cue>,
    time: u64,
}

fn placed(error: ModelError) -> Error {
    match error {
        ModelError::ResourceLimit => Error::Limit,
        other => Error::Model(other),
    }
}

fn parts(snapshot: &Snapshot, item: &SlideAnimation, remaining: &mut usize) -> Result<Vec<Part>> {
    if !snapshot.model().slide_object_visible(item.target)? {
        return Ok(Vec::new());
    }
    let mut units = Vec::new();
    let mut put = |part| {
        *remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
        units.push(part);
        Ok::<_, Error>(())
    };
    use AnimationBuild::*;
    match item.build {
        Whole => put(Part::Object)?,
        Background => put(Part::Background)?,
        Category(i) => put(Part::Category(i))?,
        Series(i) => put(Part::Series(i))?,
        build @ (Paragraphs | Paragraph(_) | ListLevel(_)) => {
            let paragraphs = snapshot.model().animation_paragraphs(item.target)?;
            for (i, (bytes, level)) in paragraphs.enumerate() {
                if build == Paragraphs || build == Paragraph(i as u32) || build == ListLevel(level)
                {
                    put(bytes.into())?;
                }
            }
        }
        build @ (Words | Characters) => {
            for bytes in snapshot
                .model()
                .animation_text(item.target, build == Words)?
            {
                put(bytes.into())?;
            }
        }
    }
    Ok(units)
}

impl Timeline {
    pub fn new(snapshot: &Snapshot, slide: SlideId) -> Result<Self> {
        let model = snapshot.model();
        let animations = model.slide_animations(slide)?;
        let size = model.slide_size().ok_or(Error::MissingSize)?;
        let mut groups = Vec::new();
        let mut open = None;
        let mut cues = Vec::with_capacity(animations.len());
        let mut clock = AnimationClock::default();
        let mut bounds = BTreeMap::new();
        let mut remaining = 1_000_000;
        for (index, item) in animations.iter().enumerate() {
            item.validate(model, slide)?;
            let units = parts(snapshot, item, &mut remaining)?;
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
            let rect = match bounds.entry(item.target) {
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
                    *entry.insert(rect)
                }
            };
            let motion = match &item.effect {
                AnimationEffect::Path(path) => Some(Motion::new(
                    VectorPath::motion(path, size)?,
                    model.motion_offset(item.target, item.motion.origin)?,
                )?),
                _ => None,
            };
            cues.push(Cue {
                group: cue.step,
                offset: cue.begin_ms(),
                span: cue.span_ms,
                units,
                bounds: rect,
                motion,
            });
        }
        Ok(Self {
            source: snapshot.clone(),
            slide,
            size,
            display: model.slide_display(slide)?,
            fields: model.slide_fields(slide)?.into(),
            groups,
            cues,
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
            groups: Vec::new(),
            cues: Vec::new(),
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
        let items = self.source.model().slide_animations(self.slide)?;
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
        let items = self.source.model().slide_animations(self.slide)?;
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
        let items = self.source.model().slide_animations(self.slide)?;
        let mut mixes = BTreeMap::new();
        let mut active = Vec::new();
        for (index, (cue, item)) in self.cues.iter().zip(items).enumerate() {
            for (i, unit) in cue.units.iter().enumerate() {
                if i % 256 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                mixes
                    .entry((item.target, unit.clone()))
                    .or_insert_with(Mix::default)
                    .prepare(&item.effect);
            }
            if let Some(phase) = groups[cue.group].phase(cue, item, elapsed_ms) {
                active.push((phase.stamp(cue.offset), index, phase));
            }
        }
        active.sort_unstable_by_key(|&(stamp, index, _)| (stamp, index));
        for (_, index, phase) in active {
            let (cue, item) = (&self.cues[index], &items[index]);
            for (i, unit) in cue.units.iter().enumerate() {
                if i % 256 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let shift = i as u64 * u64::from(item.interval_ms);
                let Some((progress, done)) = phase.progress(item, shift) else {
                    continue;
                };
                let mix = mixes
                    .entry((item.target, unit.clone()))
                    .or_insert_with(Mix::default);
                let begin = cue.offset.map(|at| at.saturating_add(shift));
                let end = begin
                    .zip(item.active_ms())
                    .map(|(a, b)| a.saturating_add(b));
                if !(done && item.exit == AnimationEnd::Reset) {
                    mix.apply(
                        item,
                        cue,
                        self.size,
                        progress,
                        done,
                        [phase.stamp(begin), phase.stamp(end)],
                    );
                }
                if let Some(stamp) = phase.hidden {
                    mix.show(false, stamp);
                }
            }
        }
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
        })
    }
}
