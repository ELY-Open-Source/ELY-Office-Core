use std::collections::HashMap;
use std::ops::Range;

use eoc_model::memory::{Category, Charge};

use super::{Gpu, GpuError, Payer, Resource};
use crate::graphic::Raster;
use crate::tiles::{Digest, TILE};

/// Side of a texture that holds cached tiles.
pub(super) const PAGE: u32 = 1024;
const PAGE_BYTES: u64 = PAGE as u64 * PAGE as u64 * 4;
/// Size of a buffer that holds glyph, picture and shadow texels.
pub(super) const CHUNK: u64 = 4 << 20;

#[derive(Clone, Copy, Debug)]
pub(super) struct Slot {
    pub(super) page: usize,
    pub(super) origin: [u32; 2],
    used: u64,
    shown: u64,
}

pub(super) struct Page {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
    free: Vec<[u32; 2]>,
    _room: Charge,
}

/// Finished tiles, found by content.
pub(super) struct Tiles {
    pages: Vec<Option<Page>>,
    slots: HashMap<Digest, Slot>,
    limit: usize,
}

impl Tiles {
    pub(super) fn new(bytes: u64) -> Self {
        Self {
            pages: Vec::new(),
            slots: HashMap::new(),
            limit: (bytes / PAGE_BYTES) as usize,
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.pages.iter().flatten().count() as u64 * PAGE_BYTES
    }

    /// Finds a tile and keeps it for the frame `now`.
    pub(super) fn find(&mut self, digest: &Digest, now: u64) -> Option<Slot> {
        let slot = self.slots.get_mut(digest)?;
        slot.used = now;
        Some(*slot)
    }

    pub(super) fn get(&self, digest: &Digest) -> Option<Slot> {
        self.slots.get(digest).copied()
    }

    fn oldest(&self, now: u64) -> Option<Digest> {
        self.slots
            .iter()
            .filter(|(_, slot)| slot.used < now)
            .min_by_key(|(_, slot)| slot.used)
            .map(|(digest, _)| *digest)
    }

    /// Adds a page while there is room, and otherwise takes the place of the oldest tile.
    fn make_room(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        payer: &Payer,
        now: u64,
    ) -> Result<(), GpuError> {
        let oldest = self.oldest(now);
        let grows = self.pages.iter().flatten().count() < self.limit;
        let mut room = None;
        if grows {
            room = payer.spare(Category::Gpu, PAGE_BYTES);
            if room.is_none() && oldest.is_none() {
                room = Some(payer.demand(Category::Gpu, PAGE_BYTES)?);
            }
        }
        if let Some(room) = room {
            let page = Some(Page::new(gpu, layout, room));
            match self.pages.iter_mut().find(|page| page.is_none()) {
                Some(empty) => *empty = page,
                None => self.pages.push(page),
            }
            return Ok(());
        }
        self.remove(&oldest.ok_or(GpuError::Limit(Resource::Tiles))?);
        Ok(())
    }

    pub(super) fn insert(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        payer: &Payer,
        digest: Digest,
        now: u64,
    ) -> Result<Slot, GpuError> {
        if self.pages.iter().flatten().all(|p| p.free.is_empty()) {
            self.make_room(gpu, layout, payer, now)?;
        }
        let (page, origin) = self
            .pages
            .iter_mut()
            .enumerate()
            .find_map(|(i, page)| Some((i, page.as_mut()?.free.pop()?)))
            .ok_or(GpuError::Limit(Resource::Tiles))?;
        let slot = Slot {
            page,
            origin,
            used: now,
            shown: 0,
        };
        self.slots.insert(digest, slot);
        Ok(slot)
    }

    pub(super) fn remove(&mut self, digest: &Digest) {
        if let Some(slot) = self.slots.remove(digest)
            && let Some(page) = &mut self.pages[slot.page]
        {
            page.free.push(slot.origin);
        }
    }

    pub(super) fn texture(&self, page: usize) -> Option<&wgpu::Texture> {
        self.pages[page].as_ref().map(|p| &p.texture)
    }

    pub(super) fn view(&self, page: usize) -> Option<&wgpu::TextureView> {
        self.pages[page].as_ref().map(|p| &p.view)
    }

    pub(super) fn bind(&self, page: usize) -> Option<&wgpu::BindGroup> {
        self.pages[page].as_ref().map(|p| &p.bind)
    }

    /// Marks the tiles of the frame `now` as visible.
    pub(super) fn show(&mut self, now: u64) {
        for slot in self.slots.values_mut().filter(|slot| slot.used == now) {
            slot.shown = now;
        }
    }

    /// Takes out the pages without a tile of the visible frame.
    pub(super) fn release(&mut self, visible: u64) -> Vec<Page> {
        let mut released = Vec::new();
        for (index, page) in self.pages.iter_mut().enumerate() {
            let own = |slot: &Slot| slot.page == index;
            if self
                .slots
                .values()
                .any(|slot| own(slot) && slot.shown == visible)
            {
                continue;
            }
            self.slots.retain(|_, slot| !own(slot));
            released.extend(page.take());
        }
        released
    }
}

pub(super) fn picture_bind(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("eoc picture"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 1,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

impl Page {
    fn new(gpu: &Gpu, layout: &wgpu::BindGroupLayout, room: Charge) -> Self {
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("eoc tiles"),
            size: wgpu::Extent3d {
                width: PAGE,
                height: PAGE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = picture_bind(gpu, layout, &view);
        let side = PAGE / TILE;
        Self {
            texture,
            view,
            bind,
            free: (0..side * side)
                .rev()
                .map(|i| [i % side * TILE, i / side * TILE])
                .collect(),
            _room: room,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Span {
    pub(super) chunk: usize,
    pub(super) start: u32,
    length: u32,
    used: u64,
}

pub(super) struct Chunk {
    buffer: wgpu::Buffer,
    bind: wgpu::BindGroup,
    words: u32,
    free: Vec<Range<u32>>,
    _room: Charge,
}

/// Source texels of drawn objects, shared by every tile that shows them.
pub(super) struct Inks {
    chunks: Vec<Option<Chunk>>,
    spans: HashMap<(Digest, bool), Span>,
    limit: u64,
    largest: u64,
}

impl Inks {
    pub(super) fn new(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        payer: &Payer,
        bytes: u64,
    ) -> Result<Self, GpuError> {
        let limits = gpu.device.limits();
        let mut inks = Self {
            chunks: Vec::new(),
            spans: HashMap::new(),
            limit: bytes.max(CHUNK),
            largest: limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size),
        };
        inks.grow(gpu, layout, CHUNK, payer.demand(Category::Gpu, CHUNK)?);
        Ok(inks)
    }

    pub(super) fn bytes(&self) -> u64 {
        self.chunks
            .iter()
            .flatten()
            .map(|c| u64::from(c.words) * 4)
            .sum()
    }

    pub(super) fn bind(&self, chunk: usize) -> Option<&wgpu::BindGroup> {
        self.chunks[chunk].as_ref().map(|c| &c.bind)
    }

    fn grow(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, size: u64, room: Charge) {
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eoc inks"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("eoc inks"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        let words = (size / 4) as u32;
        let chunk = Some(Chunk {
            buffer,
            bind,
            words,
            free: std::iter::once(0..words).collect(),
            _room: room,
        });
        match self.chunks.iter_mut().find(|c| c.is_none()) {
            Some(empty) => *empty = chunk,
            None => self.chunks.push(chunk),
        }
    }

    fn take(&mut self, words: u32) -> Option<(usize, u32)> {
        self.chunks.iter_mut().enumerate().find_map(|(i, chunk)| {
            let free = &mut chunk.as_mut()?.free;
            let at = free.iter().position(|r| r.end - r.start >= words)?;
            let start = free[at].start;
            free[at].start += words;
            if free[at].is_empty() {
                free.remove(at);
            }
            Some((i, start))
        })
    }

    /// Returns the chunk once it holds nothing.
    fn release(&mut self, span: Span) -> Option<Chunk> {
        let chunk = self.chunks[span.chunk].as_mut()?;
        let free = &mut chunk.free;
        let at = free.partition_point(|r| r.start < span.start);
        free.insert(at, span.start..span.start + span.length);
        if at + 1 < free.len() && free[at].end == free[at + 1].start {
            free[at].end = free.remove(at + 1).end;
        }
        if at > 0 && free[at - 1].end == free[at].start {
            free[at - 1].end = free.remove(at).end;
        }
        let whole = free.first().is_some_and(|r| *r == (0..chunk.words));
        if whole && span.chunk > 0 {
            self.chunks[span.chunk].take()
        } else {
            None
        }
    }

    /// Forgets all texels. Finished tiles do not need them, and the first chunk stays for solid fills.
    pub(super) fn clear(&mut self) -> Vec<Chunk> {
        self.spans.clear();
        let mut chunks = self.chunks.iter_mut();
        if let Some(Some(first)) = chunks.next() {
            first.free = std::iter::once(0..first.words).collect();
        }
        chunks.filter_map(Option::take).collect()
    }

    /// Finds texels or edges and keeps them for the frame `now`.
    pub(super) fn find(&mut self, key: &(Digest, bool), now: u64) -> Option<Span> {
        let span = self.spans.get_mut(key)?;
        span.used = now;
        Some(*span)
    }

    /// Uploads texels once. `None` means they do not fit and the tile is painted on the CPU.
    pub(super) fn place(
        &mut self,
        (gpu, layout, payer): (&Gpu, &wgpu::BindGroupLayout, &Payer),
        (digest, mask): (Digest, bool),
        raster: &Raster<'_>,
        now: u64,
        pay: impl FnOnce(u64) -> Result<(), GpuError>,
    ) -> Result<Option<Span>, GpuError> {
        if let Some(span) = self.find(&(digest, mask), now) {
            return Ok(Some(span));
        }
        let size = (raster.bytes.len() as u64).next_multiple_of(4);
        if size > self.largest {
            return Ok(None);
        }
        pay(size)?;
        let words = (size / 4) as u32;
        let (chunk, start) = loop {
            if let Some(found) = self.take(words) {
                break found;
            }
            let wanted = size.max(CHUNK);
            if self.bytes() + wanted <= self.limit
                && let Some(room) = payer.spare(Category::Gpu, wanted)
            {
                self.grow(gpu, layout, wanted, room);
                continue;
            }
            let oldest = self
                .spans
                .iter()
                .filter(|(_, s)| s.used < now)
                .min_by_key(|(_, s)| s.used)
                .map(|(k, s)| (*k, *s));
            let Some((key, span)) = oldest else {
                return Ok(None);
            };
            self.spans.remove(&key);
            gpu.retire(self.release(span));
        };
        let offset = u64::from(start) * 4;
        let Some(owner) = &self.chunks[chunk] else {
            return Ok(None);
        };
        let buffer = &owner.buffer;
        let (whole, rest) = raster.bytes.as_chunks::<4>();
        gpu.queue.write_buffer(buffer, offset, whole.as_flattened());
        if !rest.is_empty() {
            let mut last = [0; 4];
            last[..rest.len()].copy_from_slice(rest);
            gpu.queue.write_buffer(buffer, offset + size - 4, &last);
        }
        let span = Span {
            chunk,
            start,
            length: words,
            used: now,
        };
        self.spans.insert((digest, mask), span);
        Ok(Some(span))
    }
}
