//! Expands one effect into ordered units, and all effects of an object into separately painted parts.
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    AnimationBuild, Drawing, Model, ModelError, Object, ObjectId, ResolvedBox, Shape,
    SlideAnimation, SlideRect, Snapshot,
};
use eoc_render::{DisplayList, Draw, Layout, RenderError, Viewport};
use eoc_text::Fonts;

use super::{Cue, Error, Frame, Part, Pose, Result, Timeline, sample::Change};

type Key = (ObjectId, Part);

fn spend(remaining: &mut usize) -> Result<()> {
    *remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
    Ok(())
}

/// The units of one effect in the order they start.
pub(super) fn units(
    snapshot: &Snapshot,
    item: &SlideAnimation,
    remaining: &mut usize,
) -> Result<Vec<Part>> {
    use AnimationBuild::*;
    let model = snapshot.model();
    if item.effect.media_call().is_some() || !model.slide_object_visible(item.target)? {
        return Ok(Vec::new());
    }
    let single = match item.build {
        Whole => Some(Part::Object),
        Background => Some(Part::Background),
        ChartFrame => Some(Part::ChartFrame),
        Series(at) => Some(Part::Series(at)),
        Category(at) => Some(Part::Category(at)),
        _ => None,
    };
    if let Some(part) = single {
        spend(remaining)?;
        return Ok(vec![part]);
    }
    if item.build == Missing {
        return Err(ModelError::InvalidAnimation.into());
    }
    let ranges = model.animation_text(item)?;
    *remaining = remaining.checked_sub(ranges.len()).ok_or(Error::Limit)?;
    Ok(ranges.into_iter().map(Part::from).collect())
}

/// How the parts of a slide's objects are composed at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Steps {
    plan: Arc<Plan>,
    shown: Arc<BTreeMap<Key, bool>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Plan {
    covers: BTreeMap<Key, Vec<Part>>,
    boxes: BTreeMap<Key, SlideRect>,
    owners: Owners,
}

/// The group around each object inside an animated group, with that group's resting visible bounds.
type Owners = BTreeMap<ObjectId, (ObjectId, SlideRect)>;

fn owners(model: &Model, animated: impl Iterator<Item = ObjectId>) -> Result<Owners> {
    let mut owners = Owners::new();
    let mut groups = animated.collect::<Vec<_>>();
    while let Some(group) = groups.pop() {
        let Object::Drawing(Drawing {
            shape: Shape::Group(members),
            ..
        }) = model.object(group)?
        else {
            continue;
        };
        let geometry = model.slide_geometry(group)?;
        let bounds = geometry.visible_bounds.unwrap_or(geometry.bounds);
        for &member in members {
            if owners.insert(member, (group, bounds)).is_none() {
                groups.push(member);
            }
        }
    }
    Ok(owners)
}

fn within(inner: Part, outer: Part) -> bool {
    match (inner, outer) {
        (Part::Object, _) => false,
        (_, Part::Object) => true,
        (Part::Text { start, end }, Part::Text { start: a, end: b }) => {
            a <= start && end <= b && (a, b) != (start, end)
        }
        _ => false,
    }
}

fn text_parts(
    content: &ResolvedBox,
    empty: impl Iterator<Item = usize>,
    used: &BTreeSet<Part>,
) -> BTreeMap<Part, Vec<Part>> {
    let mut ranges = used
        .iter()
        .filter_map(|part| match *part {
            Part::Text { start, end } => Some((start, end)),
            _ => None,
        })
        .collect::<Vec<_>>();
    ranges.sort_by_key(|&(start, end)| (start, Reverse(end)));
    let mut result = BTreeMap::new();
    for at in empty {
        let part = Part::from(at..at);
        let owned = ranges
            .iter()
            .filter(|&&(start, end)| (start, end) == (at, at) || start < at && at < end)
            .map(|&(start, end)| (start..end).into())
            .collect();
        result.insert(part, owned);
    }
    let text = content.text();
    let cuts = ranges
        .iter()
        .flat_map(|&(start, end)| [start, end])
        .chain([0, text.len()])
        .collect::<BTreeSet<_>>();
    let mut pending = ranges.iter().filter(|(start, end)| start < end).peekable();
    let mut active: Vec<(usize, usize)> = Vec::new();
    for (&start, &end) in cuts.iter().zip(cuts.iter().skip(1)) {
        active.retain(|range| range.1 > start);
        while let Some(&range) = pending.next_if(|range| range.0 <= start) {
            active.push(range);
        }
        if text[start..end].bytes().any(|byte| byte != b'\n') {
            let owned = active.iter().map(|&(a, b)| (a..b).into()).collect();
            result.insert((start..end).into(), owned);
        }
    }
    result.insert(
        Part::Background,
        used.get(&Part::Background).copied().into_iter().collect(),
    );
    result
}

fn chart_parts(
    (series, categories): (u32, u32),
    used: &BTreeSet<Part>,
    remaining: &mut usize,
) -> Result<BTreeMap<Part, Vec<Part>>> {
    let by_series = used.iter().any(|part| matches!(part, Part::Series(_)));
    let by_category = used.iter().any(|part| matches!(part, Part::Category(_)));
    let mut result = BTreeMap::new();
    let mut put = |part, covers: &[Part]| {
        spend(remaining)?;
        let owned = covers.iter().filter(|p| used.contains(p)).copied();
        result.insert(part, owned.collect());
        Ok::<_, Error>(())
    };
    put(Part::ChartFrame, &[Part::ChartFrame])?;
    if by_category && !by_series {
        for category in 0..categories {
            put(Part::Category(category), &[Part::Category(category)])?;
        }
        return Ok(result);
    }
    for series in 0..series {
        if !by_category {
            put(Part::Series(series), &[Part::Series(series)])?;
            continue;
        }
        for category in 0..categories {
            put(
                Part::Point { series, category },
                &[Part::Series(series), Part::Category(category)],
            )?;
        }
    }
    Ok(result)
}

impl Steps {
    pub(super) fn new(
        snapshot: &Snapshot,
        items: &[SlideAnimation],
        cues: &[Cue],
        remaining: &mut usize,
    ) -> Result<Self> {
        let model = snapshot.model();
        let mut used = BTreeMap::<ObjectId, BTreeSet<Part>>::new();
        for (item, cue) in items.iter().zip(cues) {
            if !cue.units.is_empty() {
                used.entry(item.target).or_default().extend(&cue.units);
            }
        }
        let owners = owners(model, used.keys().copied())?;
        let mut covers = BTreeMap::new();
        for (id, used) in used {
            let parts = if used.iter().eq([&Part::Object]) {
                BTreeMap::from([(Part::Object, Vec::new())])
            } else {
                match model.object(id)? {
                    Object::Chart(chart) => {
                        let count =
                            |rows: u32, columns: u32| rows.checked_mul(columns).ok_or(Error::Limit);
                        let mut categories = 0;
                        for series in &chart.series {
                            let values = series.values;
                            categories =
                                categories.max(count(values.row_count, values.column_count)?);
                        }
                        chart_parts((chart.series.len() as u32, categories), &used, remaining)?
                    }
                    Object::Drawing(Drawing {
                        shape: Shape::TextBox(_),
                        ..
                    }) => {
                        let empty = model
                            .animation_paragraphs(id)?
                            .filter(|(bytes, _)| bytes.is_empty())
                            .map(|(bytes, _)| bytes.start);
                        text_parts(&model.presented_box(id)?, empty, &used)
                    }
                    // Other objects have no text, so their background is all of them.
                    _ => BTreeMap::from([(Part::Background, vec![Part::Background])]),
                }
            };
            for (part, mut owned) in parts {
                if used.contains(&Part::Object) {
                    owned.insert(0, Part::Object);
                }
                covers.insert((id, part), owned);
            }
        }
        Ok(Self {
            plan: Arc::new(Plan {
                covers,
                boxes: BTreeMap::new(),
                owners,
            }),
            shown: Arc::default(),
        })
    }

    /// The separately painted parts of an object, back to front.
    pub fn parts(&self, target: ObjectId) -> impl Iterator<Item = Part> + '_ {
        self.plan
            .covers
            .range((target, Part::Object)..)
            .take_while(move |((id, _), _)| *id == target)
            .map(|((_, part), _)| *part)
    }

    /// The effects around a painted part from the outermost, each with its own box if measured.
    /// Their visibility is the one that counts when effects of different size share the part.
    pub(crate) fn around(
        &self,
        poses: &BTreeMap<Key, Pose>,
        target: Key,
    ) -> Option<Vec<(Part, Pose, Option<SlideRect>)>> {
        let shown = self.shown.get(&target).copied();
        self.plan
            .covers
            .get(&target)?
            .iter()
            .map(|&unit| {
                let key = (target.0, unit);
                let mut pose = *poses.get(&key)?;
                pose.visible = shown.unwrap_or(pose.visible);
                Some((unit, pose, self.bounds(key)))
            })
            .collect()
    }

    /// Whether an animated group carries the object.
    pub(crate) fn carried(&self, id: ObjectId) -> bool {
        self.plan.owners.contains_key(&id)
    }

    /// Whether effects move the object, or an object inside it, apart from what is painted with it.
    pub(crate) fn splits(&self, id: ObjectId) -> bool {
        self.plan.covers.keys().any(|&(moved, _)| {
            let mut at = moved;
            while let Some(&(owner, _)) = self.plan.owners.get(&at) {
                if owner == id {
                    return true;
                }
                at = owner;
            }
            false
        })
    }

    /// Every pose a painted part passes through, from the outermost group inwards like `Frame::hit`.
    pub(crate) fn chain(
        &self,
        poses: &BTreeMap<Key, Pose>,
        target: Key,
        bounds: SlideRect,
    ) -> Option<Vec<(Pose, SlideRect)>> {
        let mut levels = Vec::new();
        let mut enclose = |around: Vec<(Part, Pose, Option<SlideRect>)>, bounds| {
            let around = around.into_iter().rev();
            levels.extend(around.map(|(_, pose, own)| (pose, own.unwrap_or(bounds))));
        };
        let mut id = target.0;
        // A carried object without effects of its own follows its groups alone.
        if !self.carried(id) || self.parts(id).next().is_some() {
            enclose(self.around(poses, target)?, bounds);
        }
        while let Some(&(owner, area)) = self.plan.owners.get(&id) {
            if let Some(part) = self.parts(owner).next() {
                enclose(self.around(poses, (owner, part))?, area);
            }
            id = owner;
        }
        levels.reverse();
        Some(levels)
    }

    pub(super) fn bounds(&self, target: Key) -> Option<SlideRect> {
        self.plan.boxes.get(&target).copied()
    }

    pub(super) fn resolve(&self, visibility: &Visibility) -> Self {
        let shown: BTreeMap<_, _> = self
            .plan
            .covers
            .iter()
            .filter(|(_, owned)| owned.len() > 1)
            .map(|(&(id, part), owned)| {
                let known = owned
                    .iter()
                    .filter_map(|&unit| Some((unit, visibility.get(&(id, unit))?)))
                    .collect::<Vec<_>>();
                // A waiting entrance hides its content, unless a smaller unit has already entered.
                let waiting = known.iter().any(|(unit, (first, last))| {
                    last.is_none()
                        && !first
                        && !known
                            .iter()
                            .any(|(other, (_, acted))| acted.is_some() && within(*other, *unit))
                });
                let last = known.iter().filter_map(|(_, (_, last))| *last);
                let last = last.max_by_key(|change| change.0);
                ((id, part), !waiting && last.is_none_or(|change| change.1))
            })
            .collect();
        Self {
            plan: Arc::clone(&self.plan),
            shown: shown.into(),
        }
    }
}

/// Whether each unit starts visible, and when that last changed. Later changes win.
pub(super) type Visibility = BTreeMap<Key, (bool, Option<(Change, bool)>)>;

impl Frame {
    /// Whether the effects leave any part of the object to be seen.
    pub(super) fn shows(&self, id: ObjectId) -> bool {
        let mut parts = self.steps.parts(id).peekable();
        parts.peek().is_none()
            || parts.any(|part| {
                self.steps
                    .around(&self.layers, (id, part))
                    .is_some_and(|around| {
                        around
                            .iter()
                            .all(|(_, p, _)| p.visible && p.opacity > 0. && p.scale > 0.)
                    })
            })
    }
}

impl Timeline {
    /// The parts to paint for an object, back to front. An object without effects is one part.
    pub fn parts(&self, target: ObjectId) -> Vec<Part> {
        let parts = self.steps.parts(target).collect::<Vec<_>>();
        if parts.is_empty() {
            vec![Part::Object]
        } else {
            parts
        }
    }

    /// Find the box of each text and chart unit, so that it grows, wipes and flies by itself.
    pub fn measure(
        &mut self,
        layout: Layout,
        viewport: Viewport,
        fonts: &mut Fonts,
    ) -> std::result::Result<(), RenderError> {
        let items = Arc::clone(&self.items);
        let keys = items
            .iter()
            .zip(&self.cues)
            .flat_map(|(item, cue)| cue.units.iter().map(|&unit| (item.target, unit)))
            .filter(|(_, part)| !matches!(part, Part::Object | Part::Background))
            .collect::<BTreeSet<_>>();
        let draws = keys
            .iter()
            .map(|&(id, part)| Draw::Part {
                id,
                part,
                angle: 0,
                rgba: [0, 0, 0, 255],
            })
            .collect::<Vec<_>>();
        let list = DisplayList::with_fonts(&self.source, 0, layout, viewport, &draws, fonts)?;
        let boxes = keys
            .into_iter()
            .zip(list.commands())
            .filter(|(_, command)| command.rgba()[3] != 0)
            .map(|(key, command)| {
                let area = command.rotated_bounds();
                let left = area.left.floor();
                let top = area.top.floor();
                let bounds = SlideRect {
                    left_emu: left as i64,
                    top_emu: top as i64,
                    width_emu: (area.right.ceil() - left).max(1.) as u64,
                    height_emu: (area.bottom.ceil() - top).max(1.) as u64,
                };
                (key, bounds)
            })
            .collect();
        Arc::make_mut(&mut self.steps.plan).boxes = boxes;
        Ok(())
    }
}
