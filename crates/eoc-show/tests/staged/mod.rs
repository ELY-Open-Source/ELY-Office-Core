//! Compares the staged layers of a morph with `Morph::frame`, on the CPU and on every real device.
#[cfg(feature = "gpu")]
#[path = "../../../eoc-render/tests/gpu/device.rs"]
#[expect(
    dead_code,
    reason = "`like` allows for edges that `compare` would refuse"
)]
pub mod device;
#[cfg(feature = "gpu")]
#[path = "../gpu/screens.rs"]
pub mod screens;

use std::num::NonZeroU64;

use eoc_render::{Canvas, CpuTiles, Layout, PixelFormat, Scene, TileFormat, Viewport};
use eoc_show::morph::{Moment, Stage};

/// One of the sixteen samples of a pixel, with rounding.
const SAMPLE: u8 = 18;

pub fn canvas(stage: &Stage, viewport: Viewport) -> Canvas {
    let one = NonZeroU64::new(1).unwrap();
    Canvas {
        version: stage.morph().version(),
        resources: 0,
        layout: Layout {
            content_width_emu: one,
            content_height_emu: one,
        },
        viewport,
    }
}

pub fn scene(stage: &Stage, viewport: Viewport, moment: &Moment) -> Scene {
    Scene::page(canvas(stage, viewport), moment.layers().to_vec()).unwrap()
}

/// Edges may be off by one sample in `edges` pixels, because curves are divided differently.
#[track_caller]
fn like(name: &str, pixels: &[u8], expected: &[u8], width: u32, edges: usize) {
    assert_eq!(pixels.len(), expected.len());
    let mut off = 0;
    let mut largest = 0;
    let pairs = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0);
    for (index, (a, b)) in pairs.enumerate() {
        let difference = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        largest = largest.max(difference);
        off += usize::from(difference > 3);
        assert!(
            difference <= SAMPLE,
            "{name}: {a:?} instead of {b:?} at {} {}",
            index % width as usize,
            index / width as usize
        );
    }
    println!("{name}: largest {largest}, edge pixels {off}");
    assert!(off <= edges, "{name}: {off} edge pixels differ");
}

#[track_caller]
pub fn check(scene: &Scene, expected: &[u8], edges: usize) {
    let format = TileFormat {
        pixels: PixelFormat::Rgba8,
        row_alignment: 1,
    };
    let mut tiles = CpuTiles::new(format, 256 << 20).unwrap();
    let frame = tiles.update(scene).unwrap();
    let pixels = frame
        .compose(|id| frame.changed.iter().find(|tile| tile.id == id))
        .unwrap();
    let width = scene.key().viewport.width();
    like("Cpu", &pixels, expected, width, edges);
    #[cfg(feature = "gpu")]
    screens::each(scene, |name, drawn| {
        like(name, drawn, expected, width, edges)
    });
}
