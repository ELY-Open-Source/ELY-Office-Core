use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::mpsc::channel;
use std::time::Duration;

use eoc_model::tasks::{Queue, Scheduler, TaskError, TaskState};
use eoc_model::*;
use eoc_render::SlideHitMap;
use eoc_show::media::tracks::{Tracks, Turn};
use eoc_show::media::{Command as Play, Player, State, Voice};
use eoc_show::preview::{self, PictureError, View, start_picture};
use eoc_show::session::{
    Audience, AudiencePage, Click, Command, Error, Input, Key, Mode, Response, Show, Start, Status,
    Targets,
};
use eoc_show::timeline::{self, Part};
use eoc_text::Fonts;

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

struct Deck {
    model: Model,
    pages: [SlideId; 3],
    button: ObjectId,
    video: ObjectId,
    link: ObjectId,
    text: ObjectId,
}

fn deck() -> Result<Deck, ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 10_000_000,
        height_emu: 5_000_000,
    })?;
    let frame = |left_emu| Drawing {
        left_emu,
        top_emu: 1_000_000,
        width_emu: 1_000_000,
        height_emu: 1_000_000,
        shape: Shape::Rectangle,
    };
    let button = model.insert_on_slide(first, frame(0))?;
    let mut media = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: [1, 2, 3].into(),
        },
    );
    media.duration_ms = Some(5000);
    media.bookmarks.push(MediaBookmark {
        name: "A".into(),
        position_ms: 1000,
    });
    let video = model.insert_slide_media(first, frame(2_000_000), media)?;
    let link = model.insert_on_slide(first, frame(4_000_000))?;
    let text = model.insert_on_slide(first, frame(8_000_000))?;
    let second = model.begin_slide()?;
    let third = model.begin_slide()?;
    model.set_slide_link(link, Some(third))?;
    model.set_slide_link(video, Some(third))?;
    let on = |target, effect, start| SlideAnimation {
        start,
        ..SlideAnimation::new(target, effect)
    };
    let path = || AnimationEffect::Path("M 0 0 L 0 0.5 E".into());
    model.set_slide_animations(
        first,
        vec![
            on(text, AnimationEffect::FadeIn, AnimationStart::Click),
            on(text, AnimationEffect::GrowShrink, AnimationStart::Click),
            on(button, path(), AnimationStart::Object(button)),
            on(link, path(), AnimationStart::Object(button)),
            on(link, AnimationEffect::Blink, AnimationStart::Object(link)),
            on(text, path(), AnimationStart::Object(video)),
            on(
                button,
                AnimationEffect::GrowShrink,
                AnimationStart::Bookmark {
                    media: video,
                    name: "A".into(),
                },
            ),
        ],
    )?;
    Ok(Deck {
        model,
        pages: [first, second, third],
        button,
        video,
        link,
        text,
    })
}

fn start(snapshot: &Snapshot) -> Show {
    Show::new(snapshot, Start::Beginning, Mode::Window, SCREENS, 0).unwrap()
}

fn page(show: &Show) -> AudiencePage {
    let Audience::Slide(page) = show.audience(2).unwrap().1 else {
        panic!()
    };
    page
}

#[derive(Clone, Copy)]
enum Act {
    At([f32; 2]),
    Focus(ObjectId),
    Key(Key),
}

const BUTTON: Act = Act::At([0.05, 0.3]);
const VIDEO: Act = Act::At([0.25, 0.3]);
const EMPTY: Act = Act::At([0.95, 0.9]);

/// Outlines of every page, as a host would keep them.
struct Stage(BTreeMap<SlideId, SlideHitMap>);

impl Stage {
    fn new(snapshot: &Snapshot) -> Self {
        let map = |id| SlideHitMap::new(snapshot, id, &mut Fonts::default()).unwrap();
        let pages = snapshot.model().slides();
        Self(pages.iter().map(|&id| (id, map(id))).collect())
    }

    fn send(&self, show: &mut Show, act: Act, now: u64) -> Result<Response, Error> {
        let input = match act {
            Act::Key(key) => Input::Key(key),
            Act::Focus(id) => Input::Activate(id),
            Act::At(point) => {
                let page = show.current()?.unwrap();
                Input::Click(Click {
                    point,
                    map: &self.0[&page],
                    tolerance_emu: 0.,
                })
            }
        };
        show.input(input, now)
    }
}

fn clicks(show: &Show) -> usize {
    show.describe().unwrap().timeline.unwrap().clicks.started
}

#[test]
fn media_then_links_then_triggers_consume_the_click_before_the_main_sequence() -> Result<(), Error>
{
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    let object = |id| (id, Part::Object);
    assert_eq!(
        stage.send(&mut show, VIDEO, 100)?,
        Response::Media(deck.video)
    );
    assert_eq!(show.current()?, Some(deck.pages[0]));
    assert_eq!(clicks(&show), 0);
    assert_eq!(stage.send(&mut show, BUTTON, 100)?, Response::Handled);
    assert_eq!(clicks(&show), 0);
    show.command(Command::Tick, 600)?;
    let state = page(&show);
    // One trigger moved two objects. The clip was controlled and its trigger answered as well,
    // but its link was not followed.
    for (id, y) in [
        (deck.button, 2_500_000.),
        (deck.link, 2_500_000.),
        (deck.text, 2_500_000.),
    ] {
        assert_eq!(state.layers[&object(id)].offset_emu, [0., y]);
    }
    assert!(!state.layers[&object(deck.text)].visible);
    // The button has left, so its old place is empty and performs a plain advance.
    assert_eq!(stage.send(&mut show, BUTTON, 700)?, Response::Handled);
    show.command(Command::Tick, 1200)?;
    let state = page(&show);
    assert_eq!(state.layers[&object(deck.text)].opacity, 1.);
    assert_eq!(state.layers[&object(deck.text)].scale, 1.);
    // At its new place the link wins over the trigger on the same object.
    assert_eq!(
        stage.send(&mut show, Act::At([0.45, 0.8]), 1300)?,
        Response::Handled
    );
    assert_eq!(show.current()?, Some(deck.pages[2]));
    assert_eq!(
        stage.send(&mut show, Act::At([1.5, 0.]), 1300),
        Err(Error::InvalidPointer)
    );
    assert_eq!(
        stage.send(&mut show, Act::Focus(deck.link), 1300),
        Err(Error::WrongPage)
    );
    Ok(())
}

#[test]
fn keyboard_mouse_and_remote_walk_the_same_steps() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut runs = Vec::new();
    let forward = [
        Key::Space,
        Key::Enter,
        Key::N,
        Key::Right,
        Key::Down,
        Key::PageDown,
    ];
    let back = [Key::Backspace, Key::P, Key::Left, Key::Up, Key::PageUp];
    let inputs = forward.map(Act::Key).into_iter().chain([EMPTY]);
    for (i, next) in inputs.enumerate() {
        let mut show = start(&snapshot);
        let mut seen = Vec::new();
        for step in 1..=3 {
            assert_eq!(stage.send(&mut show, next, step * 1000)?, Response::Handled);
            seen.push(page(&show));
        }
        for step in 4..=6 {
            let key = Act::Key(back[i % back.len()]);
            assert_eq!(stage.send(&mut show, key, step * 1000)?, Response::Handled);
            seen.push(page(&show));
        }
        assert_eq!(seen[2].slide, deck.pages[1]);
        assert_eq!(seen[5].slide, deck.pages[0]);
        runs.push(seen);
    }
    assert!(runs.windows(2).all(|pair| pair[0] == pair[1]));
    let mut show = start(&snapshot);
    stage.send(&mut show, Act::Key(Key::End), 10)?;
    assert_eq!(show.current()?, Some(deck.pages[2]));
    stage.send(&mut show, Act::Key(Key::Home), 20)?;
    assert_eq!(show.current()?, Some(deck.pages[0]));
    stage.send(&mut show, Act::Key(Key::B), 30)?;
    assert_eq!(show.audience(2)?.1, Audience::Black);
    stage.send(&mut show, Act::Key(Key::Period), 40)?;
    let mut focused = start(&snapshot);
    stage.send(&mut focused, Act::Focus(deck.button), 40)?;
    stage.send(&mut show, BUTTON, 40)?;
    assert_eq!(page(&focused), page(&show));
    stage.send(&mut show, Act::Key(Key::Escape), 50)?;
    assert_eq!(show.status(), Status::Exited);
    assert_eq!(stage.send(&mut show, BUTTON, 60), Err(Error::Exited));
    Ok(())
}

#[test]
fn a_page_without_click_advance_ignores_the_empty_click_but_still_runs_triggers()
-> Result<(), Error> {
    let mut deck = deck()?;
    let keep = deck.model.slide_animations(deck.pages[0])?[2..].to_vec();
    deck.model.set_slide_animations(deck.pages[0], keep)?;
    deck.model.record_slide_transition(
        deck.pages[0],
        SlideTransition {
            advance_click: Some(false),
            advance_after_ms: Some(400),
            ..Default::default()
        },
    )?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    let surface = show.audience(2)?.0;
    assert_eq!(stage.send(&mut show, EMPTY, 0)?, Response::Ignored);
    assert!(show.accepts(&surface, 2));
    assert_eq!(stage.send(&mut show, BUTTON, 0)?, Response::Handled);
    assert!(!show.accepts(&surface, 2));
    // The click arrives with the automatic turn and is spent on it.
    assert_eq!(stage.send(&mut show, BUTTON, 400)?, Response::Handled);
    assert_eq!(show.current()?, Some(deck.pages[1]));
    show.command(Command::Pause, 500)?;
    assert_eq!(stage.send(&mut show, BUTTON, 600), Err(Error::Paused));
    Ok(())
}

#[test]
fn a_replayed_input_log_gives_the_same_frames_at_any_tick_rate() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let stage = Stage::new(&snapshot);
    let log = [
        (120, EMPTY),
        (300, BUTTON),
        (450, VIDEO),
        (700, Act::Key(Key::PageDown)),
        (950, Act::Key(Key::PageUp)),
        (1500, Act::Focus(deck.link)),
    ];
    let mut runs = Vec::new();
    for rate in [1, 16, 250] {
        let mut show = start(&snapshot);
        let mut frames = Vec::new();
        let mut events = log.into_iter().peekable();
        for now in 0..=2000 {
            if let Some((_, input)) = events.next_if(|(at, _)| *at == now) {
                stage.send(&mut show, input, now)?;
            } else if now % rate == 0 || now % 250 == 0 {
                show.command(Command::Tick, now)?;
            }
            if now % 250 == 0 {
                frames.push(page(&show));
            }
        }
        runs.push(frames);
    }
    assert_eq!(runs[0], runs[1]);
    assert_eq!(runs[1], runs[2]);
    Ok(())
}

#[test]
fn silent_pictures_leave_the_document_and_the_running_show_alone() -> Result<(), Error> {
    let scheduler = Scheduler::new(NonZeroUsize::MIN);
    let deck = deck()?;
    let first = deck.pages[0];
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    stage.send(&mut show, EMPTY, 100)?;
    let (surface, before) = show.audience(2)?;
    let entry = start_picture(
        &scheduler,
        Queue::Visible,
        &snapshot,
        (first, View::Entry),
        |_, frame, _| Ok(frame.clone()),
    )
    .unwrap()
    .wait()
    .unwrap();
    assert!(!entry.layers[&(deck.text, Part::Object)].visible);
    let still = start_picture(
        &scheduler,
        Queue::Visible,
        &snapshot,
        (first, View::Thumbnail),
        |_, frame, _| Ok(frame.clone()),
    )
    .unwrap()
    .wait()
    .unwrap();
    assert!(still.layers.is_empty());
    assert_eq!(still.version, snapshot.version());
    assert!(show.accepts(&surface, 2));
    assert_eq!(show.audience(2)?.1, before);
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    Ok(())
}

#[test]
fn a_cancelled_or_dropped_picture_never_holds_up_an_edit() -> Result<(), Error> {
    let scheduler = Scheduler::new(NonZeroUsize::MIN);
    let deck = deck()?;
    let slide = deck.pages[0];
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let (entered, started) = channel();
    let (stopped, ended) = channel();
    let job = start_picture(
        &scheduler,
        Queue::Visible,
        &snapshot,
        (slide, View::Entry),
        move |_, _, cancelled| {
            entered.send(()).unwrap();
            while !cancelled() {
                std::thread::yield_now();
            }
            stopped.send(()).unwrap();
            Err::<(), _>(preview::Error::Cancelled)
        },
    )
    .unwrap();
    let limit = Duration::from_secs(60);
    started.recv_timeout(limit).unwrap();
    assert_eq!(job.status().state, TaskState::Running);
    let edited = doc.edit(snapshot.version(), |tx| tx.set_slide_hidden(slide, true))?;
    assert!(!doc.undo(edited.version())?.model().slide_hidden(slide)?);
    drop(job);
    ended.recv_timeout(limit).unwrap();
    let job = start_picture(
        &scheduler,
        Queue::Visible,
        &snapshot,
        (slide, View::Entry),
        |_, _, cancelled| {
            while !cancelled() {
                std::thread::yield_now();
            }
            Ok(())
        },
    )
    .unwrap();
    job.cancel();
    assert_eq!(job.wait(), Err(TaskError::Cancelled));
    let broken = start_picture(
        &scheduler,
        Queue::Visible,
        &snapshot,
        (slide, View::Entry),
        |_, _, _| -> Result<(), _> { Err(preview::Error::MissingPose) },
    );
    assert_eq!(
        broken.unwrap().wait(),
        Err(TaskError::Failed(PictureError::Paint(
            preview::Error::MissingPose
        )))
    );
    Ok(())
}

#[test]
fn outlines_of_another_page_never_decide_a_click() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    let before = page(&show);
    let click = Click {
        point: [0.05, 0.3],
        map: &stage.0[&deck.pages[1]],
        tolerance_emu: 0.,
    };
    assert_eq!(
        show.input(Input::Click(click), 0),
        Err(Error::Timeline(timeline::Error::WrongFrame))
    );
    assert_eq!(page(&show), before);
    assert_eq!(stage.send(&mut show, BUTTON, 0)?, Response::Handled);
    Ok(())
}

fn opened(snapshot: &Snapshot, id: ObjectId) -> Player {
    let page = snapshot.model().slide_of(id).unwrap().unwrap();
    Player::open(snapshot, page, id, 5000, None).unwrap()
}

/// Starts the show and the video at zero.
fn playing(snapshot: &Snapshot, video: ObjectId) -> (Show, Tracks) {
    let mut show = start(snapshot);
    let mut tracks = Tracks::new(snapshot, 0);
    tracks.follow(&mut show, 0).unwrap();
    let status = tracks.play(opened(snapshot, video), 0).unwrap().unwrap();
    let voice = Voice::Object(video);
    assert!(!show.pass_bookmarks(&[(voice, status)], 0).unwrap());
    (show, tracks)
}

fn roll(show: &mut Show, tracks: &mut Tracks, now: u64) -> bool {
    let reached = tracks.tick(now).unwrap();
    show.pass_bookmarks(&reached, now).unwrap()
}

#[test]
fn a_click_on_media_toggles_its_track_and_leaves_the_click_sequence_alone() -> Result<(), Error> {
    let mut deck = deck()?;
    let mut clip = deck.model.slide_media(deck.video)?.unwrap().clone();
    clip.start = MediaStart::InSequence;
    deck.model.set_slide_media(deck.video, Some(clip))?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    let mut tracks = Tracks::new(&snapshot, 0);
    tracks.follow(&mut show, 0)?;
    for (now, expected) in [
        (100, None),
        (200, Some(State::Paused)),
        (300, Some(State::Playing)),
    ] {
        let Response::Media(id) = stage.send(&mut show, VIDEO, now)? else {
            panic!()
        };
        assert_eq!(id, deck.video);
        assert_eq!(tracks.follow(&mut show, now)?, Turn::default());
        let status = tracks.toggle(id, now).unwrap();
        assert_eq!(status.map(|s| s.state), expected);
        if expected.is_none() {
            tracks.play(opened(&snapshot, id), now).unwrap();
        }
        assert_eq!(clicks(&show), 0);
        assert_eq!(show.current()?, Some(deck.pages[0]));
    }
    // Both animated clicks and the media click are still to come.
    for (step, now) in [400, 500, 600].into_iter().enumerate() {
        assert_eq!(stage.send(&mut show, EMPTY, now)?, Response::Handled);
        assert_eq!(show.current()?, Some(deck.pages[0]), "step {step}");
    }
    stage.send(&mut show, EMPTY, 700)?;
    assert_eq!(show.current()?, Some(deck.pages[1]));
    Ok(())
}

#[test]
fn a_bookmark_starts_all_its_effects_when_it_was_passed_not_when_it_was_noticed()
-> Result<(), Error> {
    let mut deck = deck()?;
    let first = deck.pages[0];
    let on = |target, name: &str, path: &str| SlideAnimation {
        start: AnimationStart::Bookmark {
            media: deck.video,
            name: name.into(),
        },
        ..SlideAnimation::new(target, AnimationEffect::Path(path.into()))
    };
    let mut clip = deck.model.slide_media(deck.video)?.unwrap().clone();
    clip.bookmarks.push(MediaBookmark {
        name: "B".into(),
        position_ms: 1100,
    });
    deck.model.set_slide_media(deck.video, Some(clip))?;
    // The later bookmark comes first in the list, so only the moment can order the two.
    let items = vec![
        SlideAnimation::new(deck.text, AnimationEffect::FadeIn),
        on(deck.button, "B", "M 0 0 L 0.5 0 E"),
        on(deck.button, "A", "M 0 0 L 0 0.5 E"),
        on(deck.link, "A", "M 0 0 L 0 0.5 E"),
    ];
    deck.model.set_slide_animations(first, items)?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    for rate in [1, 16, 1350] {
        let (mut show, mut tracks) = playing(&snapshot, deck.video);
        let mut started = false;
        for now in 1..=1350 {
            if now % rate == 0 || now == 1350 {
                started |= roll(&mut show, &mut tracks, now);
            }
        }
        assert!(started);
        let state = page(&show);
        let offset = |id| state.layers[&(id, Part::Object)].offset_emu;
        assert_eq!(offset(deck.button), [2_500_000., 0.], "rate {rate}");
        assert_eq!(offset(deck.link), [0., 1_750_000.], "rate {rate}");
        assert!(!state.layers[&(deck.text, Part::Object)].visible);
        assert_eq!(clicks(&show), 0);
        show.command(Command::NextPage, 1400)?;
        assert!(!roll(&mut show, &mut tracks, 1500));
    }
    Ok(())
}

#[test]
fn a_seek_over_a_bookmark_starts_nothing_until_the_bookmark_is_played() -> Result<(), Error> {
    let deck = deck()?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let voice = Voice::Object(deck.video);
    let scale = |show: &Show| page(show).layers[&(deck.button, Part::Object)].scale;
    let (mut show, mut tracks) = playing(&snapshot, deck.video);
    let jump = |tracks: &mut Tracks, to, now| {
        let status = tracks.command(deck.video, Play::Seek(to), now).unwrap();
        [(voice, status)]
    };
    let ahead = jump(&mut tracks, 3000, 500);
    assert_eq!(ahead[0].1.skipped, [0]);
    assert!(!show.pass_bookmarks(&ahead, 500)?);
    assert!(!roll(&mut show, &mut tracks, 800));
    assert_eq!(scale(&show), 1.);
    let back = jump(&mut tracks, 900, 800);
    assert!(!show.pass_bookmarks(&back, 800)?);
    // Playback reaches the bookmark at 900.
    assert!(roll(&mut show, &mut tracks, 1025));
    assert_eq!(scale(&show), 1.125);

    // The bookmark was played 250 ms before this seek left it behind.
    let (mut show, mut tracks) = playing(&snapshot, deck.video);
    let late = jump(&mut tracks, 4000, 1250);
    assert!(show.pass_bookmarks(&late, 1250)?);
    assert_eq!(scale(&show), 1.25);
    Ok(())
}

#[test]
fn a_loop_restarts_the_effects_from_the_last_pass() -> Result<(), Error> {
    let mut deck = deck()?;
    let mut clip = deck.model.slide_media(deck.video)?.unwrap().clone();
    clip.loop_playback = true;
    deck.model.set_slide_media(deck.video, Some(clip))?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let (mut fine, mut steady) = playing(&snapshot, deck.video);
    let mut starts = 0;
    for now in (50..=11_250).step_by(50) {
        starts += usize::from(roll(&mut fine, &mut steady, now));
    }
    assert_eq!(starts, 3);
    let (mut coarse, mut tracks) = playing(&snapshot, deck.video);
    let reached = tracks.tick(11_250).unwrap();
    assert_eq!(reached[0].1.crossings[0].count, 3);
    assert!(coarse.pass_bookmarks(&reached, 11_250)?);
    assert_eq!(page(&coarse), page(&fine));
    let pose = page(&coarse).layers[&(deck.button, Part::Object)];
    assert_eq!(pose.scale, 1.25);
    Ok(())
}

#[test]
fn presenter_and_next_page_pictures_request_no_media_and_advance_nothing() -> Result<(), Error> {
    let scheduler = Scheduler::new(NonZeroUsize::MIN);
    let mut deck = deck()?;
    let [_, second, _] = deck.pages;
    let mut clip = deck.model.slide_media(deck.video)?.unwrap().clone();
    clip.start = MediaStart::Automatic;
    clip.bookmarks.clear();
    let shape = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 640_000,
        height_emu: 360_000,
        shape: Shape::Rectangle,
    };
    let sound = deck.model.insert_slide_media(second, shape, clip)?;
    let entering = SlideAnimation {
        start: AnimationStart::WithPrevious,
        ..SlideAnimation::new(sound, AnimationEffect::FadeIn)
    };
    let mut items = deck.model.slide_animations(second)?.to_vec();
    items.push(entering);
    deck.model.set_slide_animations(second, items)?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let (mut show, mut tracks) = playing(&snapshot, deck.video);
    show.command(Command::Advance, 100)?;
    assert_eq!(tracks.follow(&mut show, 100)?, Turn::default());
    let request = tracks.request(Voice::Object(deck.video)).unwrap();
    let state = show.describe()?;
    let (surface, audience) = show.audience(2)?;
    for _ in 0..3 {
        let next = show.presenter(1)?.1.next.unwrap();
        assert_eq!(next.slide, second);
        assert_eq!(next.layers[&(sound, Part::Object)].opacity, 0.);
        for view in [View::Entry, View::Thumbnail] {
            start_picture(
                &scheduler,
                Queue::Visible,
                &snapshot,
                (second, view),
                |_, frame, _| Ok(frame.clone()),
            )
            .unwrap()
            .wait()
            .unwrap();
        }
    }
    assert_eq!(show.take_media_cues()?, []);
    assert_eq!(tracks.follow(&mut show, 100)?, Turn::default());
    assert_eq!(tracks.players().count(), 1);
    assert!(tracks.player(deck.video).unwrap().accepts(&request));
    assert_eq!(show.describe()?, state);
    assert_eq!(show.audience(2)?.1, audience);
    assert_eq!(show.admit(&surface, 2, &[]), Ok(()));
    show.command(Command::NextPage, 200)?;
    assert_eq!(tracks.follow(&mut show, 200)?.start, [sound]);
    Ok(())
}

#[test]
fn action_buttons_come_before_triggers_and_a_kiosk_answers_nothing_else() -> Result<(), Error> {
    let mut deck = deck()?;
    let [first, _, last] = deck.pages;
    deck.model
        .set_show_action(deck.button, Some(ShowAction::LastViewed))?;
    let doc = Document::new(deck.model)?;
    let snapshot = doc.snapshot()?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    // Nothing was viewed before, yet neither the trigger nor the main sequence gets the click.
    let before = page(&show);
    assert_eq!(stage.send(&mut show, BUTTON, 0)?, Response::Handled);
    assert_eq!(page(&show), before);
    assert_eq!(clicks(&show), 0);
    let snapshot = doc.edit(snapshot.version(), |tx| {
        tx.set_show_action(deck.button, Some(ShowAction::Last))?;
        tx.set_show_setup(ShowSetup {
            kind: ShowKind::Kiosk { restart_ms: 60_000 },
            ..ShowSetup::default()
        })
    })?;
    let stage = Stage::new(&snapshot);
    let mut show = start(&snapshot);
    for quiet in [EMPTY, Act::Key(Key::Space)] {
        assert_eq!(stage.send(&mut show, quiet, 10)?, Response::Ignored);
    }
    for barred in [Key::Left, Key::Home, Key::B] {
        let result = stage.send(&mut show, Act::Key(barred), 10);
        assert_eq!(result, Err(Error::Restricted));
    }
    assert_eq!(show.current()?, Some(first));
    assert_eq!(clicks(&show), 0);
    // An answered click puts off the restart of an idle kiosk.
    let idle = show.next_turn_ms()?.unwrap();
    assert_eq!(
        stage.send(&mut show, VIDEO, 5000)?,
        Response::Media(deck.video)
    );
    assert!(show.next_turn_ms()?.unwrap() > idle);
    assert_eq!(stage.send(&mut show, BUTTON, 6000)?, Response::Handled);
    assert_eq!(show.current()?, Some(last));
    Ok(())
}
