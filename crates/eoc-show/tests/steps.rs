use std::num::NonZeroU64;

use eoc_model::*;
use eoc_render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Viewport,
};
use eoc_show::preview::{Layer, compose};
use eoc_show::session::{Command, Mode, Show, Start, Status, Targets};
use eoc_show::timeline::{Error, Part, Pose, Timeline, Trigger};

fn draft() -> Result<(Model, SlideId, ObjectId, ObjectId), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: (8 * PX) as u64,
        height_emu: (4 * PX) as u64,
    })?;
    let mut add = |x: i64| {
        model.insert_on_slide(
            page,
            Drawing {
                left_emu: x * PX,
                top_emu: PX,
                width_emu: (2 * PX) as u64,
                height_emu: (2 * PX) as u64,
                shape: Shape::Rectangle,
            },
        )
    };
    let (a, b) = (add(1)?, add(5)?);
    Ok((model, page, a, b))
}

fn effect(target: ObjectId, effect: AnimationEffect, start: AnimationStart) -> SlideAnimation {
    SlideAnimation {
        start,
        ..SlideAnimation::new(target, effect)
    }
}

fn play(doc: &Document, page: SlideId, items: Vec<SlideAnimation>) -> Result<Timeline, Error> {
    let before = doc.snapshot()?;
    let after = doc.edit(before.version(), |tx| tx.set_slide_animations(page, items))?;
    Timeline::new(&after, page)
}

fn pose(timeline: &Timeline, at: u64, id: ObjectId) -> Result<Pose, Error> {
    Ok(timeline.sample(at)?.layers[&(id, Part::Object)])
}

fn paint(snapshot: &Snapshot, id: ObjectId) -> CpuTile {
    let size = snapshot.model().slide_size().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(size.width_emu).unwrap(),
        content_height_emu: NonZeroU64::new(size.height_emu).unwrap(),
    };
    let draw = Draw::Drawing {
        id,
        angle: 0,
        rgba: [255, 0, 0, 255],
    };
    let view = Viewport::new(8, 4, 1., 1.).unwrap();
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 8,
        height: 4,
    };
    DisplayList::new(snapshot, 0, layout, view, &[draw])
        .unwrap()
        .paint(area, usize::MAX)
        .unwrap()
}

#[test]
fn presets_never_show_early_or_vanish_before_their_end() -> Result<(), Error> {
    use AnimationEffect::*;
    for preset in AnimationEffect::PRESETS {
        let (mut model, page, a, _) = draft()?;
        let mut item = effect(a, preset.clone(), AnimationStart::Click);
        item.delay_ms = 100;
        item.duration_ms = 400;
        model.set_slide_animations(page, vec![item])?;
        let snapshot = Document::new(model)?.snapshot()?;
        let mut live = Timeline::new(&snapshot, page)?;
        let tile = paint(&snapshot, a);
        let bounds = snapshot.model().slide_geometry(a)?.bounds;
        let image = |timeline: &Timeline, at| {
            let layer = Layer::Animated {
                tile: &tile,
                target: (a, Part::Object),
                bounds,
            };
            compose(&timeline.sample(at).unwrap(), &[layer]).unwrap()
        };
        let empty = vec![0; tile.pixels().len()];
        let shown = tile.pixels().to_vec();
        assert_ne!(empty, shown);
        let before = if preset.entrance() { &empty } else { &shown };
        assert_eq!(&image(&live, 0), before, "{preset:?}");
        assert!(live.trigger(Trigger::Advance, 10)?);
        assert_eq!(&image(&live, 109), before, "{preset:?}");
        if preset != Disappear && preset.exit() {
            assert!(pose(&live, 509, a)?.visible, "{preset:?}");
        }
        assert_eq!(live.main_end_ms()?, Some(510));
        let last = image(&live, 510);
        match preset {
            GrowShrink => assert_eq!(pose(&live, 510, a)?.scale, 1.5),
            _ if preset.exit() => assert_eq!(last, empty, "{preset:?}"),
            _ => assert_eq!(last, shown, "{preset:?}"),
        }
        let middle = pose(&live, 310, a)?;
        assert_eq!(middle, pose(&live, 310, a)?);
        match preset {
            FadeIn | FadeOut | FloatIn | FloatOut => assert_eq!(middle.opacity, 0.5),
            ZoomIn | ZoomOut => assert_eq!(middle.scale, 0.5),
            WipeIn | WipeOut => assert_eq!(middle.mask.map(|mask| mask.progress), Some(0.5)),
            FlyIn | FlyOut => assert_ne!(middle.offset_emu, [0., 0.]),
            Blink => assert_eq!(middle.opacity, 0.),
            GrowShrink => assert_eq!(middle.scale, 1.25),
            Appear => assert!(middle.visible),
            Disappear => assert!(!middle.visible),
            Path(_) | Media(_) | PlayBookmark(_) | Custom(_) => unreachable!(),
        }
    }
    Ok(())
}

#[test]
fn start_modes_measure_from_the_click_the_previous_begin_and_the_previous_end() -> Result<(), Error>
{
    use AnimationStart::*;
    let (model, page, a, b) = draft()?;
    let doc = Document::new(model)?;
    let fade = |target, start, delay_ms, duration_ms| SlideAnimation {
        delay_ms,
        duration_ms,
        ..effect(target, AnimationEffect::FadeIn, start)
    };
    let mut timeline = play(
        &doc,
        page,
        vec![
            fade(a, Click, 500, 1000),
            fade(b, WithPrevious, 100, 200),
            fade(b, WithBlock, 50, 100),
            fade(a, AfterPrevious, 25, 100),
        ],
    )?;
    assert!(!pose(&timeline, 99_999, a)?.visible);
    assert!(timeline.trigger(Trigger::Advance, 1000)?);
    assert!(!pose(&timeline, 1049, b)?.visible);
    assert_eq!(pose(&timeline, 1100, b)?.opacity, 0.5);
    assert!(!pose(&timeline, 1174, a)?.visible);
    assert_eq!(pose(&timeline, 1225, a)?.opacity, 0.5);
    assert_eq!(pose(&timeline, 1700, b)?.opacity, 0.5);
    assert_eq!(pose(&timeline, 2000, a)?.opacity, 0.5);
    assert_eq!(timeline.main_end_ms()?, Some(2500));

    let mut entry = play(
        &doc,
        page,
        vec![
            fade(a, AfterPrevious, 100, 200),
            fade(b, AfterPrevious, 0, 200),
            fade(a, Click, 0, 100),
        ],
    )?;
    assert_eq!(pose(&entry, 200, a)?.opacity, 0.5);
    assert_eq!(pose(&entry, 400, b)?.opacity, 0.5);
    assert_eq!(entry.main_end_ms()?, None);
    assert!(entry.trigger(Trigger::Advance, 600)?);
    assert_eq!(pose(&entry, 650, a)?.opacity, 0.5);
    assert!(!entry.trigger(Trigger::Advance, 700)?);
    Ok(())
}

#[test]
fn an_early_click_finishes_the_step_and_stepping_back_restores_it() -> Result<(), Error> {
    use AnimationStart::*;
    let (model, page, a, b) = draft()?;
    let doc = Document::new(model)?;
    let mut long = effect(a, AnimationEffect::FadeIn, Click);
    long.duration_ms = 1000;
    let mut timeline = play(
        &doc,
        page,
        vec![long.clone(), effect(b, AnimationEffect::FadeIn, Click)],
    )?;
    assert!(timeline.trigger(Trigger::Advance, 0)?);
    assert!(timeline.trigger(Trigger::Advance, 100)?);
    assert_eq!(pose(&timeline, 50, a)?.opacity, 0.05);
    assert_eq!(pose(&timeline, 100, a)?.opacity, 1.);
    assert_eq!(timeline.main_end_ms()?, Some(600));
    assert!(timeline.previous_step(150)?);
    assert!(!pose(&timeline, 150, b)?.visible);
    assert_eq!(pose(&timeline, 150, a)?.opacity, 1.);
    assert!(timeline.previous_step(160)?);
    assert!(!pose(&timeline, 160, a)?.visible);

    for stops in [false, true] {
        let mut pulse = effect(a, AnimationEffect::GrowShrink, WithPrevious);
        pulse.repeat = None;
        pulse.stop_on_click = stops;
        let mut timeline = play(
            &doc,
            page,
            vec![pulse, effect(b, AnimationEffect::Appear, Click)],
        )?;
        assert_eq!(timeline.main_end_ms()?, None);
        assert!(timeline.trigger(Trigger::Advance, 350)?);
        let scale = if stops { 1.5 } else { 1.1 };
        assert!((pose(&timeline, 600, a)?.scale - scale).abs() < 1e-9);
        assert_eq!(timeline.timed_end_ms()?, Some(850));
        assert!(timeline.previous_step(700)?);
        assert!((pose(&timeline, 1100, a)?.scale - 1.1).abs() < 1e-9);
    }

    let mut brief = effect(a, AnimationEffect::Appear, Click);
    brief.exit = AnimationEnd::HideOnClick;
    let mut timeline = play(
        &doc,
        page,
        vec![brief, effect(b, AnimationEffect::Appear, Click)],
    )?;
    assert!(timeline.trigger(Trigger::Advance, 0)?);
    assert!(pose(&timeline, 5000, a)?.visible);
    assert!(timeline.trigger(Trigger::Advance, 5000)?);
    assert!(!pose(&timeline, 5000, a)?.visible);
    assert!(timeline.previous_step(6000)?);
    assert!(pose(&timeline, 6000, a)?.visible);
    assert!(timeline.release(6100)?);
    assert!(!pose(&timeline, 6100, a)?.visible);
    assert!(!timeline.release(6200)?);
    Ok(())
}

#[test]
fn later_effects_replace_a_property_and_finished_exits_leave_nothing_behind() -> Result<(), Error> {
    use AnimationEffect::*;
    use AnimationStart::*;
    let (model, page, a, b) = draft()?;
    let doc = Document::new(model)?;
    for exit in [FadeOut, FlyOut, WipeOut, ZoomOut, FloatOut, Disappear] {
        let timeline = play(
            &doc,
            page,
            vec![
                effect(a, exit.clone(), WithPrevious),
                effect(a, Appear, AfterPrevious),
            ],
        )?;
        let first = pose(&timeline, 0, a)?;
        assert_eq!(first.visible, exit != Disappear);
        assert_eq!(first.offset_emu, [0., 0.]);
        let back = pose(&timeline, 500, a)?;
        assert!(back.visible, "{exit:?}");
        assert_eq!(
            (back.opacity, back.scale, back.offset_emu, back.mask),
            (1., 1., [0., 0.], None),
            "{exit:?}"
        );
    }

    let mut blink = effect(a, Blink, WithPrevious);
    blink.duration_ms = 400;
    let mut fade = effect(a, FadeIn, WithPrevious);
    fade.duration_ms = 1000;
    let timeline = play(
        &doc,
        page,
        vec![
            fade,
            blink,
            effect(a, GrowShrink, WithPrevious),
            effect(a, GrowShrink, AfterPrevious),
            effect(a, Path("M 0 0 L .5 0 E".into()), WithPrevious),
            effect(a, Path("M 0 0 L 0 .5 E".into()), AfterPrevious),
        ],
    )?;
    assert_eq!(pose(&timeline, 100, a)?.opacity, 0.);
    assert_eq!(pose(&timeline, 300, a)?.opacity, 0.3);
    assert_eq!(pose(&timeline, 500, a)?.scale, 1.5);
    assert_eq!(pose(&timeline, 1000, a)?.scale, 2.25);
    assert_eq!(pose(&timeline, 750, a)?.offset_emu, [2. * PX as f64, 0.]);
    assert_eq!(pose(&timeline, 1250, a)?.offset_emu, [0., PX as f64]);

    let mut timeline = play(
        &doc,
        page,
        vec![
            effect(a, Appear, Object(b)),
            effect(a, Disappear, Click),
            effect(b, Blink, Click),
        ],
    )?;
    assert!(!pose(&timeline, 0, a)?.visible);
    assert!(timeline.trigger(Trigger::Object(b), 10)?);
    assert!(timeline.trigger(Trigger::Advance, 20)?);
    assert!(!pose(&timeline, 20, a)?.visible);
    // The branch is still active, so this click only takes its effect to the end.
    assert!(timeline.trigger(Trigger::Object(b), 30)?);
    assert!(!pose(&timeline, 30, a)?.visible);
    assert!(timeline.trigger(Trigger::Object(b), 31)?);
    assert!(pose(&timeline, 31, a)?.visible);
    timeline.finish_main_sequence()?;
    assert_eq!(pose(&timeline, 31, b)?.opacity, 1.);
    Ok(())
}

#[test]
fn repeat_duration_auto_reverse_hold_reset_and_hide_have_defined_ends() -> Result<(), Error> {
    use AnimationStart::*;
    let (model, page, a, b) = draft()?;
    let doc = Document::new(model)?;
    let mut fade = effect(a, AnimationEffect::FadeIn, WithPrevious);
    fade.repeat = None;
    fade.repeat_for_ms = Some(750);
    for (exit, visible, opacity) in [
        (AnimationEnd::Hold, true, 0.5),
        (AnimationEnd::Hide, false, 0.5),
        (AnimationEnd::Reset, false, 1.),
    ] {
        fade.exit = exit;
        let next = effect(b, AnimationEffect::Appear, AfterPrevious);
        let timeline = play(&doc, page, vec![fade.clone(), next])?;
        assert_eq!(pose(&timeline, 749, a)?.opacity, 0.498);
        assert!(!pose(&timeline, 749, b)?.visible);
        let end = pose(&timeline, 750, a)?;
        assert_eq!((end.visible, end.opacity), (visible, opacity), "{exit:?}");
        assert!(pose(&timeline, 750, b)?.visible);
        assert_eq!(timeline.main_end_ms()?, Some(1250));
    }
    let mut grow = effect(a, AnimationEffect::GrowShrink, WithPrevious);
    grow.auto_reverse = true;
    grow.repeat = Some(2.);
    grow.repeat_for_ms = Some(5000);
    let timeline = play(&doc, page, vec![grow])?;
    assert_eq!(timeline.main_end_ms()?, Some(2000));
    assert_eq!(pose(&timeline, 1500, a)?.scale, 1.5);
    assert_eq!(pose(&timeline, 2000, a)?.scale, 1.);
    let mut invalid = effect(a, AnimationEffect::FadeIn, Click);
    invalid.repeat_for_ms = Some(0);
    assert_eq!(
        play(&doc, page, vec![invalid]).err(),
        Some(Error::Model(ModelError::InvalidAnimation))
    );
    Ok(())
}

#[test]
fn endless_effects_and_waiting_branches_never_hold_a_page_or_the_exit() {
    use AnimationStart::*;
    let targets = Targets {
        audience: 1,
        presenter: None,
    };
    let (mut model, page, a, b) = draft().unwrap();
    let next = model.begin_slide().unwrap();
    let mut pulse = effect(a, AnimationEffect::GrowShrink, WithPrevious);
    pulse.repeat = None;
    pulse.stop_on_click = true;
    let blocked = effect(a, AnimationEffect::Blink, AfterPrevious);
    let branch = effect(b, AnimationEffect::FadeOut, Object(b));
    model
        .set_slide_animations(page, vec![pulse, blocked, branch])
        .unwrap();
    let doc = Document::new(model).unwrap();
    let show = || {
        let snapshot = doc.snapshot().unwrap();
        Show::new(&snapshot, Start::Beginning, Mode::Window, targets, 0).unwrap()
    };
    for command in [Command::Advance, Command::NextPage, Command::Jump(next)] {
        let mut live = show();
        assert!(live.command(command, 250).unwrap());
        assert_eq!(live.current().unwrap(), Some(next));
    }
    let mut live = show();
    assert!(live.command(Command::Exit, 90).unwrap());
    assert_eq!(live.status(), Status::Exited);
    let timed = SlideTransition {
        advance_after_ms: Some(300),
        advance_click: Some(false),
        ..Default::default()
    };
    let version = doc.snapshot().unwrap().version();
    doc.edit(version, |tx| tx.set_slide_transition(page, timed))
        .unwrap();
    let mut live = show();
    assert!(live.command(Command::Advance, 100).unwrap());
    assert!(!live.command(Command::Advance, 100).unwrap());
    assert_eq!(live.current().unwrap(), Some(page));
    let mut live = show();
    live.command(Command::Tick, 299).unwrap();
    assert_eq!(live.current().unwrap(), Some(page));
    live.command(Command::Tick, 300).unwrap();
    assert_eq!(live.current().unwrap(), Some(next));
}
