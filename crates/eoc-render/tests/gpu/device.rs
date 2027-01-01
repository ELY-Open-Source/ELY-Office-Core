//! Real devices for the tests of every crate that draws with a presenter.
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eoc_render::gpu::{Delivery, Frame, Gpu, GpuError, Host, Limits, Options, Presenter, wgpu};
use eoc_render::{PixelFormat, TileFormat};

pub const FORMAT: TileFormat = TileFormat {
    pixels: PixelFormat::Rgba8,
    row_alignment: 1,
};
pub const WAIT: Duration = Duration::from_secs(20);

/// Every graphics card and backend of this machine, without software rasterizers.
pub fn gpus() -> Vec<Gpu> {
    let mut found: Vec<Gpu> = Vec::new();
    for backends in [
        wgpu::Backends::DX12,
        wgpu::Backends::VULKAN,
        wgpu::Backends::METAL,
    ] {
        for power in [
            wgpu::PowerPreference::LowPower,
            wgpu::PowerPreference::HighPerformance,
        ] {
            match Gpu::open(&Options {
                backends,
                power,
                software: false,
            }) {
                Ok(gpu) => {
                    let known = |g: &Gpu| {
                        g.info().name == gpu.info().name && g.info().backend == gpu.info().backend
                    };
                    if !found.iter().any(known) {
                        println!("{:?} {}", gpu.info().backend, gpu.info().name);
                        found.push(gpu);
                    }
                }
                Err(GpuError::NoAdapter | GpuError::SoftwareAdapter) => {}
                Err(error) => panic!("{backends:?}: {error}"),
            }
        }
    }
    if found.is_empty() {
        println!("NOT RUN: no graphics adapter");
    }
    found
}

pub fn presenter(gpu: &Gpu, format: PixelFormat, limits: Limits) -> Presenter {
    Presenter::new(gpu.clone(), format, Host::SameDevice, FORMAT, limits).unwrap()
}

pub fn next(presenter: &mut Presenter) -> Delivery {
    let start = Instant::now();
    while start.elapsed() < WAIT {
        if let Some(delivery) = presenter.advance().unwrap() {
            return delivery;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("no delivery");
}

/// Test-only readback. The product hands the texture to the host's compositor.
pub fn read(gpu: &Gpu, frame: &Frame) -> Vec<u8> {
    let texture = frame.texture();
    let size = texture.size();
    let row = (size.width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * size.height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device().create_command_encoder(&Default::default());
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
        size,
    );
    gpu.queue().submit([encoder.finish()]);
    let (sender, receiver) = mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |r| sender.send(r).unwrap());
    gpu.device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(WAIT),
        })
        .unwrap();
    receiver.recv().unwrap().unwrap();
    let mapped = buffer.get_mapped_range(..).unwrap();
    unpad(&mapped, row as usize, size.width as usize, frame.format)
}

pub fn unpad(bytes: &[u8], row: usize, width: usize, format: PixelFormat) -> Vec<u8> {
    let mut pixels: Vec<[u8; 4]> = bytes
        .chunks(row)
        .flat_map(|r| r[..width * 4].as_chunks::<4>().0.iter().copied())
        .collect();
    if format == PixelFormat::Bgra8 {
        pixels.iter_mut().for_each(|p| p.swap(0, 2));
    }
    pixels.into_flattened()
}

/// Channel rounding may differ by `step`. Other pixels may differ only on slanted or curved edges.
pub fn compare(name: &str, pixels: &[u8], expected: &[u8], step: u8, edges: usize) {
    assert_eq!(pixels.len(), expected.len());
    let (mut largest, mut outside) = (0, 0);
    let mut places = Vec::new();
    for (index, (a, b)) in pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
        .enumerate()
    {
        let difference = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        if difference > step {
            outside += 1;
            places.push((index, *a, *b));
        } else {
            largest = largest.max(difference);
        }
    }
    println!("{name}: rounding {largest}, edge pixels {outside}");
    places.truncate(60);
    assert!(
        outside <= edges,
        "{name}: {outside} pixels differ: {places:?}"
    );
}
