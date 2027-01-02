#[path = "graphics/media.rs"]
mod media;
#[path = "graphics/slide.rs"]
mod slide;

use std::num::NonZeroU64;

use eoc_model::{
    ColorStop, Document, Drawing, DrawingStyle, Fill, Model, Object, ObjectId, Segment, Shadow,
    Shape, Snapshot, Stroke, VectorPath,
};
use eoc_render::{
    CpuTile, DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Point,
    Rect, RenderError, Target, Viewport,
};

const CLEAR: [u8; 4] = [0; 4];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn xy(x: i64, y: i64) -> [i64; 2] {
    [x * PX, y * PX]
}

fn object(shape: Shape, [x, y, w, h]: [i64; 4]) -> Object {
    Object::Drawing(Drawing {
        left_emu: x * PX,
        top_emu: y * PX,
        width_emu: (w * PX) as u64,
        height_emu: (h * PX) as u64,
        shape,
    })
}

fn insert(model: &mut Model, shape: Shape, area: [i64; 4], style: DrawingStyle) -> ObjectId {
    let id = model.insert(object(shape, area)).unwrap();
    model.set_drawing_style(id, style).unwrap();
    id
}

fn filled(fill: Fill) -> DrawingStyle {
    DrawingStyle {
        fill: Some(fill),
        ..DrawingStyle::default()
    }
}

fn layer(id: ObjectId) -> Draw {
    Draw::Drawing {
        id,
        angle: 0,
        rgba: [255; 4],
    }
}

fn frame(snapshot: &Snapshot, viewport: Viewport, draws: &[Draw]) -> DisplayList {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(256 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(192 * PX as u64).unwrap(),
    };
    DisplayList::new(snapshot, 0, layout, viewport, draws).unwrap()
}

fn list(model: Model, draws: &[Draw]) -> DisplayList {
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    frame(&snapshot, Viewport::new(80, 48, 1., 1.).unwrap(), draws)
}

fn region(x: u32, y: u32, width: u32, height: u32) -> DeviceRect {
    DeviceRect {
        x,
        y,
        width,
        height,
    }
}

fn full(list: &DisplayList) -> CpuTile {
    let v = list.key().viewport;
    list.paint(region(0, 0, v.width(), v.height()), usize::MAX)
        .unwrap()
}

fn pixel(tile: &CpuTile, x: u32, y: u32) -> [u8; 4] {
    let offset = (y - tile.area().y) as usize * tile.stride() + (x - tile.area().x) as usize * 4;
    tile.pixels()[offset..offset + 4].try_into().unwrap()
}

fn hit(list: &DisplayList, x: u32, y: u32) -> Option<Target> {
    list.hit(DevicePoint {
        x: f64::from(x) + 0.5,
        y: f64::from(y) + 0.5,
    })
    .unwrap()
}

fn box_path(left: i64, top: i64, right: i64, bottom: i64) -> VectorPath {
    VectorPath {
        segments: vec![
            Segment::Move(xy(left, top)),
            Segment::Line(xy(right, top)),
            Segment::Line(xy(right, bottom)),
            Segment::Line(xy(left, bottom)),
            Segment::Close,
        ],
        even_odd: false,
    }
}

#[test]
fn curves_fill_rules_and_ellipses_have_distinct_interiors_and_hit_targets() {
    let mut model = Model::default();
    let mut path = VectorPath {
        segments: vec![
            Segment::Move(xy(0, 8)),
            Segment::Quadratic(xy(10, -4), xy(20, 8)),
            Segment::Line(xy(20, 16)),
            Segment::Cubic(xy(20, 24), xy(0, 24), xy(0, 16)),
            Segment::Close,
        ],
        even_odd: true,
    };
    path.segments.extend(box_path(7, 9, 13, 15).segments);
    let back = insert(
        &mut model,
        Shape::Rectangle,
        [2, 2, 20, 24],
        filled(Fill::Solid(RED)),
    );
    let hole = insert(
        &mut model,
        Shape::Path(path.clone()),
        [2, 2, 20, 24],
        filled(Fill::Solid(GREEN)),
    );
    path.even_odd = false;
    let solid = insert(
        &mut model,
        Shape::Path(path),
        [26, 2, 20, 24],
        filled(Fill::Solid(GREEN)),
    );
    let ellipse = insert(
        &mut model,
        Shape::Ellipse,
        [50, 2, 20, 20],
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 4 * PX as u64,
                rgba: GREEN,
            }),
            ..filled(Fill::Solid(BLUE))
        },
    );
    let list = list(
        model,
        &[layer(back), layer(hole), layer(solid), layer(ellipse)],
    );
    let image = full(&list);
    // Along the vertical centerline the quadratic and cubic reach y=2 and y=22 locally.
    for (x, y, color, target) in [
        (12, 2, RED, Some(back)),
        (12, 6, GREEN, Some(hole)),
        (12, 13, RED, Some(back)),
        (12, 22, GREEN, Some(hole)),
        (12, 25, RED, Some(back)),
        (36, 13, GREEN, Some(solid)),
        (50, 2, CLEAR, None),
        (60, 12, BLUE, Some(ellipse)),
        (60, 3, GREEN, Some(ellipse)),
    ] {
        assert_eq!(pixel(&image, x, y), color, "{x} {y}");
        assert_eq!(hit(&list, x, y), target.map(Target::Drawing));
    }
}

fn stops() -> Vec<ColorStop> {
    vec![
        ColorStop {
            offset: 0,
            rgba: [0, 0, 0, 255],
        },
        ColorStop {
            offset: 100_000,
            rgba: [200, 100, 0, 255],
        },
    ]
}

#[test]
fn linear_and_radial_gradients_interpolate_at_pixel_centers_and_clamp_at_the_end() {
    let mut model = Model::default();
    // Three different colors mix evenly. Two follow PowerPoint's curve, see `blended`.
    let mut even = stops();
    even.insert(
        1,
        ColorStop {
            offset: 50_000,
            rgba: [100, 50, 0, 255],
        },
    );
    let horizontal = insert(
        &mut model,
        Shape::Rectangle,
        [0, 0, 10, 10],
        filled(Fill::Linear {
            angle: 0,
            stops: even.clone(),
        }),
    );
    let vertical = insert(
        &mut model,
        Shape::Rectangle,
        [12, 0, 10, 10],
        filled(Fill::Linear {
            angle: 90 * 60_000,
            stops: even,
        }),
    );
    let radial = insert(
        &mut model,
        Shape::Rectangle,
        [24, 0, 10, 10],
        filled(Fill::Radial {
            center: xy(5, 5),
            radius_emu: 5 * PX as u64,
            stops: stops(),
        }),
    );
    let tile = full(&list(
        model,
        &[layer(horizontal), layer(vertical), layer(radial)],
    ));
    for (position, expected) in [
        (0, [10, 5, 0, 255]),
        (4, [90, 45, 0, 255]),
        (9, [190, 95, 0, 255]),
    ] {
        assert_eq!(pixel(&tile, position, 3), expected);
        assert_eq!(pixel(&tile, 15, position), expected);
    }
    assert_eq!(pixel(&tile, 29, 5), [28, 14, 0, 255]);
    assert_eq!(pixel(&tile, 32, 5), [141, 71, 0, 255]);
    assert_eq!(pixel(&tile, 24, 0), [200, 100, 0, 255]);
}

#[test]
fn pattern_period_and_three_alpha_factors_survive_source_over() {
    let mut model = Model::default();
    let background = insert(
        &mut model,
        Shape::Rectangle,
        [16, 0, 8, 8],
        filled(Fill::Solid(GREEN)),
    );
    let pattern = Fill::Pattern {
        rows: [0x80, 0x40, 0, 0, 0, 0, 0, 0],
        foreground: [255, 0, 0, 128],
        background: BLUE,
        unit_emu: 2 * PX as u64,
    };
    let id = insert(
        &mut model,
        Shape::Rectangle,
        [0, 0, 24, 20],
        DrawingStyle {
            opacity: 128,
            ..filled(pattern)
        },
    );
    let image = full(&list(
        model,
        &[
            layer(background),
            Draw::Drawing {
                id,
                angle: 0,
                rgba: [255, 255, 255, 128],
            },
        ],
    ));
    for (x, y) in [(0, 0), (1, 1), (2, 2), (0, 16), (16, 16)] {
        assert_eq!(pixel(&image, x, y), [32, 0, 0, 32]);
    }
    for (x, y) in [(0, 2), (2, 1), (4, 4), (15, 15)] {
        assert_eq!(pixel(&image, x, y), [0, 0, 64, 64]);
    }
    assert_eq!(pixel(&image, 16, 0), [32, 223, 0, 255]);
    assert_eq!(pixel(&image, 18, 0), [0, 191, 64, 255]);
}

#[test]
fn clipping_precedes_independent_flips_and_transparent_pixels_pass_hits_through() {
    for (flip_x, flip_y) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut model = Model::default();
        let under = insert(
            &mut model,
            Shape::Rectangle,
            [3, 4, 12, 10],
            filled(Fill::Solid(RED)),
        );
        let clipped = insert(
            &mut model,
            Shape::Rectangle,
            [3, 4, 12, 10],
            DrawingStyle {
                clip: Some(box_path(0, 0, 5, 4)),
                flip_x,
                flip_y,
                ..filled(Fill::Solid(BLUE))
            },
        );
        let list = list(model, &[layer(under), layer(clipped)]);
        let tile = full(&list);
        for y in 4..14 {
            for x in 3..15 {
                let column = if flip_x { x >= 10 } else { x < 8 };
                let row = if flip_y { y >= 10 } else { y < 8 };
                let (color, id) = if column && row {
                    (BLUE, clipped)
                } else {
                    (RED, under)
                };
                assert_eq!(pixel(&tile, x, y), color);
                assert_eq!(hit(&list, x, y), Some(Target::Drawing(id)));
            }
        }
    }
}

#[test]
fn shadow_blur_extends_damage_without_extending_the_hit_target() {
    let mut model = Model::default();
    let id = insert(
        &mut model,
        Shape::Rectangle,
        [3, 4, 6, 6],
        DrawingStyle {
            shadow: Some(Shadow {
                offset_emu: xy(10, 0),
                blur_emu: PX as u64,
                rgba: RED,
                ..Shadow::default()
            }),
            ..filled(Fill::Solid(BLUE))
        },
    );
    let list = list(model, &[layer(id)]);
    let tile = full(&list);
    assert_eq!(
        list.commands()[0].device_bounds(list.key().viewport),
        Some(region(3, 3, 17, 8))
    );
    assert_eq!(pixel(&tile, 5, 6), BLUE);
    assert_eq!(hit(&list, 5, 6), Some(Target::Drawing(id)));
    // PowerPoint fades as a Gaussian with a third of the blur, which hardly leaves the edge here.
    for (x, y, expected) in [
        (11, 6, CLEAR),
        (12, 3, CLEAR),
        (12, 5, [3, 0, 0, 3]),
        (15, 6, RED),
        (19, 6, [3, 0, 0, 3]),
        (20, 6, CLEAR),
    ] {
        assert_eq!(pixel(&tile, x, y), expected);
        assert_eq!(hit(&list, x, y), None);
    }
    let shadow = list.paint(region(12, 3, 8, 8), 256).unwrap();
    assert_eq!(pixel(&shadow, 15, 6), RED);
    assert_eq!(
        list.paint(region(12, 3, 8, 8), 255).unwrap_err(),
        RenderError::ResourceLimit
    );
}

#[test]
fn scaled_groups_obey_member_order_and_composite_once() {
    let mut model = Model::default();
    let red = insert(
        &mut model,
        Shape::Rectangle,
        [10, 20, 8, 8],
        filled(Fill::Solid(RED)),
    );
    let blue = insert(
        &mut model,
        Shape::Rectangle,
        [14, 20, 8, 8],
        DrawingStyle {
            opacity: 128,
            ..filled(Fill::Solid(BLUE))
        },
    );
    let a = insert(
        &mut model,
        Shape::Group(vec![red, blue]),
        [2, 2, 24, 16],
        DrawingStyle::default(),
    );
    let b = insert(
        &mut model,
        Shape::Group(vec![blue, red]),
        [30, 2, 24, 16],
        DrawingStyle::default(),
    );
    let nested = insert(
        &mut model,
        Shape::Group(vec![a]),
        [2, 24, 24, 16],
        DrawingStyle {
            opacity: 128,
            flip_x: true,
            ..DrawingStyle::default()
        },
    );
    let list = list(model, &[layer(a), layer(b), layer(nested)]);
    let image = full(&list);
    for (x, y, expected, id) in [
        (5, 8, RED, a),
        (12, 8, [127, 0, 128, 255], a),
        (22, 8, [0, 0, 128, 128], a),
        (42, 8, RED, b),
        (5, 27, [0, 0, 64, 64], nested),
        (12, 27, [64, 0, 64, 128], nested),
        (22, 27, [128, 0, 0, 128], nested),
    ] {
        assert_eq!(pixel(&image, x, y), expected);
        assert_eq!(hit(&list, x, y), Some(Target::Drawing(id)));
    }
    assert_eq!(pixel(&image, 28, 8), CLEAR);
    assert_eq!(hit(&list, 28, 8), None);
}

#[test]
fn connector_tracks_rotated_endpoint_edges_across_edits_and_undo() -> Result<(), RenderError> {
    let mut model = Model::default();
    let start = model.insert(object(Shape::Rectangle, [2, 8, 8, 4]))?;
    let end = model.insert(object(Shape::Ellipse, [26, 6, 8, 8]))?;
    let edge = insert(
        &mut model,
        Shape::Connector { start, end },
        [45, 37, 1, 1],
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 2 * PX as u64,
                rgba: GREEN,
            }),
            ..DrawingStyle::default()
        },
    );
    let document = Document::new(model)?;
    let old = document.snapshot()?;
    let viewport = Viewport::new(60, 40, 1., 1.)?;
    let original = frame(&old, viewport, &[layer(edge)]);
    let moved = document.edit(old.version(), |tx| {
        tx.replace(end, object(Shape::Ellipse, [2, 26, 8, 8]))?;
        tx.set_drawing_style(
            start,
            DrawingStyle {
                angle: 90 * 60_000,
                ..DrawingStyle::default()
            },
        )
    })?;
    let current = frame(&moved, viewport, &[layer(edge)]);
    // Initially x=10..26 at y=10. After rotation the lower face is y=14 and the ellipse starts at y=26.
    assert_eq!(
        original.commands()[0].bounds,
        Rect::from_emu(9 * PX, 9 * PX, 18 * PX as u64, 2 * PX as u64)?
    );
    assert_eq!(
        current.commands()[0].bounds,
        Rect::from_emu(5 * PX, 13 * PX, 2 * PX as u64, 14 * PX as u64)?
    );
    let first = full(&original);
    let last = full(&current);
    for (x, y, old_color, new_color) in [
        (16, 9, GREEN, CLEAR),
        (5, 19, CLEAR, GREEN),
        (5, 11, CLEAR, CLEAR),
        (45, 37, CLEAR, CLEAR),
    ] {
        assert_eq!(pixel(&first, x, y), old_color);
        assert_eq!(pixel(&last, x, y), new_color);
        assert_eq!(
            hit(&current, x, y),
            (new_color == GREEN).then_some(Target::Drawing(edge))
        );
    }
    let restored = document.undo(moved.version())?;
    assert_eq!(
        full(&frame(&restored, viewport, &[layer(edge)])).pixels(),
        first.pixels()
    );
    Ok(())
}

fn compare_tiles(list: &DisplayList, reference: &CpuTile, step: [u32; 2]) {
    let width = reference.area().width;
    let height = reference.area().height;
    let mut assembled = vec![0xff; reference.pixels().len()];
    for y in (0..height).step_by(step[1] as usize) {
        for x in (0..width).step_by(step[0] as usize) {
            let area = region(x, y, step[0].min(width - x), step[1].min(height - y));
            let bytes = (area.width * area.height * 4) as usize;
            let patch = list.paint(area, bytes).unwrap();
            assert_eq!(patch.key(), reference.key());
            assert_eq!(patch.area(), area);
            for (dy, row) in patch.pixels().chunks_exact(patch.stride()).enumerate() {
                let at = (y as usize + dy) * reference.stride() + x as usize * 4;
                assembled[at..at + row.len()].copy_from_slice(row);
            }
        }
    }
    assert_eq!(assembled, reference.pixels());
}

#[test]
fn rotated_clip_across_frozen_panes_matches_every_tile_byte_in_both_directions()
-> Result<(), RenderError> {
    let mut model = Model::default();
    let clip = VectorPath {
        segments: vec![
            Segment::Move(xy(0, 0)),
            Segment::Line(xy(84, 0)),
            Segment::Line(xy(0, 64)),
            Segment::Close,
        ],
        even_odd: false,
    };
    let id = insert(
        &mut model,
        Shape::Rectangle,
        [0, 0, 84, 64],
        DrawingStyle {
            clip: Some(clip),
            angle: 19 * 60_000 + 30_000,
            ..filled(Fill::Solid(GREEN))
        },
    );
    let snapshot = Document::new(model)?.snapshot()?;
    let view = Viewport::new(160, 126, 1.25, 1.2)?
        .with_frozen(Point::from_logical_px(24., 18.)?)?
        .with_scroll(Point::from_logical_px(9., 7.)?)?
        .with_rotation(-13 * 60_000 - 45_000);
    let draws = [Draw::Drawing {
        id,
        angle: 7 * 60_000 + 45_000,
        rgba: [255; 4],
    }];
    // Precomputed device pixels for document points (14,12), (52,12), (19,29), (36,29), (70,39).
    for (rtl, inside, outside) in [
        (false, [(11, 33), (54, 22), (22, 46), (34, 43)], (87, 45)),
        (true, [(126, 5), (84, 15), (122, 21), (111, 24)], (65, 51)),
    ] {
        let list = frame(&snapshot, view.with_rtl(rtl), &draws);
        let image = full(&list);
        for (x, y) in inside {
            assert_eq!(pixel(&image, x, y), GREEN);
            assert_eq!(hit(&list, x, y), Some(Target::Drawing(id)));
        }
        assert_eq!(pixel(&image, outside.0, outside.1), CLEAR);
        assert_eq!(hit(&list, outside.0, outside.1), None);
        assert!(
            image
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| (1..255).contains(&p[3]))
        );
        for step in [[17, 13], [1, 31], [36, 27]] {
            compare_tiles(&list, &image, step);
        }
    }
    Ok(())
}

/// The edge of a shadow in PowerPoint 16.0.20625, every sixth of the blur from outside inwards.
#[test]
fn a_blurred_edge_fades_as_in_powerpoint() {
    let mut model = Model::default();
    let id = insert(
        &mut model,
        Shape::Rectangle,
        [200, -30, 100, 100],
        DrawingStyle {
            shadow: Some(Shadow {
                offset_emu: xy(-170, 0),
                blur_emu: 24 * PX as u64,
                ..Shadow::default()
            }),
            ..filled(Fill::Solid(BLUE))
        },
    );
    let list = list(model, &[layer(id)]);
    let tile = list.paint(region(0, 18, 64, 4), 1 << 20).unwrap();
    for (step, drawn) in [0, 2, 6, 19, 44, 83, 133, 182, 218, 240, 250, 254]
        .into_iter()
        .enumerate()
    {
        let alpha = pixel(&tile, 6 + 4 * step as u32, 20)[3];
        assert!(alpha.abs_diff(drawn) <= 3, "{step}: {alpha} {drawn}");
    }
}
