//! Object, word and character morphs between two sampled slides of one snapshot.
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;

use eoc_model::{
    Drawing, ModelError, MorphMode, Object, ObjectId, Shape, SlideId, SlideRect, Snapshot, Version,
};
use eoc_render::{ImagePage, Layout, RenderError, Viewport, chart};
use eoc_text::Fonts;

use crate::preview;
use crate::timeline::{Frame, Part as Target, Pose};

mod look;
mod matching;
mod outline;
mod paint;
mod text;

use look::{Body, Look, Pair};
use matching::{Content, Kind, Node};

const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Model(ModelError),
    Render(RenderError),
    /// The two sampled frames do not belong to the snapshot.
    IncompatibleFrames,
    MissingSize,
    InvalidProgress,
    UnsupportedObject(ObjectId),
    /// The caller must supply the painted frame of this table.
    MissingImage(ObjectId),
    InvalidImage(ObjectId),
    Limit,
    Cancelled,
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

impl From<RenderError> for Error {
    fn from(value: RenderError) -> Self {
        match value {
            RenderError::ResourceLimit => Self::Limit,
            other => Self::Render(other),
        }
    }
}

impl From<preview::Error> for Error {
    fn from(value: preview::Error) -> Self {
        match value {
            preview::Error::Cancelled => Self::Cancelled,
            preview::Error::Limit => Self::Limit,
            preview::Error::InvalidGeometry | preview::Error::Uneven => {
                Self::Render(RenderError::InvalidGeometry)
            }
            preview::Error::IncompatibleFrames | preview::Error::MissingPose => {
                Self::IncompatibleFrames
            }
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Why an object fades instead of being interpolated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// A `!!` name occurs more than once on a slide.
    DuplicateName,
    /// A `!!` name has no counterpart.
    MissingTarget,
    /// A `!!` name belongs to different object types.
    TypeMismatch,
    /// Several copies of one object leave more than one possible counterpart.
    AmbiguousCopy,
    /// Contours differ in number, openness or nesting.
    Outline,
    Fill,
    Clip,
    PictureContent,
    ChartContent,
    TableContent,
    /// The text differs or wraps differently in object mode.
    TextContent,
    /// Text shadows and highlights are painted with the finished box only.
    TextEffect,
    /// Glow, soft edge, inner shadow and reflection are painted with the finished object only.
    Effect,
    /// A group effect or a skewed member needs the finished group.
    GroupEffect,
    /// An animation leaves the object scaled, clipped or partly visible.
    Animation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Issue {
    pub object: ObjectId,
    pub other: Option<ObjectId>,
    pub reason: Reason,
}

#[derive(Debug)]
enum Ink {
    Look(Box<Look>),
    /// A finished root object, painted from the source snapshot on one of the two slides.
    Original(ObjectId, usize),
}

#[derive(Debug)]
enum Part {
    Still(Ink),
    Fade { ink: Ink, enter: bool },
    Blend { from: Ink, to: Ink },
    Morph(Box<Pair>),
}

/// An immutable plan. Sampling is a pure function of progress, in either direction.
pub struct Morph {
    snapshot: Snapshot,
    frames: [Frame; 2],
    layout: Layout,
    mode: MorphMode,
    base: Vec<Part>,
    parts: Vec<Part>,
    ranks: Vec<[f64; 2]>,
    charts: BTreeMap<ObjectId, chart::ChartLayout>,
    tables: Vec<ObjectId>,
    reaches: BTreeMap<ObjectId, Reach>,
    pairs: Vec<(ObjectId, ObjectId)>,
    issues: Vec<Issue>,
}

/// Where the picture of a table lies beside its frame, in sizes of the frame.
#[derive(Clone, Copy)]
struct Reach {
    shift: [f64; 2],
    scale: [f64; 2],
}

enum Obstacle {
    Finished(Reason),
    Error(Error),
}

impl<T: Into<Error>> From<T> for Obstacle {
    fn from(value: T) -> Self {
        Self::Error(value.into())
    }
}

struct Leaf {
    node: Node,
    ink: Option<Ink>,
}

struct Collector<'a> {
    snapshot: &'a Snapshot,
    frame: &'a Frame,
    side: usize,
    fonts: &'a mut Fonts,
    charts: &'a mut BTreeMap<ObjectId, chart::ChartLayout>,
    tables: &'a mut Vec<ObjectId>,
    issues: &'a mut Vec<Issue>,
    leaves: Vec<Leaf>,
}

/// What the effects of one object leave to be drawn.
enum State {
    Hidden,
    /// The poses move the whole object. The hidden parts are missing from it.
    Placed {
        poses: Vec<Pose>,
        hidden: Vec<Target>,
    },
    /// Single parts are moved, scaled, clipped or half transparent.
    Apart,
}

fn still(pose: &Pose) -> bool {
    let level = pose.turn == 0. && pose.shear == 0.;
    pose.scale == 1. && pose.stretch == [1.; 2] && level && pose.mask.is_none()
}

fn plain(pose: &Pose) -> bool {
    still(pose) && pose.opacity == 1. && pose.offset_emu == [0., 0.]
}

fn gone(pose: &Pose) -> bool {
    pose.hidden()
}

impl Collector<'_> {
    fn state(&self, id: ObjectId) -> Result<State> {
        let parts = self.frame.steps.parts(id).collect::<Vec<_>>();
        let mut hidden = Vec::new();
        let mut shown = Vec::new();
        for &part in &parts {
            let around = self
                .frame
                .steps
                .around(&self.frame.layers, (id, part))
                .ok_or(Error::IncompatibleFrames)?;
            if around.iter().any(|(_, pose, _)| gone(pose)) {
                hidden.push(part);
            } else {
                shown.push(around);
            }
        }
        if parts.len() < 2 {
            return Ok(match shown.pop() {
                None if !parts.is_empty() => State::Hidden,
                around => State::Placed {
                    poses: around
                        .into_iter()
                        .flatten()
                        .map(|(_, pose, _)| pose)
                        .collect(),
                    hidden,
                },
            });
        }
        let Some(first) = shown.first() else {
            return Ok(State::Hidden);
        };
        let outer = |unit: Target| unit == Target::Object;
        if shown
            .iter()
            .flatten()
            .any(|(unit, pose, _)| !outer(*unit) && !plain(pose))
        {
            return Ok(State::Apart);
        }
        let poses = first
            .iter()
            .filter(|(unit, ..)| outer(*unit))
            .map(|(_, pose, _)| *pose)
            .collect();
        Ok(State::Placed { poses, hidden })
    }

    fn report(&mut self, object: ObjectId, reason: Reason) {
        self.issues.push(Issue {
            object,
            other: None,
            reason,
        });
    }

    fn node(&self, id: ObjectId, ancestors: Vec<usize>, drawn: bool) -> Result<Node> {
        let model = self.snapshot.model();
        let (kind, content) = match model.object(id)? {
            Object::Table(_) => (Kind::Table, Content::Plain),
            Object::Chart(_) => (Kind::Chart, Content::Plain),
            Object::Drawing(Drawing { shape, .. }) => match shape {
                Shape::Group(_) => (Kind::Group, Content::Plain),
                Shape::Connector { .. } => (Kind::Connector, Content::Plain),
                Shape::Picture(picture) => (Kind::Picture, Content::Picture(picture.data.clone())),
                Shape::TextBox(_) => (
                    Kind::Shape,
                    Content::Text(model.presented_box(id)?.text().to_owned()),
                ),
                Shape::Rectangle | Shape::StoryBox(_) => (Kind::Shape, Content::Rectangle),
                Shape::Ellipse => (Kind::Shape, Content::Ellipse),
                Shape::Path(path) => (Kind::Shape, Content::Path(path.clone())),
            },
            _ => return Err(Error::UnsupportedObject(id)),
        };
        Ok(Node {
            id,
            origin: model.copy_source(id).unwrap_or(id),
            name: model.slide_object_settings(id)?.name.clone(),
            ancestors,
            kind,
            content,
            drawn,
        })
    }

    fn structured(&mut self, id: ObjectId, frame: SlideRect) -> Result<()> {
        let poses = match self.state(id)? {
            State::Hidden => return Ok(()),
            State::Placed { poses, hidden } if hidden.is_empty() => poses,
            _ => {
                self.report(id, Reason::Animation);
                let node = self.node(id, Vec::new(), true)?;
                self.leaves.push(Leaf {
                    node,
                    ink: Some(Ink::Original(id, self.side)),
                });
                return Ok(());
            }
        };
        if poses.iter().any(|p| p.mask.is_some() || p.shear != 0.) {
            self.report(id, Reason::Animation);
        }
        let body = if matches!(self.snapshot.model().object(id)?, Object::Chart(_)) {
            let unit = eoc_render::EMU_PER_LOGICAL_PX as u64;
            let pixels =
                |n: u64| u32::try_from(((n + unit / 2) / unit).max(1)).map_err(|_| Error::Limit);
            let layout = chart::layout(
                self.snapshot,
                id,
                self.fonts,
                &eoc_text::TextStyle::default(),
                pixels(frame.width_emu)?,
                pixels(frame.height_emu)?,
            )?;
            self.charts.insert(id, layout);
            Body::Chart(id)
        } else {
            self.tables.push(id);
            Body::Table(id)
        };
        let mut look = Look::plain(frame, body);
        for pose in &poses {
            look.pose(pose);
        }
        let node = self.node(id, Vec::new(), true)?;
        self.leaves.push(Leaf {
            node,
            ink: Some(Ink::Look(Box::new(look))),
        });
        Ok(())
    }

    fn members(
        &mut self,
        layers: &[eoc_model::SlideObjectLayer],
    ) -> std::result::Result<(), Obstacle> {
        let model = self.snapshot.model();
        let mut owners: Vec<(usize, usize, Vec<Pose>)> = Vec::new();
        let mut skip = None;
        for layer in layers {
            if skip.is_some_and(|depth| depth < layer.depth) {
                continue;
            }
            skip = None;
            while owners.last().is_some_and(|o| o.0 >= layer.depth) {
                owners.pop();
            }
            let mut poses = owners.last().map(|o| o.2.clone()).unwrap_or_default();
            if !model.slide_object_visible(layer.id)? {
                skip = Some(layer.depth);
                continue;
            }
            let hidden = match self.state(layer.id)? {
                State::Hidden => {
                    skip = Some(layer.depth);
                    continue;
                }
                State::Placed { poses: own, hidden } if own.iter().all(still) => {
                    poses.extend(own);
                    hidden
                }
                _ => return Err(Obstacle::Finished(Reason::Animation)),
            };
            let ancestors = owners.iter().map(|o| o.1).collect();
            let Object::Drawing(drawing) = model.object(layer.id)? else {
                return Err(Error::UnsupportedObject(layer.id).into());
            };
            let group = matches!(drawing.shape, Shape::Group(_));
            if group
                && model
                    .drawing_style(layer.id)?
                    .is_some_and(|s| !s.transform_only())
            {
                return Err(Obstacle::Finished(Reason::GroupEffect));
            }
            let ink = if group {
                owners.push((layer.depth, self.leaves.len(), poses));
                None
            } else {
                let mut look = Look::new(model, self.fonts, layer.id, &hidden)?;
                for pose in &poses {
                    look.pose(pose);
                }
                Some(Ink::Look(Box::new(look)))
            };
            let node = self.node(layer.id, ancestors, !group)?;
            self.leaves.push(Leaf { node, ink });
        }
        Ok(())
    }

    fn run(mut self, cancelled: &mut dyn FnMut() -> bool) -> Result<Vec<Leaf>> {
        let model = self.snapshot.model();
        let layers = model.slide_layers(self.frame.slide)?;
        for span in layers.chunk_by(|_, next| next.depth > 0) {
            if cancelled() {
                return Err(Error::Cancelled);
            }
            let id = span[0].id;
            if !model.slide_object_visible(id)? {
                continue;
            }
            if !matches!(model.object(id)?, Object::Drawing(_)) {
                match model.slide_frame(id)? {
                    Some(frame) => self.structured(id, frame)?,
                    None if matches!(model.object(id)?, Object::Table(_)) => {}
                    None => return Err(Error::UnsupportedObject(id)),
                }
                continue;
            }
            let start = self.leaves.len();
            match self.members(span) {
                Ok(()) => {}
                Err(Obstacle::Error(error)) => return Err(error),
                Err(Obstacle::Finished(reason)) => {
                    self.leaves.truncate(start);
                    self.report(id, reason);
                    let node = self.node(id, Vec::new(), true)?;
                    self.leaves.push(Leaf {
                        node,
                        ink: Some(Ink::Original(id, self.side)),
                    });
                }
            }
        }
        Ok(self.leaves)
    }
}

/// Keeps `base` and puts every other item directly above its predecessor in `other`.
fn merge(base: &[usize], other: &[usize]) -> Vec<usize> {
    let known: BTreeSet<_> = base.iter().copied().collect();
    let mut follow = BTreeMap::<Option<usize>, Vec<usize>>::new();
    let mut anchor = None;
    for &item in other {
        if known.contains(&item) {
            anchor = Some(item);
        } else {
            follow.entry(anchor).or_default().push(item);
        }
    }
    let mut result = follow.remove(&None).unwrap_or_default();
    for &item in base {
        result.push(item);
        result.extend(follow.remove(&Some(item)).unwrap_or_default());
    }
    result
}

fn fields(
    model: &eoc_model::Model,
    fonts: &mut Fonts,
    frames: [&Frame; 2],
    size: SlideRect,
) -> Result<Vec<Part>> {
    let mut base = Vec::new();
    let backdrop = |slide| -> Result<Option<_>> {
        Ok(model.slide_background(slide)?.map(|fill| {
            let mut look = Look::plain(size, Body::Rectangle);
            look.fill = fill;
            look
        }))
    };
    let ink = |look| Ink::Look(Box::new(look));
    let [first, last] = [backdrop(frames[0].slide)?, backdrop(frames[1].slide)?];
    match (first, last) {
        (Some(a), Some(b)) if a.fill == b.fill => base.push(Part::Still(ink(a))),
        (Some(a), Some(b)) => base.push(Part::Blend {
            from: ink(a),
            to: ink(b),
        }),
        (Some(a), None) => base.push(Part::Fade {
            ink: ink(a),
            enter: false,
        }),
        (None, Some(b)) => base.push(Part::Fade {
            ink: ink(b),
            enter: true,
        }),
        (None, None) => {}
    }
    let mut incoming: Vec<_> = frames[1].fields.iter().collect();
    for old in frames[0].fields.iter() {
        let from = ink(Look::field(fonts, old.0, &old.1)?);
        if let Some(at) = incoming.iter().position(|new| new.0 == old.0) {
            let new = incoming.remove(at);
            base.push(if new.1 == old.1 {
                Part::Still(from)
            } else {
                Part::Blend {
                    from,
                    to: ink(Look::field(fonts, new.0, &new.1)?),
                }
            });
        } else {
            base.push(Part::Fade {
                ink: from,
                enter: false,
            });
        }
    }
    for new in incoming {
        base.push(Part::Fade {
            ink: ink(Look::field(fonts, new.0, &new.1)?),
            enter: true,
        });
    }
    Ok(base)
}

impl Morph {
    /// `from` is the last frame of the page being left and `to` the first frame of the target page.
    pub fn new(
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        from: &Frame,
        to: &Frame,
        mode: MorphMode,
    ) -> Result<Self> {
        Self::new_until(snapshot, fonts, from, to, mode, &mut || false)
    }

    pub fn new_until(
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        from: &Frame,
        to: &Frame,
        mode: MorphMode,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        if from.version != snapshot.version() || to.version != snapshot.version() {
            return Err(Error::IncompatibleFrames);
        }
        let model = snapshot.model();
        let size = model.slide_size().ok_or(Error::MissingSize)?;
        let extent = |v| NonZeroU64::new(v).ok_or(Error::MissingSize);
        let layout = Layout {
            content_width_emu: extent(size.width_emu)?,
            content_height_emu: extent(size.height_emu)?,
        };
        let page = SlideRect {
            left_emu: 0,
            top_emu: 0,
            width_emu: size.width_emu,
            height_emu: size.height_emu,
        };
        let base = fields(model, fonts, [from, to], page)?;
        let mut charts = BTreeMap::new();
        let mut tables = Vec::new();
        let mut issues = Vec::new();
        let mut collect = |frame, side| {
            Collector {
                snapshot,
                frame,
                side,
                fonts: &mut *fonts,
                charts: &mut charts,
                tables: &mut tables,
                issues: &mut issues,
                leaves: Vec::new(),
            }
            .run(cancelled)
        };
        let mut old = collect(from, 0)?;
        let mut new = collect(to, 1)?;
        let nodes = [&old, &new].map(|side| side.iter().map(|l| &l.node).collect::<Vec<_>>());
        let matched = matching::pair(&nodes[0], &nodes[1], &mut issues);
        let pairs = matched
            .iter()
            .map(|&(a, b)| (nodes[0][a].id, nodes[1][b].id))
            .collect();
        drop(nodes);

        let mut parts = Vec::new();
        let mut places: [Vec<Option<usize>>; 2] = [vec![None; old.len()], vec![None; new.len()]];
        for (a, b) in matched {
            let (Some(first), Some(last)) = (old[a].ink.take(), new[b].ink.take()) else {
                continue;
            };
            let ids = (old[a].node.id, new[b].node.id);
            places[0][a] = Some(parts.len());
            places[1][b] = Some(parts.len());
            parts.push(join(first, last, mode, |reason| {
                issues.push(Issue {
                    object: ids.0,
                    other: Some(ids.1),
                    reason,
                });
            }));
        }
        for (side, leaves) in [&mut old, &mut new].into_iter().enumerate() {
            for (index, leaf) in leaves.iter_mut().enumerate() {
                if let Some(ink) = leaf.ink.take() {
                    places[side][index] = Some(parts.len());
                    parts.push(Part::Fade {
                        ink,
                        enter: side == 1,
                    });
                }
            }
        }
        let orders = places.map(|side| side.into_iter().flatten().collect::<Vec<_>>());
        let mut ranks = vec![[0.; 2]; parts.len()];
        for side in 0..2 {
            let order = merge(&orders[side], &orders[1 - side]);
            for (rank, part) in order.into_iter().enumerate() {
                ranks[part][side] = rank as f64;
            }
        }
        issues.sort_unstable();
        issues.dedup();
        eprintln!(
            "stage=show_morph revision={} parts={} issues={}",
            snapshot.version().revision,
            parts.len(),
            issues.len()
        );
        Ok(Self {
            snapshot: snapshot.clone(),
            frames: [from.clone(), to.clone()],
            layout,
            mode,
            base,
            parts,
            ranks,
            charts,
            tables,
            reaches: BTreeMap::new(),
            pairs,
            issues,
        })
    }

    pub fn version(&self) -> Version {
        self.snapshot.version()
    }

    pub fn slides(&self) -> [SlideId; 2] {
        [self.frames[0].slide, self.frames[1].slide]
    }

    pub fn mode(&self) -> MorphMode {
        self.mode
    }

    /// Matched objects on the first and second slide, groups included.
    pub fn pairs(&self) -> &[(ObjectId, ObjectId)] {
        &self.pairs
    }

    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }

    /// Tables whose finished frames the caller passes to `frame` as straight RGBA8.
    pub fn tables(&self) -> &[ObjectId] {
        &self.tables
    }

    /// The picture of this table covers another area of its slide than the frame does.
    pub fn set_table_area(&mut self, id: ObjectId, area: SlideRect) -> Result<()> {
        let frame = self.snapshot.model().slide_frame(id)?;
        let frame = frame.ok_or(Error::UnsupportedObject(id))?;
        let center = |rect: SlideRect| {
            [
                rect.left_emu as f64 + rect.width_emu as f64 / 2.,
                rect.top_emu as f64 + rect.height_emu as f64 / 2.,
            ]
        };
        let size = |rect: SlideRect| [rect.width_emu as f64, rect.height_emu as f64];
        let ([from, to], [old, new]) = ([frame, area].map(center), [frame, area].map(size));
        let reach = Reach {
            shift: std::array::from_fn(|i| (to[i] - from[i]) / old[i]),
            scale: std::array::from_fn(|i| new[i] / old[i]),
        };
        self.reaches.insert(id, reach);
        Ok(())
    }

    /// A complete premultiplied RGBA8 viewport. Progress runs from 0 to 1, or back.
    pub fn frame(
        &self,
        fonts: &mut Fonts,
        viewport: Viewport,
        progress: f64,
        images: &BTreeMap<ObjectId, ImagePage>,
    ) -> Result<Vec<u8>> {
        self.frame_until(fonts, viewport, progress, images, &mut || false)
    }

    pub fn frame_until(
        &self,
        fonts: &mut Fonts,
        viewport: Viewport,
        progress: f64,
        images: &BTreeMap<ObjectId, ImagePage>,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<u8>> {
        if !(0.0..=1.).contains(&progress) {
            return Err(Error::InvalidProgress);
        }
        for id in &self.tables {
            let image = images.get(id).ok_or(Error::MissingImage(*id))?;
            let bytes = u64::from(image.width) * u64::from(image.height) * 4;
            if bytes == 0 || bytes != image.rgba.len() as u64 {
                return Err(Error::InvalidImage(*id));
            }
        }
        let mut order: Vec<_> = (0..self.parts.len()).collect();
        let rank = |i: usize| {
            let [a, b] = self.ranks[i];
            a + (b - a) * progress
        };
        order.sort_by(|&a, &b| {
            rank(a)
                .total_cmp(&rank(b))
                .then(self.ranks[a][1].total_cmp(&self.ranks[b][1]))
        });
        let parts = self
            .base
            .iter()
            .chain(order.into_iter().map(|i| &self.parts[i]));
        paint::frame(self, fonts, viewport, progress, images, parts, cancelled)
    }
}

fn join(from: Ink, to: Ink, mode: MorphMode, mut report: impl FnMut(Reason)) -> Part {
    let (Ink::Look(a), Ink::Look(b)) = (&from, &to) else {
        return Part::Blend { from, to };
    };
    match Pair::new(a, b, mode) {
        Ok(pair) => {
            if pair.text.replaced {
                report(Reason::TextContent);
            }
            Part::Morph(Box::new(pair))
        }
        Err(reason) => {
            report(reason);
            Part::Blend { from, to }
        }
    }
}
