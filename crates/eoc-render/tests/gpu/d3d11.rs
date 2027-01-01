use std::sync::Arc;

use eoc_render::PixelFormat;
use eoc_render::gpu::{
    Composition, D3d11Link, Delivery, Gpu, GpuError, Host, Limits, Options, Presenter, wgpu,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIFactory1,
};
use windows::core::Interface;

use crate::screen::{Page, view};
use crate::{FORMAT, compare, next, plain, unpad};

struct Card {
    name: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

/// A D3D11 host device on every hardware card, as GPUI creates one.
fn cards() -> Vec<Card> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
    let mut cards = Vec::new();
    for index in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        let description = unsafe { adapter.GetDesc1() }.unwrap();
        if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                &adapter.cast::<IDXGIAdapter>().unwrap(),
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .unwrap();
        // Virtual machines offer D3D11 cards without D3D12, so there is no device to share.
        let open = D3d11Link::open_device(device.as_ref().unwrap(), &Options::default());
        if matches!(open, Err(GpuError::NoAdapter)) {
            println!("NOT RUN: card {index} has no D3D12");
            continue;
        }
        cards.push(Card {
            name: String::from_utf16_lossy(&description.Description)
                .trim_end_matches('\0')
                .into(),
            device: device.unwrap(),
            context: context.unwrap(),
        });
    }
    if cards.is_empty() {
        println!("NOT RUN: no D3D11 card");
    }
    cards
}

impl Card {
    fn read(&self, texture: &ID3D11Texture2D, format: PixelFormat) -> Vec<u8> {
        let mut layout = D3D11_TEXTURE2D_DESC::default();
        let mut staging = None;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            texture.GetDesc(&mut layout);
            layout.Usage = D3D11_USAGE_STAGING;
            layout.BindFlags = 0;
            layout.MiscFlags = 0;
            layout.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            self.device
                .CreateTexture2D(&layout, None, Some(&mut staging))
                .unwrap();
            let staging = staging.unwrap();
            self.context.CopyResource(&staging, texture);
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .unwrap();
            let row = mapped.RowPitch as usize;
            let bytes =
                std::slice::from_raw_parts(mapped.pData.cast(), row * layout.Height as usize);
            let pixels = unpad(bytes, row, layout.Width as usize, format);
            self.context.Unmap(&staging, 0);
            pixels
        }
    }
}

fn connect(card: &Card, format: PixelFormat) -> (Gpu, Arc<D3d11Link>) {
    let gpu = D3d11Link::open_device(&card.device, &Options::default()).unwrap();
    let link = D3d11Link::new(&gpu, &card.device, &card.context, format).unwrap();
    (gpu, link)
}

#[test]
fn a_d3d11_host_reads_finished_d3d12_frames_in_both_formats() {
    for card in cards() {
        for format in [PixelFormat::Bgra8, PixelFormat::Rgba8] {
            let (gpu, link) = connect(&card, format);
            let limits = Limits {
                surfaces: 2,
                ..Limits::default()
            };
            let host = Host::D3d11(link);
            let mut presenter = Presenter::new(gpu, format, host, FORMAT, limits).unwrap();
            assert_eq!(presenter.status().host, Composition::D3d11);
            for step in 0..8u8 {
                let page = Page {
                    tint: step * 30,
                    moved: i64::from(step) * 9,
                    ..Page::default()
                };
                let (scene, expected) = plain(page, view(1.));
                presenter.request(scene).unwrap();
                let Delivery::Frame(frame) = next(&mut presenter) else {
                    panic!("{:?}", presenter.status());
                };
                let opened = frame.open_d3d11(&card.context).unwrap().unwrap();
                let pixels = card.read(opened.texture(), format);
                let name = format!("{} {format:?} {step}", card.name);
                compare(&name, &pixels, &expected, 2, 8);
                opened.release(&card.context).unwrap();
            }
        }
    }
}

#[test]
fn unreleased_surfaces_are_replaced_and_never_written_again() {
    for card in cards() {
        let format = PixelFormat::Bgra8;
        let (gpu, link) = connect(&card, format);
        let limits = Limits {
            surfaces: 1,
            ..Limits::default()
        };
        let host = Host::D3d11(link);
        let mut presenter = Presenter::new(gpu, format, host, FORMAT, limits).unwrap();
        let (scene, expected) = plain(Page::default(), view(1.));
        presenter.request(scene).unwrap();
        let Delivery::Frame(frame) = next(&mut presenter) else {
            panic!("{:?}", presenter.status());
        };
        let opened = frame.open_d3d11(&card.context).unwrap().unwrap();
        let texture = opened.texture().clone();
        let changed = Page {
            tint: 200,
            ..Page::default()
        };
        presenter.request(plain(changed, view(1.)).0).unwrap();
        for _ in 0..50 {
            assert!(presenter.advance().unwrap().is_none());
        }
        drop(opened);
        assert!(matches!(next(&mut presenter), Delivery::Frame(_)));
        compare("kept", &card.read(&texture, format), &expected, 2, 8);
    }
}

#[test]
fn another_card_or_backend_is_refused_before_any_frame() {
    let cards = cards();
    let format = PixelFormat::Bgra8;
    if let [first, second, ..] = cards.as_slice() {
        let gpu = D3d11Link::open_device(&first.device, &Options::default()).unwrap();
        let link = D3d11Link::new(&gpu, &second.device, &second.context, format);
        assert!(matches!(link.err(), Some(GpuError::AdapterMismatch(a, b)) if a != b));
    } else {
        println!("NOT RUN: a mismatch needs two cards");
    }
    let vulkan = Options {
        backends: wgpu::Backends::VULKAN,
        ..Options::default()
    };
    if let (Some(card), Ok(gpu)) = (cards.first(), Gpu::open(&vulkan)) {
        let link = D3d11Link::new(&gpu, &card.device, &card.context, format);
        let refused = GpuError::UnsupportedBackend(wgpu::Backend::Vulkan);
        assert_eq!(link.err(), Some(refused));
    }
}
