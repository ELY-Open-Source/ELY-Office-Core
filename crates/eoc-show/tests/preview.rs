use std::num::NonZeroU64;

use eoc_model::{
    AnimationBuild, AnimationDirection, AnimationEffect, AnimationStart, Document, Drawing, Model,
    Object, ObjectId, Shape, SlideAnimation, SlideId, SlideRect, SlideSize, Snapshot,
};
use eoc_render::{
    Canvas, CpuTile, CpuTiles, DevicePoint, DeviceRect, DisplayList, Draw,
    EMU_PER_LOGICAL_PX as PX, Layout, Overlay, PixelFormat, Point, Rect, TileFormat, Viewport,
};
use eoc_show::preview::{Element, Error, Layer, compose, compose_until, placement, scene};
use eoc_show::timeline::{Part, Timeline, Trigger};

const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const RED: [u8; 4] = [255, 0, 0, 255];
const CLEAR: [u8; 4] = [0; 4];

fn page() -> (Model, SlideId) {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: (8 * PX) as u64,
            height_emu: (4 * PX) as u64,
        })
        .unwrap();
    (model, slide)
}

fn add(model: &mut Model, x: i64, width: i64, shape: Shape) -> ObjectId {
    model
        .insert(Object::Drawing(Drawing {
            left_emu: x * PX,
            top_emu: 0,
            width_emu: (width * PX) as u64,
            height_emu: (4 * PX) as u64,
            shape,
        }))
        .unwrap()
}

fn drawing(id: ObjectId, rgba: [u8; 4]) -> Draw {
    Draw::Drawing { id, angle: 0, rgba }
}

fn display(snapshot: &Snapshot, resources: u64, v: Viewport, draw: Draw) -> DisplayList {
    let size = snapshot.model().slide_size().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(size.width_emu).unwrap(),
        content_height_emu: NonZeroU64::new(size.height_emu).unwrap(),
    };
    DisplayList::new(snapshot, resources, layout, v, &[draw]).unwrap()
}

fn area(x: u32, y: u32, width: u32, height: u32) -> DeviceRect {
    DeviceRect {
        x,
        y,
        width,
        height,
    }
}

fn full(snapshot: &Snapshot, v: Viewport, draw: Draw) -> CpuTile {
    display(snapshot, 0, v, draw)
        .paint(area(0, 0, v.width(), v.height()), usize::MAX)
        .unwrap()
}

fn animated<'a>(snapshot: &Snapshot, tile: &'a CpuTile, id: ObjectId, part: Part) -> Layer<'a> {
    Layer::Animated {
        tile,
        target: (id, part),
        bounds: snapshot.model().slide_geometry(id).unwrap().bounds,
    }
}

fn auto(id: ObjectId, effect: AnimationEffect) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 1000,
        ..SlideAnimation::new(id, effect)
    }
}

fn pixel(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    bytes.as_chunks::<4>().0[(y * width + x) as usize]
}

#[test]
fn animated_and_static_tiles_follow_input_order_and_keep_premultiplied_alpha() {
    let (mut model, slide) = page();
    let background = add(&mut model, 0, 8, Shape::Rectangle);
    let id = add(&mut model, 2, 4, Shape::Rectangle);
    let foreground = add(&mut model, 4, 1, Shape::Rectangle);
    let mut fade = SlideAnimation::new(id, AnimationEffect::FadeIn);
    fade.duration_ms = 1000;
    model.set_slide_animations(slide, vec![fade]).unwrap();
    let doc = Document::new(model).unwrap();
    let snapshot = doc.snapshot().unwrap();
    let viewport = Viewport::new(8, 4, 1., 1.).unwrap();
    let back = full(&snapshot, viewport, drawing(background, BLUE));
    let middle = display(&snapshot, 0, viewport, drawing(id, [255, 0, 0, 128]))
        .paint(area(2, 0, 4, 4), 64)
        .unwrap();
    let front = display(&snapshot, 0, viewport, drawing(foreground, GREEN))
        .paint(area(4, 1, 1, 2), 8)
        .unwrap();
    assert_eq!(middle.pixels()[..4], [128, 0, 0, 128]);
    let mut layers = [
        Layer::Static(&back),
        animated(&snapshot, &middle, id, Part::Object),
        Layer::Static(&front),
    ];
    let mut timeline = Timeline::new(&snapshot, slide).unwrap();
    let before = compose(&timeline.sample(0).unwrap(), &layers).unwrap();
    assert_eq!(pixel(&before, 8, 2, 1), BLUE);
    assert_eq!(pixel(&before, 8, 4, 1), GREEN);
    assert!(timeline.trigger(Trigger::Advance, 10).unwrap());
    let frame = timeline.sample(510).unwrap();
    let half = compose(&frame, &layers).unwrap();
    assert_eq!(pixel(&half, 8, 1, 1), BLUE);
    assert_eq!(pixel(&half, 8, 2, 1), [64, 0, 191, 255]);
    assert_eq!(pixel(&half, 8, 4, 1), GREEN);
    assert_eq!(pixel(&half, 8, 4, 0), [64, 0, 191, 255]);
    layers.swap(1, 2);
    let swapped = compose(&frame, &layers).unwrap();
    assert_eq!(pixel(&swapped, 8, 4, 1), [64, 191, 0, 255]);
    let completed = compose(&timeline.sample(1010).unwrap(), &layers).unwrap();
    assert_eq!(pixel(&completed, 8, 4, 1), [128, 127, 0, 255]);
    assert!(timeline.previous_step(1010).unwrap());
    assert_eq!(
        compose(&timeline.sample(1010).unwrap(), &layers).unwrap(),
        before
    );
    assert_eq!(compose(&frame, &layers).unwrap(), swapped);
    assert_eq!(middle.pixels()[..4], [128, 0, 0, 128]);
    assert_eq!(doc.snapshot().unwrap().version(), snapshot.version());
}

#[test]
fn simultaneous_path_zoom_and_wipe_match_unproject_in_rotated_and_scrolled_views() {
    let (mut model, slide) = page();
    let id = add(&mut model, 2, 4, Shape::Rectangle);
    let mut wipe = auto(id, AnimationEffect::WipeIn);
    wipe.direction = Some(AnimationDirection::Right);
    model
        .set_slide_animations(
            slide,
            vec![
                auto(id, AnimationEffect::Path("M 0 0 L .5 0 E".into())),
                auto(id, AnimationEffect::ZoomIn),
                wipe,
            ],
        )
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let timeline = Timeline::new(&snapshot, slide).unwrap();
    let frame = timeline.sample(500).unwrap();
    let pose = frame.layers[&(id, Part::Object)];
    assert_eq!(pose.offset_emu, [2. * PX as f64, 0.]);
    assert_eq!(pose.scale, 0.5);
    assert_eq!(pose.mask.map(|mask| mask.progress), Some(0.5));
    let bounds = snapshot.model().slide_geometry(id).unwrap().bounds;
    let normal = Viewport::new(8, 4, 1., 1.).unwrap();
    let masked = placement(&frame, &(id, Part::Object), bounds, normal);
    assert_eq!(masked, Err(Error::Uneven));
    let zoom = Viewport::new(16, 8, 1.25, 1.6).unwrap();
    let views = [
        normal,
        zoom,
        zoom.with_rotation(90 * 60_000),
        zoom.with_scroll(Point::from_logical_px(1., 0.).unwrap())
            .unwrap()
            .with_rtl(true),
    ];
    for viewport in views {
        let tile = full(&snapshot, viewport, drawing(id, RED));
        let layers = [animated(&snapshot, &tile, id, Part::Object)];
        let hidden = compose(&timeline.sample(0).unwrap(), &layers).unwrap();
        assert!(hidden.iter().all(|&byte| byte == 0));
        let result = compose(&frame, &layers).unwrap();
        let mut count = 0;
        for y in 0..viewport.height() {
            for x in 0..viewport.width() {
                let point = viewport
                    .unproject(DevicePoint {
                        x: f64::from(x) + 0.5,
                        y: f64::from(y) + 0.5,
                    })
                    .unwrap();
                // The soft edge of a wipe is a seventh of the object wide.
                let shown = pose.unproject(bounds, [point.x, point.y]).map_or(0., |at| {
                    let x = (at[0] - bounds.left_emu as f64) / bounds.width_emu as f64;
                    (0.5 * 8. - 7. * x).clamp(0., 1.)
                });
                count += usize::from(shown > 0.5);
                assert_eq!(
                    pixel(&result, viewport.width(), x, y),
                    RED.map(|v| (f64::from(v) * shown).round() as u8)
                );
            }
        }
        assert_eq!(count, if viewport == normal { 2 } else { 8 });
        if viewport == normal {
            assert_eq!(pixel(&result, 8, 5, 1), RED);
            assert_eq!(pixel(&result, 8, 5, 2), RED);
            assert_eq!(pixel(&result, 8, 6, 2), CLEAR);
            let left = display(&snapshot, 0, viewport, drawing(id, RED))
                .paint(area(2, 0, 2, 4), 32)
                .unwrap();
            let right = display(&snapshot, 0, viewport, drawing(id, GREEN))
                .paint(area(4, 0, 2, 4), 32)
                .unwrap();
            let split = [
                animated(&snapshot, &left, id, Part::Object),
                animated(&snapshot, &right, id, Part::Object),
            ];
            assert_eq!(compose(&frame, &split).unwrap(), result);
            let later = compose(&timeline.sample(750).unwrap(), &split).unwrap();
            assert_eq!(pixel(&later, 8, 6, 2), RED);
            assert_eq!(pixel(&later, 8, 7, 2), GREEN);
            let end = compose(&timeline.sample(1000).unwrap(), &layers).unwrap();
            assert_eq!(pixel(&end, 8, 5, 1), CLEAR);
            assert_eq!(pixel(&end, 8, 6, 1), RED);
        }
    }
}

#[test]
fn grapheme_steps_use_separate_ink_and_inherit_whole_object_opacity() {
    let (mut model, slide) = page();
    let id = add(&mut model, 0, 6, Shape::TextBox("A\u{301}B".into()));
    let mut appear = auto(id, AnimationEffect::Appear);
    appear.duration_ms = 0;
    appear.interval_ms = 500;
    appear.build = AnimationBuild::Characters;
    model
        .set_slide_animations(slide, vec![auto(id, AnimationEffect::FadeIn), appear])
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let v = Viewport::new(8, 4, 1., 1.).unwrap();
    let make = |left: i64, rgba| {
        let bounds = Rect::from_emu(left * PX, 0, (3 * PX) as u64, (4 * PX) as u64).unwrap();
        let draw = Draw::Overlay {
            id,
            role: Overlay::Selection,
            bounds,
            rgba,
        };
        display(&snapshot, 0, v, draw)
            .paint(area(left as u32, 0, 3, 4), 48)
            .unwrap()
    };
    let left = make(0, RED);
    let right = make(3, GREEN);
    let layers = [
        animated(&snapshot, &left, id, (0..3).into()),
        animated(&snapshot, &right, id, (3..4).into()),
    ];
    let timeline = Timeline::new(&snapshot, slide).unwrap();
    let early = timeline.sample(250).unwrap();
    let first = compose(&early, &layers).unwrap();
    assert_eq!(pixel(&first, 8, 0, 0), [64, 0, 0, 64]);
    assert_eq!(pixel(&first, 8, 3, 0), CLEAR);
    let second = compose(&timeline.sample(500).unwrap(), &layers).unwrap();
    assert_eq!(pixel(&second, 8, 2, 0), [128, 0, 0, 128]);
    assert_eq!(pixel(&second, 8, 3, 0), [0, 128, 0, 128]);
    assert_eq!(pixel(&second, 8, 6, 0), CLEAR);
    let wrong = animated(&snapshot, &left, id, (0..1).into());
    assert_eq!(compose(&early, &[wrong]), Err(Error::MissingPose));
}

#[test]
fn stale_resources_invalid_geometry_limits_and_cancellation_do_not_return_partial_pixels() {
    let (mut model, slide) = page();
    let id = add(&mut model, 0, 8, Shape::Rectangle);
    model
        .set_slide_animations(slide, vec![auto(id, AnimationEffect::FadeOut)])
        .unwrap();
    let doc = Document::new(model).unwrap();
    let snapshot = doc.snapshot().unwrap();
    let mut frame = Timeline::new(&snapshot, slide)
        .unwrap()
        .sample(500)
        .unwrap();
    let v = Viewport::new(128, 96, 1., 1.).unwrap();
    let draw = drawing(id, BLUE);
    let tile = full(&snapshot, v, draw);
    let other = display(&snapshot, 1, v, draw)
        .paint(area(0, 0, 1, 1), 4)
        .unwrap();
    let scaled = full(&snapshot, Viewport::new(128, 96, 2., 1.).unwrap(), draw);
    let newer = doc
        .edit(snapshot.version(), |tx| tx.set_slide_hidden(slide, true))
        .unwrap();
    let stale = full(&newer, v, draw);
    for bad in [&other, &scaled, &stale] {
        assert_eq!(
            compose(&frame, &[Layer::Static(&tile), Layer::Static(bad)]),
            Err(Error::IncompatibleFrames)
        );
    }
    assert_eq!(compose(&frame, &[]), Err(Error::IncompatibleFrames));
    let huge = Viewport::new(16_385, 4096, 1., 1.).unwrap();
    let small = display(&snapshot, 0, huge, draw)
        .paint(area(0, 0, 1, 1), 4)
        .unwrap();
    assert_eq!(compose(&frame, &[Layer::Static(&small)]), Err(Error::Limit));
    let layers = [Layer::Static(&tile)];
    let mut calls = 0;
    let complete = compose_until(&frame, &layers, &mut || {
        calls += 1;
        false
    })
    .unwrap();
    assert!(calls >= 5);
    for stop in [1, calls - 2, calls] {
        let mut index = 0;
        assert_eq!(
            compose_until(&frame, &layers, &mut || {
                index += 1;
                index == stop
            }),
            Err(Error::Cancelled)
        );
        assert_eq!(index, stop);
    }
    assert_eq!(compose(&frame, &layers).unwrap(), complete);
    assert_eq!(complete, tile.pixels());
    let target = (id, Part::Object);
    let bounds = SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: 0,
        height_emu: 1,
    };
    assert_eq!(
        compose(
            &frame,
            &[Layer::Animated {
                tile: &tile,
                target,
                bounds
            }]
        ),
        Err(Error::InvalidGeometry)
    );
    frame.layers.get_mut(&target).unwrap().opacity = f64::NAN;
    assert_eq!(
        compose(&frame, &[animated(&snapshot, &tile, id, Part::Object)]),
        Err(Error::InvalidGeometry)
    );
}

#[test]
fn turned_and_stretched_objects_are_painted_and_a_single_placement_refuses_them() {
    use eoc_model::{Behavior, BehaviorChange, CustomEffect, EffectClass};
    let (mut model, slide) = page();
    let id = add(&mut model, 3, 2, Shape::Rectangle);
    let effect = |changes: Vec<BehaviorChange>| {
        let behaviors = changes.into_iter().map(|c| Behavior::new(c, 1000));
        let effect = CustomEffect {
            class: EffectClass::Emphasis,
            preset: None,
            variant: None,
            behaviors: behaviors.collect(),
        };
        vec![auto(id, AnimationEffect::Custom(effect.into()))]
    };
    let turn = BehaviorChange::Turn {
        from: None,
        to: None,
        by: Some(90 * 60_000),
    };
    let scale = |x, y| BehaviorChange::Scale {
        from: None,
        to: Some([x, y]),
        by: None,
    };
    let view = Viewport::new(8, 4, 1., 1.).unwrap();
    let doc = Document::new(model).unwrap();
    // The covered columns and rows, and whether one scale can describe the change.
    for (changes, columns, rows, even) in [
        (vec![turn.clone()], 2..6, 1..3, false),
        (vec![scale(200_000, 50_000)], 2..6, 1..3, false),
        (vec![turn, scale(100_000, 50_000)], 3..5, 1..3, false),
        (vec![scale(50_000, 50_000)], 3..4, 1..3, true),
    ] {
        let version = doc.snapshot().unwrap().version();
        let snapshot = doc
            .edit(version, |tx| {
                tx.set_slide_animations(slide, effect(changes))
            })
            .unwrap();
        let frame = Timeline::new(&snapshot, slide)
            .unwrap()
            .sample(1000)
            .unwrap();
        let tile = full(&snapshot, view, drawing(id, RED));
        let layer = animated(&snapshot, &tile, id, Part::Object);
        let result = compose(&frame, &[layer]).unwrap();
        // The layers for a presenter show the same, whether they are moved or painted.
        let list = std::sync::Arc::new(display(&snapshot, 0, view, drawing(id, RED)));
        let element = Element::Animated {
            list: list.clone(),
            target: (id, Part::Object),
            bounds: snapshot.model().slide_geometry(id).unwrap().bounds,
        };
        let scene = scene(&frame, Canvas::from(list.key()), &[element]).unwrap();
        let format = TileFormat {
            pixels: PixelFormat::Rgba8,
            row_alignment: 1,
        };
        let mut tiles = CpuTiles::new(format, 1 << 20).unwrap();
        let shown = tiles.update(&scene).unwrap();
        let tile = |id| shown.changed.iter().find(|tile| tile.id == id);
        assert!(shown.compose(tile).unwrap() == result);
        for y in 0..4 {
            for x in 0..8 {
                let inside = rows.contains(&y) && columns.contains(&x);
                let half = even && x == 4 && rows.contains(&y);
                if !half {
                    let expected = if inside { RED } else { CLEAR };
                    assert_eq!(pixel(&result, 8, x, y), expected, "{x} {y}");
                }
            }
        }
        let bounds = snapshot.model().slide_geometry(id).unwrap().bounds;
        let single = placement(&frame, &(id, Part::Object), bounds, view);
        if even {
            assert_eq!(single.unwrap().unwrap().scale, 0.5);
        } else {
            assert_eq!(single, Err(Error::Uneven));
        }
    }
}
