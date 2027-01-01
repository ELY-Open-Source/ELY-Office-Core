use std::sync::Arc;

use eoc_model::{
    AnimationBuild, AnimationEffect, AnimationStart, Document, Drawing, DrawingStyle, Model,
    ModelError, Object, ObjectId, Shape, SlideAnimation, SlideObjectSettings, SlideRect, SlideSize,
    Stroke,
};
use eoc_render::SlideHitMap;
use eoc_show::timeline::{Error, Timeline, Trigger};
use eoc_text::Fonts;

const UNIT: i64 = 9_525;

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    fonts
}

fn add(model: &mut Model, [x, y, w, h]: [i64; 4], shape: Shape) -> Result<ObjectId, ModelError> {
    model.insert(Object::Drawing(Drawing {
        left_emu: x * UNIT,
        top_emu: y * UNIT,
        width_emu: (w * UNIT) as u64,
        height_emu: (h * UNIT) as u64,
        shape,
    }))
}

fn auto(id: ObjectId, effect: AnimationEffect) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 1000,
        ..SlideAnimation::new(id, effect)
    }
}

fn at(x: i64, y: i64) -> [f64; 2] {
    [x, y].map(|v| (v * UNIT) as f64)
}

#[test]
fn playback_hits_follow_group_and_member_motion_and_skip_what_is_not_shown() -> Result<(), Error> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: (400 * UNIT) as u64,
        height_emu: (200 * UNIT) as u64,
    })?;
    let back = add(&mut model, [0, 0, 400, 200], Shape::Rectangle)?;
    let oval = add(&mut model, [20, 20, 40, 40], Shape::Ellipse)?;
    let owner = add(&mut model, [20, 20, 80, 80], Shape::Group(vec![oval]))?;
    model.set_slide_object_settings(
        owner,
        SlideObjectSettings {
            child_space: Some(SlideRect {
                left_emu: 20 * UNIT,
                top_emu: 20 * UNIT,
                width_emu: (40 * UNIT) as u64,
                height_emu: (40 * UNIT) as u64,
            }),
            ..Default::default()
        },
    )?;
    let late = add(&mut model, [300, 20, 40, 40], Shape::Rectangle)?;
    model.set_drawing_style(
        late,
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: (10 * UNIT) as u64,
                rgba: [255, 0, 0, 255],
            }),
            ..Default::default()
        },
    )?;
    model.set_slide_animations(
        slide,
        vec![
            auto(owner, AnimationEffect::Path("M 0 0 L .5 0 E".into())),
            auto(oval, AnimationEffect::Path("M 0 0 L 0 .4 E".into())),
            SlideAnimation::new(late, AnimationEffect::Appear),
        ],
    )?;
    let doc = Document::new(model)?;
    let snapshot = doc.snapshot()?;
    let map = SlideHitMap::new(&snapshot, slide, &mut fonts()).unwrap();
    let mut timeline = Timeline::new(&snapshot, slide)?;
    let first = timeline.sample(0)?;
    let hit = first.hit(&map, at(60, 60), 0.)?.unwrap();
    assert_eq!((hit.id, hit.root), (oval, owner));
    assert_eq!(first.hit(&map, at(21, 21), 0.)?.unwrap().id, back);
    // The group moved 200 to the right and its member another 80 down.
    let last = timeline.sample(1000)?;
    let hit = last.hit(&map, at(260, 140), 0.)?.unwrap();
    assert_eq!((hit.id, hit.root), (oval, owner));
    assert_eq!(hit.local_emu, at(20, 20));
    assert_eq!(last.hit(&map, at(60, 60), 0.)?.unwrap().id, back);
    assert_eq!(last.hit(&map, at(320, 40), 0.)?.unwrap().id, back);
    assert!(timeline.trigger(Trigger::Advance, 1000)?);
    let shown = timeline.sample(1000)?;
    assert_eq!(shown.hit(&map, at(320, 40), 0.)?.unwrap().id, late);
    // The outer half of the stroke is part of the animated object as well.
    assert_eq!(shown.hit(&map, at(297, 40), 0.)?.unwrap().id, late);
    assert_eq!(
        shown.hit(&map, [f64::NAN, 0.], 0.),
        Err(Error::InvalidPoint)
    );
    let changed = doc.edit(snapshot.version(), |tx| tx.set_slide_hidden(slide, true))?;
    let stale = SlideHitMap::new(&changed, slide, &mut fonts()).unwrap();
    assert_eq!(shown.hit(&stale, at(320, 40), 0.), Err(Error::WrongFrame));
    Ok(())
}

#[test]
fn paragraphs_not_yet_revealed_do_not_catch_the_pointer() -> Result<(), Error> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: (400 * UNIT) as u64,
        height_emu: (200 * UNIT) as u64,
    })?;
    let text = add(
        &mut model,
        [0, 0, 200, 100],
        Shape::TextBox("AAAA\nBBBB".into()),
    )?;
    let reveal = |build, start| SlideAnimation {
        build,
        start,
        ..SlideAnimation::new(text, AnimationEffect::Appear)
    };
    model.set_slide_animations(
        slide,
        vec![
            reveal(AnimationBuild::Paragraph(0), AnimationStart::Click),
            reveal(AnimationBuild::Paragraph(1), AnimationStart::Click),
        ],
    )?;
    let snapshot = Document::new(model)?.snapshot()?;
    let map = SlideHitMap::new(&snapshot, slide, &mut fonts()).unwrap();
    let rows: Vec<i64> = (1..100)
        .filter(|&y| map.hit(at(5, y), 0.).unwrap().is_some())
        .collect();
    let (top, bottom) = (rows[2], rows[rows.len() - 3]);
    let mut timeline = Timeline::new(&snapshot, slide)?;
    let seen = |timeline: &Timeline| -> Result<[bool; 2], Error> {
        let frame = timeline.sample(10_000)?;
        Ok([
            frame.hit(&map, at(5, top), 0.)?.is_some(),
            frame.hit(&map, at(5, bottom), 0.)?.is_some(),
        ])
    };
    assert_eq!(seen(&timeline)?, [false, false]);
    timeline.trigger(Trigger::Advance, 1)?;
    assert_eq!(seen(&timeline)?, [true, false]);
    timeline.trigger(Trigger::Advance, 2)?;
    assert_eq!(seen(&timeline)?, [true, true]);
    Ok(())
}

#[test]
fn painted_members_of_a_moving_group_stand_where_the_pointer_finds_them() -> Result<(), Error> {
    use eoc_render::{DeviceRect, DisplayList, Draw, Layout, Viewport};
    use eoc_show::preview::{Layer, compose};
    use eoc_show::timeline::Part;
    use std::num::NonZeroU64;

    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let (width, height) = (400, 200);
    model.set_slide_size(SlideSize {
        width_emu: (width * UNIT) as u64,
        height_emu: (height * UNIT) as u64,
    })?;
    let member = add(&mut model, [20, 20, 40, 40], Shape::Rectangle)?;
    let still = add(&mut model, [70, 20, 10, 10], Shape::Rectangle)?;
    let inner = add(
        &mut model,
        [20, 20, 60, 40],
        Shape::Group(vec![still, member]),
    )?;
    let other = add(&mut model, [20, 80, 60, 20], Shape::Rectangle)?;
    let outer = add(
        &mut model,
        [20, 20, 60, 80],
        Shape::Group(vec![other, inner]),
    )?;
    model.set_slide_animations(
        slide,
        vec![
            auto(outer, AnimationEffect::Path("M 0 0 L .5 0 E".into())),
            auto(outer, AnimationEffect::GrowShrink),
            auto(member, AnimationEffect::Path("M 0 0 L 0 .4 E".into())),
            auto(member, AnimationEffect::FadeIn),
        ],
    )?;
    let document = Document::new(model)?;
    let snapshot = document.snapshot()?;
    let map = SlideHitMap::new(&snapshot, slide, &mut fonts()).unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new((width * UNIT) as u64).unwrap(),
        content_height_emu: NonZeroU64::new((height * UNIT) as u64).unwrap(),
    };
    let viewport = Viewport::new(width as u32, height as u32, 1., 1.).unwrap();
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: width as u32,
        height: height as u32,
    };
    let tiles = [member, still].map(|id| {
        let draw = Draw::Drawing {
            id,
            angle: 0,
            rgba: [255, 0, 0, 255],
        };
        let tile = DisplayList::new(&snapshot, 0, layout, viewport, &[draw])
            .and_then(|list| list.paint(area, usize::MAX))
            .unwrap();
        (id, tile)
    });
    let timeline = Timeline::new(&snapshot, slide)?;
    for elapsed in [0, 250, 600, 1000] {
        let frame = timeline.sample(elapsed)?;
        let mut above = vec![false; (width * height) as usize];
        for (id, tile) in &tiles {
            let layer = Layer::Animated {
                tile,
                target: (*id, Part::Object),
                bounds: snapshot.model().slide_geometry(*id)?.bounds,
            };
            let picture = compose(&frame, &[layer]).unwrap();
            let mut painted = 0;
            for y in 0..height {
                for x in 0..width {
                    let index = (y * width + x) as usize;
                    let shown = picture[index * 4 + 3] > 0;
                    let point = [x, y].map(|v| (v as f64 + 0.5) * UNIT as f64);
                    let hit = frame.hit(&map, point, 0.)?.map(|hit| hit.id);
                    assert_eq!(
                        shown && !above[index],
                        hit == Some(*id),
                        "{elapsed} {x} {y}"
                    );
                    above[index] |= shown;
                    painted += usize::from(shown);
                }
            }
            assert_eq!(painted > 0, elapsed > 0 || *id == still, "{elapsed}");
        }
    }
    Ok(())
}
