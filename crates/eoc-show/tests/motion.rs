use eoc_model::*;
use eoc_render::SlideHitMap;
use eoc_show::timeline::{Action, Error, Part, Timeline, Trigger};
use eoc_text::Fonts;

const SIZE: SlideSize = SlideSize {
    width_emu: 10_000_000,
    height_emu: 5_000_000,
};

fn drawing(rect: [i64; 4], shape: Shape) -> Drawing {
    Drawing {
        left_emu: rect[0],
        top_emu: rect[1],
        width_emu: rect[2] as u64,
        height_emu: rect[3] as u64,
        shape,
    }
}

fn page() -> Result<(Model, SlideId), ModelError> {
    let mut m = Model::default();
    let slide = m.begin_slide()?;
    m.set_slide_size(SIZE)?;
    Ok((m, slide))
}

fn path(id: ObjectId, text: &str) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 1000,
        ..SlideAnimation::new(id, AnimationEffect::Path(text.into()))
    }
}

fn center(model: &Model, id: ObjectId) -> [f64; 2] {
    let [a, _, b, _] = model.slide_geometry(id).unwrap().corners_emu;
    [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]
}

fn near(a: [f64; 2], b: [f64; 2]) {
    assert!(
        (a[0] - b[0]).abs() < 1. && (a[1] - b[1]).abs() < 1.,
        "{a:?} {b:?}"
    );
}

fn outlines(snapshot: &Snapshot, slide: SlideId) -> SlideHitMap {
    SlideHitMap::new(snapshot, slide, &mut Fonts::default()).unwrap()
}

fn hit(timeline: &Timeline, map: &SlideHitMap, point: [f64; 2], ms: u64) -> Option<ObjectId> {
    let frame = timeline.sample(ms).unwrap();
    frame.hit(map, point, 0.).unwrap().map(|hit| hit.id)
}

fn at(timeline: &Timeline, id: ObjectId, ms: u64) -> [f64; 2] {
    timeline.sample(ms).unwrap().layers[&(id, Part::Object)].offset_emu
}

#[test]
fn layout_and_parent_origins_place_every_key_point_before_and_after_a_move() -> Result<(), Error> {
    let (mut m, slide) = page()?;
    let a = m.insert_on_slide(
        slide,
        drawing([1_000_000, 1_000_000, 800_000, 400_000], Shape::Rectangle),
    )?;
    let b = m.insert_on_slide(
        slide,
        drawing([5_000_000, 3_000_000, 800_000, 400_000], Shape::Rectangle),
    )?;
    const CORNER: &str = "M 0.1 0.1 L 0.3 0.1 l 0 0.4 E";
    let mut parent = path(b, CORNER);
    parent.motion.origin = MotionOrigin::Parent;
    m.set_slide_animations(slide, vec![path(a, CORNER), parent])?;
    let doc = Document::new(m)?;
    let first = doc.snapshot()?;
    let moved = doc.edit(first.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[a, b])?;
        tx.move_objects(&selected, [700_000, -300_000])
    })?;
    // Both legs cover 2,000,000 EMU, so the corner is reached halfway.
    let points = [[1e6, 5e5], [3e6, 5e5], [3e6, 25e5]];
    for state in [first, moved] {
        let timeline = Timeline::new(&state, slide)?;
        for (ms, [x, y]) in [0, 500, 1000].into_iter().zip(points) {
            near(at(&timeline, a, ms), [x, y]);
            let from = center(state.model(), b);
            let delta = at(&timeline, b, ms);
            near([from[0] + delta[0], from[1] + delta[1]], [x, y]);
        }
    }
    Ok(())
}

#[test]
fn members_of_a_rotated_and_scaled_group_move_along_slide_axes_from_their_visible_center()
-> Result<(), Error> {
    let (mut m, slide) = page()?;
    let a = m.insert_on_slide(
        slide,
        drawing([2_000_000, 1_000_000, 1_000_000, 400_000], Shape::Rectangle),
    )?;
    let b = m.insert_on_slide(
        slide,
        drawing([4_000_000, 1_600_000, 1_000_000, 400_000], Shape::Rectangle),
    )?;
    let mut parent = path(b, "M 0 0 L 0.2 0 E");
    parent.motion.origin = MotionOrigin::Parent;
    m.set_slide_animations(slide, vec![path(a, "M 0 0 L 0.2 0 E"), parent])?;
    let doc = Document::new(m)?;
    let mut group = None;
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[a, b])?;
        let id = tx.group_objects(&selected)?;
        group = Some(id);
        let Object::Drawing(mut frame) = tx.model().object(id)?.clone() else {
            panic!()
        };
        frame.width_emu *= 2;
        frame.height_emu *= 2;
        tx.replace(id, Object::Drawing(frame))?;
        let selected = tx.model().select_objects(slide, &[id])?;
        tx.rotate_objects(&selected, 90 * 60_000, None)
    })?;
    let group = group.unwrap();
    let model = state.model();
    let [left, right, ..] = model.slide_geometry(a)?.corners_emu;
    near([right[0] - left[0], right[1] - left[1]], [0., 2_000_000.]);
    let timeline = Timeline::new(&state, slide)?;
    near(at(&timeline, a, 0), [0., 0.]);
    near(at(&timeline, a, 1000), [2_000_000., 0.]);
    let bounds = model.slide_geometry(group)?.bounds;
    let from = center(model, b);
    for (ms, x) in [(0, 0.), (500, 1e6), (1000, 2e6)] {
        let delta = at(&timeline, b, ms);
        near(
            [from[0] + delta[0], from[1] + delta[1]],
            [bounds.left_emu as f64 + x, bounds.top_emu as f64],
        );
    }
    let old = center(model, a);
    let map = outlines(&state, slide);
    assert_eq!(hit(&timeline, &map, old, 0), Some(a));
    assert_eq!(hit(&timeline, &map, old, 1000), None);
    assert_eq!(hit(&timeline, &map, [old[0] + 2e6, old[1]], 1000), Some(a));
    Ok(())
}

#[test]
fn every_path_starts_from_the_layout_position_and_the_latest_one_wins() -> Result<(), Error> {
    let (mut m, slide) = page()?;
    let id = m.insert_on_slide(slide, drawing([0, 0, 500_000, 500_000], Shape::Rectangle))?;
    let mut second = path(id, "M 0.2 0 L 0.2 0.4 E");
    second.start = AnimationStart::Click;
    let mut third = path(id, "M 0 0 L 0.1 0 E");
    third.duration_ms = 500;
    m.set_slide_animations(slide, vec![path(id, "M 0 0 L 0.2 0 E"), second, third])?;
    let snapshot = Document::new(m)?.snapshot()?;
    let mut timeline = Timeline::new(&snapshot, slide)?;
    near(at(&timeline, id, 1500), [2e6, 0.]);
    assert!(timeline.trigger(Trigger::Advance, 2000)?);
    near(at(&timeline, id, 2000), [0., 0.]);
    near(at(&timeline, id, 2250), [5e5, 0.]);
    near(at(&timeline, id, 3000), [1e6, 0.]);
    let mut finished = Timeline::new(&snapshot, slide)?;
    finished.finish_main_sequence()?;
    near(at(&finished, id, 0), [1e6, 0.]);
    for repeat in [Some(1.), None] {
        let (mut m, slide) = page()?;
        let id = m.insert_on_slide(slide, drawing([0, 0, 500_000, 500_000], Shape::Rectangle))?;
        let mut first = path(id, "M 0 0 L 0.2 0 E");
        first.repeat = repeat;
        let mut next = path(id, "M 0.2 0 L 0.2 0.4 E");
        next.start = AnimationStart::AfterPrevious;
        m.set_slide_animations(slide, vec![first, next])?;
        let mut finished = Timeline::new(&Document::new(m)?.snapshot()?, slide)?;
        finished.finish_main_sequence()?;
        near(at(&finished, id, 0), [2e6, 2e6]);
    }
    Ok(())
}

#[test]
fn easing_changes_speed_but_neither_end_of_a_closed_path() -> Result<(), Error> {
    let (mut m, slide) = page()?;
    let id = m.insert_on_slide(slide, drawing([0, 0, 500_000, 500_000], Shape::Rectangle))?;
    let square = |accelerate, decelerate| SlideAnimation {
        accelerate,
        decelerate,
        ..path(id, "M 0 0 L 0.1 0 l 0 0.2 L 0 0.2 Z")
    };
    m.set_slide_animations(slide, vec![square(0.5, 0.5)])?;
    let timeline = Timeline::new(&Document::new(m)?.snapshot()?, slide)?;
    near(at(&timeline, id, 0), [0., 0.]);
    near(at(&timeline, id, 250), [5e5, 0.]);
    near(at(&timeline, id, 500), [1e6, 1e6]);
    near(at(&timeline, id, 750), [0., 5e5]);
    near(at(&timeline, id, 1000), [0., 0.]);
    Ok(())
}

#[test]
fn only_the_topmost_object_answers_and_a_hidden_one_does_not() -> Result<(), Error> {
    let (mut m, slide) = page()?;
    let mut add = |rect, shape| m.insert_on_slide(slide, drawing(rect, shape));
    let below = add([0, 0, 4_000_000, 4_000_000], Shape::Rectangle)?;
    let ellipse = add([0, 0, 2_000_000, 2_000_000], Shape::Ellipse)?;
    let mut fade = SlideAnimation::new(ellipse, AnimationEffect::FadeIn);
    fade.start = AnimationStart::AfterPrevious;
    fade.delay_ms = 100;
    let on = |target, trigger| SlideAnimation {
        start: AnimationStart::Object(trigger),
        ..SlideAnimation::new(target, AnimationEffect::GrowShrink)
    };
    m.set_slide_animations(slide, vec![fade, on(below, below), on(below, ellipse)])?;
    let snapshot = Document::new(m)?.snapshot()?;
    let map = outlines(&snapshot, slide);
    let mut timeline = Timeline::new(&snapshot, slide)?;
    assert_eq!(hit(&timeline, &map, [1e6, 1e6], 0), Some(below));
    assert_eq!(timeline.activate(ellipse, 0)?, None);
    assert_eq!(hit(&timeline, &map, [1e6, 1e6], 400), Some(ellipse));
    assert_eq!(hit(&timeline, &map, [1e5, 1e5], 400), Some(below));
    let action = Some((ellipse, Action::Trigger));
    assert_eq!(timeline.activate(ellipse, 400)?, action);
    Ok(())
}

#[test]
fn a_repeated_trigger_restarts_its_effects() -> Result<(), Error> {
    let (mut m, slide) = page()?;
    let id = m.insert_on_slide(slide, drawing([0, 0, 500_000, 500_000], Shape::Rectangle))?;
    let mut item = path(id, "M 0 0 L 0.5 0 E");
    item.start = AnimationStart::Object(id);
    m.set_slide_animations(slide, vec![item])?;
    let mut timeline = Timeline::new(&Document::new(m)?.snapshot()?, slide)?;
    assert!(timeline.trigger(Trigger::Object(id), 0)?);
    near(at(&timeline, id, 500), [25e5, 0.]);
    assert!(timeline.trigger(Trigger::Object(id), 500)?);
    near(at(&timeline, id, 600), [5e5, 0.]);
    Ok(())
}
