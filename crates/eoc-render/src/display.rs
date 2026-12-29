use crate::geometry::Rotation;
use crate::{DevicePoint, DeviceRect, Layout, Point, Rect, RenderError, Viewport};
use eoc_model::{ModelError, Object, ObjectId, Shape, Snapshot, Version};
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
    Overlay {
        id: ObjectId,
        role: Overlay,
        bounds: Rect,
        rgba: [u8; 4],
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Command {
    pub target: Target,
    pub bounds: Rect,
    pub ellipse: bool,
    pub angle: i32,
    rgba: [u8; 4],
    rotation: Rotation,
}

impl Command {
    fn prepare(snapshot: &Snapshot, draw: Draw) -> Result<Self, RenderError> {
        let (target, bounds, ellipse, angle, rgba) = match draw {
            Draw::Drawing { id, angle, rgba } => {
                let Object::Drawing(drawing) = snapshot.model().object(id)? else {
                    return Err(RenderError::UnsupportedObject(id));
                };
                let ellipse = match drawing.shape {
                    Shape::Rectangle => false,
                    Shape::Ellipse => true,
                    Shape::Connector { .. } | Shape::TextBox(_) | Shape::Picture(_) => {
                        return Err(RenderError::UnsupportedObject(id));
                    }
                };
                let bounds = Rect::from_emu(
                    drawing.left_emu,
                    drawing.top_emu,
                    drawing.width_emu,
                    drawing.height_emu,
                )?;
                (Target::Drawing(id), bounds, ellipse, angle, rgba)
            }
            Draw::Overlay {
                id,
                role,
                bounds,
                rgba,
            } => {
                snapshot.model().object(id)?;
                bounds.validate()?;
                (Target::Overlay(id, role), bounds, false, 0, rgba)
            }
        };
        Ok(Self {
            target,
            bounds,
            ellipse,
            angle,
            rgba,
            rotation: Rotation::new(angle),
        })
    }

    pub fn rgba(&self) -> [u8; 4] {
        self.rgba
    }

    fn rotated_bounds(&self) -> Rect {
        let center = self.bounds.center();
        let corners = self
            .bounds
            .corners()
            .map(|p| self.rotation.apply(p.x, p.y, center.x, center.y));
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
        let (x, y) = self
            .rotation
            .inverse()
            .apply(point.x, point.y, center.x, center.y);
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

#[derive(Debug)]
pub struct DisplayList {
    pub(crate) key: FrameKey,
    pub(crate) commands: Vec<Command>,
}

impl DisplayList {
    pub fn new(
        snapshot: &Snapshot,
        resources: u64,
        layout: Layout,
        viewport: Viewport,
        draws: &[Draw],
    ) -> Result<Self, RenderError> {
        let mut commands = Vec::new();
        commands
            .try_reserve_exact(draws.len())
            .map_err(|_| RenderError::ResourceLimit)?;
        for &draw in draws {
            commands.push(Command::prepare(snapshot, draw)?);
        }
        let generation = NEXT_FRAME
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| ModelError::VersionExhausted)?;
        let key = FrameKey {
            version: snapshot.version(),
            resources,
            layout,
            viewport,
            generation,
        };
        Ok(Self { key, commands })
    }

    pub fn key(&self) -> FrameKey {
        self.key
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
            .rev()
            .find(|c| c.rgba[3] != 0 && c.contains(at))
            .map(|c| c.target))
    }
}
