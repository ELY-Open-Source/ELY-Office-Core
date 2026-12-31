use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    AnimationBuild, AnimationEffect, AnimationEnd, AnimationStart, ModelError, Object, ObjectId,
    SlideAnimation, SlideId, SlideRect, SlideSize, Snapshot, VectorPath, Version,
};
use unicode_segmentation::UnicodeSegmentation;

mod mark;
mod motion;
mod sample;

pub(crate) use mark::Mark;
use motion::Motion;
pub use sample::Pose;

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
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

type Result<T> = std::result::Result<T, Error>;

struct Cue {
    group: usize,
    offset: Option<u64>,
    span: Option<u64>,
    units: Vec<Part>,
    bounds: SlideRect,
    motion: Option<Motion>,
}

#[derive(Clone, Copy)]
struct Group {
    first: usize,
    at_ms: Option<u64>,
    completed: bool,
}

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

fn add(a: Option<u64>, b: Option<u64>) -> Result<Option<u64>> {
    match (a, b) {
        (Some(a), Some(b)) => a.checked_add(b).map(Some).ok_or(Error::Limit),
        _ => Ok(None),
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
        Words | Characters => {
            let resolved = snapshot.model().presented_box(item.target)?;
            for para in &resolved.paragraphs {
                let offset = para.bytes.start;
                let value = &resolved.text()[para.bytes.clone()];
                if item.build == Words {
                    for (at, word) in value
                        .split_word_bound_indices()
                        .filter(|(_, s)| !s.trim().is_empty())
                    {
                        put((offset + at..offset + at + word.len()).into())?;
                    }
                } else {
                    for (at, ch) in value.grapheme_indices(true) {
                        put((offset + at..offset + at + ch.len()).into())?;
                    }
                }
            }
        }
    }
    Ok(units)
}

fn one_span(item: &SlideAnimation) -> Option<u64> {
    item.repeat.map(|n| {
        let factor = if item.auto_reverse { 2. } else { 1. };
        (f64::from(item.duration_ms) * factor * n).ceil() as u64
    })
}

fn entry(start: &AnimationStart) -> bool {
    matches!(
        start,
        AnimationStart::WithPrevious | AnimationStart::AfterPrevious
    )
}

impl Timeline {
    pub fn new(snapshot: &Snapshot, slide: SlideId) -> Result<Self> {
        let model = snapshot.model();
        let animations = model.slide_animations(slide)?;
        let size = model.slide_size().ok_or(Error::MissingSize)?;
        let mut groups = Vec::new();
        let mut cues = Vec::with_capacity(animations.len());
        let mut start = Some(0);
        let mut end = Some(0);
        let mut bounds = BTreeMap::new();
        let mut remaining = 1_000_000;
        for (index, item) in animations.iter().enumerate() {
            item.validate(model, slide)?;
            if index == 0 || !entry(&item.start) {
                groups.push(Group {
                    first: index,
                    at_ms: entry(&item.start).then_some(0),
                    completed: false,
                });
                start = Some(0);
            } else if item.start == AnimationStart::AfterPrevious {
                start = end;
            }
            let units = parts(snapshot, item, &mut remaining)?;
            start = add(start, Some(item.delay_ms.into()))?;
            let delay = u64::from(item.interval_ms) * units.len().saturating_sub(1) as u64;
            let span = add(one_span(item), Some(delay))?;
            end = add(start, span)?;
            let rect = match bounds.entry(item.target) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let rect = match model.object(item.target)? {
                        Object::Drawing(_) => model.slide_geometry(item.target)?.bounds,
                        _ => model
                            .slide_frame(item.target)?
                            .ok_or(ModelError::InvalidAnimation)?,
                    };
                    *entry.insert(rect)
                }
            };
            let motion = match &item.effect {
                AnimationEffect::Path(path) => Some(Motion::new(VectorPath::motion(path, size)?)?),
                _ => None,
            };
            cues.push(Cue {
                group: groups.len() - 1,
                offset: start,
                span,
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

    pub fn trigger(&mut self, event: Trigger<'_>, at_ms: u64) -> Result<bool> {
        if at_ms < self.time {
            return Err(Error::InvalidTime);
        }
        let items = self.source.model().slide_animations(self.slide)?;
        let mut consumed = false;
        for group in &mut self.groups {
            let matches = match (&items[group.first].start, event) {
                (AnimationStart::Click, Trigger::Advance) => group.at_ms.is_none(),
                (AnimationStart::Object(id), Trigger::Object(target)) => *id == target,
                (
                    AnimationStart::Bookmark { media, name },
                    Trigger::Bookmark {
                        media: object,
                        name: key,
                    },
                ) => *media == object && name == key,
                _ => false,
            };
            if matches {
                group.at_ms = Some(at_ms);
                group.completed = false;
                consumed = true;
                if event == Trigger::Advance {
                    break;
                }
            }
        }
        self.time = at_ms;
        Ok(consumed)
    }

    pub fn previous_step(&mut self, at_ms: u64) -> Result<bool> {
        if at_ms < self.time {
            return Err(Error::InvalidTime);
        }
        self.time = at_ms;
        let items = self.source.model().slide_animations(self.slide)?;
        let Some(group) = self
            .groups
            .iter_mut()
            .rev()
            .find(|g| g.at_ms.is_some() && items[g.first].start == AnimationStart::Click)
        else {
            return Ok(false);
        };
        group.at_ms = None;
        group.completed = false;
        Ok(true)
    }

    pub fn finish_main_sequence(&mut self) -> Result<()> {
        let items = self.source.model().slide_animations(self.slide)?;
        for group in &mut self.groups {
            if entry(&items[group.first].start) || items[group.first].start == AnimationStart::Click
            {
                group.at_ms.get_or_insert(self.time);
                group.completed = true;
            }
        }
        Ok(())
    }

    /// The last scheduled main effect, excluding independent interactive sequences.
    pub fn main_end_ms(&self) -> Result<Option<u64>> {
        let items = self.source.model().slide_animations(self.slide)?;
        let mut last = 0;
        for cue in &self.cues {
            let group = self.groups[cue.group];
            if matches!(
                items[group.first].start,
                AnimationStart::Object(_) | AnimationStart::Bookmark { .. }
            ) {
                continue;
            }
            if group.completed {
                last = last.max(self.time);
                continue;
            }
            let Some(at) = add(add(group.at_ms, cue.offset)?, cue.span)? else {
                return Ok(None);
            };
            last = last.max(at);
        }
        Ok(Some(last))
    }

    pub fn sample(&self, elapsed_ms: u64) -> Result<Frame> {
        self.sample_until(elapsed_ms, &mut || false)
    }

    pub fn sample_until(
        &self,
        elapsed_ms: u64,
        cancel: &mut impl FnMut() -> bool,
    ) -> Result<Frame> {
        if cancel() {
            return Err(Error::Cancelled);
        }
        let mut layers = BTreeMap::new();
        let items = self.source.model().slide_animations(self.slide)?;
        for (cue, item) in self.cues.iter().zip(items) {
            let group = self.groups[cue.group];
            let time = group
                .at_ms
                .and_then(|at| elapsed_ms.checked_sub(at))
                .and_then(|elapsed| cue.offset.and_then(|offset| elapsed.checked_sub(offset)));
            for (i, unit) in cue.units.iter().enumerate() {
                if i % 256 == 0 && cancel() {
                    return Err(Error::Cancelled);
                }
                let now = time.and_then(|t| t.checked_sub(i as u64 * u64::from(item.interval_ms)));
                let key = (item.target, unit.clone());
                let pose = layers
                    .entry(key)
                    .or_insert_with(|| Pose::initial(item.effect.entrance()));
                if group.completed || now.is_some() {
                    let (progress, done) =
                        sample::progress(item, now.unwrap_or(0), group.completed);
                    if done && item.exit == AnimationEnd::Reset {
                        continue;
                    }
                    pose.apply(item, cue, self.size, progress, done);
                }
            }
        }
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
