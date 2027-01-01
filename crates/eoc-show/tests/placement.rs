use std::num::NonZeroU64;
use std::sync::Arc;

use eoc_model::{
    AnimationEffect, AnimationStart, Document, Drawing, Model, Object, ObjectId, Shape,
    SlideAnimation, SlideSize,
};
use eoc_render::{
    Canvas, CpuTiles, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, PixelFormat,
    TileFormat, Viewport,
};
use eoc_show::preview::{self, Element, compose, placement, scene};
use eoc_show::timeline::{Part, Timeline};

const SIZE: [u32; 2] = [96, 60];

fn add(model: &mut Model, x: i64, y: i64, shape: Shape) -> ObjectId {
    model
        .insert(Object::Drawing(Drawing {
            left_emu: x * PX,
            top_emu: y * PX,
            width_emu: (40 * PX) as u64,
            height_emu: (24 * PX) as u64,
            shape,
        }))
        .unwrap()
}

#[test]
fn placed_layers_match_the_cpu_preview_through_every_effect() {
    for effect in AnimationEffect::PRESETS {
        let mut model = Model::default();
        let slide = model.begin_slide().unwrap();
        let slide_size = SlideSize {
            width_emu: u64::from(SIZE[0]) * PX as u64,
            height_emu: u64::from(SIZE[1]) * PX as u64,
        };
        model.set_slide_size(slide_size).unwrap();
        let back = add(&mut model, 6, 10, Shape::Rectangle);
        let id = add(&mut model, 30, 20, Shape::Ellipse);
        let animation = SlideAnimation {
            start: AnimationStart::WithPrevious,
            duration_ms: 1000,
            ..SlideAnimation::new(id, effect.clone())
        };
        model.set_slide_animations(slide, vec![animation]).unwrap();
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        let view = Viewport::new(SIZE[0], SIZE[1], 1., 1.).unwrap();
        let layout = Layout {
            content_width_emu: NonZeroU64::new(slide_size.width_emu).unwrap(),
            content_height_emu: NonZeroU64::new(slide_size.height_emu).unwrap(),
        };
        let list = |id, rgba| {
            let draw = Draw::Drawing { id, angle: 0, rgba };
            Arc::new(DisplayList::new(&snapshot, 0, layout, view, &[draw]).unwrap())
        };
        let (below, above) = (list(back, [0, 0, 255, 255]), list(id, [255, 0, 0, 128]));
        let full = |list: &DisplayList| {
            let [width, height] = SIZE;
            let area = DeviceRect {
                x: 0,
                y: 0,
                width,
                height,
            };
            list.paint(area, usize::MAX).unwrap()
        };
        let (low, high) = (full(&below), full(&above));
        let bounds = snapshot.model().slide_geometry(id).unwrap().bounds;
        let target = (id, Part::Object);
        let timeline = Timeline::new(&snapshot, slide).unwrap();
        let format = TileFormat {
            pixels: PixelFormat::Rgba8,
            row_alignment: 1,
        };
        for at in [0, 130, 333, 500, 790, 999, 1000] {
            let frame = timeline.sample(at).unwrap();
            let expected = compose(
                &frame,
                &[
                    preview::Layer::Static(&low),
                    preview::Layer::Animated {
                        tile: &high,
                        target,
                        bounds,
                    },
                ],
            )
            .unwrap();
            let elements = [
                Element::Static(below.clone()),
                Element::Animated {
                    list: above.clone(),
                    target,
                    bounds,
                },
            ];
            let scene = scene(&frame, Canvas::from(below.key()), &elements).unwrap();
            // Only a wipe is painted beforehand. Every other preset moves its cached layer.
            let single = placement(&frame, &target, bounds, view);
            let wipes = matches!(effect, AnimationEffect::WipeIn | AnimationEffect::WipeOut);
            assert!(wipes || single.is_ok(), "{effect:?} {at}");
            let mut tiles = CpuTiles::new(format, 1 << 20).unwrap();
            let shown = tiles.update(&scene).unwrap();
            let pixels = shown
                .compose(|id| shown.changed.iter().find(|t| t.id == id))
                .unwrap();
            assert!(pixels == expected, "{effect:?} {at}");
        }
    }
}
