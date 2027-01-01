//! Scratch textures for the plates of one frame.
use eoc_model::memory::{Category, Charge};

use super::store::picture_bind;
use super::{Gpu, GpuError, Payer, Resource};

const SIDE: u32 = 1024;
const STEP: u32 = 256;

/// Where a plate lies on a sheet.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cell {
    pub(super) sheet: usize,
    pub(super) origin: [u32; 2],
    pub(super) size: [u32; 2],
}

pub(super) struct Sheet {
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
    size: [u32; 2],
    level: u32,
    used: u64,
    /// The next free place in the current row, and the height of that row.
    free: [u32; 2],
    row: u32,
    _room: Charge,
}

impl Sheet {
    fn take(&mut self, [width, height]: [u32; 2]) -> Option<[u32; 2]> {
        let mut origin = self.free;
        let mut row = self.row;
        if origin[0] + width > self.size[0] {
            origin = [0, origin[1] + row];
            row = 0;
        }
        if origin[0] + width > self.size[0] || origin[1] + height > self.size[1] {
            return None;
        }
        self.free = [origin[0] + width, origin[1]];
        self.row = row.max(height);
        Some(origin)
    }
}

/// A plate is drawn from plates one level deeper, so no sheet is read while it is written.
#[derive(Default)]
pub(super) struct Sheets(Vec<Sheet>);

impl Sheets {
    pub(super) fn bytes(&self) -> u64 {
        let area = |s: &Sheet| u64::from(s.size[0]) * u64::from(s.size[1]) * 4;
        self.0.iter().map(area).sum()
    }

    pub(super) fn view(&self, sheet: usize) -> Option<(&wgpu::TextureView, [u32; 2])> {
        self.0.get(sheet).map(|s| (&s.view, s.size))
    }

    pub(super) fn bind(&self, sheet: usize) -> Option<&wgpu::BindGroup> {
        self.0.get(sheet).map(|s| &s.bind)
    }

    pub(super) fn place(
        &mut self,
        (gpu, layout, payer): (&Gpu, &wgpu::BindGroupLayout, &Payer),
        level: u32,
        size: [u32; 2],
        now: u64,
    ) -> Result<Cell, GpuError> {
        for (index, sheet) in self.0.iter_mut().enumerate() {
            if sheet.used < now {
                sheet.used = now;
                sheet.level = level;
                sheet.free = [0; 2];
                sheet.row = 0;
                if let Some(origin) = sheet.take(size) {
                    return Ok(Cell {
                        sheet: index,
                        origin,
                        size,
                    });
                }
                sheet.used = now - 1;
            } else if sheet.level == level
                && let Some(origin) = sheet.take(size)
            {
                return Ok(Cell {
                    sheet: index,
                    origin,
                    size,
                });
            }
        }
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if size[0] > limit || size[1] > limit {
            return Err(GpuError::Limit(Resource::Surface));
        }
        let full = size.map(|n| n.next_multiple_of(STEP).max(SIDE).min(limit));
        let bytes = u64::from(full[0]) * u64::from(full[1]) * 4;
        let room = payer.demand(Category::Gpu, bytes)?;
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("eoc sheet"),
            size: wgpu::Extent3d {
                width: full[0],
                height: full[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.0.push(Sheet {
            bind: picture_bind(gpu, layout, &view),
            view,
            size: full,
            level,
            used: now,
            free: [size[0], 0],
            row: size[1],
            _room: room,
        });
        Ok(Cell {
            sheet: self.0.len() - 1,
            origin: [0; 2],
            size,
        })
    }

    /// Takes out the sheets that the frame `now` did not need.
    pub(super) fn trim(&mut self, now: u64) -> Vec<Sheet> {
        let (kept, idle) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|sheet| sheet.used == now);
        self.0 = kept;
        idle
    }
}
