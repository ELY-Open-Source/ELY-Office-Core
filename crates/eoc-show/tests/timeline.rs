use eoc_model::*;
use eoc_show::timeline::{Error, Part, Timeline, Trigger};

fn draft() -> Result<(Model, SlideId, ObjectId, ObjectId), ModelError> {
    let mut m = Model::default();
    let page = m.begin_slide()?;
    m.set_slide_size(SlideSize {
        width_emu: 12_192_000,
        height_emu: 6_858_000,
    })?;
    let rect = Drawing {
        left_emu: 610_000,
        top_emu: 300_000,
        width_emu: 7_250_000,
        height_emu: 980_000,
        shape: Shape::TextBox("A\u{301}B\n界".into()),
    };
    let a = m.insert_on_slide(page, rect.clone())?;
    let b = m.insert_on_slide(
        page,
        Drawing {
            left_emu: 8_000_000,
            shape: Shape::Rectangle,
            ..rect
        },
    )?;
    Ok((m, page, a, b))
}

fn motion(a: ObjectId) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms: 1000,
        ..SlideAnimation::new(a, AnimationEffect::Path("M 0 0 L .05 0 E".into()))
    }
}

#[test]
fn path_samples_follow_the_same_snapshot_and_move_the_hit_region() -> Result<(), Error> {
    let (mut m, page, a, b) = draft()?;
    m.set_slide_animations(
        page,
        vec![motion(a), SlideAnimation::new(b, AnimationEffect::Appear)],
    )?;
    let doc = Document::new(m)?;
    let snapshot = doc.snapshot()?;
    let mut live = Timeline::new(&snapshot, page)?;
    let preview = Timeline::new(&snapshot, page)?;
    assert_eq!(live.version(), snapshot.version());
    assert_eq!(live.page(), page);
    let rect = snapshot.model().slide_geometry(a)?.bounds;
    let changed = doc.edit(snapshot.version(), |tx| {
        let mut edit = motion(a);
        edit.accelerate = 0.5;
        edit.decelerate = 0.5;
        tx.replace_animation(page, 0, edit)
    })?;
    let eased = Timeline::new(&changed, page)?;
    // PowerPoint 16.0.20625 speeds up and slows down along a cosine.
    let early = 609_600. * 0.5 * (0.5 - std::f64::consts::FRAC_1_PI);
    let quarter = [0., early, 304_800., 609_600. - early, 609_600.];
    for (idx, at) in [0, 250, 500, 750, 1000].into_iter().enumerate() {
        let state = live.sample(at)?;
        let key = (a, Part::Object);
        assert_eq!(state, preview.sample(at)?);
        assert_eq!(state.layers[&key].offset_emu, [idx as f64 * 152_400., 0.]);
        let [x, y] = eased.sample(at)?.layers[&key].offset_emu;
        assert!((x - quarter[idx]).abs() < 1e-6 && y == 0., "{at} {x}");
        assert!(!state.layers[&(b, Part::Object)].visible);
    }
    let last = live.sample(1000)?.layers[&(a, Part::Object)];
    assert_eq!(last.unproject(rect, [610_010., 300_000.]), None);
    assert_eq!(
        last.unproject(rect, [1_219_610., 300_000.]),
        Some([610_010., 300_000.])
    );
    assert_eq!(live.main_end_ms()?, None);
    assert!(live.trigger(Trigger::Advance, 1000)?);
    assert!(live.sample(1000)?.layers[&(b, Part::Object)].visible);
    assert_eq!(live.main_end_ms()?, Some(1500));
    assert!(!live.trigger(Trigger::Advance, 1200)?);
    assert!(live.previous_step(1400)?);
    assert!(!live.sample(1400)?.layers[&(b, Part::Object)].visible);
    assert!(!live.previous_step(1400)?);
    assert_eq!(
        live.trigger(Trigger::Advance, 1399),
        Err(Error::InvalidTime)
    );
    assert_eq!(
        preview.sample_until(500, &mut || true),
        Err(Error::Cancelled)
    );
    assert_eq!(doc.snapshot()?.version(), changed.version());
    Ok(())
}

#[test]
fn trigger_branches_do_not_consume_main_clicks_and_repeated_sampling_is_pure() -> Result<(), Error>
{
    let (mut m, s, a, b) = draft()?;
    let mut fade = SlideAnimation::new(a, AnimationEffect::FadeIn);
    fade.start = AnimationStart::Object(b);
    fade.delay_ms = 100;
    let mut path = motion(a);
    path.delay_ms = 50;
    let mut secondary = SlideAnimation::new(b, AnimationEffect::ZoomIn);
    secondary.start = AnimationStart::Object(b);
    let mut after = SlideAnimation::new(a, AnimationEffect::Blink);
    after.start = AnimationStart::AfterPrevious;
    after.delay_ms = 50;
    after.duration_ms = 200;
    let main = SlideAnimation::new(a, AnimationEffect::FadeOut);
    m.set_slide_animations(s, vec![fade, path, secondary, after, main])?;
    let doc = Document::new(m)?;
    let version = doc.snapshot()?.version();
    let mut t = Timeline::new(&doc.snapshot()?, s)?;
    let obj = (a, Part::Object);
    assert!(!t.trigger(Trigger::Object(a), 0)?);
    assert!(t.trigger(Trigger::Object(b), 500)?);
    assert!(!t.sample(599)?.layers[&obj].visible);
    assert_eq!(t.sample(600)?.layers[&obj].opacity, 0.);
    assert_eq!(t.sample(750)?.layers[&obj].offset_emu, [60960., 0.]);
    assert_eq!(t.sample(750)?.layers[&(b, Part::Object)].scale, 0.5);
    assert_eq!(t.sample(850)?.layers[&obj].opacity, 0.5);
    assert_eq!(t.sample(1150)?.layers[&obj].opacity, 0.);
    assert_eq!(t.main_end_ms()?, None);
    assert!(t.trigger(Trigger::Advance, 1200)?);
    assert_eq!(t.main_end_ms()?, Some(1700));
    assert_eq!(t.sample(1450)?.layers[&obj].opacity, 0.5);
    assert!(!t.sample(1700)?.layers[&obj].visible);
    assert_eq!(doc.snapshot()?.version(), version);
    Ok(())
}

#[test]
fn substeps_use_graphemes_while_newlines_delimit_paragraphs() -> Result<(), Error> {
    let (mut m, s, a, _) = draft()?;
    let mut effect = SlideAnimation::new(a, AnimationEffect::Appear);
    effect.build = AnimationBuild::Characters;
    effect.interval_ms = 125;
    effect.duration_ms = 0;
    m.set_slide_animations(s, vec![effect])?;
    let doc = Document::new(m)?;
    let mut timeline = Timeline::new(&doc.snapshot()?, s)?;
    assert!(timeline.trigger(Trigger::Advance, 10)?);
    let sample = timeline.sample(135)?;
    assert_eq!(sample.layers.len(), 3);
    for (range, visible) in [(0..3, true), (3..4, true), (5..8, false)] {
        assert_eq!(sample.layers[&(a, range.into())].visible, visible);
    }
    assert_eq!(timeline.main_end_ms()?, Some(260));
    assert!(timeline.sample(260)?.layers.values().all(|p| p.visible));
    Ok(())
}

#[test]
fn reverse_repeated_curve_has_no_early_exit_and_reset_is_explicit() -> Result<(), Error> {
    let (mut m, s, a, b) = draft()?;
    let mut path = motion(a);
    path.effect = AnimationEffect::Path("M 0 0 C 0 .2 .2 .2 .2 0 E".into());
    path.repeat = Some(2.);
    path.auto_reverse = true;
    let mut exit = SlideAnimation::new(b, AnimationEffect::FadeOut);
    exit.start = AnimationStart::AfterPrevious;
    exit.exit = AnimationEnd::Reset;
    m.set_slide_animations(s, vec![path, exit])?;
    let timeline = Timeline::new(&Document::new(m)?.snapshot()?, s)?;
    assert_eq!(timeline.main_end_ms()?, Some(4500));
    let layer = (a, Part::Object);
    for at in [500, 1500, 2500, 3500] {
        let [x, y] = timeline.sample(at)?.layers[&layer].offset_emu;
        assert!((x - 1_219_200.).abs() < 1. && (y - 1_028_700.).abs() < 1.);
    }
    assert_eq!(timeline.sample(4000)?.layers[&layer].offset_emu, [0., 0.]);
    let key = (b, Part::Object);
    assert_eq!(timeline.sample(4250)?.layers[&key].opacity, 0.5);
    assert_eq!(timeline.sample(4500)?.layers[&key].opacity, 1.);
    Ok(())
}

#[test]
fn infinite_groups_can_be_completed_or_left_without_ticking() -> Result<(), Error> {
    let (mut m, s, a, b) = draft()?;
    let mut first = motion(a);
    first.repeat = None;
    let mut after = SlideAnimation::new(b, AnimationEffect::Appear);
    after.start = AnimationStart::AfterPrevious;
    m.set_slide_animations(s, vec![first, after])?;
    let mut t = Timeline::new(&Document::new(m)?.snapshot()?, s)?;
    assert_eq!(t.main_end_ms()?, None);
    assert!(!t.sample(1000000)?.layers[&(b, Part::Object)].visible);
    t.finish_main_sequence()?;
    assert!(t.sample(1000000)?.layers[&(b, Part::Object)].visible);
    assert_eq!(t.main_end_ms()?, Some(0));
    Ok(())
}
