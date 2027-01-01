//! Shares D3D12 textures and fences with a D3D11 host on the same graphics card and process.
//!
//! Every unsafe call passes interfaces and descriptions that live for the whole call. Handles are
//! unnamed, never inherited and closed as soon as the other API has opened them.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use wgpu::hal::api::Dx12;
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Device, ID3D11Device5, ID3D11DeviceContext, ID3D11DeviceContext4,
    ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_SHARED, D3D12_HEAP_FLAG_SHARED, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, ID3D12Device, ID3D12DeviceChild, ID3D12Fence, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface;

use super::ring::{Frame, State, description};
use super::{Exchange, Gpu, GpuError, Options};
use crate::PixelFormat;

const PROBE_SIDE: u32 = 4;
const PROBE_WAIT: Duration = Duration::from_secs(5);
/// Distinct channels reveal a swapped format. The order is red, green, blue, alpha.
const EOC_COLOR: [u8; 4] = [51, 102, 153, 255];
const HOST_COLOR: [u8; 4] = [204, 17, 85, 238];

fn failed(step: Exchange) -> impl Fn(windows::core::Error) -> GpuError {
    move |error| GpuError::Exchange(step, error.code().0)
}

fn native(format: PixelFormat) -> DXGI_FORMAT {
    match format {
        PixelFormat::Rgba8 => DXGI_FORMAT_R8G8B8A8_UNORM,
        PixelFormat::Bgra8 => DXGI_FORMAT_B8G8R8A8_UNORM,
    }
}

fn stored(color: [u8; 4], format: PixelFormat) -> [u8; 4] {
    let [r, g, b, a] = color;
    match format {
        PixelFormat::Rgba8 => color,
        PixelFormat::Bgra8 => [b, g, r, a],
    }
}

fn host_card(host: &ID3D11Device) -> Result<u64, GpuError> {
    let device: IDXGIDevice = host.cast().map_err(failed(Exchange::Interface))?;
    let luid = unsafe { device.GetAdapter().and_then(|a| a.GetDesc()) }
        .map_err(failed(Exchange::Interface))?
        .AdapterLuid;
    Ok(card(luid))
}

fn card(luid: windows::Win32::Foundation::LUID) -> u64 {
    u64::from(luid.LowPart) | u64::from(luid.HighPart as u32) << 32
}

fn raw_device(gpu: &Gpu) -> Result<ID3D12Device, GpuError> {
    let device = unsafe { gpu.device.as_hal::<Dx12>() }
        .ok_or(GpuError::UnsupportedBackend(gpu.info.backend))?;
    Ok(device.raw_device().clone())
}

/// Shares one object and closes the handle after `open` returns.
fn share<T>(
    device: &ID3D12Device,
    object: &ID3D12DeviceChild,
    step: Exchange,
    open: impl FnOnce(HANDLE) -> windows::core::Result<T>,
) -> Result<T, GpuError> {
    let handle = unsafe { device.CreateSharedHandle(object, None, GENERIC_ALL.0, None) }
        .map_err(failed(step))?;
    let result = open(handle).map_err(failed(step));
    let closed = unsafe { CloseHandle(handle) }.map_err(failed(step));
    result.and_then(|value| closed.map(|()| value))
}

#[derive(Debug)]
struct Signal {
    eoc: ID3D12Fence,
    host: ID3D11Fence,
    last: AtomicU64,
}

impl Signal {
    fn new(device: &ID3D12Device, host: &ID3D11Device5) -> Result<Self, GpuError> {
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_SHARED) }
            .map_err(failed(Exchange::CreateFence))?;
        let object = fence.cast().map_err(failed(Exchange::Interface))?;
        let opened: Option<ID3D11Fence> = share(device, &object, Exchange::OpenFence, |handle| {
            let mut opened = None;
            unsafe { host.OpenSharedFence(handle, &mut opened) }?;
            Ok(opened)
        })?;
        Ok(Self {
            eoc: fence,
            host: opened.ok_or(GpuError::Exchange(Exchange::OpenFence, 0))?,
            last: AtomicU64::new(0),
        })
    }

    fn next(&self) -> u64 {
        self.last.fetch_add(1, Ordering::Relaxed) + 1
    }
}

/// A verified connection to the host's D3D11 device.
#[derive(Debug)]
pub struct D3d11Link {
    device: ID3D11Device5,
    /// Signaled by EOC after drawing, waited for by the host.
    drawn: Signal,
    /// Signaled by the host after reading, checked by EOC before drawing again.
    read: Signal,
    generation: u64,
}

/// One texture that both devices have opened.
#[derive(Debug)]
pub(super) struct Shared {
    texture: ID3D11Texture2D,
    link: Arc<D3d11Link>,
    drawn: AtomicU64,
}

impl Shared {
    pub(super) fn signal(&self, gpu: &Gpu) -> Result<(), GpuError> {
        let value = self.link.drawn.next();
        let queue = unsafe { gpu.queue.as_hal::<Dx12>() }
            .ok_or(GpuError::UnsupportedBackend(gpu.info.backend))?;
        queue.add_signal_fence(self.link.drawn.eoc.clone(), value);
        self.drawn.store(value, Ordering::Release);
        Ok(())
    }

    pub(super) fn is_read(&self, value: u64) -> bool {
        unsafe { self.link.read.eoc.GetCompletedValue() >= value }
    }

    fn wait(&self, context: &ID3D11DeviceContext4) -> Result<(), GpuError> {
        let value = self.drawn.load(Ordering::Acquire);
        unsafe { context.Wait(&self.link.drawn.host, value) }.map_err(failed(Exchange::DrawSignal))
    }

    /// Flushes, because a hidden window may never present again.
    fn finish(&self, context: &ID3D11DeviceContext4) -> Result<u64, GpuError> {
        let value = self.link.read.next();
        unsafe {
            context
                .Signal(&self.link.read.host, value)
                .map_err(failed(Exchange::ReadSignal))?;
            context.Flush();
        }
        Ok(value)
    }
}

pub(super) fn hand_over(encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
    encoder.transition_resources(
        std::iter::empty(),
        std::iter::once(wgpu::wgt::TextureTransition {
            texture,
            selector: None,
            state: wgpu::TextureUses::PRESENT,
        }),
    );
}

fn context4(context: &ID3D11DeviceContext) -> Result<ID3D11DeviceContext4, GpuError> {
    context.cast().map_err(failed(Exchange::Interface))
}

impl D3d11Link {
    /// Opens a D3D12 device on the graphics card that the host draws with.
    pub fn open_device(host: &ID3D11Device, options: &Options) -> Result<Gpu, GpuError> {
        let wanted = host_card(host)?;
        let options = Options {
            backends: wgpu::Backends::DX12,
            ..*options
        };
        Gpu::open_where(&options, |adapter| {
            let adapter = unsafe { adapter.as_hal::<Dx12>() };
            let description = adapter.map(|a| unsafe { a.raw_adapter().GetDesc() });
            matches!(description, Some(Ok(d)) if card(d.AdapterLuid) == wanted)
        })
    }

    /// Checks the card, import, channel order, access and both signals before the first frame.
    ///
    /// This waits for the GPU once, so call it while starting up.
    pub fn new(
        gpu: &Gpu,
        host: &ID3D11Device,
        context: &ID3D11DeviceContext,
        format: PixelFormat,
    ) -> Result<Arc<Self>, GpuError> {
        let device = raw_device(gpu)?;
        let own = card(unsafe { device.GetAdapterLuid() });
        let other = host_card(host)?;
        if own != other {
            return Err(GpuError::AdapterMismatch(own, other));
        }
        let host: ID3D11Device5 = host.cast().map_err(failed(Exchange::Interface))?;
        let link = Arc::new(Self {
            drawn: Signal::new(&device, &host)?,
            read: Signal::new(&device, &host)?,
            device: host,
            generation: gpu.generation,
        });
        let context = context4(context)?;
        gpu.guarded(|| link.verify(gpu, &context, format))?;
        Ok(link)
    }

    pub(super) fn surface(
        self: &Arc<Self>,
        gpu: &Gpu,
        size: [u32; 2],
        format: PixelFormat,
    ) -> Result<(wgpu::Texture, Shared), GpuError> {
        if self.generation != gpu.generation {
            return Err(GpuError::DeviceLost);
        }
        let device = raw_device(gpu)?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let layout = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: size[0].into(),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: native(format),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_SHARED,
                &layout,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut resource,
            )
        }
        .map_err(failed(Exchange::CreateTexture))?;
        let resource = resource.ok_or(GpuError::Exchange(Exchange::CreateTexture, 0))?;
        let object = resource.cast().map_err(failed(Exchange::Interface))?;
        let opened: ID3D11Texture2D =
            share(&device, &object, Exchange::OpenTexture, |handle| unsafe {
                self.device.OpenSharedResource1(handle)
            })?;
        let mut seen = D3D11_TEXTURE2D_DESC::default();
        unsafe { opened.GetDesc(&mut seen) };
        if seen.Format != native(format) || [seen.Width, seen.Height] != size {
            return Err(GpuError::Exchange(Exchange::PixelFormat, 0));
        }
        let layout = description(size, format);
        // The resource was just created on this device from the same size and format.
        let texture = unsafe {
            let raw = wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                layout.format,
                layout.dimension,
                layout.size,
                1,
                1,
                None,
            );
            gpu.device.create_texture_from_hal::<Dx12>(
                raw,
                &layout,
                wgpu::TextureUses::UNINITIALIZED,
                false,
            )
        };
        let shared = Shared {
            texture: opened,
            link: self.clone(),
            drawn: AtomicU64::new(0),
        };
        Ok((texture, shared))
    }

    fn verify(
        self: &Arc<Self>,
        gpu: &Gpu,
        context: &ID3D11DeviceContext4,
        format: PixelFormat,
    ) -> Result<(), GpuError> {
        let (texture, shared) = self.surface(gpu, [PROBE_SIDE; 2], format)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let [r, g, b, a] = EOC_COLOR.map(|n| f64::from(n) / 255.);
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("eoc probe"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        hand_over(&mut encoder, &texture);
        let commands = encoder.finish();
        shared.signal(gpu)?;
        gpu.queue.submit([commands]);
        shared.wait(context)?;
        self.check_host_read(&shared, context, format)?;

        let color = stored(HOST_COLOR, format).repeat((PROBE_SIDE * PROBE_SIDE) as usize);
        unsafe {
            context.UpdateSubresource(
                &shared.texture,
                0,
                None,
                color.as_ptr().cast(),
                PROBE_SIDE * 4,
                0,
            );
        }
        let value = shared.finish(context)?;
        self.check_host_write(gpu, &texture, value, format)
    }

    fn check_host_read(
        &self,
        shared: &Shared,
        context: &ID3D11DeviceContext4,
        format: PixelFormat,
    ) -> Result<(), GpuError> {
        let fail = failed(Exchange::HostRead);
        let mut layout = D3D11_TEXTURE2D_DESC::default();
        let mut staging = None;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // The mapped pointer is read inside one row, before the resource is unmapped.
        let seen = unsafe {
            shared.texture.GetDesc(&mut layout);
            layout.Usage = D3D11_USAGE_STAGING;
            layout.BindFlags = 0;
            layout.MiscFlags = 0;
            layout.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            self.device
                .CreateTexture2D(&layout, None, Some(&mut staging))
                .map_err(&fail)?;
            let staging: ID3D11Texture2D =
                staging.ok_or(GpuError::Exchange(Exchange::HostRead, 0))?;
            context.CopyResource(&staging, &shared.texture);
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(&fail)?;
            let seen = mapped.pData.cast::<[u8; 4]>().read_unaligned();
            context.Unmap(&staging, 0);
            seen
        };
        compare(seen, EOC_COLOR, format, Exchange::HostRead)
    }

    fn check_host_write(
        &self,
        gpu: &Gpu,
        texture: &wgpu::Texture,
        value: u64,
        format: PixelFormat,
    ) -> Result<(), GpuError> {
        let row = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eoc probe"),
            size: u64::from(row * PROBE_SIDE),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        {
            let queue = unsafe { gpu.queue.as_hal::<Dx12>() }
                .ok_or(GpuError::UnsupportedBackend(gpu.info.backend))?;
            queue.add_wait_fence(self.read.eoc.clone(), value);
        }
        gpu.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = sender.send(result);
        });
        gpu.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(PROBE_WAIT),
            })
            .map_err(|_| GpuError::Exchange(Exchange::ReadSignal, 0))?;
        let unread = GpuError::Exchange(Exchange::HostWrite, 0);
        if !matches!(receiver.try_recv(), Ok(Ok(()))) {
            return Err(unread);
        }
        let view = buffer.get_mapped_range(..4).map_err(|_| unread.clone())?;
        let seen = view.as_chunks::<4>().0.first().copied().ok_or(unread)?;
        compare(seen, HOST_COLOR, format, Exchange::HostWrite)
    }
}

fn compare(
    seen: [u8; 4],
    color: [u8; 4],
    format: PixelFormat,
    step: Exchange,
) -> Result<(), GpuError> {
    let [a, b, c, d] = seen;
    if seen == stored(color, format) {
        Ok(())
    } else if [c, b, a, d] == stored(color, format) {
        Err(GpuError::Exchange(Exchange::PixelFormat, 0))
    } else {
        Err(GpuError::Exchange(step, 0))
    }
}

/// A frame opened on the host's D3D11 device. Without a release its surface is never reused.
#[derive(Debug)]
pub struct D3d11Frame {
    frame: Frame,
    shared: Arc<Shared>,
    state: Arc<State>,
    released: bool,
}

impl Frame {
    /// Makes the host's later D3D11 commands wait for the drawing. `None` without a link.
    pub fn open_d3d11(
        mut self,
        context: &ID3D11DeviceContext,
    ) -> Result<Option<D3d11Frame>, GpuError> {
        let context = context4(context)?;
        let Some((shared, state)) = self.open() else {
            return Ok(None);
        };
        let opened = D3d11Frame {
            frame: self,
            shared,
            state,
            released: false,
        };
        opened.shared.wait(&context)?;
        Ok(Some(opened))
    }
}

impl D3d11Frame {
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn texture(&self) -> &ID3D11Texture2D {
        &self.shared.texture
    }

    /// Call after issuing the last command that reads the texture.
    pub fn release(mut self, context: &ID3D11DeviceContext) -> Result<(), GpuError> {
        let value = self.shared.finish(&context4(context)?)?;
        self.state.reading(value);
        self.released = true;
        Ok(())
    }
}

impl Drop for D3d11Frame {
    fn drop(&mut self) {
        if !self.released {
            self.state.abandon();
        }
    }
}
