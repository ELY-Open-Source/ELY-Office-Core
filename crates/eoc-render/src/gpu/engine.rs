use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::memory::{Category, Charge};

use super::cast::celled;
use super::patch::{self, Quad, Texels, split};
use super::ring::Surface;
use super::shader;
use super::sheets::{Cell, Sheets};
use super::store::{Inks, PAGE, Slot, Tiles, picture_bind};
use super::{Gpu, GpuError, Payer, Resource};
use crate::graphic::Raster;
use crate::scene::{Alpha, Image, ImageFrame, Placement, Scene, SceneLayer, Source};
use crate::tiles::{Digest, History, Plan, Tile, content_length, fills};
use crate::{DeviceRect, DisplayList, Passage, PixelFormat, Redraw, RenderError};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pipe {
    Erase,
    Ink,
    Fill,
    Tile,
    Image,
    Passage,
    /// A plate on the screen, and marks on a sheet.
    Plate,
    Figure,
    Clip,
    Over(Taken),
    Add(Taken),
    Blur,
}

/// What a mark reads its pixels from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Taken {
    Image,
    Plate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Bind {
    Chunk(usize),
    Page(usize),
    Picture(usize),
    Pages,
    Sheet(usize),
}

pub(super) struct Batch {
    pipe: Pipe,
    bind: Bind,
    range: Range<u32>,
}

#[derive(Default)]
pub(super) struct Quads {
    bytes: Vec<u8>,
    count: u32,
}

impl Quads {
    pub(super) fn push(&mut self, batches: &mut Vec<Batch>, pipe: Pipe, bind: Bind, quad: Quad) {
        quad.write(&mut self.bytes);
        self.count += 1;
        match batches.last_mut() {
            Some(last)
                if last.pipe == pipe && last.bind == bind && last.range.end == self.count - 1 =>
            {
                last.range.end = self.count;
            }
            _ => batches.push(Batch {
                pipe,
                bind,
                range: self.count - 1..self.count,
            }),
        }
    }
}

struct Picture {
    id: u64,
    revision: u64,
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    bytes: u64,
    used: u64,
    _room: Charge,
}

/// One finished page of a running transition.
struct Held {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// What the page shows, or `None` until it is drawn completely.
    content: Option<u64>,
    _room: Charge,
}

pub(super) struct Drawn {
    pub(super) damage: Vec<DeviceRect>,
    pub(super) redraws: Vec<Redraw>,
    pub(super) reused: usize,
    pub(super) uploaded: u64,
    pub(super) quads: u32,
    pub(super) done: Arc<AtomicBool>,
    /// Pays for the staging copies until the work is done.
    pub(super) room: Charge,
}

struct Pipelines {
    erase: wgpu::RenderPipeline,
    ink: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
    tile: wgpu::RenderPipeline,
    image: wgpu::RenderPipeline,
    passage: wgpu::RenderPipeline,
    plate: wgpu::RenderPipeline,
    figure: wgpu::RenderPipeline,
    clip: wgpu::RenderPipeline,
    over: [wgpu::RenderPipeline; 2],
    add: [wgpu::RenderPipeline; 2],
    blur: wgpu::RenderPipeline,
}

pub(super) struct Engine {
    gpu: Gpu,
    inks_layout: wgpu::BindGroupLayout,
    picture_layout: wgpu::BindGroupLayout,
    pages_layout: wgpu::BindGroupLayout,
    passing_layout: wgpu::BindGroupLayout,
    pipelines: Pipelines,
    format: wgpu::TextureFormat,
    payer: Payer,
    quads: wgpu::Buffer,
    quads_room: Charge,
    tiles: Tiles,
    inks: Inks,
    sheets: Sheets,
    /// Outlines and paints of the current frame.
    passing: Option<(wgpu::Buffer, wgpu::BindGroup, Charge)>,
    pictures: Vec<Picture>,
    held: [Option<Held>; 2],
    pages: Option<wgpu::BindGroup>,
    history: History,
    shown: HashMap<u64, DeviceRect>,
    clock: u64,
    visible: u64,
    /// Bytes that a failed frame left in the queue.
    carried: (u64, Charge),
}

struct LayerPlan<'a> {
    plan: Plan,
    list: &'a DisplayList,
    length: usize,
}

fn attributes() -> [wgpu::VertexAttribute; 6] {
    wgpu::vertex_attr_array![
        0 => Sint32x4, 1 => Sint32x4, 2 => Float32x4, 3 => Float32x4, 4 => Uint32x4, 5 => Uint32x4
    ]
}

fn pipelines(
    gpu: &Gpu,
    inks: &wgpu::BindGroupLayout,
    picture: &wgpu::BindGroupLayout,
    pages: &wgpu::BindGroupLayout,
    passing: &wgpu::BindGroupLayout,
    screen: wgpu::TextureFormat,
) -> Pipelines {
    let device = &gpu.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("eoc"),
        source: wgpu::ShaderSource::Wgsl(shader::SOURCE.into()),
    });
    let attributes = attributes();
    let make = |entry: &str, layouts: &[&wgpu::BindGroupLayout], format, blend| {
        let layouts: Vec<_> = layouts.iter().map(|&layout| Some(layout)).collect();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(entry),
            bind_group_layouts: &layouts,
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("quad"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: Quad::SIZE,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
    let store = wgpu::TextureFormat::Rgba8Unorm;
    let blend = |src_factor, dst_factor| {
        let component = wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation: wgpu::BlendOperation::Add,
        };
        Some(wgpu::BlendState {
            color: component,
            alpha: component,
        })
    };
    let sum = blend(wgpu::BlendFactor::One, wgpu::BlendFactor::One);
    let keep = blend(wgpu::BlendFactor::Zero, wgpu::BlendFactor::SrcAlpha);
    Pipelines {
        erase: make("erase", &[inks], store, None),
        ink: make("ink", &[inks], store, over),
        fill: make("ink", &[inks], screen, over),
        tile: make("tile", &[picture], screen, over),
        image: make("image", &[picture], screen, over),
        passage: make("passage", &[pages], screen, None),
        plate: make("cell", &[picture], screen, over),
        figure: make("figure", &[inks, passing], store, over),
        clip: make("clip", &[inks, passing], store, keep),
        over: ["image", "cell"].map(|entry| make(entry, &[picture], store, over)),
        add: ["image", "cell"].map(|entry| make(entry, &[picture], store, sum)),
        blur: make("blur", &[picture], store, None),
    }
}

fn layout(gpu: &Gpu, entries: &[(u32, wgpu::BindingType)]) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = entries
        .iter()
        .map(|&(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        })
        .collect();
    gpu.device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("eoc"),
            entries: &entries,
        })
}

fn quad_buffer(gpu: &Gpu, size: u64) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("eoc quads"),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn extent([width, height]: [u32; 2]) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// The interaction layer of an untransformed list is drawn straight onto the screen.
fn is_live(layer: &SceneLayer, list: &DisplayList) -> bool {
    layer.placement.is_identity() && !list.key().viewport.is_rotated()
}

/// One page with its tiles. A transition has two, the page being left first.
struct PagePlan<'a> {
    scene: &'a Scene,
    layers: Vec<Option<LayerPlan<'a>>>,
    shown: HashMap<u64, DeviceRect>,
}

impl PagePlan<'_> {
    fn content(&self) -> u64 {
        let mut keys: Vec<_> = self.shown.keys().collect();
        keys.sort_unstable();
        signature(keys)
    }
}

fn pages(scene: &Scene) -> Result<Vec<PagePlan<'_>>, RenderError> {
    scene
        .transition()
        .map(|(from, _)| from)
        .into_iter()
        .chain([scene])
        .map(|scene| {
            let layers = plans(scene)?;
            Ok(PagePlan {
                shown: shown(scene, &layers),
                scene,
                layers,
            })
        })
        .collect()
}

/// Everything visible, by content.
fn screen(scene: &Scene, pages: &[PagePlan<'_>]) -> HashMap<u64, DeviceRect> {
    let whole = whole(scene);
    let mut result = match (scene.transition(), pages) {
        (Some((_, passage)), [from, to]) => {
            let parts = ("passage", passage, from.content(), to.content());
            HashMap::from([(signature(parts), whole)])
        }
        (_, [page, ..]) => page.shown.clone(),
        _ => HashMap::new(),
    };
    result.insert(signature(("base", scene.is_opaque())), whole);
    result
}

fn whole(scene: &Scene) -> DeviceRect {
    let viewport = scene.viewport();
    DeviceRect {
        x: 0,
        y: 0,
        width: viewport.width(),
        height: viewport.height(),
    }
}

fn plans(scene: &Scene) -> Result<Vec<Option<LayerPlan<'_>>>, RenderError> {
    scene
        .layers()
        .iter()
        .map(|layer| {
            let Source::List(list) = &layer.source else {
                return Ok(None);
            };
            let length = if is_live(layer, list) {
                content_length(list)
            } else {
                list.commands().len()
            };
            Ok(Some(LayerPlan {
                plan: Plan::new(list, length)?,
                list,
                length,
            }))
        })
        .collect()
}

fn signature(parts: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    parts.hash(&mut hash);
    hash.finish()
}

fn place_bits(placement: &Placement) -> [u64; 4] {
    let [x, y] = placement.offset;
    [placement.scale, x, y, placement.opacity].map(f64::to_bits)
}

fn target(placement: &Placement, area: [f64; 4], [width, height]: [u32; 2]) -> Option<DeviceRect> {
    if placement.opacity == 0. {
        return None;
    }
    let x = placement.target(0, area[0], area[2], width);
    let y = placement.target(1, area[1], area[3], height);
    (!x.is_empty() && !y.is_empty()).then(|| DeviceRect {
        x: x.start,
        y: y.start,
        width: x.end - x.start,
        height: y.end - y.start,
    })
}

fn edges(area: DeviceRect) -> [f64; 4] {
    [area.x, area.y, area.x + area.width, area.y + area.height].map(f64::from)
}

fn shown(scene: &Scene, plans: &[Option<LayerPlan<'_>>]) -> HashMap<u64, DeviceRect> {
    let viewport = scene.viewport();
    let size = [viewport.width(), viewport.height()];
    let mut result = HashMap::new();
    for (index, (layer, plan)) in scene.layers().iter().zip(plans).enumerate() {
        let bits = place_bits(&layer.placement);
        match (&layer.source, plan) {
            (Source::Image(image, frame), _) => {
                if let Some(area) = target(&layer.placement, frame.bounds(), size) {
                    let parts = (
                        index,
                        image.id,
                        image.revision,
                        frame_bits(frame),
                        bits,
                        rect_bits(area),
                    );
                    result.insert(signature(parts), area);
                }
            }
            (Source::Plate(plate, frame), _) => {
                if let Some(area) = target(&layer.placement, frame.bounds(), size) {
                    let parts = (
                        index,
                        plate.digest(),
                        frame_bits(frame),
                        bits,
                        rect_bits(area),
                    );
                    result.insert(signature(parts), area);
                }
            }
            (Source::List(list), Some(plan)) => {
                for spot in &plan.plan.spots {
                    let area = edges(plan.plan.screen(spot, viewport));
                    if let Some(area) = target(&layer.placement, area, size) {
                        let digest = plan.plan.tiles[spot.tile].digest;
                        let parts = (index, digest, spot.inset, bits, rect_bits(area));
                        result.insert(signature(parts), area);
                    }
                }
                if is_live(layer, list) {
                    for (order, fill) in fills(list, plan.length).into_iter().enumerate() {
                        let parts = (index, order, fill.rgba, rect_bits(fill.area));
                        result.insert(signature(parts), fill.area);
                    }
                }
            }
            (Source::List(_), None) => {}
        }
    }
    result
}

fn frame_bits(frame: &ImageFrame) -> ([[u64; 2]; 3], [u64; 4], bool) {
    let corners = frame.corners.map(|corner| corner.map(f64::to_bits));
    (corners, frame.crop.map(f64::to_bits), frame.smooth)
}

fn rect_bits(area: DeviceRect) -> [u32; 4] {
    [area.x, area.y, area.width, area.height]
}

fn damage(old: &HashMap<u64, DeviceRect>, new: &HashMap<u64, DeviceRect>) -> Vec<DeviceRect> {
    let gone = old.iter().filter(|(k, _)| !new.contains_key(k));
    let added = new.iter().filter(|(k, _)| !old.contains_key(k));
    let mut areas: Vec<_> = gone.chain(added).map(|(_, area)| *area).collect();
    areas.sort_unstable_by_key(|a| (a.y, a.x, a.height, a.width));
    areas.dedup();
    areas
}

#[derive(Default)]
struct Batches {
    erase: Vec<Quad>,
    inks: Vec<(Bind, Quad)>,
}

pub(super) struct Work {
    budget: u64,
    uploaded: u64,
    room: Charge,
    payer: Payer,
    pub(super) quads: Quads,
    atlas: BTreeMap<usize, Batches>,
    inserted: Vec<Digest>,
    /// Plates drawn for this frame, by content and level.
    pub(super) cells: HashMap<(Digest, u32), Cell>,
    /// Deeper levels come first.
    pub(super) sheets: BTreeMap<(Reverse<u32>, usize), Vec<Batch>>,
    pub(super) passing: Vec<u8>,
    redraws: Vec<Redraw>,
    reused: usize,
}

impl Work {
    /// Call before handing bytes to the queue, which copies them into staging memory.
    fn charge(&mut self, bytes: u64) -> Result<(), GpuError> {
        if self.uploaded + bytes > self.budget {
            return Err(GpuError::Limit(Resource::Upload));
        }
        self.room.merge(self.payer.demand(Category::Upload, bytes)?);
        self.uploaded += bytes;
        Ok(())
    }
}

impl Engine {
    pub(super) fn new(
        gpu: Gpu,
        payer: Payer,
        format: PixelFormat,
        tile_bytes: u64,
        ink_bytes: u64,
    ) -> Result<Self, GpuError> {
        gpu.clone().guarded(|| {
            let texels = wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            };
            let texture = wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            };
            let inks_layout = layout(&gpu, &[(0, texels)]);
            let passing_layout = layout(&gpu, &[(0, texels)]);
            let picture_layout = layout(&gpu, &[(1, texture)]);
            let pages_layout = layout(&gpu, &[(2, texture), (3, texture)]);
            let size = Quad::SIZE * 1024;
            Ok(Self {
                pipelines: pipelines(
                    &gpu,
                    &inks_layout,
                    &picture_layout,
                    &pages_layout,
                    &passing_layout,
                    format.into(),
                ),
                format: format.into(),
                quads_room: payer.demand(Category::Gpu, size)?,
                quads: quad_buffer(&gpu, size),
                tiles: Tiles::new(tile_bytes),
                inks: Inks::new(&gpu, &inks_layout, &payer, ink_bytes)?,
                inks_layout,
                picture_layout,
                pages_layout,
                passing_layout,
                sheets: Sheets::default(),
                passing: None,
                payer,
                gpu,
                pictures: Vec::new(),
                held: [None, None],
                pages: None,
                history: History::default(),
                shown: HashMap::new(),
                clock: 0,
                visible: 0,
                carried: (0, Charge::default()),
            })
        })
    }

    pub(super) fn tile_bytes(&self) -> u64 {
        self.tiles.bytes()
    }

    pub(super) fn ink_bytes(&self) -> u64 {
        self.inks.bytes()
    }

    pub(super) fn picture_bytes(&self) -> u64 {
        let pages = self.held.iter().flatten().map(|held| {
            let size = held.texture.size();
            u64::from(size.width) * u64::from(size.height) * 4
        });
        self.pictures
            .iter()
            .map(|p| p.bytes)
            .chain(pages)
            .sum::<u64>()
            + self.sheets.bytes()
    }

    /// Gives up every texture that the visible frame does not need.
    pub(super) fn release(&mut self) {
        let visible = self.visible;
        let (kept, idle) = std::mem::take(&mut self.pictures)
            .into_iter()
            .partition(|picture| picture.used == visible);
        self.pictures = kept;
        self.gpu.retire((
            self.tiles.release(visible),
            self.inks.clear(),
            idle,
            std::mem::take(&mut self.held),
            self.pages.take(),
            std::mem::take(&mut self.sheets),
            self.passing.take(),
        ));
    }

    /// The next frame is delivered in full, whatever the host showed before.
    pub(super) fn forget_screen(&mut self) {
        self.shown.clear();
    }

    /// Whether the scene differs from the last delivered screen.
    pub(super) fn is_changed(&self, scene: &Scene) -> Result<bool, GpuError> {
        Ok(self.shown.is_empty() || screen(scene, &pages(scene)?) != self.shown)
    }

    /// Draws missing tiles and, with a surface, the whole screen from cached tiles.
    pub(super) fn draw(
        &mut self,
        scene: &Scene,
        surface: Option<&Surface>,
        budget: u64,
    ) -> Result<Drawn, GpuError> {
        let pages = pages(scene)?;
        self.clock += 1;
        let (uploaded, room) = std::mem::take(&mut self.carried);
        let mut work = Work {
            budget,
            uploaded,
            room,
            payer: Payer {
                optional: surface.is_none(),
                ..self.payer.clone()
            },
            quads: Quads::default(),
            atlas: BTreeMap::new(),
            inserted: Vec::new(),
            cells: HashMap::new(),
            sheets: BTreeMap::new(),
            passing: Vec::new(),
            redraws: Vec::new(),
            reused: 0,
        };
        let gpu = self.gpu.clone();
        let result = gpu.guarded(|| self.submit(scene, &pages, surface, &mut work));
        match result {
            Ok(done) => {
                let now = self.clock;
                let mut areas = Vec::new();
                if surface.is_some() {
                    self.visible = now;
                    self.tiles.show(now);
                    self.settle(scene, &pages);
                    let screen = screen(scene, &pages);
                    areas = damage(&self.shown, &screen);
                    self.shown = screen;
                }
                Ok(Drawn {
                    damage: areas,
                    redraws: work.redraws,
                    reused: work.reused,
                    uploaded: work.uploaded,
                    quads: work.quads.count,
                    done,
                    room: work.room,
                })
            }
            Err(error) => {
                self.carried = (work.uploaded, work.room);
                for digest in &work.inserted {
                    self.tiles.remove(digest);
                }
                for held in self.held.iter_mut().flatten() {
                    held.content = None;
                }
                Err(error)
            }
        }
    }

    /// Remembers what a finished screen shows and drops what it no longer uses.
    fn settle(&mut self, scene: &Scene, pages: &[PagePlan<'_>]) {
        let now = self.clock;
        let tiles = pages.iter().enumerate().flat_map(|(side, page)| {
            page.layers.iter().enumerate().flat_map(move |(at, layer)| {
                let tiles = layer.iter().flat_map(|layer| &layer.plan.tiles);
                tiles.map(move |tile| (index(side, at), tile))
            })
        });
        self.history.replace(tiles);
        if scene.transition().is_some() {
            for (held, page) in self.held.iter_mut().zip(pages) {
                if let Some(held) = held {
                    held.content = Some(page.content());
                }
            }
        } else if self.held.iter().any(Option::is_some) {
            self.gpu
                .retire((std::mem::take(&mut self.held), self.pages.take()));
        }
        let (kept, idle): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pictures)
            .into_iter()
            .partition(|picture| picture.used == now);
        self.pictures = kept;
        let sheets = self.sheets.trim(now);
        if !idle.is_empty() || !sheets.is_empty() {
            self.gpu.retire((idle, sheets));
        }
    }

    fn submit(
        &mut self,
        scene: &Scene,
        pages: &[PagePlan<'_>],
        surface: Option<&Surface>,
        work: &mut Work,
    ) -> Result<Arc<AtomicBool>, GpuError> {
        let passage = scene.transition().filter(|_| surface.is_some());
        // A page that is already finished needs neither its tiles nor its pictures.
        let finished: Vec<_> = pages
            .iter()
            .enumerate()
            .map(|(side, page)| {
                passage.is_some()
                    && self.held[side].as_ref().is_some_and(|held| {
                        let whole = whole(scene);
                        held.content == Some(page.content())
                            && held.texture.size() == extent([whole.width, whole.height])
                    })
            })
            .collect();
        let open = || {
            let sides = pages.iter().enumerate();
            sides.filter(|(side, _)| !finished[*side])
        };
        self.fill_tiles(open(), work)?;
        let mut passes = Vec::new();
        for (page, Batches { erase, inks }) in std::mem::take(&mut work.atlas) {
            let mut batches = Vec::new();
            for quad in erase {
                let quad = quad.on([PAGE; 2]);
                work.quads
                    .push(&mut batches, Pipe::Erase, Bind::Chunk(0), quad);
            }
            for (bind, quad) in inks {
                let quad = quad.on([PAGE; 2]);
                work.quads.push(&mut batches, Pipe::Ink, bind, quad);
            }
            passes.push((page, batches));
        }
        let mut sides = Vec::new();
        let mut screen = Vec::new();
        if let Some((_, passage)) = passage {
            for (side, page) in open() {
                self.hold(side, whole(scene), work)?;
                let mut batches = Vec::new();
                self.compose(page, work, &mut batches)?;
                sides.push((side, batches));
            }
            self.bind_pages()?;
            let quad = passed(whole(scene), passage, scene.is_opaque());
            work.quads
                .push(&mut screen, Pipe::Passage, Bind::Pages, quad);
        } else if surface.is_some() {
            for page in pages {
                self.compose(page, work, &mut screen)?;
            }
        }
        let size = work.quads.bytes.len() as u64;
        work.charge(size)?;
        if size > self.quads.size() {
            let size = size.next_power_of_two();
            let room = work.payer.demand(Category::Gpu, size)?;
            let old = std::mem::replace(&mut self.quads, quad_buffer(&self.gpu, size));
            let room = std::mem::replace(&mut self.quads_room, room);
            self.gpu.retire((old, room));
        }
        self.gpu
            .queue
            .write_buffer(&self.quads, 0, &work.quads.bytes);
        self.upload_passing(work)?;
        let mut encoder = self
            .gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("eoc frame"),
            });
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let gone = || GpuError::Limit(Resource::Tiles);
        for (page, batches) in &passes {
            let view = self.tiles.view(*page).ok_or_else(gone)?;
            self.pass(&mut encoder, view, wgpu::LoadOp::Load, batches)?;
        }
        for ((_, sheet), batches) in &work.sheets {
            let (view, _) = self.sheets.view(*sheet).ok_or_else(gone)?;
            self.pass(&mut encoder, view, clear, batches)?;
        }
        for (side, batches) in &sides {
            let held = self.held[*side].as_ref().ok_or_else(gone)?;
            self.pass(&mut encoder, &held.view, clear, batches)?;
        }
        if let Some(surface) = surface {
            let base = if scene.is_opaque() {
                wgpu::LoadOp::Clear(wgpu::Color::BLACK)
            } else {
                clear
            };
            self.pass(&mut encoder, surface.view(), base, &screen)?;
            surface.finish(&mut encoder);
        }
        let commands = encoder.finish();
        if let Some(surface) = surface {
            surface.signal(&self.gpu)?;
        }
        self.gpu.queue.submit([commands]);
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        self.gpu
            .queue
            .on_submitted_work_done(move || flag.store(true, Ordering::Release));
        Ok(done)
    }

    /// Prepares the texture that keeps one page during a transition.
    fn hold(&mut self, side: usize, whole: DeviceRect, work: &Work) -> Result<(), GpuError> {
        let size = extent([whole.width, whole.height]);
        if let Some(held) = &mut self.held[side]
            && held.texture.size() == size
        {
            held.content = None;
            return Ok(());
        }
        let bytes = u64::from(whole.width) * u64::from(whole.height) * 4;
        let room = work.payer.demand(Category::Gpu, bytes)?;
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("eoc page"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let held = Held {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            texture,
            content: None,
            _room: room,
        };
        self.pages = None;
        if let Some(old) = self.held[side].replace(held) {
            self.gpu.retire(old);
        }
        Ok(())
    }

    fn bind_pages(&mut self) -> Result<(), GpuError> {
        if self.pages.is_some() {
            return Ok(());
        }
        let [Some(old), Some(new)] = &self.held else {
            return Err(GpuError::Limit(Resource::Tiles));
        };
        let entries = [(2, old), (3, new)].map(|(binding, held)| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(&held.view),
        });
        self.pages = Some(
            self.gpu
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("eoc pages"),
                    layout: &self.pages_layout,
                    entries: &entries,
                }),
        );
        Ok(())
    }

    fn pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
        batches: &[Batch],
    ) -> Result<(), GpuError> {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("eoc"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_vertex_buffer(0, self.quads.slice(..));
        for batch in batches {
            pass.set_pipeline(match batch.pipe {
                Pipe::Erase => &self.pipelines.erase,
                Pipe::Ink => &self.pipelines.ink,
                Pipe::Fill => &self.pipelines.fill,
                Pipe::Tile => &self.pipelines.tile,
                Pipe::Image => &self.pipelines.image,
                Pipe::Passage => &self.pipelines.passage,
                Pipe::Plate => &self.pipelines.plate,
                Pipe::Figure => &self.pipelines.figure,
                Pipe::Clip => &self.pipelines.clip,
                Pipe::Over(taken) => &self.pipelines.over[taken as usize],
                Pipe::Add(taken) => &self.pipelines.add[taken as usize],
                Pipe::Blur => &self.pipelines.blur,
            });
            if matches!(batch.pipe, Pipe::Figure | Pipe::Clip) {
                let passing = self.passing.as_ref().map(|(_, bind, _)| bind);
                pass.set_bind_group(1, passing.ok_or(GpuError::Limit(Resource::Tiles))?, &[]);
            }
            let bind = match batch.bind {
                Bind::Chunk(chunk) => self.inks.bind(chunk),
                Bind::Page(page) => self.tiles.bind(page),
                Bind::Picture(at) => self.pictures.get(at).map(|p| &p.bind),
                Bind::Pages => self.pages.as_ref(),
                Bind::Sheet(sheet) => self.sheets.bind(sheet),
            };
            pass.set_bind_group(0, bind.ok_or(GpuError::Limit(Resource::Tiles))?, &[]);
            pass.draw(0..4, batch.range.clone());
        }
        Ok(())
    }

    fn fill_tiles<'a>(
        &mut self,
        pages: impl Iterator<Item = (usize, &'a PagePlan<'a>)>,
        work: &mut Work,
    ) -> Result<(), GpuError> {
        let now = self.clock;
        let mut missing = Vec::new();
        // Tiles already present are kept first, so making room never drops one of them.
        for (side, page) in pages {
            for (order, layer) in page.layers.iter().enumerate() {
                let Some(layer) = layer else { continue };
                for (at, tile) in layer.plan.tiles.iter().enumerate() {
                    if self.tiles.find(&tile.digest, now).is_some() {
                        work.reused += 1;
                    } else {
                        missing.push((index(side, order), layer, at));
                    }
                }
            }
        }
        for (index, layer, at) in missing {
            let tile = &layer.plan.tiles[at];
            if self.tiles.get(&tile.digest).is_some() {
                continue;
            }
            let reason = self.history.reason(index, tile);
            for spot in layer.plan.spots.iter().filter(|s| s.tile == at) {
                work.redraws.push(Redraw {
                    area: layer.plan.screen(spot, layer.list.key().viewport),
                    reason,
                });
            }
            let inks = if tile.view.is_rotated() {
                None
            } else {
                self.place_inks(layer.list, tile, work)?
            };
            let slot = self.tiles.insert(
                &self.gpu,
                &self.picture_layout,
                &work.payer,
                tile.digest,
                now,
            )?;
            work.inserted.push(tile.digest);
            let Some(inks) = inks else {
                self.upload_tile(layer.list, tile, slot, work)?;
                continue;
            };
            let [x, y] = slot.origin;
            let page = work.atlas.entry(slot.page).or_default();
            page.erase
                .push(Quad::fill(DeviceRect { x, y, ..tile.area }, [0; 4]));
            page.inks.extend(inks.into_iter().map(|(bind, mut quad)| {
                quad.area[0] += x as i32;
                quad.area[1] += y as i32;
                quad.column[3] += x as f32;
                quad.row[3] += y as f32;
                (bind, quad)
            }));
        }
        Ok(())
    }

    /// `None` when some texels do not fit into GPU buffers.
    fn place_inks(
        &mut self,
        list: &DisplayList,
        tile: &Tile,
        work: &mut Work,
    ) -> Result<Option<Vec<(Bind, Quad)>>, GpuError> {
        let mut parts = Vec::new();
        patch::quads(list, tile, |quad, texels| parts.push((quad, texels)));
        let mut result = Vec::with_capacity(parts.len());
        let mut last = Bind::Chunk(0);
        for (mut quad, texels) in parts {
            let source = match &texels {
                Texels::None => None,
                Texels::Color(raster, digest) => Some((raster, (**digest, false))),
                Texels::Mask(raster, digest) => Some((raster, (**digest, true))),
            };
            if let Some((raster, key)) = source {
                let payer = work.payer.clone();
                let Some(span) = self.inks.place(
                    (&self.gpu, &self.inks_layout, &payer),
                    key,
                    raster,
                    self.clock,
                    |bytes| work.charge(bytes),
                )?
                else {
                    return Ok(None);
                };
                quad.data[2] = span.start;
                last = Bind::Chunk(span.chunk);
            }
            result.push((last, quad));
        }
        Ok(Some(result))
    }

    fn upload_tile(
        &self,
        list: &DisplayList,
        tile: &Tile,
        slot: Slot,
        work: &mut Work,
    ) -> Result<(), GpuError> {
        let (pixels, _room) = tile.paint(list)?;
        let bytes = pixels.as_flattened();
        let texture = self
            .tiles
            .texture(slot.page)
            .ok_or(GpuError::Limit(Resource::Tiles))?;
        work.charge(bytes.len() as u64)?;
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: slot.origin[0],
                    y: slot.origin[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tile.area.width * 4),
                rows_per_image: None,
            },
            extent([tile.area.width, tile.area.height]),
        );
        Ok(())
    }

    fn compose(
        &mut self,
        page: &PagePlan<'_>,
        work: &mut Work,
        batches: &mut Vec<Batch>,
    ) -> Result<(), GpuError> {
        let viewport = page.scene.viewport();
        let size = [viewport.width(), viewport.height()];
        for (layer, plan) in page.scene.layers().iter().zip(&page.layers) {
            let placement = &layer.placement;
            let opacity = (placement.opacity as f32).to_bits();
            let slope = (1. / placement.scale) as f32;
            match (&layer.source, plan) {
                (Source::Image(image, frame), _) => {
                    let Some(area) = target(placement, frame.bounds(), size) else {
                        continue;
                    };
                    let at = self.upload_image(image, work)?;
                    let quad = pictured(image, frame, placement, area);
                    work.quads
                        .push(batches, Pipe::Image, Bind::Picture(at), quad.on(size));
                }
                (Source::List(list), Some(plan)) => {
                    let mut parts = Vec::new();
                    for spot in &plan.plan.spots {
                        let screen = plan.plan.screen(spot, viewport);
                        let Some(area) = target(placement, edges(screen), size) else {
                            continue;
                        };
                        let digest = &plan.plan.tiles[spot.tile].digest;
                        let slot = self
                            .tiles
                            .get(digest)
                            .ok_or(GpuError::Limit(Resource::Tiles))?;
                        let at = placement.source(0, area.x);
                        let (x, slope_x) = if plan.plan.mirrored {
                            (f64::from(size[0]) - at - f64::from(spot.local.x), -slope)
                        } else {
                            (at - f64::from(spot.local.x), slope)
                        };
                        let y = placement.source(1, area.y) - f64::from(spot.local.y);
                        let x = split(x + f64::from(spot.inset[0]));
                        let y = split(y + f64::from(spot.inset[1]));
                        let [left, top] = slot.origin.map(|n| n as i32);
                        let quad = Quad {
                            area: rect_bits(area).map(|n| n as i32),
                            place: [left, top, x.0, y.0],
                            column: [slope_x, 0., x.1, area.x as f32],
                            row: [0., slope, y.1, area.y as f32],
                            data: [
                                spot.inset[0],
                                spot.inset[1],
                                spot.local.width,
                                spot.local.height,
                            ],
                            tint: [0, opacity, 0, 0],
                        };
                        parts.push((slot.page, quad.on(size)));
                    }
                    parts.sort_by_key(|(page, _)| *page);
                    for (page, quad) in parts {
                        work.quads.push(batches, Pipe::Tile, Bind::Page(page), quad);
                    }
                    if is_live(layer, list) {
                        for fill in fills(list, plan.length) {
                            let quad = Quad::fill(fill.area, fill.rgba).on(size);
                            work.quads.push(batches, Pipe::Fill, Bind::Chunk(0), quad);
                        }
                    }
                }
                (Source::Plate(plate, frame), _) => {
                    let Some(area) = target(placement, frame.bounds(), size) else {
                        continue;
                    };
                    let cell = self.cast(plate, 0, work)?;
                    let quad = celled(cell, frame, placement, area);
                    let bind = Bind::Sheet(cell.sheet);
                    work.quads.push(batches, Pipe::Plate, bind, quad.on(size));
                }
                (Source::List(_), None) => {}
            }
        }
        Ok(())
    }

    pub(super) fn scratch(
        &mut self,
        level: u32,
        size: [u32; 2],
        work: &Work,
    ) -> Result<Cell, GpuError> {
        let shared = (&self.gpu, &self.picture_layout, &work.payer);
        self.sheets.place(shared, level, size, self.clock)
    }

    pub(super) fn sheet_size(&self, sheet: usize) -> Result<[u32; 2], GpuError> {
        let view = self.sheets.view(sheet);
        view.map(|(_, size)| size)
            .ok_or(GpuError::Limit(Resource::Tiles))
    }

    /// The chunk and first word of texels or edges that are already uploaded.
    pub(super) fn kept(&mut self, key: (Digest, bool)) -> Option<(usize, u32)> {
        let span = self.inks.find(&key, self.clock)?;
        Some((span.chunk, span.start))
    }

    /// `None` when they do not fit.
    pub(super) fn keep(
        &mut self,
        key: (Digest, bool),
        raster: &Raster<'_>,
        work: &mut Work,
    ) -> Result<Option<(usize, u32)>, GpuError> {
        let payer = work.payer.clone();
        let shared = (&self.gpu, &self.inks_layout, &payer);
        let span = self
            .inks
            .place(shared, key, raster, self.clock, |bytes| work.charge(bytes))?;
        Ok(span.map(|span| (span.chunk, span.start)))
    }

    fn upload_passing(&mut self, work: &mut Work) -> Result<(), GpuError> {
        if work.sheets.is_empty() {
            return Ok(());
        }
        let bytes = work.passing.len() as u64;
        let held = self
            .passing
            .as_ref()
            .map_or(0, |(buffer, ..)| buffer.size());
        if held == 0 || held < bytes {
            let size = bytes.next_power_of_two().max(1 << 14);
            let room = work.payer.demand(Category::Gpu, size)?;
            let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("eoc passing"),
                size,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = self
                .gpu
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("eoc passing"),
                    layout: &self.passing_layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                });
            if let Some(old) = self.passing.replace((buffer, bind, room)) {
                self.gpu.retire(old);
            }
        }
        work.charge(bytes)?;
        if let Some((buffer, ..)) = &self.passing {
            self.gpu.queue.write_buffer(buffer, 0, &work.passing);
        }
        Ok(())
    }

    /// Returns the picture's place among the loaded ones.
    pub(super) fn upload_image(
        &mut self,
        image: &Image,
        work: &mut Work,
    ) -> Result<usize, GpuError> {
        let now = self.clock;
        let loaded = |p: &Picture| p.id == image.id && p.revision == image.revision;
        if let Some(at) = self.pictures.iter().position(loaded) {
            self.pictures[at].used = now;
            return Ok(at);
        }
        let size = extent([image.width, image.height]);
        let format = wgpu::TextureFormat::from(image.format);
        let limit = self.gpu.device.limits().max_texture_dimension_2d;
        if image.width > limit || image.height > limit {
            return Err(GpuError::Limit(Resource::Surface));
        }
        let last = (image.height - 1) as usize * image.stride as usize + image.width as usize * 4;
        work.charge(last as u64)?;
        // The next picture of a video overwrites its own texture, unless both are on screen.
        let older = self.pictures.iter().position(|p| {
            p.id == image.id
                && p.used < now
                && p.texture.size() == size
                && p.texture.format() == format
        });
        let at = match older {
            Some(at) => at,
            None => {
                let bytes = u64::from(image.width) * u64::from(image.height) * 4;
                let room = work.payer.demand(Category::Gpu, bytes)?;
                let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("eoc image"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                self.pictures.push(Picture {
                    id: image.id,
                    revision: image.revision,
                    bind: picture_bind(&self.gpu, &self.picture_layout, &view),
                    texture,
                    bytes,
                    used: now,
                    _room: room,
                });
                self.pictures.len() - 1
            }
        };
        let picture = &mut self.pictures[at];
        picture.revision = image.revision;
        picture.used = now;
        self.gpu.queue.write_texture(
            picture.texture.as_image_copy(),
            &image.bytes[..last],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.stride),
                rows_per_image: None,
            },
            size,
        );
        Ok(at)
    }
}

/// Tells the layers of both pages apart in the redraw history.
fn index(side: usize, layer: usize) -> usize {
    layer * 2 + side
}

fn passed(whole: DeviceRect, passage: Passage, opaque: bool) -> Quad {
    let size = [whole.width, whole.height];
    let steps = passage.steps(size);
    let mut quad = Quad {
        area: rect_bits(whole).map(|n| n as i32),
        place: [opaque.into(), 0, 0, 0],
        data: [passage.motion as u32, steps.across, steps.down, steps.limit],
        tint: [passage.at, passage.total, 0, 0],
        ..Quad::default()
    }
    .on(size);
    quad.tint[3] = steps.reach;
    quad
}

pub(super) fn pictured(
    image: &Image,
    frame: &ImageFrame,
    placement: &Placement,
    area: DeviceRect,
) -> Quad {
    const STRAIGHT: u32 = 1;
    const SMOOTH: u32 = 2;
    const TEST: u32 = 4;
    let [left, top, width, height] = frame.crop;
    let full = [image.width, image.height].map(f64::from);
    let part = [left * full[0], top * full[1]];
    let span = [width * full[0], height * full[1]];
    let start = frame.locate(placement.source(0, area.x), placement.source(1, area.y));
    let slopes = frame.slopes();
    // Texel positions are relative to a whole texel, so their fractions keep full precision.
    let axes = [0, 1].map(|axis| {
        let (whole, rest) = split(part[axis] + start[axis] * span[axis]);
        let low = part[axis] - f64::from(whole);
        let [x, y] = slopes[axis].map(|n| (n * span[axis] / placement.scale) as f32);
        (
            whole,
            [x, y, rest],
            [low as f32, (low + span[axis]) as f32].map(f32::to_bits),
        )
    });
    let [(x, [xx, xy, x0], [x1, x2]), (y, [yx, yy, y0], [y1, y2])] = axes;
    let flag = |set: bool, bit: u32| if set { bit } else { 0 };
    let flags = flag(image.alpha == Alpha::Straight, STRAIGHT)
        | flag(frame.smooth, SMOOTH)
        | flag(!frame.is_aligned(), TEST);
    Quad {
        area: rect_bits(area).map(|n| n as i32),
        place: [0, 0, x, y],
        column: [xx, xy, x0, area.x as f32],
        row: [yx, yy, y0, area.y as f32],
        data: [x1, y1, 0, flags],
        tint: [x2, (placement.opacity as f32).to_bits(), 0, y2],
    }
}
