use eoc::model::{
    AnimationDirection, AnimationEffect, AnimationEnd, AnimationStart, Drawing, ObjectId, Shape,
    SlideAnimation, SlideId, SlideSize, Snapshot,
};
use eoc::show::session::{Audience, Command, Mode, Show, Start, Targets};
use eoc::show::timeline::{Pose, Timeline, Trigger};
use eoc::{
    Conformance::{Strict, Transitional},
    FileFormat::{self, Odp, Pptx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};

const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const CLICKS: [u64; 4] = [40, 900, 1000, 2600];
const TIMES: [u64; 12] = [0, 39, 40, 139, 140, 240, 440, 839, 840, 1100, 2700, 9000];

type Frames = Vec<Vec<Pose>>;

/// Poses in object order, with every click that has happened by each sampled time.
fn preview(snapshot: &Snapshot, page: SlideId) -> Frames {
    let mut timeline = Timeline::new(snapshot, page).unwrap();
    let mut clicks = CLICKS.into_iter().peekable();
    TIMES
        .into_iter()
        .map(|at| {
            while let Some(click) = clicks.next_if(|&click| click <= at) {
                timeline.trigger(Trigger::Advance, click).unwrap();
            }
            timeline.sample(at).unwrap().layers.into_values().collect()
        })
        .collect()
}

fn show(snapshot: &Snapshot, page: SlideId) -> Frames {
    let targets = Targets {
        audience: 1,
        presenter: None,
    };
    let mut live = Show::new(snapshot, Start::Current(page), Mode::Window, targets, 0).unwrap();
    let steps = snapshot
        .model()
        .slide_animations(page)
        .unwrap()
        .iter()
        .filter(|item| item.start == AnimationStart::Click)
        .count();
    let mut clicks = CLICKS.into_iter().take(steps).peekable();
    TIMES
        .into_iter()
        .map(|at| {
            while let Some(click) = clicks.next_if(|&click| click <= at) {
                assert!(live.command(Command::Advance, click).unwrap());
            }
            live.command(Command::Tick, at).unwrap();
            let (_, Audience::Slide(frame)) = live.audience(1).unwrap() else {
                panic!("no slide at {at}")
            };
            assert_eq!(frame.slide, page);
            frame.layers.into_values().collect()
        })
        .collect()
}

fn reopened(session: &mut Session<'_>, saved: &Snapshot) -> (Vec<SlideAnimation>, Frames) {
    let bytes = session.encode(saved, SaveTarget::NewFile).unwrap();
    let id = session.open_bytes(&bytes).unwrap();
    let copy = session.document(id).unwrap().snapshot().unwrap();
    let page = copy.model().slides()[0];
    let ids = saved
        .model()
        .order()
        .iter()
        .copied()
        .zip(copy.model().order().iter().copied())
        .map(|(old, new)| (new, old))
        .collect();
    let items = copy
        .model()
        .slide_animations(page)
        .unwrap()
        .iter()
        .map(|item| item.rebound(&ids).unwrap())
        .collect();
    let frames = preview(&copy, page);
    assert_eq!(frames, show(&copy, page));
    recovered(saved, &copy);
    session.close(id).unwrap();
    (items, frames)
}

/// A record made before saving still fits the reopened file.
fn recovered(saved: &Snapshot, copy: &Snapshot) {
    let targets = Targets {
        audience: 1,
        presenter: None,
    };
    let mut live = Show::new(saved, Start::Beginning, Mode::Window, targets, 0).unwrap();
    live.command(Command::Tick, 150).unwrap();
    let record = live.checkpoint(&[]).unwrap();
    let mut again = Show::restore(copy, &record, 0).unwrap().show;
    again.command(Command::Bind(targets), 0).unwrap();
    let poses = |show: &Show| -> Vec<Pose> {
        let (_, Audience::Slide(frame)) = show.audience(1).unwrap() else {
            panic!("no slide")
        };
        frame.layers.into_values().collect()
    };
    assert_eq!(poses(&live), poses(&again));
}

fn directions(effect: &AnimationEffect) -> Vec<Option<AnimationDirection>> {
    use AnimationDirection::*;
    use AnimationEffect::*;
    let sides = [Left, Right, Up, Down];
    let corners = [UpLeft, UpRight, DownLeft, DownRight];
    let mut result = vec![None];
    if matches!(
        effect,
        FlyIn | FlyOut | FloatIn | FloatOut | WipeIn | WipeOut
    ) {
        result.extend(sides.map(Some));
    }
    if matches!(effect, FlyIn | FlyOut | FloatIn | FloatOut) {
        result.extend(corners.map(Some));
    }
    result
}

fn deck(session: &mut Session<'_>, format: FileFormat) -> (eoc::model::DocumentId, SlideId) {
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let page = start.model().slides()[0];
    doc.edit(start.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        for (left_emu, shape) in [
            (610_000, Shape::TextBox("EOC\n形式".into())),
            (7_000_000, Shape::Rectangle),
        ] {
            tx.insert_on_slide(
                page,
                Drawing {
                    left_emu,
                    top_emu: 900_000,
                    width_emu: 3_600_000,
                    height_emu: 1_800_000,
                    shape,
                },
            )?;
        }
        Ok(())
    })
    .unwrap();
    (id, page)
}

#[test]
fn every_preset_and_direction_plays_the_same_after_saving_in_each_format() {
    for format in FORMATS {
        let mut session = Session::default();
        let (id, page) = deck(&mut session, format);
        let mut cases = 0;
        for effect in AnimationEffect::PRESETS {
            for direction in directions(&effect) {
                let doc = session.document(id).unwrap();
                let before = doc.snapshot().unwrap();
                let target = before.model().order()[0];
                let mut item = SlideAnimation::new(target, effect.clone());
                item.direction = direction;
                item.delay_ms = 100;
                item.duration_ms = 700;
                let added = doc
                    .edit(before.version(), |tx| {
                        tx.insert_animation(page, 0, item.clone())
                    })
                    .unwrap();
                let played = preview(&added, page);
                assert_eq!(played, show(&added, page));
                let undone = doc.undo(added.version()).unwrap();
                assert!(undone.model().slide_animations(page).unwrap().is_empty());
                assert!(preview(&undone, page).iter().all(Vec::is_empty));
                assert_eq!(
                    reopened(&mut session, &added),
                    (vec![item], played),
                    "{format:?} {effect:?} {direction:?}"
                );
                cases += 1;
            }
        }
        assert_eq!(cases, 14 + 4 * 8 + 2 * 4);
    }
}

fn mixed(target: ObjectId, other: ObjectId) -> Vec<SlideAnimation> {
    AnimationEffect::PRESETS
        .into_iter()
        .enumerate()
        .map(|(index, effect)| {
            let mut item = SlideAnimation::new(if index % 3 == 0 { other } else { target }, effect);
            item.start = match index % 4 {
                0 => AnimationStart::Click,
                1 | 3 => AnimationStart::WithPrevious,
                _ => AnimationStart::AfterPrevious,
            };
            item.delay_ms = 30 * (index as u32 % 5);
            item.duration_ms = 200 + 10 * index as u32;
            item
        })
        .collect()
}

#[test]
fn editing_reordering_deleting_and_undoing_a_sequence_survive_each_format() {
    for format in FORMATS {
        let mut session = Session::default();
        let (id, page) = deck(&mut session, format);
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let &[text, shape] = start.model().order() else {
            panic!()
        };
        let items = mixed(text, shape);
        let mut states = vec![start.clone()];
        states.push(
            doc.edit(start.version(), |tx| {
                for (at, item) in items.iter().enumerate() {
                    tx.insert_animation(page, at, item.clone())?;
                }
                Ok(())
            })
            .unwrap(),
        );
        for step in 0..4 {
            let version = states.last().unwrap().version();
            states.push(
                doc.edit(version, |tx| match step {
                    0 => tx.move_animation(page, 11, 2),
                    1 => tx.remove_animation(page, 4).map(|_| ()),
                    2 => {
                        let mut item = tx.model().slide_animations(page)?[6].clone();
                        item.start = AnimationStart::WithBlock;
                        item.delay_ms = 0;
                        item.duration_ms = 90;
                        item.repeat = None;
                        item.repeat_for_ms = Some(410);
                        item.stop_on_click = true;
                        item.exit = AnimationEnd::HideOnClick;
                        tx.replace_animation(page, 6, item)
                    }
                    _ => tx.set_slide_animations(page, Vec::new()),
                })
                .unwrap(),
            );
        }
        let expected: Vec<_> = states.iter().map(|state| preview(state, page)).collect();
        for (state, frames) in states.iter().zip(&expected) {
            let (saved, played) = reopened(&mut session, state);
            assert_eq!(&played, frames, "{format:?}");
            assert_eq!(
                saved.len(),
                state.model().slide_animations(page).unwrap().len()
            );
        }
        let doc = session.document(id).unwrap();
        let mut version = states.last().unwrap().version();
        for (state, frames) in states.iter().zip(&expected).rev().skip(1) {
            let undone = doc.undo(version).unwrap();
            assert_eq!(
                undone.model().slide_animations(page).unwrap(),
                state.model().slide_animations(page).unwrap()
            );
            assert_eq!(&preview(&undone, page), frames);
            version = undone.version();
        }
        for (state, frames) in states.iter().zip(&expected).skip(1) {
            let redone = doc.redo(version).unwrap();
            assert_eq!(redone.content_id(), state.content_id());
            assert_eq!(&preview(&redone, page), frames);
            version = redone.version();
        }
    }
}
