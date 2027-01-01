//! Acceptance flow A33: every preset, the S1 timeline and an early click, in three playback paths.

use eoc::model::{
    AnimationEffect, AnimationStart, Drawing, ObjectId, Shape, SlideAnimation, SlideId, SlideSize,
    SlideTransition, Snapshot, TransitionEffect,
};
use eoc::show::session::{Audience, AudiencePage, Command, Mode, Show, Start, Targets};
use eoc::show::timeline::{Part, Timeline, Trigger};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Odp, Pptx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};

type Result<T = ()> = std::result::Result<T, FileError>;

const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const WIDTH: u64 = 12_192_000;
const SCREEN: Targets = Targets {
    audience: 1,
    presenter: None,
};

struct Deck {
    session: Session<'static>,
    snapshot: Snapshot,
    pages: Vec<SlideId>,
}

/// Three pages. The first has the three objects of S1, the second fades in over 500 ms.
fn deck(format: FileFormat) -> Result<Deck> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let snapshot = doc.edit(blank.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: WIDTH,
            height_emu: 6_858_000,
        })?;
        let first = tx.model().slides()[0];
        let second = tx.insert_slide(1)?;
        let third = tx.insert_slide(2)?;
        let mut objects = Vec::new();
        for left in 0..3 {
            objects.push(tx.insert_on_slide(
                first,
                Drawing {
                    left_emu: left * 3_000_000,
                    top_emu: 1_000_000,
                    width_emu: 1_000_000,
                    height_emu: 1_000_000,
                    shape: Shape::Rectangle,
                },
            )?);
        }
        let timed = |target, effect, start, delay_ms| SlideAnimation {
            start,
            delay_ms,
            duration_ms: 400,
            ..SlideAnimation::new(target, effect)
        };
        for (at, item) in [
            timed(
                objects[0],
                AnimationEffect::FadeIn,
                AnimationStart::Click,
                0,
            ),
            timed(
                objects[1],
                AnimationEffect::Path("M 0 0 L 0.25 0 E".into()),
                AnimationStart::WithPrevious,
                0,
            ),
            timed(
                objects[2],
                AnimationEffect::FadeIn,
                AnimationStart::AfterPrevious,
                200,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            tx.insert_animation(first, at, item)?;
        }
        // OpenDocument stores the click rule once for all pages.
        tx.set_slide_transition(
            third,
            SlideTransition {
                advance_click: Some(true),
                ..SlideTransition::default()
            },
        )?;
        tx.set_slide_transition(
            first,
            SlideTransition {
                advance_click: Some(true),
                advance_after_ms: Some(1_500),
                ..SlideTransition::default()
            },
        )?;
        tx.set_slide_transition(
            second,
            SlideTransition {
                effect: TransitionEffect::FadeSmoothly,
                duration_ms: Some(500),
                advance_click: Some(true),
                ..SlideTransition::default()
            },
        )
    })?;
    let pages = snapshot.model().slides().to_vec();
    Ok(Deck {
        session,
        snapshot,
        pages,
    })
}

fn reopen(deck: &Deck) -> Result<Deck> {
    let bytes = deck.session.encode(&deck.snapshot, SaveTarget::NewFile)?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    let pages = snapshot.model().slides().to_vec();
    Ok(Deck {
        session,
        snapshot,
        pages,
    })
}

fn objects(deck: &Deck) -> Vec<ObjectId> {
    deck.snapshot
        .model()
        .page_objects()
        .unwrap()
        .remove(&deck.pages[0])
        .unwrap()
}

fn shown(show: &Show) -> AudiencePage {
    let Audience::Slide(page) = show.audience(1).unwrap().1 else {
        panic!()
    };
    page
}

/// Opacity of the first, path offset of the second and opacity of the third object.
fn pose(
    layers: &std::collections::BTreeMap<(ObjectId, Part), eoc::show::timeline::Pose>,
    ids: &[ObjectId],
) -> [f64; 3] {
    let seen = |id| {
        layers
            .get(&(id, Part::Object))
            .map_or(0., |pose| if pose.visible { pose.opacity } else { 0. })
    };
    [
        seen(ids[0]),
        layers
            .get(&(ids[1], Part::Object))
            .map_or(0., |pose| pose.offset_emu[0]),
        seen(ids[2]),
    ]
}

/// The key points of PRD 12.3, counted from the ordinary click.
const POINTS: [(u64, [f64; 3]); 9] = [
    (0, [0., 0., 0.]),
    (100, [0.25, 0.25, 0.]),
    (200, [0.5, 0.5, 0.]),
    (400, [1., 1., 0.]),
    (599, [1., 1., 0.]),
    (700, [1., 1., 0.25]),
    (800, [1., 1., 0.5]),
    (1_000, [1., 1., 1.]),
    (2_400, [1., 1., 1.]),
];

fn near(actual: [f64; 3], expected: [f64; 3], at: u64) {
    for (index, (a, b)) in actual.into_iter().zip(expected).enumerate() {
        let scale = if index == 1 { WIDTH as f64 / 4. } else { 1. };
        assert!((a - b * scale).abs() < 0.01 * scale, "{at} {index} {a} {b}");
    }
}

fn play(deck: &Deck) {
    let ids = objects(deck);
    let mut preview = Timeline::new(&deck.snapshot, deck.pages[0]).unwrap();
    preview.trigger(Trigger::Advance, 1_000).unwrap();
    for (at, expected) in POINTS {
        near(
            pose(&preview.sample(1_000 + at).unwrap().layers, &ids),
            expected,
            at,
        );
    }

    // Without another click the page turns by itself, once.
    let mut show = Show::new(&deck.snapshot, Start::Beginning, Mode::Window, SCREEN, 0).unwrap();
    assert!(show.command(Command::Advance, 1_000).unwrap());
    for (at, expected) in POINTS {
        show.command(Command::Tick, 1_000 + at).unwrap();
        near(pose(&shown(&show).layers, &ids), expected, at);
    }
    show.command(Command::Tick, 3_499).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[0]));
    show.command(Command::Tick, 3_500).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));
    let transition = shown(&show).transition.unwrap();
    assert_eq!(
        (
            transition.effect,
            transition.duration_ms,
            transition.progress_ms
        ),
        (TransitionEffect::FadeSmoothly, 500, 0)
    );
    show.command(Command::Tick, 3_750).unwrap();
    assert_eq!(shown(&show).transition.unwrap().progress_ms, 250);
    show.command(Command::Tick, 4_000).unwrap();
    assert_eq!(shown(&show).transition, None);
    show.command(Command::Tick, 60_000).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));

    // A click at 1,700 ms ends the fade at 2,200 ms and cancels the planned turn.
    let mut show = Show::new(&deck.snapshot, Start::Beginning, Mode::Window, SCREEN, 0).unwrap();
    show.command(Command::Advance, 1_000).unwrap();
    show.command(Command::Advance, 2_700).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));
    show.command(Command::Tick, 3_199).unwrap();
    assert_eq!(shown(&show).transition.unwrap().progress_ms, 499);
    show.command(Command::Tick, 3_200).unwrap();
    assert_eq!(shown(&show).transition, None);
    show.command(Command::Tick, 3_500).unwrap();
    show.command(Command::Tick, 9_000).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));

    // A click exactly on the planned turn is spent on that turn.
    let mut show = Show::new(&deck.snapshot, Start::Beginning, Mode::Window, SCREEN, 0).unwrap();
    show.command(Command::Advance, 1_000).unwrap();
    show.command(Command::Advance, 3_500).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));
    show.command(Command::Tick, 3_600).unwrap();
    assert_eq!(show.current().unwrap(), Some(deck.pages[1]));
}

#[test]
fn a33_the_timed_and_the_early_click_course_match_in_preview_show_and_reopened_file() -> Result {
    for format in FORMATS {
        eprintln!("format={format:?}");
        let deck = deck(format)?;
        play(&deck);
        play(&reopen(&deck)?);
    }
    Ok(())
}

#[test]
fn a33_each_transition_applied_to_all_pages_is_kept_by_the_file_and_undone_as_one_step() -> Result {
    for format in FORMATS {
        let source = deck(format)?;
        let doc = source
            .session
            .document(source.snapshot.version().document)?;
        let mut current = source.snapshot.clone();
        for effect in TransitionEffect::PRESETS {
            let value = SlideTransition {
                effect,
                duration_ms: (effect != TransitionEffect::None).then_some(700),
                advance_click: Some(true),
                ..SlideTransition::default()
            };
            let all = doc.edit(current.version(), |tx| tx.set_all_slide_transitions(value))?;
            let changed = Deck {
                session: Session::default(),
                snapshot: all.clone(),
                pages: source.pages.clone(),
            };
            let bytes = source.session.encode(&all, SaveTarget::NewFile)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let saved = session.document(id)?.snapshot()?;
            for snapshot in [&changed.snapshot, &saved] {
                let pages = snapshot.model().slides();
                for &page in pages {
                    assert_eq!(
                        snapshot.model().slide_transition(page)?.effect,
                        effect,
                        "{format:?}"
                    );
                }
                let mut show =
                    Show::new(snapshot, Start::Current(pages[1]), Mode::Window, SCREEN, 0).unwrap();
                show.command(Command::NextPage, 1_000).unwrap();
                show.command(Command::Tick, 1_350).unwrap();
                let running = shown(&show).transition;
                assert_eq!(
                    running.map(|t| (t.effect, t.duration_ms, t.progress_ms)),
                    (effect != TransitionEffect::None).then_some((effect, 700, 350)),
                    "{format:?}"
                );
            }
            let undone = doc.undo(all.version())?;
            assert_eq!(undone.content_id(), current.content_id());
            current = undone;
        }
    }
    Ok(())
}

#[test]
fn a33_no_animation_preset_plays_as_a_plain_fade() -> Result {
    let source = deck(Pptx(Transitional))?;
    let doc = source
        .session
        .document(source.snapshot.version().document)?;
    let target = objects(&source)[0];
    let mut courses = Vec::new();
    let mut current = source.snapshot.clone();
    for effect in AnimationEffect::PRESETS {
        let name = format!("{effect:?}");
        let edited = doc.edit(current.version(), |tx| {
            tx.replace_animation(source.pages[0], 0, SlideAnimation::new(target, effect))
        })?;
        let mut timeline = Timeline::new(&edited, source.pages[0]).unwrap();
        timeline.trigger(Trigger::Advance, 0).unwrap();
        let course: Vec<_> = [0, 100, 250, 400, 500]
            .map(|at| {
                let frame = timeline.sample(at).unwrap();
                format!("{:?}", frame.layers.get(&(target, Part::Object)))
            })
            .into();
        courses.push((name, course));
        current = doc.undo(edited.version())?;
        assert_eq!(current.content_id(), source.snapshot.content_id());
    }
    for (index, (name, course)) in courses.iter().enumerate() {
        for (other, same) in &courses[index + 1..] {
            assert_ne!(course, same, "{name} {other}");
        }
    }
    Ok(())
}
