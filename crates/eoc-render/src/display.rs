use crate::ImageNotice;
use crate::geometry::Rotation;
use crate::graphic::{Builder, Ink, Medium};
use crate::{DevicePoint, DeviceRect, Layout, Point, Rect, RenderError, Viewport};
use eoc_model::memory::{self, Charge, Priority, Scope};
use eoc_model::{ModelError, ObjectId, SlideTransform, Snapshot, Version};
use eoc_text::Fonts;
use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_FRAME: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameKey {
    pub version: Version,
    pub resources: u64,
    pub layout: Layout,
    pub viewport: Viewport,
    generation: u64,
}

impl FrameKey {
    pub(crate) fn next(
        version: Version,
        resources: u64,
        layout: Layout,
        viewport: Viewport,
    ) -> Result<Self, RenderError> {
        let generation = NEXT_FRAME
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| ModelError::VersionExhausted)?;
        Ok(Self {
            version,
            resources,
            layout,
            viewport,
            generation,
        })
    }

    /// Whether both frames can be drawn as parts of one screen.
    pub(crate) fn fits(&self, other: &Self) -> bool {
        self.version == other.version
            && self.resources == other.resources
            && self.layout == other.layout
            && self.viewport == other.viewport
    }

    pub fn generation(self) -> u64 {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Caret(usize),
    Selection,
    Comment,
    DragHandle(u8),
}

/// A piece of an object that an animation can move or show on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Object,
    /// The shape's fill and outline without its text.
    Background,
    /// UTF-8 bytes of the presented text. An empty range is an empty paragraph.
    Text {
        start: usize,
        end: usize,
    },
    ChartFrame,
    Series(u32),
    Category(u32),
    Point {
        series: u32,
        category: u32,
    },
}

impl From<std::ops::Range<usize>> for Part {
    fn from(bytes: std::ops::Range<usize>) -> Self {
        Self::Text {
            start: bytes.start,
            end: bytes.end,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Drawing(ObjectId),
    Overlay(ObjectId, Overlay),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Draw {
    Drawing {
        id: ObjectId,
        angle: i32,
        rgba: [u8; 4],
    },
    /// One animation part, at the place it takes in the whole object.
    Part {
        id: ObjectId,
        part: Part,
        angle: i32,
        rgba: [u8; 4],
    },
    PicturePage {
        id: ObjectId,
        page_index: u32,
        angle: i32,
        opacity: u8,
    },
    Overlay {
        id: ObjectId,
        role: Overlay,
        bounds: Rect,
        rgba: [u8; 4],
    },
}

impl Draw {
    pub fn id(&self) -> ObjectId {
        match *self {
            Self::Drawing { id, .. }
            | Self::Part { id, .. }
            | Self::PicturePage { id, .. }
            | Self::Overlay { id, .. } => id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Command {
    pub target: Target,
    /// In document coordinates, or in the group's child space for a member drawn on its own.
    pub bounds: Rect,
    pub ellipse: bool,
    pub angle: i32,
    pub(crate) rgba: [u8; 4],
    pub(crate) rotation: Rotation,
    pub(crate) coverage: Rect,
    // The composed group transform and its inverse for a member drawn on its own.
    pub(crate) place: Option<[SlideTransform; 2]>,
}

impl Command {
    pub(crate) fn local(&self, point: Point) -> Point {
        if let Some([_, inverse]) = self.place {
            let [x, y] = inverse.apply([point.x, point.y]);
            return Point { x, y };
        }
        let center = self.bounds.center();
        let (x, y) = self
            .rotation
            .inverse()
            .apply(point.x, point.y, center.x, center.y);
        Point { x, y }
    }

    /// The place on the slide of a point of the object.
    pub(crate) fn placed(&self, Point { x, y }: Point) -> Point {
        let (x, y) = match self.place {
            Some([place, _]) => place.apply([x, y]).into(),
            None => {
                let center = self.bounds.center();
                self.rotation.apply(x, y, center.x, center.y)
            }
        };
        Point { x, y }
    }

    pub fn rgba(&self) -> [u8; 4] {
        self.rgba
    }

    /// The drawn area on the slide after rotation, including a shadow.
    pub fn rotated_bounds(&self) -> Rect {
        let corners = self.coverage.corners().map(|p| {
            let Point { x, y } = self.placed(p);
            (x, y)
        });
        Rect {
            left: corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min),
            top: corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min),
            right: corners
                .iter()
                .map(|p| p.0)
                .fold(f64::NEG_INFINITY, f64::max),
            bottom: corners
                .iter()
                .map(|p| p.1)
                .fold(f64::NEG_INFINITY, f64::max),
        }
    }

    pub fn device_bounds(&self, viewport: Viewport) -> Option<DeviceRect> {
        viewport.device_bounds(self.rotated_bounds())
    }

    pub(crate) fn contains(&self, point: Point) -> bool {
        let center = self.bounds.center();
        let Point { x, y } = self.local(point);
        if !self.bounds.contains(Point { x, y }) {
            return false;
        }
        if !self.ellipse {
            return true;
        }
        let dx = 2. * (x - center.x) / (self.bounds.right - self.bounds.left);
        let dy = 2. * (y - center.y) / (self.bounds.bottom - self.bounds.top);
        dx * dx + dy * dy <= 1.
    }
}

/// One prepared object. Frames that show it unchanged share it together with its memory charge.
#[derive(Debug)]
pub(crate) struct Prepared {
    draw: Draw,
    ink: Ink,
    notices: Vec<(ObjectId, ImageNotice)>,
    /// Pixel bytes that this object takes from the limit of a frame.
    cost: usize,
    _room: Vec<Charge>,
}

impl Deref for Prepared {
    type Target = Ink;

    fn deref(&self) -> &Ink {
        &self.ink
    }
}

#[derive(Debug)]
pub struct DisplayList {
    pub(crate) key: FrameKey,
    pub(crate) commands: Vec<Command>,
    pub(crate) inks: Vec<Arc<Prepared>>,
    notices: Vec<(ObjectId, ImageNotice)>,
    // Tiles painted later belong to the document that this frame shows.
    pub(crate) scope: Option<Scope>,
    reused: usize,
    medium: Medium,
}

impl DisplayList {
    pub fn new(
        snapshot: &Snapshot,
        resources: u64,
        layout: Layout,
        viewport: Viewport,
        draws: &[Draw],
    ) -> Result<Self, RenderError> {
        Self::with_fonts(
            snapshot,
            resources,
            layout,
            viewport,
            draws,
            &mut Fonts::default(),
        )
    }

    pub fn with_fonts(
        snapshot: &Snapshot,
        resources: u64,
        layout: Layout,
        viewport: Viewport,
        draws: &[Draw],
        fonts: &mut Fonts,
    ) -> Result<Self, RenderError> {
        let medium = Medium::Window;
        Self::drawn_for(medium, snapshot, resources, layout, viewport, draws, fonts)
    }

    /// Like `with_fonts`, for another medium than a window.
    pub fn drawn_for(
        medium: Medium,
        snapshot: &Snapshot,
        resources: u64,
        layout: Layout,
        viewport: Viewport,
        draws: &[Draw],
        fonts: &mut Fonts,
    ) -> Result<Self, RenderError> {
        let place = (resources, layout, viewport, medium);
        Self::build(snapshot, place, draws, fonts, |_| None)
    }

    /// Like `with_fonts` for the view of `base`, taking over what `base` prepared for objects that `kept` accepts.
    /// The caller guarantees that these objects, the fonts and the resources are the same as in `base`.
    pub fn next(
        base: &Self,
        snapshot: &Snapshot,
        draws: &[Draw],
        fonts: &mut Fonts,
        kept: impl Fn(ObjectId) -> bool,
    ) -> Result<Self, RenderError> {
        let FrameKey {
            resources,
            layout,
            viewport,
            ..
        } = base.key;
        let mut known = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (index, ink) in base.inks.iter().enumerate() {
            known.entry(ink.draw.id()).or_default().push(index);
        }
        Self::build(
            snapshot,
            (resources, layout, viewport, base.medium),
            draws,
            fonts,
            |draw| {
                let index = known.get(&draw.id()).filter(|_| kept(draw.id()))?;
                let index = index.iter().find(|&&at| base.inks[at].draw == *draw)?;
                Some((base.commands[*index], Arc::clone(&base.inks[*index])))
            },
        )
    }

    /// How many objects were taken over from the frame before.
    pub fn reused(&self) -> usize {
        self.reused
    }

    fn build(
        snapshot: &Snapshot,
        (resources, layout, viewport, medium): (u64, Layout, Viewport, Medium),
        draws: &[Draw],
        fonts: &mut Fonts,
        find: impl Fn(&Draw) -> Option<(Command, Arc<Prepared>)>,
    ) -> Result<Self, RenderError> {
        let mut commands = Vec::new();
        let mut inks = Vec::new();
        let mut builder = Builder::new(snapshot, fonts, viewport, medium);
        inks.try_reserve_exact(draws.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        commands
            .try_reserve_exact(draws.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        let mut notices = Vec::new();
        let mut reused = 0;
        for &draw in draws {
            let (command, ink) = if let Some(found) = find(&draw) {
                builder.spend(found.1.cost)?;
                reused += 1;
                found
            } else {
                let before = builder.remaining();
                let (prepared, room) = memory::collect(|| builder.prepare(draw));
                let (command, ink) = prepared?;
                let ink = Prepared {
                    draw,
                    ink,
                    notices: builder.take_notices(),
                    cost: before - builder.remaining(),
                    _room: room,
                };
                (command, Arc::new(ink))
            };
            notices.extend_from_slice(&ink.notices);
            commands.push(command);
            inks.push(ink);
        }
        let key = FrameKey::next(snapshot.version(), resources, layout, viewport)?;
        Ok(Self {
            key,
            commands,
            inks,
            notices,
            scope: memory::current()
                .map(|scope| scope.for_document().with_priority(Priority::Ordinary)),
            reused,
            medium,
        })
    }

    pub fn key(&self) -> FrameKey {
        self.key
    }

    pub fn notices(&self) -> &[(ObjectId, ImageNotice)] {
        &self.notices
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }

    pub fn hit(&self, point: DevicePoint) -> Result<Option<Target>, RenderError> {
        let viewport = self.key.viewport;
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(RenderError::InvalidGeometry);
        }
        if !(0.0..f64::from(viewport.width())).contains(&point.x)
            || !(0.0..f64::from(viewport.height())).contains(&point.y)
        {
            return Ok(None);
        }
        let at = viewport.unproject(point)?;
        Ok(self
            .commands
            .iter()
            .zip(&self.inks)
            .rev()
            .find(|(c, ink)| ink.color(c, at)[3] != 0)
            .map(|(c, _)| c.target))
    }
}
