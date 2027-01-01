use std::collections::HashMap;
use std::ops::Range;

use eoc_model::memory::{Category, Charge, Scope, on_behalf, vector};
use sha2::{Digest as _, Sha256};

use crate::image::MAX_PIXEL_BYTES;
use crate::scene::{ImageFrame, PixelFormat, Scene, SceneLayer, Source, intersects};
use crate::simd::Kernels;
use crate::{DeviceRect, DisplayList, FrameKey, Passage, RenderError, Target, Viewport, nearest};

/// Side of a cached tile in device pixels.
pub const TILE: u32 = 256;
const BLACK: [u8; 4] = [0, 0, 0, 255];
const TILE_BYTES: usize = (TILE * TILE * 4) as usize;
/// Scroll distances closer than this share one sampling origin.
const ORIGIN_STEPS: f64 = (1 << 20) as f64;

/// Long enough to read the slopes of a transform without rounding.
pub(crate) const UNIT: f64 = (1u64 << 32) as f64;

pub(crate) type Digest = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The area was not on screen in the previous frame.
    Exposed,
    Content,
    Scale,
    SamplingOrigin,
    /// A rotated view cannot prove that moved content is unchanged.
    Rotated,
    /// The tile left the cache to stay within its limit.
    Evicted,
    /// A new device or a new receiver holds no tiles yet.
    NewStore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redraw {
    pub area: DeviceRect,
    pub reason: Reason,
}

#[derive(Debug)]
pub(crate) struct Tile {
    pub(crate) digest: Digest,
    pub(crate) commands: Vec<usize>,
    pub(crate) view: Viewport,
    /// The part of `view` that fills the tile from its top left corner.
    pub(crate) area: DeviceRect,
    cell: [u64; 2],
    stamp: Stamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    ratio: u64,
    phase: [u64; 2],
    turned: Option<[u64; 11]>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spot {
    pub(crate) tile: usize,
    /// Position on screen before mirroring.
    pub(crate) local: DeviceRect,
    pub(crate) inset: [u32; 2],
}

#[derive(Debug)]
pub(crate) struct Plan {
    pub(crate) tiles: Vec<Tile>,
    pub(crate) spots: Vec<Spot>,
    pub(crate) mirrored: bool,
}

#[derive(Clone, Copy)]
struct Strip {
    tile: u64,
    phase: f64,
    start: u32,
    length: u32,
    inset: u32,
}

/// Splits a screen axis at the frozen edge.
fn bands([frozen, _]: [f64; 2], length: u32) -> [Range<u32>; 2] {
    let edge = (frozen - 0.5).ceil().clamp(0., f64::from(length)) as u32;
    [0..edge, edge..length]
}

fn strips(pane: [f64; 2], length: u32) -> Vec<Strip> {
    let mut result = Vec::new();
    let steps = (pane[1].fract() * ORIGIN_STEPS).round();
    let carry = steps == ORIGIN_STEPS;
    let base = pane[1].trunc() as u64 + u64::from(carry);
    let phase = if carry { 0. } else { steps / ORIGIN_STEPS };
    for (band, shift, phase) in bands(pane, length)
        .into_iter()
        .zip([(0, 0.), (base, phase)])
        .map(|(band, (shift, phase))| (band, shift, phase))
    {
        let mut start = band.start;
        while start < band.end {
            let at = u64::from(start) + shift;
            let inset = (at % u64::from(TILE)) as u32;
            let size = (TILE - inset).min(band.end - start);
            result.push(Strip {
                tile: at / u64::from(TILE),
                phase,
                start,
                length: size,
                inset,
            });
            start += size;
        }
    }
    result
}

fn floats(hash: &mut Sha256, values: impl IntoIterator<Item = f64>) {
    for value in values {
        hash.update(value.to_le_bytes());
    }
}

fn numbers(hash: &mut Sha256, values: impl IntoIterator<Item = u64>) {
    for value in values {
        hash.update(value.to_le_bytes());
    }
}

fn framed(hash: &mut Sha256, frame: &ImageFrame) {
    floats(hash, frame.corners.as_flattened().iter().copied());
    floats(hash, frame.crop);
    hash.update([frame.smooth.into()]);
}

fn rect_numbers(area: DeviceRect) -> [u64; 4] {
    [area.x, area.y, area.width, area.height].map(u64::from)
}

fn hash_command(hash: &mut Sha256, list: &DisplayList, index: usize) {
    let command = &list.commands[index];
    for rect in std::iter::once(command.bounds).chain(list.inks[index].extents()) {
        floats(hash, [rect.left, rect.top, rect.right, rect.bottom]);
    }
    if let Some([place, _]) = command.place {
        for at in [[0., 0.], [UNIT, 0.], [0., UNIT]] {
            floats(hash, place.apply(at));
        }
    }
    hash.update([command.place.is_some().into()]);
    hash.update(command.angle.to_le_bytes());
    hash.update(command.rgba());
    hash.update([command.ellipse.into()]);
    hash.update(list.inks[index].digest());
}

/// The number of commands below the trailing carets, selections, comments and handles.
pub(crate) fn content_length(list: &DisplayList) -> usize {
    let trailing = list
        .commands()
        .iter()
        .rev()
        .take_while(|c| matches!(c.target, Target::Overlay(..)));
    list.commands().len() - trailing.count()
}

fn grid(viewport: Viewport) -> impl Iterator<Item = DeviceRect> {
    let (width, height) = (viewport.width(), viewport.height());
    (0..height).step_by(TILE as usize).flat_map(move |y| {
        (0..width).step_by(TILE as usize).map(move |x| DeviceRect {
            x,
            y,
            width: TILE.min(width - x),
            height: TILE.min(height - y),
        })
    })
}

impl Plan {
    /// Tiles for the first `length` commands. Empty tiles are left out.
    pub(crate) fn new(list: &DisplayList, length: usize) -> Result<Self, RenderError> {
        if list.key.viewport.is_rotated() {
            Ok(Self::turned(list, length))
        } else {
            Self::anchored(list, length)
        }
    }

    fn turned(list: &DisplayList, length: usize) -> Self {
        let view = list.key.viewport;
        let bounds = visible(list, length);
        let mut plan = Self {
            tiles: Vec::new(),
            spots: Vec::new(),
            mirrored: false,
        };
        for area in grid(view) {
            let commands = touching(&bounds, area);
            if commands.is_empty() {
                continue;
            }
            let mut hash = Sha256::new();
            hash.update(b"turned");
            numbers(&mut hash, view.bits());
            numbers(&mut hash, rect_numbers(area));
            for &index in &commands {
                hash_command(&mut hash, list, index);
            }
            plan.spots.push(Spot {
                tile: plan.tiles.len(),
                local: area,
                inset: [0; 2],
            });
            plan.tiles.push(Tile {
                digest: hash.finalize().into(),
                commands,
                view,
                area,
                cell: [area.x, area.y].map(u64::from),
                stamp: Stamp {
                    ratio: view.ratio().to_bits(),
                    phase: [0; 2],
                    turned: Some(view.bits()),
                },
            });
        }
        plan
    }

    fn anchored(list: &DisplayList, length: usize) -> Result<Self, RenderError> {
        let view = list.key.viewport;
        let [x_pane, y_pane] = view.panes();
        let columns = strips(x_pane, view.width());
        let rows = strips(y_pane, view.height());
        let mut cells = vec![Vec::new(); columns.len() * rows.len()];
        let side = f64::from(TILE);
        let step = view.emu_per_pixel();
        for (index, command) in list.commands[..length].iter().enumerate() {
            if command.rgba()[3] == 0 {
                continue;
            }
            let area = command.rotated_bounds();
            let near = |strip: &Strip, low: f64, high: f64| {
                let start = strip.tile as f64 * side + strip.phase;
                low / step < start + side + 0.01 && high / step > start - 0.01
            };
            for (y, _) in rows
                .iter()
                .enumerate()
                .filter(|(_, s)| near(s, area.top, area.bottom))
            {
                for (x, _) in columns
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| near(s, area.left, area.right))
                {
                    cells[y * columns.len() + x].push(index);
                }
            }
        }
        let mut plan = Self {
            tiles: Vec::new(),
            spots: Vec::new(),
            mirrored: view.is_mirrored(),
        };
        let mut known = HashMap::new();
        for (index, commands) in cells.into_iter().enumerate() {
            if commands.is_empty() {
                continue;
            }
            let (row, column) = (rows[index / columns.len()], columns[index % columns.len()]);
            let phase = [column.phase, row.phase].map(f64::to_bits);
            let ratio = view.ratio().to_bits();
            let mut hash = Sha256::new();
            hash.update(b"anchored");
            numbers(
                &mut hash,
                [ratio, column.tile, row.tile, phase[0], phase[1]],
            );
            for &index in &commands {
                hash_command(&mut hash, list, index);
            }
            let digest = hash.finalize().into();
            let tile = match known.get(&digest) {
                Some(&tile) => tile,
                None => {
                    let origin = [
                        column.tile as f64 * side + column.phase,
                        row.tile as f64 * side + row.phase,
                    ];
                    plan.tiles.push(Tile {
                        digest,
                        commands,
                        view: view.content(TILE, origin)?,
                        area: DeviceRect {
                            x: 0,
                            y: 0,
                            width: TILE,
                            height: TILE,
                        },
                        cell: [column.tile, row.tile],
                        stamp: Stamp {
                            ratio,
                            phase,
                            turned: None,
                        },
                    });
                    known.insert(digest, plan.tiles.len() - 1);
                    plan.tiles.len() - 1
                }
            };
            plan.spots.push(Spot {
                tile,
                local: DeviceRect {
                    x: column.start,
                    y: row.start,
                    width: column.length,
                    height: row.length,
                },
                inset: [column.inset, row.inset],
            });
        }
        Ok(plan)
    }

    pub(crate) fn screen(&self, spot: &Spot, viewport: Viewport) -> DeviceRect {
        let mut area = spot.local;
        if self.mirrored {
            area.x = viewport.width() - area.x - area.width;
        }
        area
    }
}

/// Screen bounds of the drawn commands, by index.
fn visible(list: &DisplayList, length: usize) -> Vec<(usize, DeviceRect)> {
    list.commands[..length]
        .iter()
        .enumerate()
        .filter(|(_, c)| c.rgba()[3] != 0)
        .filter_map(|(i, c)| Some((i, c.device_bounds(list.key.viewport)?)))
        .collect()
}

fn touching(bounds: &[(usize, DeviceRect)], area: DeviceRect) -> Vec<usize> {
    bounds
        .iter()
        .filter(|(_, b)| intersects(*b, area))
        .map(|(i, _)| *i)
        .collect()
}

/// Transparent pixels charged to the document that they show.
pub(crate) fn allocate(
    scope: Option<&Scope>,
    count: usize,
) -> Result<(Vec<[u8; 4]>, Charge), RenderError> {
    let (mut pixels, room) = on_behalf(scope, || vector(Category::Tiles, count))?;
    pixels.resize(count, [0; 4]);
    Ok((pixels, room))
}

impl Tile {
    /// Premultiplied RGBA8 pixels of `area`, without row padding.
    pub(crate) fn paint(&self, list: &DisplayList) -> Result<(Vec<[u8; 4]>, Charge), RenderError> {
        let count = self.area.width as usize * self.area.height as usize;
        let (mut pixels, room) = allocate(list.scope.as_ref(), count)?;
        let commands = self.commands.iter().copied();
        list.blend(self.view, self.area, commands, &mut pixels);
        Ok((pixels, room))
    }
}

/// Remembers what each cell showed last, to explain why a tile is drawn again.
#[derive(Debug, Default)]
pub(crate) struct History {
    cells: HashMap<(usize, [u64; 2]), (Digest, Stamp)>,
    started: bool,
}

impl History {
    pub(crate) fn reason(&self, layer: usize, tile: &Tile) -> Reason {
        let Some((digest, stamp)) = self.cells.get(&(layer, tile.cell)) else {
            return if self.started {
                Reason::Exposed
            } else {
                Reason::NewStore
            };
        };
        if *digest == tile.digest {
            Reason::Evicted
        } else if stamp.ratio != tile.stamp.ratio {
            Reason::Scale
        } else if stamp.turned != tile.stamp.turned {
            Reason::Rotated
        } else if stamp.phase != tile.stamp.phase {
            Reason::SamplingOrigin
        } else {
            Reason::Content
        }
    }

    pub(crate) fn replace<'a>(&mut self, tiles: impl Iterator<Item = (usize, &'a Tile)>) {
        self.started = true;
        self.cells = tiles
            .map(|(layer, tile)| ((layer, tile.cell), (tile.digest, tile.stamp)))
            .collect();
    }
}

/// A solid rectangle of the interaction layer, in straight sRGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fill {
    pub area: DeviceRect,
    pub rgba: [u8; 4],
}

fn first(range: Range<u32>, reached: impl Fn(u32) -> bool) -> u32 {
    let (mut low, mut high) = (range.start, range.end);
    while low < high {
        let middle = low.midpoint(high);
        if reached(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// Exact pixel rectangles of the unrotated overlays from index `start` on.
pub(crate) fn fills(list: &DisplayList, start: usize) -> Vec<Fill> {
    let viewport = list.key.viewport;
    let view = viewport.unmirrored();
    let [x_pane, y_pane] = view.panes();
    let mut result = Vec::new();
    for command in &list.commands[start..] {
        if command.rgba()[3] == 0 {
            continue;
        }
        let bounds = command.bounds;
        let rows = bands(y_pane, view.height()).map(|band| {
            let at = |y: u32| view.sample(0.5, f64::from(y) + 0.5).y;
            first(band.clone(), |y| at(y) >= bounds.top)..first(band, |y| at(y) >= bounds.bottom)
        });
        let columns = bands(x_pane, view.width()).map(|band| {
            let at = |x: u32| view.sample(f64::from(x) + 0.5, 0.5).x;
            first(band.clone(), |x| at(x) >= bounds.left)..first(band, |x| at(x) >= bounds.right)
        });
        for y in rows.iter().filter(|r| !r.is_empty()) {
            for x in columns.iter().filter(|r| !r.is_empty()) {
                let left = if viewport.is_mirrored() {
                    view.width() - x.end
                } else {
                    x.start
                };
                result.push(Fill {
                    area: DeviceRect {
                        x: left,
                        y: y.start,
                        width: x.end - x.start,
                        height: y.end - y.start,
                    },
                    rgba: command.rgba(),
                });
            }
        }
    }
    result
}

/// The screen and layer ranges that one layer contributes to a screen area.
struct Reach {
    target: DeviceRect,
    source: DeviceRect,
}

fn reach(layer: &SceneLayer, viewport: Viewport, area: DeviceRect) -> Option<Reach> {
    let limits = [viewport.width(), viewport.height()];
    let bounds = match &layer.source {
        Source::List(_) => [0., 0., f64::from(limits[0]), f64::from(limits[1])],
        Source::Image(_, frame) | Source::Plate(_, frame) => frame.bounds(),
    };
    let placement = layer.placement;
    if placement.opacity == 0. {
        return None;
    }
    let low = [area.x, area.y];
    let high = [area.x + area.width, area.y + area.height];
    let axes = [0, 1].map(|axis| {
        let range = placement.target(axis, bounds[axis], bounds[axis + 2], limits[axis]);
        let target = range.start.max(low[axis])..range.end.min(high[axis]);
        if target.is_empty() {
            return None;
        }
        let last = limits[axis] - 1;
        let start = (nearest(placement.source(axis, target.start)) as u32).min(last);
        let end = (nearest(placement.source(axis, target.end - 1)) as u32).min(last) + 1;
        Some((target, start..end))
    });
    let [Some((tx, sx)), Some((ty, sy))] = axes else {
        return None;
    };
    let rect = |x: &Range<u32>, y: &Range<u32>| DeviceRect {
        x: x.start,
        y: y.start,
        width: x.end - x.start,
        height: y.end - y.start,
    };
    Some(Reach {
        target: rect(&tx, &ty),
        source: rect(&sx, &sy),
    })
}

struct Composite<'a> {
    scene: &'a Scene,
    base: [u8; 4],
    bounds: Vec<Vec<(usize, DeviceRect)>>,
}

impl<'a> Composite<'a> {
    /// The pages of a transition stay transparent until they are mixed.
    fn new(scene: &'a Scene, opaque: bool) -> Self {
        let base = if opaque { BLACK } else { [0; 4] };
        let bounds = scene
            .layers()
            .iter()
            .map(|layer| match &layer.source {
                Source::List(list) => visible(list, list.commands.len()),
                Source::Image(..) | Source::Plate(..) => Vec::new(),
            })
            .collect();
        Self {
            scene,
            base,
            bounds,
        }
    }

    fn digest(&self, area: DeviceRect) -> Option<Digest> {
        let view = self.scene.viewport();
        let mut hash = Sha256::new();
        hash.update(b"composite");
        numbers(&mut hash, view.bits());
        numbers(&mut hash, rect_numbers(area));
        hash.update(self.base);
        let mut used = self.base != [0; 4];
        for (layer, bounds) in self.scene.layers().iter().zip(&self.bounds) {
            let Some(reach) = reach(layer, view, area) else {
                continue;
            };
            let placement = layer.placement;
            let [x, y] = placement.offset;
            match &layer.source {
                Source::List(list) => {
                    let commands = touching(bounds, reach.source);
                    if commands.is_empty() {
                        continue;
                    }
                    for index in commands {
                        hash_command(&mut hash, list, index);
                    }
                }
                Source::Image(image, frame) => {
                    numbers(&mut hash, [image.id, image.revision]);
                    framed(&mut hash, frame);
                }
                Source::Plate(plate, frame) => {
                    hash.update(plate.digest());
                    framed(&mut hash, frame);
                }
            }
            used = true;
            floats(&mut hash, [placement.scale, x, y, placement.opacity]);
            numbers(&mut hash, rect_numbers(reach.target));
            hash.update(b"layer");
        }
        used.then(|| hash.finalize().into())
    }

    fn paint(&self, area: DeviceRect) -> Result<(Vec<[u8; 4]>, Charge), RenderError> {
        let kernels = Kernels::active();
        let scope = self.scene.scope();
        let (mut pixels, room) = allocate(scope, area.width as usize * area.height as usize)?;
        pixels.fill(self.base);
        let mut line = Vec::with_capacity(area.width as usize);
        for (layer, bounds) in self.scene.layers().iter().zip(&self.bounds) {
            let Some(Reach { target, source }) = reach(layer, self.scene.viewport(), area) else {
                continue;
            };
            let placement = layer.placement;
            let picture = match &layer.source {
                Source::List(_) => None,
                Source::Image(image, frame) => Some((&**image, frame)),
                Source::Plate(plate, frame) => Some((on_behalf(scope, || plate.image())?, frame)),
            };
            let (painted, _room) = match &layer.source {
                Source::List(list) => {
                    let count = source.width as usize * source.height as usize;
                    let (mut painted, room) = allocate(scope, count)?;
                    let commands = touching(bounds, source).into_iter();
                    list.blend(self.scene.viewport(), source, commands, &mut painted);
                    (painted, room)
                }
                Source::Image(..) | Source::Plate(..) => Default::default(),
            };
            for y in target.y..target.y + target.height {
                let v = placement.source(1, y);
                line.clear();
                line.extend((target.x..target.x + target.width).map(|x| {
                    let u = placement.source(0, x);
                    let front = if let Some((image, frame)) = picture {
                        image.sample(frame, None, u, v)
                    } else {
                        let column =
                            (nearest(u) as u32).clamp(source.x, source.x + source.width - 1);
                        let row = (nearest(v) as u32).clamp(source.y, source.y + source.height - 1);
                        let start = (row - source.y) as usize * source.width as usize;
                        painted[start + (column - source.x) as usize]
                    };
                    if placement.opacity < 1. {
                        front.map(|n| (f64::from(n) * placement.opacity).round() as u8)
                    } else {
                        front
                    }
                }));
                let start =
                    (y - area.y) as usize * area.width as usize + (target.x - area.x) as usize;
                let row = &mut pixels[start..start + line.len()];
                kernels.blend(row.as_flattened_mut(), line.as_flattened());
            }
        }
        Ok((pixels, room))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileFormat {
    pub pixels: PixelFormat,
    /// Each row starts at a multiple of this many bytes.
    pub row_alignment: u32,
}

/// Premultiplied sRGB pixels that the host uploads once and keeps until the tile is retired.
#[derive(Debug)]
pub struct PixelTile {
    pub id: TileId,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: PixelFormat,
    pub bytes: Vec<u8>,
    _room: Charge,
}

/// Where a tile appears. A mirrored tile is flipped from left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedTile {
    pub id: TileId,
    /// The valid part of the tile that is shown.
    pub source: DeviceRect,
    pub target: [u32; 2],
    pub mirrored: bool,
}

/// One screen for a host that composites tiles itself.
#[derive(Debug)]
pub struct TileFrame {
    pub key: FrameKey,
    pub changed: Vec<PixelTile>,
    pub placed: Vec<PlacedTile>,
    /// Drawn over the tiles in this order.
    pub interaction: Vec<Fill>,
    /// These tiles are no longer referenced by this or a later frame.
    pub retired: Vec<TileId>,
    pub redraws: Vec<Redraw>,
}

#[derive(Debug)]
struct Kept {
    id: TileId,
    used: u64,
}

/// Paints only the tiles that the host does not hold yet.
#[derive(Debug)]
pub struct CpuTiles {
    format: TileFormat,
    limit: usize,
    kept: HashMap<Digest, Kept>,
    history: History,
    clock: u64,
    next: u64,
    /// Both finished pages of the running transition.
    pages: [Option<Page>; 2],
}

#[derive(Debug)]
struct Page {
    digest: Option<Digest>,
    pixels: Vec<[u8; 4]>,
    _room: Charge,
}

/// Mixes both pages of a transition, painting each page only when it changes.
fn mix(
    pages: &mut [Option<Page>; 2],
    scene: &Scene,
    from: &Scene,
    passage: Passage,
) -> Result<(Vec<[u8; 4]>, Charge), RenderError> {
    let view = scene.viewport();
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: view.width(),
        height: view.height(),
    };
    let count = (area.width as usize)
        .checked_mul(area.height as usize)
        .filter(|&n| n <= MAX_PIXEL_BYTES / 4)
        .ok_or(RenderError::ResourceLimit)?;
    for (page, scene) in pages.iter_mut().zip([from, scene]) {
        let composite = Composite::new(scene, false);
        let digest = composite.digest(area);
        if page
            .as_ref()
            .is_none_or(|p| p.digest != digest || p.pixels.len() != count)
        {
            let (pixels, _room) = composite.paint(area)?;
            *page = Some(Page {
                digest,
                pixels,
                _room,
            });
        }
    }
    let [Some(old), Some(new)] = pages else {
        return Err(RenderError::InvalidTile);
    };
    let (mut pixels, room) = on_behalf(scene.scope(), || vector(Category::Tiles, count))?;
    let width = area.width as usize;
    passage.paint(&old.pixels, &new.pixels, width, &mut pixels, &mut || false);
    if scene.is_opaque() {
        pixels.iter_mut().for_each(|pixel| pixel[3] = 255);
    }
    Ok((pixels, room))
}

/// The charge ends when the host drops the tile after uploading it.
fn encode(
    scope: Option<&Scope>,
    id: TileId,
    pixels: &[[u8; 4]],
    [width, height]: [u32; 2],
    format: TileFormat,
) -> Result<PixelTile, RenderError> {
    let stride = (width * 4)
        .checked_next_multiple_of(format.row_alignment)
        .ok_or(RenderError::ResourceLimit)?;
    let size = (stride as usize)
        .checked_mul(height as usize)
        .ok_or(RenderError::ResourceLimit)?;
    let (mut bytes, _room) = on_behalf(scope, || vector(Category::Upload, size))?;
    let kernels = Kernels::active();
    for row in pixels.chunks_exact(width as usize) {
        let start = bytes.len();
        bytes.extend_from_slice(row.as_flattened());
        if format.pixels == PixelFormat::Bgra8 {
            kernels.swap_red_blue(&mut bytes[start..]);
        }
        bytes.resize(start + stride as usize, 0);
    }
    Ok(PixelTile {
        id,
        width,
        height,
        stride,
        format: format.pixels,
        bytes,
        _room,
    })
}

impl CpuTiles {
    /// `byte_limit` bounds the tiles held by the host, counted without row padding.
    pub fn new(format: TileFormat, byte_limit: usize) -> Result<Self, RenderError> {
        if format.row_alignment == 0 {
            return Err(RenderError::InvalidTile);
        }
        Ok(Self {
            format,
            limit: byte_limit / TILE_BYTES,
            kept: HashMap::new(),
            history: History::default(),
            clock: 0,
            next: 0,
            pages: [None, None],
        })
    }

    pub fn held_bytes(&self) -> usize {
        self.kept.len() * TILE_BYTES
    }

    /// Forgets every tile after the host has dropped its copies.
    pub fn reset(&mut self) {
        self.kept.clear();
        self.history = History::default();
        self.pages = [None, None];
    }

    /// A failed update changes nothing, so the last frame stays valid.
    pub fn update(&mut self, scene: &Scene) -> Result<TileFrame, RenderError> {
        let viewport = scene.viewport();
        let mut frame = TileFrame {
            key: scene.key(),
            changed: Vec::new(),
            placed: Vec::new(),
            interaction: Vec::new(),
            retired: Vec::new(),
            redraws: Vec::new(),
        };
        let mut used = HashMap::new();
        let mut next = self.next;
        let mut place = |digest: Digest| match self.kept.get(&digest).map(|k| k.id) {
            Some(id) => (*used.entry(digest).or_insert(id), false),
            None => match used.get(&digest) {
                Some(&id) => (id, false),
                None => {
                    let id = TileId(next);
                    next += 1;
                    used.insert(digest, id);
                    (id, true)
                }
            },
        };
        let mut plan = None;
        if let Some(list) = scene.plain() {
            let length = content_length(list);
            let tiles = Plan::new(list, length)?;
            if tiles.tiles.len() > self.limit {
                return Err(RenderError::ResourceLimit);
            }
            for spot in &tiles.spots {
                let tile = &tiles.tiles[spot.tile];
                let (id, missing) = place(tile.digest);
                let area = tiles.screen(spot, viewport);
                if missing {
                    let reason = self.history.reason(0, tile);
                    frame.redraws.push(Redraw { area, reason });
                    let (pixels, _room) = tile.paint(list)?;
                    let size = [TILE; 2];
                    let tile = encode(scene.scope(), id, &pixels, size, self.format)?;
                    frame.changed.push(tile);
                }
                frame.placed.push(PlacedTile {
                    id,
                    source: DeviceRect {
                        x: spot.inset[0],
                        y: spot.inset[1],
                        ..spot.local
                    },
                    target: [area.x, area.y],
                    mirrored: tiles.mirrored,
                });
            }
            frame.interaction = fills(list, length);
            plan = Some(tiles);
        } else if let Some((from, passage)) = scene.transition() {
            let (mixed, _room) = mix(&mut self.pages, scene, from, passage)?;
            let width = viewport.width() as usize;
            for area in grid(viewport) {
                let size = [area.width, area.height];
                let columns = area.x as usize..(area.x + area.width) as usize;
                let rows = mixed.chunks_exact(width).skip(area.y as usize);
                let pixels: Vec<_> = rows
                    .take(area.height as usize)
                    .flat_map(|row| &row[columns.clone()])
                    .copied()
                    .collect();
                let mut hash = Sha256::new();
                hash.update(b"mixed");
                numbers(&mut hash, size.map(u64::from));
                hash.update(pixels.as_flattened());
                let (id, missing) = place(hash.finalize().into());
                if missing {
                    if frame.placed.len() >= self.limit {
                        return Err(RenderError::ResourceLimit);
                    }
                    let reason = Reason::Content;
                    frame.redraws.push(Redraw { area, reason });
                    let tile = encode(scene.scope(), id, &pixels, size, self.format)?;
                    frame.changed.push(tile);
                }
                frame.placed.push(PlacedTile {
                    id,
                    source: DeviceRect { x: 0, y: 0, ..area },
                    target: [area.x, area.y],
                    mirrored: false,
                });
            }
        } else {
            let composite = Composite::new(scene, scene.is_opaque());
            for area in grid(viewport) {
                let Some(digest) = composite.digest(area) else {
                    continue;
                };
                let (id, missing) = place(digest);
                if missing {
                    if frame.placed.len() >= self.limit {
                        return Err(RenderError::ResourceLimit);
                    }
                    let reason = if !self.history.started {
                        Reason::NewStore
                    } else if viewport.is_rotated() {
                        Reason::Rotated
                    } else {
                        Reason::Content
                    };
                    frame.redraws.push(Redraw { area, reason });
                    let (pixels, _room) = composite.paint(area)?;
                    let size = [area.width, area.height];
                    let tile = encode(scene.scope(), id, &pixels, size, self.format)?;
                    frame.changed.push(tile);
                }
                frame.placed.push(PlacedTile {
                    id,
                    source: DeviceRect { x: 0, y: 0, ..area },
                    target: [area.x, area.y],
                    mirrored: false,
                });
            }
        }
        if scene.transition().is_none() {
            self.pages = [None, None];
        }
        self.next = next;
        self.clock += 1;
        let clock = self.clock;
        for (digest, id) in used {
            self.kept.insert(digest, Kept { id, used: clock });
        }
        let tiles = plan.iter().flat_map(|p| p.tiles.iter().map(|t| (0, t)));
        self.history.replace(tiles);
        if self.kept.len() > self.limit {
            let mut old: Vec<_> = self
                .kept
                .iter()
                .filter(|(_, k)| k.used < clock)
                .map(|(digest, k)| (k.used, k.id, *digest))
                .collect();
            old.sort_unstable();
            for (_, id, digest) in old.into_iter().take(self.kept.len() - self.limit) {
                self.kept.remove(&digest);
                frame.retired.push(id);
            }
        }
        Ok(frame)
    }
}

impl TileFrame {
    /// Composites the frame from the tiles a host holds, as premultiplied RGBA8.
    pub fn compose<'a>(
        &self,
        tile: impl Fn(TileId) -> Option<&'a PixelTile>,
    ) -> Result<Vec<u8>, RenderError> {
        let view = self.key.viewport;
        let width = view.width() as usize;
        let count = width
            .checked_mul(view.height() as usize)
            .filter(|&n| n <= MAX_PIXEL_BYTES / 4)
            .ok_or(RenderError::ResourceLimit)?;
        let (mut pixels, _room) = allocate(None, count)?;
        let kernels = Kernels::active();
        for placed in &self.placed {
            let tile = tile(placed.id).ok_or(RenderError::InvalidTile)?;
            let area = placed.source;
            for y in 0..area.height {
                let row = &tile.bytes[(area.y + y) as usize * tile.stride as usize..];
                let start = (placed.target[1] + y) as usize * width + placed.target[0] as usize;
                for x in 0..area.width {
                    let mut pixel = row.as_chunks::<4>().0[(area.x + x) as usize];
                    if tile.format == PixelFormat::Bgra8 {
                        pixel.swap(0, 2);
                    }
                    let column = if placed.mirrored {
                        area.width - 1 - x
                    } else {
                        x
                    };
                    pixels[start + column as usize] = pixel;
                }
            }
        }
        for fill in &self.interaction {
            let area = fill.area;
            for y in area.y..area.y + area.height {
                let start = y as usize * width + area.x as usize;
                for pixel in &mut pixels[start..start + area.width as usize] {
                    kernels.cover(pixel, &fill.rgba);
                }
            }
        }
        Ok(pixels.into_flattened())
    }
}
