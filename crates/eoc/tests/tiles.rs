use std::num::NonZeroU64;

use eoc::model::{Drawing, Model, Object, Shape};
use eoc::render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Point, RenderError, Viewport,
};
use eoc::{Layout, Session};

const WIDTH: u32 = 259;
const HEIGHT: u32 = 237;
const EMPTY: [u8; 4] = [0; 4];
const RED: [u8; 4] = [128, 0, 0, 128];
const MIXED: [u8; 4] = [64, 0, 128, 192];

fn scene(viewport: Viewport, angles: [i32; 2]) -> Result<DisplayList, RenderError> {
    let mut model = Model::default();
    let unit = EMU_PER_LOGICAL_PX as u64;
    let ellipse = model.insert(Object::Drawing(Drawing {
        left_emu: 128 * EMU_PER_LOGICAL_PX,
        top_emu: 160 * EMU_PER_LOGICAL_PX,
        width_emu: 256 * unit,
        height_emu: 192 * unit,
        shape: Shape::Ellipse,
    }))?;
    let rectangle = model.insert(Object::Drawing(Drawing {
        left_emu: 59 * EMU_PER_LOGICAL_PX,
        top_emu: 50 * EMU_PER_LOGICAL_PX,
        width_emu: 501 * unit,
        height_emu: 500 * unit,
        shape: Shape::Rectangle,
    }))?;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(960 * unit).unwrap(),
        content_height_emu: NonZeroU64::new(720 * unit).unwrap(),
    };
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let mut view = session.attach_view(id, layout)?;
    let draws = [
        Draw::Drawing {
            id: rectangle,
            angle: angles[0],
            rgba: [255, 0, 0, 128],
        },
        Draw::Drawing {
            id: ellipse,
            angle: angles[1],
            rgba: [0, 0, 255, 128],
        },
    ];
    session.frame(&mut view, viewport, &draws)
}

fn pixel(tile: &CpuTile, x: u32, y: u32) -> &[u8] {
    let start = (y - tile.area().y) as usize * tile.stride() + (x - tile.area().x) as usize * 4;
    &tile.pixels()[start..start + 4]
}

fn compare_tiles(viewport: Viewport, angles: [i32; 2]) -> Result<CpuTile, RenderError> {
    let frame = scene(viewport, angles)?;
    let screen = DeviceRect {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    };
    let bytes = WIDTH as usize * HEIGHT as usize * 4;
    let whole = frame.paint(screen, bytes)?;
    assert_eq!(whole.area(), screen);
    assert_eq!(whole.stride(), WIDTH as usize * 4);
    assert_eq!(whole.pixels().len(), bytes);
    assert_eq!(whole.key(), frame.key());
    assert!(whole.pixels().as_chunks::<4>().0.contains(&MIXED));
    for edge in [106, 211] {
        assert!(
            (0..HEIGHT).any(|y| pixel(&whole, edge - 1, y)[3] > 0 && pixel(&whole, edge, y)[3] > 0)
        );
        assert!(
            (0..WIDTH).any(|x| pixel(&whole, x, edge - 1)[3] > 0 && pixel(&whole, x, edge)[3] > 0)
        );
    }
    // 256 × 0.33 × 1.25 = 105.6. Round the global edges, including the clipped last span.
    for (row, y) in [0, 106, 211, HEIGHT].windows(2).enumerate() {
        for (col, x) in [0, 106, 211, WIDTH].windows(2).enumerate() {
            let area = viewport.tile_area(col as u32, row as u32).unwrap();
            assert_eq!((area.x, area.y), (x[0], y[0]));
            assert_eq!((area.width, area.height), (x[1] - x[0], y[1] - y[0]));
            let stride = area.width as usize * 4;
            let size = stride * area.height as usize;
            let tile = frame.paint(area, size)?;
            assert_eq!(tile.key(), whole.key());
            assert_eq!(tile.area(), area);
            assert_eq!(tile.stride(), stride);
            assert_eq!(tile.pixels().len(), size);
            for (dy, scanline) in tile.pixels().chunks_exact(stride).enumerate() {
                let start = (area.y as usize + dy) * whole.stride() + area.x as usize * 4;
                assert_eq!(
                    scanline,
                    &whole.pixels()[start..start + stride],
                    "{area:?} {dy}"
                );
            }
        }
    }
    assert_eq!(viewport.tile_area(3, 0), None);
    assert_eq!(viewport.tile_area(0, 3), None);
    Ok(whole)
}

#[test]
fn fractional_tiles_sample_global_centers_and_blend_in_draw_order() -> Result<(), RenderError> {
    let viewport = Viewport::new(WIDTH, HEIGHT, 0.33, 1.25)?;
    let whole = compare_tiles(viewport, [0, 0])?;
    assert_eq!(
        (
            CpuTile::FORMAT,
            CpuTile::COLOR_SPACE,
            CpuTile::PREMULTIPLIED
        ),
        ("RGBA8", "sRGB", true)
    );
    assert_eq!(pixel(&whole, 23, 21), EMPTY);
    assert_eq!(pixel(&whole, 24, 21), RED);
    assert_eq!(pixel(&whole, 25, 20), EMPTY);
    assert_eq!(pixel(&whole, 25, 21), RED);
    assert_eq!(pixel(&whole, 54, 68), RED);
    assert_eq!(pixel(&whole, 230, 226), RED);
    assert_eq!(pixel(&whole, 231, 226), EMPTY);
    for x in [105, 106] {
        for y in [105, 106] {
            assert_eq!(pixel(&whole, x, y), MIXED);
        }
    }
    Ok(())
}

#[test]
fn scrolling_frozen_panes_rtl_and_rotations_keep_the_same_raster_across_tiles()
-> Result<(), RenderError> {
    let base = Viewport::new(WIDTH, HEIGHT, 0.33, 1.25)?;
    let scrolled = base.with_scroll(Point::from_logical_px(36.0, 24.0)?)?;
    let frozen = scrolled.with_frozen(Point::from_logical_px(120.0, 110.0)?)?;
    let moved = compare_tiles(scrolled, [0, 0])?;
    let panes = compare_tiles(frozen, [0, 0])?;
    for (x, y) in [(15, 15), (15, 80), (80, 15)] {
        assert_eq!(pixel(&moved, x, y), RED);
        assert_eq!(pixel(&panes, x, y), EMPTY);
    }
    assert_eq!(pixel(&panes, 223, 200), EMPTY);
    let rtl = frozen.with_rtl(true);
    let mirrored = compare_tiles(rtl, [0, 0])?;
    for (x, y) in [(25, 21), (80, 90), (223, 200)] {
        assert_eq!(pixel(&mirrored, WIDTH - 1 - x, y), pixel(&panes, x, y));
    }
    let angled = compare_tiles(rtl.with_rotation(13 * 60_000), [17 * 60_000, -29 * 60_000])?;
    assert!(angled.pixels() != mirrored.pixels());
    Ok(())
}

#[test]
fn invalid_and_over_budget_requests_do_not_return_partial_tiles() -> Result<(), RenderError> {
    let viewport = Viewport::new(WIDTH, HEIGHT, 0.33, 1.25)?;
    let frame = scene(viewport, [0, 0])?;
    let valid = viewport.tile_area(1, 1).unwrap();
    let bytes = valid.width as usize * valid.height as usize * 4;
    assert_eq!(
        frame.paint(valid, bytes - 1).err(),
        Some(RenderError::ResourceLimit)
    );
    for area in [
        DeviceRect { width: 0, ..valid },
        DeviceRect { height: 0, ..valid },
        DeviceRect {
            x: WIDTH - 1,
            ..valid
        },
        DeviceRect {
            y: HEIGHT - 1,
            ..valid
        },
        DeviceRect {
            x: u32::MAX,
            ..valid
        },
        DeviceRect {
            y: u32::MAX,
            ..valid
        },
    ] {
        assert_eq!(
            frame.paint(area, bytes).err(),
            Some(RenderError::InvalidTile)
        );
    }
    let tile = frame.paint(valid, bytes)?;
    assert_eq!(pixel(&tile, valid.x, valid.y), MIXED);
    Ok(())
}
