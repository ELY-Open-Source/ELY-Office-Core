use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::memory::Priority;
use crate::model::tasks::TaskSpec;
use crate::model::{ChangeSet, DocumentId, ModelError, ObjectId, Snapshot, Version};
use crate::render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, FrameKey, Layer, Layout,
    RenderError, Target, Viewport,
};
use crate::text::{FontEnvironment, Fonts};
use crate::{Engine, EngineError, Queue, Reservation, Session, Task, TaskError, View};

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepaintReason {
    Viewport,
    Layout,
    Resources,
    Fonts,
    /// Results or external data changed. Their readers are not tracked per tile.
    Calculation,
    Theme,
    /// Page, master or workbook settings can affect any object.
    DocumentStructure,
}

/// Device pixels of `frame` that can differ from `base`.
#[derive(Clone, Debug, PartialEq)]
pub struct Invalidation {
    pub base: FrameKey,
    pub frame: FrameKey,
    pub regions: Vec<DeviceRect>,
    /// Why the whole viewport is listed.
    pub full: Option<RepaintReason>,
}

/// Drawing instructions together with the inputs needed to compare two frames.
pub struct Frame {
    list: DisplayList,
    snapshot: Snapshot,
    fonts: FontEnvironment,
}

fn whole(viewport: Viewport) -> DeviceRect {
    DeviceRect {
        x: 0,
        y: 0,
        width: viewport.width(),
        height: viewport.height(),
    }
}

fn intersect(a: DeviceRect, b: DeviceRect) -> Option<DeviceRect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = a.x.saturating_add(a.width).min(b.x.saturating_add(b.width));
    let bottom =
        a.y.saturating_add(a.height)
            .min(b.y.saturating_add(b.height));
    (x < right && y < bottom).then(|| DeviceRect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

fn join(regions: &mut Vec<DeviceRect>, mut next: DeviceRect) {
    while let Some(at) = regions.iter().position(|&r| intersect(r, next).is_some()) {
        let old = regions.swap_remove(at);
        let (x, y) = (old.x.min(next.x), old.y.min(next.y));
        next = DeviceRect {
            x,
            y,
            width: (old.x + old.width).max(next.x + next.width) - x,
            height: (old.y + old.height).max(next.y + next.height) - y,
        };
    }
    regions.push(next);
}

fn object(target: Target) -> ObjectId {
    match target {
        Target::Drawing(id) | Target::Overlay(id, _) => id,
    }
}

/// Objects whose drawing can differ between two snapshots. Everything else draws the same in the same view.
fn dirty(changes: &ChangeSet) -> BTreeSet<ObjectId> {
    let mut found = changes.invalidated.clone();
    found.extend(&changes.updated);
    found.extend(changes.cells.tables());
    found
}

/// What a new picture has to draw again after `base`, or `None` when a change can reach everything.
pub(crate) fn redrawn(base: &Snapshot, next: &Snapshot) -> Option<BTreeSet<ObjectId>> {
    if base.origin() != next.origin() {
        return None;
    }
    let changes = ChangeSet::between(base.model(), next.model());
    let shared = shared_change(base.version(), next.version(), &changes);
    shared.is_none().then(|| dirty(&changes))
}

impl Frame {
    pub fn key(&self) -> FrameKey {
        self.list.key()
    }

    pub fn list(&self) -> &DisplayList {
        &self.list
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    fn repaint_reason(&self, base: &Self, changes: &ChangeSet) -> Option<RepaintReason> {
        let (old, new) = (base.key(), self.key());
        [
            (old.viewport != new.viewport, RepaintReason::Viewport),
            (old.layout != new.layout, RepaintReason::Layout),
            (old.resources != new.resources, RepaintReason::Resources),
            (base.fonts != self.fonts, RepaintReason::Fonts),
        ]
        .into_iter()
        .find_map(|(changed, reason)| changed.then_some(reason))
        .or_else(|| shared_change(old.version, new.version, changes))
    }
}

/// A change that can reach any object of the document.
fn shared_change(old: Version, new: Version, changes: &ChangeSet) -> Option<RepaintReason> {
    [
        (
            old.calculation != new.calculation || old.external != new.external,
            RepaintReason::Calculation,
        ),
        (changes.theme, RepaintReason::Theme),
        (
            changes.workbook || !changes.slides.is_empty(),
            RepaintReason::DocumentStructure,
        ),
    ]
    .into_iter()
    .find_map(|(changed, reason)| changed.then_some(reason))
}

impl Frame {
    /// Compare with an earlier frame of the same document. Unprovable reuse becomes a full repaint.
    pub fn changes_since(&self, base: &Self) -> Result<Invalidation, RenderError> {
        let (old, new) = (base.key(), self.key());
        if old.version.document != new.version.document {
            return Err(ModelError::WrongDocument.into());
        }
        let changes = ChangeSet::between(base.snapshot.model(), self.snapshot.model());
        let mut result = Invalidation {
            base: old,
            frame: new,
            regions: Vec::new(),
            full: self.repaint_reason(base, &changes),
        };
        if let Some(reason) = result.full {
            eprintln!(
                "stage=repaint base={} frame={} reason={reason:?}",
                old.generation(),
                new.generation()
            );
            result.regions.push(whole(new.viewport));
            return Ok(result);
        }
        let dirty = dirty(&changes);
        let (before, after) = (base.list.commands(), self.list.commands());
        // A command kept at the same place in the paint order blends the same way.
        let same = |a: &crate::render::Command, b: &crate::render::Command| {
            a == b && !dirty.contains(&object(b.target))
        };
        let prefix = before
            .iter()
            .zip(after)
            .take_while(|(a, b)| same(a, b))
            .count();
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(a, b)| same(a, b))
            .count();
        let before = &before[prefix..before.len() - suffix];
        let after = &after[prefix..after.len() - suffix];
        let paired = before.len() == after.len();
        for (index, command) in before.iter().chain(after).enumerate() {
            let at = index % before.len().max(1);
            if paired && same(&before[at], &after[at]) {
                continue;
            }
            if let Some(area) = command.device_bounds(new.viewport) {
                join(&mut result.regions, area);
            }
        }
        result.regions.sort_by_key(|r| (r.y, r.x));
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    Srgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelInfo {
    pub format: PixelFormat,
    pub color_space: ColorSpace,
    pub premultiplied: bool,
    pub stride: usize,
    /// The area the pixels cover, in the frame's device coordinates.
    pub valid: DeviceRect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderArea {
    Viewport,
    Region(DeviceRect),
    /// Column and row on the frame's tile grid.
    Tiles(Vec<(u32, u32)>),
}

#[derive(Clone)]
pub struct RenderRequest {
    pub frame: Arc<Frame>,
    /// A frame the host still shows. Only pixels that differ from it are painted.
    pub base: Option<Arc<Frame>>,
    pub area: RenderArea,
    pub layer: Layer,
}

/// Keeps a tile's memory charged. Drop it once the last reader is done with the pixels.
pub struct ReleaseToken {
    id: u64,
    memory: Reservation,
}

impl ReleaseToken {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn held_bytes(&self) -> u64 {
        self.memory.bytes()
    }
}

pub struct Tile {
    pub pixels: CpuTile,
    pub token: ReleaseToken,
}

impl Tile {
    pub fn info(&self) -> PixelInfo {
        PixelInfo {
            format: PixelFormat::Rgba8,
            color_space: ColorSpace::Srgb,
            premultiplied: CpuTile::PREMULTIPLIED,
            stride: self.pixels.stride(),
            valid: self.pixels.area(),
        }
    }
}

/// Finished pixels. The task's completion is the signal that every tile is fully written.
pub struct Rendered {
    pub frame: FrameKey,
    pub base: Option<FrameKey>,
    /// Absent without a base frame.
    pub invalidation: Option<Invalidation>,
    pub tiles: Vec<Tile>,
}

fn grid(viewport: Viewport) -> impl Iterator<Item = DeviceRect> {
    (0..)
        .take_while(move |&row| viewport.tile_area(0, row).is_some())
        .flat_map(move |row| (0..).map_while(move |column| viewport.tile_area(column, row)))
}

fn areas(request: &RenderRequest) -> Result<Vec<DeviceRect>, RenderError> {
    let viewport = request.frame.key().viewport;
    match &request.area {
        RenderArea::Viewport => Ok(grid(viewport).collect()),
        RenderArea::Region(area) => {
            if intersect(*area, whole(viewport)) != Some(*area) {
                return Err(RenderError::InvalidTile);
            }
            Ok(grid(viewport)
                .filter_map(|tile| intersect(tile, *area))
                .collect())
        }
        RenderArea::Tiles(tiles) => tiles
            .iter()
            .map(|&(column, row)| {
                viewport
                    .tile_area(column, row)
                    .ok_or(RenderError::InvalidTile)
            })
            .collect(),
    }
}

impl Engine {
    /// Paint on the engine threads. Check `Session::check_frame` before showing the result.
    pub fn render(
        &self,
        queue: Queue,
        request: RenderRequest,
    ) -> Result<Task<Rendered, RenderError>, EngineError> {
        let limit = self.limits().tile_bytes;
        let spec = TaskSpec::new(queue).document(request.frame.key().version.document);
        self.start(spec, move |context| {
            context.check()?;
            let invalidation = request
                .base
                .as_ref()
                .map(|base| request.frame.changes_since(base))
                .transpose()
                .map_err(TaskError::Failed)?;
            let mut areas = areas(&request).map_err(TaskError::Failed)?;
            if let Some(changed) = &invalidation {
                areas = areas
                    .iter()
                    .flat_map(|&area| {
                        changed
                            .regions
                            .iter()
                            .filter_map(move |&region| intersect(area, region))
                    })
                    .collect();
            }
            let total = Some(areas.len() as u64);
            let document = request.frame.snapshot.scope();
            let scope = context.scope_on(document.as_ref(), Priority::Ordinary);
            let mut tiles = Vec::new();
            for (done, area) in areas.into_iter().enumerate() {
                context.check()?;
                context.progress(done as u64, total);
                let mut pixels = scope
                    .enter(|| request.frame.list.paint_layer(area, limit, request.layer))
                    .map_err(|error| match error {
                        RenderError::Memory(error) => TaskError::Memory(error),
                        error => TaskError::Failed(error),
                    })?;
                let memory = context.hold(pixels.take_charge());
                let id = NEXT_TOKEN
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                    .map_err(|_| TaskError::ResourceLimit)?;
                tiles.push(Tile {
                    pixels,
                    token: ReleaseToken { id, memory },
                });
            }
            context.progress(tiles.len() as u64, total);
            Ok(Rendered {
                frame: request.frame.key(),
                base: request.base.as_ref().map(|base| base.key()),
                invalidation,
                tiles,
            })
        })
    }
}

impl Session<'_> {
    /// Build instructions for the view's own viewport and make them its current frame.
    pub fn view_frame(
        &self,
        view: &mut View,
        draws: &[Draw],
        fonts: &mut Fonts,
    ) -> Result<Frame, RenderError> {
        let viewport = view.viewport().ok_or(RenderError::InvalidGeometry)?;
        let bound = self.bind_view(view)?;
        let list = self.frame_with_fonts(view, viewport, draws, fonts)?;
        if list.key().version != bound.snapshot().version() {
            view.frame = None;
            return Err(RenderError::StaleFrame);
        }
        Ok(Frame {
            list,
            snapshot: bound.snapshot().clone(),
            fonts: fonts.environment(),
        })
    }

    /// The next frame of a view that still shows `base`. Objects that cannot have changed are not drawn again.
    /// The result equals that of `view_frame`.
    pub fn next_view_frame(
        &self,
        view: &mut View,
        draws: &[Draw],
        fonts: &mut Fonts,
        base: &Frame,
    ) -> Result<Frame, RenderError> {
        let viewport = view.viewport().ok_or(RenderError::InvalidGeometry)?;
        let bound = self.bind_view(view)?;
        let snapshot = bound.snapshot();
        let old = base.key();
        let same = old.viewport == viewport
            && old.layout == view.layout()
            && old.resources == bound.resources()
            && base.fonts == fonts.environment();
        let dirty = same.then(|| redrawn(&base.snapshot, snapshot)).flatten();
        let Some(dirty) = dirty else {
            return self.view_frame(view, draws, fonts);
        };
        let list = self.work(view.document(), || {
            DisplayList::next(&base.list, snapshot, draws, fonts, |id| {
                !dirty.contains(&id)
            })
        })?;
        view.frame = Some(list.key());
        Ok(Frame {
            list,
            snapshot: snapshot.clone(),
            fonts: fonts.environment(),
        })
    }

    /// Fit the whole layout into `max_width` by `max_height` pixels without touching any view.
    pub fn thumbnail(
        &self,
        id: DocumentId,
        layout: Layout,
        draws: &[Draw],
        (max_width, max_height): (u32, u32),
        fonts: &mut Fonts,
    ) -> Result<Frame, RenderError> {
        let pixels = |emu: std::num::NonZeroU64| emu.get() as f64 / EMU_PER_LOGICAL_PX as f64;
        let (width, height) = (
            pixels(layout.content_width_emu),
            pixels(layout.content_height_emu),
        );
        let zoom = (f64::from(max_width) / width).min(f64::from(max_height) / height);
        let side = |length: f64, max: u32| ((length * zoom).round() as u32).clamp(1, max.max(1));
        let viewport = Viewport::new(side(width, max_width), side(height, max_height), zoom, 1.0)?;
        let bound = self.bind(id, layout)?;
        let list = self.work(id, || {
            DisplayList::with_fonts(
                bound.snapshot(),
                bound.resources(),
                layout,
                viewport,
                draws,
                fonts,
            )
        })?;
        Ok(Frame {
            list,
            snapshot: bound.snapshot().clone(),
            fonts: fonts.environment(),
        })
    }
}
