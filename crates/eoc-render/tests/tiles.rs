mod screen;

use std::collections::HashMap;
use std::sync::Arc;

use eoc_render::{
    Alpha, CpuTiles, Image, PixelFormat, PixelTile, Placement, Reason, RenderError, Scene,
    SceneLayer, Source, TILE, TileFormat, TileFrame, TileId, Viewport,
};
use screen::{HEIGHT, Page, WIDTH, list, reference, scrolled, slide, view, views};

const LIMIT: usize = 128 << 20;

/// Plays the host: it keeps tiles by id and never asks for one twice.
struct Receiver {
    tiles: CpuTiles,
    held: HashMap<TileId, PixelTile>,
}

impl Receiver {
    fn new(pixels: PixelFormat, row_alignment: u32) -> Self {
        let format = TileFormat {
            pixels,
            row_alignment,
        };
        Self {
            tiles: CpuTiles::new(format, LIMIT).unwrap(),
            held: HashMap::new(),
        }
    }

    fn show(&mut self, scene: &Scene) -> (TileFrame, Vec<u8>) {
        let mut frame = self.tiles.update(scene).unwrap();
        for tile in frame.changed.drain(..) {
            assert!(self.held.insert(tile.id, tile).is_none());
        }
        let pixels = frame.compose(|id| self.held.get(&id)).unwrap();
        for id in &frame.retired {
            assert!(self.held.remove(id).is_some());
        }
        (frame, pixels)
    }
}

fn plain(page: Page, view: Viewport) -> (Scene, Vec<u8>) {
    let list = list(page, view);
    let pixels = reference(&list);
    (Scene::new(vec![list.into()]).unwrap(), pixels)
}

#[test]
fn cached_tiles_equal_a_direct_paint_in_every_view_and_format() {
    for (format, alignment) in [(PixelFormat::Rgba8, 1), (PixelFormat::Bgra8, 1 << 12)] {
        for (name, view) in views() {
            let mut receiver = Receiver::new(format, alignment);
            let page = Page {
                caret: Some(250),
                ..Page::default()
            };
            let (scene, expected) = plain(page, view);
            let (_, pixels) = receiver.show(&scene);
            assert!(pixels == expected, "{name} {format:?}");
            for tile in receiver.held.values() {
                assert!(tile.stride.is_multiple_of(alignment));
                assert_eq!(tile.bytes.len(), (tile.stride * tile.height) as usize);
            }
        }
    }
}

#[test]
fn scrolling_and_unrelated_edits_keep_tiles() {
    let mut receiver = Receiver::new(PixelFormat::Rgba8, 1);
    let (scene, _) = plain(Page::default(), view(1.));
    let (first, _) = receiver.show(&scene);
    assert!(first.redraws.iter().all(|r| r.reason == Reason::NewStore));
    let all = first.redraws.len();

    // The page ends at 700 pixels, so moving down exposes a single new row of tiles.
    let (scene, expected) = plain(Page::default(), scrolled(view(1.), 0., 300.));
    let (moved, pixels) = receiver.show(&scene);
    assert!(pixels == expected);
    assert!(moved.redraws.len() < all);
    assert!(moved.redraws.iter().all(|r| r.reason == Reason::Exposed));

    let (scene, _) = plain(Page::default(), view(1.));
    assert_eq!(receiver.show(&scene).0.redraws, []);

    let changed = Page {
        tint: 200,
        ..Page::default()
    };
    let (scene, expected) = plain(changed, view(1.));
    let (edited, pixels) = receiver.show(&scene);
    assert!(pixels == expected);
    assert_eq!(edited.redraws.len(), 1);
    assert_eq!(edited.redraws[0].reason, Reason::Content);

    let (scene, _) = plain(changed, scrolled(view(1.), 0.25, 0.));
    let (shifted, _) = receiver.show(&scene);
    let origin = |r: &eoc_render::Redraw| r.reason == Reason::SamplingOrigin;
    assert!(shifted.redraws.iter().all(origin));
    let (scene, _) = plain(changed, view(1.5));
    let (zoomed, _) = receiver.show(&scene);
    assert!(zoomed.redraws.iter().any(|r| r.reason == Reason::Scale));
}

#[test]
fn a_moved_object_redraws_its_old_and_new_place_with_its_shadow() {
    let mut receiver = Receiver::new(PixelFormat::Rgba8, 1);
    receiver.show(&plain(Page::default(), view(1.)).0);
    let page = Page {
        moved: 140,
        ..Page::default()
    };
    let (scene, expected) = plain(page, view(1.));
    let (frame, pixels) = receiver.show(&scene);
    assert!(pixels == expected);
    // Its shadow reaches past column 256 while the object itself ends at 250.
    let mut columns: Vec<_> = frame.redraws.iter().map(|r| (r.area.x, r.area.y)).collect();
    columns.sort_unstable();
    assert_eq!(columns, [(0, 0), (TILE, 0)]);
}

#[test]
fn the_interaction_layer_moves_without_touching_tiles() {
    let mut receiver = Receiver::new(PixelFormat::Bgra8, 256);
    receiver.show(&plain(Page::default(), view(1.)).0);
    for x in [220, 231] {
        let page = Page {
            caret: Some(x),
            ..Page::default()
        };
        let (scene, expected) = plain(page, view(1.));
        let (frame, pixels) = receiver.show(&scene);
        assert_eq!(frame.redraws, []);
        assert_eq!(frame.interaction.len(), 2);
        assert_eq!(frame.interaction[1].area.x, x as u32);
        assert!(pixels == expected);
    }
}

#[test]
fn a_full_cache_retires_only_tiles_that_are_off_screen() {
    let (scene, _) = plain(Page::default(), view(1.));
    let format = TileFormat {
        pixels: PixelFormat::Rgba8,
        row_alignment: 1,
    };
    let side = (TILE * TILE * 4) as usize;
    let mut small = CpuTiles::new(format, 2 * side).unwrap();
    assert_eq!(small.update(&scene).err(), Some(RenderError::ResourceLimit));
    assert_eq!(small.held_bytes(), 0);

    let mut receiver = Receiver::new(PixelFormat::Rgba8, 1);
    receiver.tiles = CpuTiles::new(format, 9 * side).unwrap();
    receiver.show(&scene);
    let (below, expected) = plain(Page::default(), scrolled(view(1.), 0., 768.));
    let (frame, pixels) = receiver.show(&below);
    assert!(!frame.retired.is_empty());
    assert!(pixels == expected);
    assert_eq!(receiver.held.len() * side, receiver.tiles.held_bytes());
    assert!(receiver.tiles.held_bytes() <= 9 * side);
}

fn video(revision: u64, alpha: Alpha) -> Arc<Image> {
    let (width, height, stride) = (20u32, 10u32, 96u32);
    let mut bytes = vec![0x5a; (stride * height) as usize];
    for y in 0..height {
        for x in 0..width {
            let at = (y * stride + x * 4) as usize;
            let level = (x * 6 + y * 4 + revision as u32) as u8;
            bytes[at..at + 4].copy_from_slice(&[level / 2, level / 4, level, 128]);
        }
    }
    let size = [width, height];
    let format = PixelFormat::Bgra8;
    Arc::new(Image::new(7, revision, size, stride, format, alpha, bytes.into()).unwrap())
}

#[test]
fn moving_layers_redraw_only_the_area_they_touch() {
    let base = list(Page::default(), view(1.));
    let scene = |x: f64, revision| {
        Scene::new(vec![
            base.clone().into(),
            SceneLayer {
                source: Source::Image(video(revision, Alpha::Straight), [0., 0., 100., 60.].into()),
                placement: Placement {
                    offset: [x, 20.],
                    opacity: 0.5,
                    ..Placement::default()
                },
            },
        ])
        .unwrap()
    };
    let mut receiver = Receiver::new(PixelFormat::Rgba8, 1);
    let (_, first) = receiver.show(&scene(10., 0));
    let (frame, next) = receiver.show(&scene(40., 0));
    assert_eq!(frame.redraws.len(), 1);
    assert!(first != next);
    assert_eq!(receiver.show(&scene(40., 1)).0.redraws.len(), 1);
    assert_eq!(receiver.show(&scene(40., 1)).0.redraws, []);
    let untouched = (300 * WIDTH + 300) as usize * 4..;
    assert!(next[untouched.clone()] == reference(&base)[untouched]);
}

#[test]
fn invalid_layers_and_pictures_are_refused() {
    let base = list(Page::default(), view(1.));
    let layer = |placement| SceneLayer {
        source: Source::List(base.clone()),
        placement,
    };
    for placement in [
        Placement {
            scale: 0.,
            ..Placement::default()
        },
        Placement {
            opacity: 1.5,
            ..Placement::default()
        },
        Placement {
            offset: [f64::NAN, 0.],
            ..Placement::default()
        },
        Placement {
            clip: [5., 0., 1., 1.],
            ..Placement::default()
        },
    ] {
        let error = Scene::new(vec![layer(placement)]).err();
        assert_eq!(error, Some(RenderError::InvalidGeometry));
    }
    let other = list(Page::default(), view(1.5));
    let mixed = Scene::new(vec![base.into(), other.into()]);
    assert_eq!(mixed.err(), Some(RenderError::StaleFrame));
    let image = |size, stride, length| {
        let bytes = vec![0; length].into();
        Image::new(
            1,
            0,
            size,
            stride,
            PixelFormat::Rgba8,
            Alpha::Straight,
            bytes,
        )
        .err()
    };
    assert_eq!(image([4, 2], 16, 32), None);
    assert_eq!(image([4, 2], 24, 40), None);
    assert_eq!(image([4, 2], 24, 39), Some(RenderError::InvalidTile));
    assert_eq!(image([4, 2], 15, 32), Some(RenderError::InvalidTile));
    let huge = image([1 << 20, 1 << 20], 1 << 22, 4);
    assert_eq!(huge, Some(RenderError::ResourceLimit));
    assert_eq!(HEIGHT % TILE, 8);
}

#[test]
fn slide_groups_keep_exact_pixels_when_cached_scrolled_or_moved() {
    for (name, view) in views() {
        let mut receiver = Receiver::new(PixelFormat::Rgba8, 1);
        for moved in [0, 0, 170, 0] {
            let list = slide(moved, view);
            let expected = reference(&list);
            // The scrolled view lies below the last group.
            assert_eq!(expected.iter().any(|n| *n != 0), name != "scroll");
            let (_, pixels) = receiver.show(&Scene::new(vec![list.into()]).unwrap());
            assert!(pixels == expected, "{name} {moved}");
        }
    }
}
