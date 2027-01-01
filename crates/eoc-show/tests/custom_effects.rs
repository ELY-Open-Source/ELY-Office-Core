//! Effects that are only described by their behaviors, at chosen moments.
use std::sync::Arc;

use eoc_model::{
    AnimatedProperty as Property, AnimationEffect, AnimationStart, Behavior,
    BehaviorChange as Change, BehaviorKey, CustomEffect, Document, Drawing, EffectClass, Model,
    ModelError, ObjectId, RevealPattern, Shape, SlideAnimation, SlideId, SlideSize,
};
use eoc_show::timeline::{Error, Part, Pose, Timeline};

const WIDTH: f64 = 10_000_000.;
const HEIGHT: f64 = 5_000_000.;

/// A box of a fifth by a tenth of the page, with its center at 0.5 and 0.4.
fn draft() -> Result<(Model, SlideId, ObjectId), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: WIDTH as u64,
        height_emu: HEIGHT as u64,
    })?;
    let id = model.insert_on_slide(
        page,
        Drawing {
            left_emu: 4_000_000,
            top_emu: 1_750_000,
            width_emu: 2_000_000,
            height_emu: 500_000,
            shape: Shape::Rectangle,
        },
    )?;
    Ok((model, page, id))
}

fn key(at: u32, value: &str, formula: Option<&str>) -> BehaviorKey {
    BehaviorKey {
        at,
        value: value.into(),
        formula: formula.map(Into::into),
    }
}

fn keys(property: Property, keys: Vec<BehaviorKey>) -> Change {
    Change::Keys {
        property,
        keys,
        discrete: false,
    }
}

fn custom(target: ObjectId, class: EffectClass, behaviors: Vec<Behavior>) -> SlideAnimation {
    let effect = CustomEffect {
        class,
        preset: None,
        variant: None,
        behaviors,
    };
    let duration_ms = effect.length_ms().try_into().unwrap();
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        duration_ms,
        ..SlideAnimation::new(target, AnimationEffect::Custom(Arc::new(effect)))
    }
}

fn play(
    items: impl FnOnce(ObjectId) -> Vec<SlideAnimation>,
) -> Result<impl Fn(u64) -> Pose, Error> {
    let (mut model, page, id) = draft()?;
    model.set_slide_animations(page, items(id))?;
    let snapshot = Document::new(model)?.snapshot()?;
    let timeline = Timeline::new(&snapshot, page)?;
    Ok(move |at| timeline.sample(at).unwrap().layers[&(id, Part::Object)])
}

fn near(found: f64, expected: f64) {
    assert!((found - expected).abs() < 1e-6, "{found} {expected}");
}

#[test]
fn formulas_see_the_resting_place_and_a_missing_hold_returns_to_it() -> Result<(), Error> {
    let shown = Behavior::new(Change::Visible(true), 1);
    let fall = Behavior {
        delay_ms: 100,
        hold: false,
        ..Behavior::new(
            keys(
                Property::Y,
                vec![
                    key(0, "0.5", Some("#ppt_y-sin(pi*$)/3")),
                    key(100_000, "1", None),
                ],
            ),
            400,
        )
    };
    let pose = play(|id| vec![custom(id, EffectClass::Entrance, vec![shown, fall])])?;
    assert!(pose(0).visible);
    near(pose(50).offset_emu[1], 0.);
    let height = |t: f64| -(std::f64::consts::PI * t).sin() / 3. * HEIGHT;
    near(pose(100).offset_emu[1], height(0.5));
    near(pose(300).offset_emu[1], height(0.75));
    near(pose(500).offset_emu[1], 0.);
    Ok(())
}

#[test]
fn size_and_angle_change_on_each_axis_and_later_effects_build_on_them() -> Result<(), Error> {
    let swivel = Behavior::new(
        keys(
            Property::Width,
            vec![
                key(0, "0", Some("#ppt_w*sin(2.5*pi*$)")),
                key(100_000, "1", None),
            ],
        ),
        1000,
    );
    let spin = Behavior::new(
        Change::Turn {
            from: None,
            to: None,
            by: Some(21_600_000),
        },
        1000,
    );
    let grow = Behavior::new(
        Change::Scale {
            from: None,
            to: None,
            by: Some([200_000, 50_000]),
        },
        1000,
    );
    let pose = play(|id| {
        let first = custom(id, EffectClass::Emphasis, vec![swivel, spin]);
        let mut then = custom(id, EffectClass::Emphasis, vec![grow]);
        then.start = AnimationStart::AfterPrevious;
        vec![first, then]
    })?;
    near(pose(200).stretch[0], 1.);
    near(pose(400).stretch[0], 0.);
    near(pose(200).stretch[1], 1.);
    near(pose(250).turn, 90.);
    near(pose(1000).turn, 360.);
    near(pose(1500).stretch[0], 1.5);
    near(pose(2000).stretch[0], 2.);
    near(pose(2000).stretch[1], 0.5);
    assert_eq!(pose(2000).scale, 1.);
    Ok(())
}

#[test]
fn sums_paces_and_reversals_follow_smil_and_every_repetition_starts_afresh() -> Result<(), Error> {
    let by = |distance: &str| Change::Between {
        property: Property::X,
        from: Some("0".into()),
        to: Some(distance.into()),
        by: None,
    };
    let step = Behavior {
        adds: true,
        accumulates: true,
        repeat: 3000,
        ..Behavior::new(by("0.1"), 100)
    };
    let pose = play(|id| vec![custom(id, EffectClass::Emphasis, vec![step.clone()])])?;
    // PowerPoint 16.0.20625 ends such a shape at 0.1 whether it accumulates or not.
    for (at, share) in [(50, 0.05), (150, 0.05), (250, 0.05), (300, 0.1), (900, 0.1)] {
        near(pose(at).offset_emu[0], share * WIDTH);
    }
    let paced = Behavior {
        auto_reverse: true,
        accumulates: false,
        repeat: 1000,
        pace: vec![[0, 0], [50_000, 20_000], [100_000, 100_000]],
        ..step.clone()
    };
    let pose = play(|id| vec![custom(id, EffectClass::Emphasis, vec![paced])])?;
    for (at, share) in [
        (25, 0.01),
        (50, 0.02),
        (75, 0.06),
        (100, 0.1),
        (150, 0.02),
        (200, 0.),
    ] {
        near(pose(at).offset_emu[0], share * WIDTH);
    }
    Ok(())
}

#[test]
fn an_exit_hides_when_its_own_behavior_says_so_and_a_wipe_begins_at_its_edge() -> Result<(), Error>
{
    use eoc_model::AnimationDirection::Down;
    let wipe = Behavior {
        hold: false,
        ..Behavior::new(
            Change::Reveal {
                entering: false,
                pattern: RevealPattern::Wipe(Down),
            },
            500,
        )
    };
    let gone = Behavior {
        delay_ms: 499,
        ..Behavior::new(Change::Visible(false), 1)
    };
    let pose = play(|id| vec![custom(id, EffectClass::Exit, vec![wipe, gone])])?;
    let mask = pose(125).mask.unwrap();
    assert!(!mask.entering && mask.progress == 0.25);
    for (y, share) in [(0.1, 1.), (0.7, 1.), (0.786, 0.5), (0.9, 0.)] {
        assert!((mask.share([0.5, y]) - share).abs() < 0.01, "{y}");
    }
    assert!(pose(498).visible);
    assert!(!pose(500).visible && !pose(5000).visible);
    Ok(())
}

#[test]
fn a_flash_shows_its_object_from_key_to_key_and_then_lets_go() -> Result<(), Error> {
    let flash = Behavior {
        hold: false,
        ..Behavior::new(Change::Flash(vec![(0, false), (50_000, true)]), 1000)
    };
    let gone = Behavior {
        delay_ms: 999,
        ..Behavior::new(Change::Visible(false), 1)
    };
    let pose = play(|id| vec![custom(id, EffectClass::Exit, vec![flash, gone])])?;
    for (at, visible) in [
        (0, false),
        (499, false),
        (500, true),
        (998, true),
        (999, false),
    ] {
        assert_eq!(pose(at).visible, visible, "{at}");
    }
    assert!(!pose(5000).visible);
    Ok(())
}

#[test]
fn a_shear_moves_the_lower_edge_to_the_right() -> Result<(), Error> {
    use eoc_model::SlideRect;
    let lean = Behavior::new(
        Change::Between {
            property: Property::Shear,
            from: Some("0".into()),
            to: Some("0.5".into()),
            by: None,
        },
        1000,
    );
    let pose = play(|id| vec![custom(id, EffectClass::Emphasis, vec![lean])])?;
    near(pose(500).shear, 0.25);
    let bounds = SlideRect {
        left_emu: 4_000_000,
        top_emu: 1_750_000,
        width_emu: 2_000_000,
        height_emu: 500_000,
    };
    let at = |x: f64, y: f64| pose(1000).unproject(bounds, [x, y]);
    // PowerPoint 16.0.20625 widens a box by half its height and lets the top lean to the left.
    let [x, y] = at(4_125_000., 2_249_998.).unwrap();
    near(x, 4_000_001.);
    near(y, 2_249_998.);
    assert_eq!(at(4_100_000., 2_249_000.), None);
    assert!(at(3_880_000., 1_751_000.).is_some());
    Ok(())
}

#[test]
fn turned_and_stretched_objects_are_hit_and_painted_where_they_are_shown() -> Result<(), Error> {
    use eoc_model::SlideRect;
    let still = |change| Behavior::new(change, 1000);
    let pose = play(|id| {
        let turn = still(Change::Turn {
            from: None,
            to: Some(90 * 60_000),
            by: None,
        });
        let wide = still(Change::Scale {
            from: None,
            to: Some([200_000, 100_000]),
            by: None,
        });
        vec![custom(id, EffectClass::Emphasis, vec![turn, wide])]
    })?;
    let bounds = SlideRect {
        left_emu: 4_000_000,
        top_emu: 1_750_000,
        width_emu: 2_000_000,
        height_emu: 500_000,
    };
    let at = |x: f64, y: f64| pose(1000).unproject(bounds, [x, y]);
    // Twice as wide and upright, it now covers 500 000 by 4 000 000 around the same middle.
    let [x, y] = at(5_000_000., 3_900_000.).unwrap();
    near(x, 5_950_000.);
    near(y, 2_000_000.);
    assert_eq!(at(5_300_000., 2_000_000.), None);
    assert_eq!(at(5_000_000., 4_100_000.), None);
    Ok(())
}

#[test]
fn content_waits_out_of_sight_only_for_a_behavior_that_shows_it() -> Result<(), Error> {
    let fade = || Behavior::new(Change::Fade { entering: true }, 500);
    let late = |id, behaviors| SlideAnimation {
        delay_ms: 200,
        ..custom(id, EffectClass::Entrance, behaviors)
    };
    let pose = play(|id| vec![late(id, vec![fade()])])?;
    assert!(pose(0).visible && pose(450).visible && pose(5000).visible);
    near(pose(450).opacity, 0.5);
    let shown = Behavior::new(Change::Visible(true), 1);
    let pose = play(|id| vec![late(id, vec![shown, fade()])])?;
    assert!(!pose(0).visible && !pose(199).visible);
    assert!(pose(200).visible && pose(5000).visible);
    Ok(())
}

/// Positions of a box in a film of PowerPoint 16.0.20625, in shares of the page.
#[test]
fn a_behavior_starts_from_the_values_that_it_finds_and_not_from_later_ones() -> Result<(), Error> {
    let run = |property, from: &str, to: &str, delay_ms, ms, hold| Behavior {
        delay_ms,
        hold,
        ..Behavior::new(
            keys(property, vec![key(0, from, None), key(100_000, to, None)]),
            ms,
        )
    };
    let by = |delay_ms, ms| Behavior {
        delay_ms,
        ..Behavior::new(
            Change::Between {
                property: Property::X,
                from: None,
                to: None,
                by: Some("0.1".into()),
            },
            ms,
        )
    };
    let size = |to, delay_ms| Behavior {
        delay_ms,
        hold: false,
        ..Behavior::new(
            Change::Scale {
                from: None,
                to: Some([to; 2]),
                by: None,
            },
            300,
        )
    };
    let slow = || run(Property::X, "#ppt_x", "#ppt_x+.2", 0, 1000, true);
    let show = |behaviors| play(|id| vec![custom(id, EffectClass::Emphasis, behaviors)]);

    // The second stage of an exit goes on where the first one, which lets go, has ended.
    let pose = show(vec![
        run(Property::Y, "ppt_y", "ppt_y-.03", 0, 100, false),
        run(Property::Y, "ppt_y", "ppt_y+1", 100, 900, false),
    ])?;
    for (at, share) in [(50, -0.015), (100, -0.03), (550, 0.47)] {
        near(pose(at).offset_emu[1], share * HEIGHT);
    }
    // Without a successor the first one just lets go.
    let pose = show(vec![
        run(Property::Y, "ppt_y", "ppt_y-.03", 0, 100, false),
        slow(),
    ])?;
    near(pose(150).offset_emu[1], 0.);

    let pose = show(vec![
        slow(),
        run(Property::X, "ppt_x", "ppt_x+.1", 500, 500, true),
    ])?;
    near(pose(750).offset_emu[0], 0.15 * WIDTH);
    let pose = show(vec![slow(), by(500, 500)])?;
    near(pose(750).offset_emu[0], 0.2 * WIDTH);
    near(pose(1000).offset_emu[0], 0.3 * WIDTH);

    // One property does not see another that changes at the same time.
    let pose = show(vec![
        slow(),
        run(Property::Y, "ppt_x-.2", "ppt_x-.2", 0, 1000, true),
    ])?;
    near(pose(700).offset_emu[1], (0.3 - 0.4) * HEIGHT);

    let pose = show(vec![size(60_000, 0), size(100_000, 300), slow()])?;
    for (at, scale) in [(150, 0.8), (300, 0.6), (450, 0.8), (700, 1.)] {
        near(pose(at).stretch[0], scale);
    }
    Ok(())
}
