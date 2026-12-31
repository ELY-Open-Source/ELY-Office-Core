//! Interactive sequences by ECMA-376 Part 1 §19.5.33 (restart) and §19.5.65 (nextAc, nextCondLst).
use eoc_model::*;
use eoc_show::media::tracks::Tracks;
use eoc_show::media::{Command as Play, Player, State, Voice};
use eoc_show::session::{Command, Error, Mode, Show, Start, Targets};
use eoc_show::timeline::{Part, Timeline, Trigger};

const SCREENS: Targets = Targets {
    audience: 1,
    presenter: None,
};

struct Deck {
    model: Model,
    pages: [SlideId; 2],
    shape: ObjectId,
    video: ObjectId,
}

fn deck(loops: bool) -> Result<Deck, ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 1_000_000,
        height_emu: 1_000_000,
    })?;
    let frame = |left_emu| Drawing {
        left_emu,
        top_emu: 0,
        width_emu: 100_000,
        height_emu: 100_000,
        shape: Shape::Rectangle,
    };
    let shape = model.insert_on_slide(first, frame(0))?;
    let mut media = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: [1, 2, 3].into(),
        },
    );
    media.duration_ms = Some(300);
    media.loop_playback = loops;
    media.bookmarks.push(MediaBookmark {
        name: "A".into(),
        position_ms: 100,
    });
    let video = model.insert_slide_media(first, frame(500_000), media)?;
    let second = model.begin_slide()?;
    Ok(Deck {
        model,
        pages: [first, second],
        shape,
        video,
    })
}

fn moves(target: ObjectId, path: &str, start: AnimationStart) -> SlideAnimation {
    SlideAnimation {
        start,
        ..SlideAnimation::new(target, AnimationEffect::Path(path.into()))
    }
}

const RIGHT: &str = "M 0 0 L 0.5 0";
const DOWN: &str = "M 0 0 L 0 0.5";

/// Two steps on one object: right by 500000, then down by 500000, in 500 ms each.
fn two_steps(rules: AnimationBranch) -> Result<(Timeline, ObjectId), eoc_show::timeline::Error> {
    let mut deck = deck(false)?;
    let on = AnimationStart::Object(deck.shape);
    let first = SlideAnimation {
        branch: rules,
        ..moves(deck.shape, RIGHT, on.clone())
    };
    let second = SlideAnimation {
        branch: AnimationBranch::Continued,
        ..moves(deck.shape, DOWN, on)
    };
    deck.model
        .set_slide_animations(deck.pages[0], vec![first, second])?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    Ok((Timeline::new(&snapshot, deck.pages[0])?, deck.shape))
}

fn at(timeline: &Timeline, id: ObjectId, ms: u64) -> [i64; 2] {
    timeline.sample(ms).unwrap().layers[&(id, Part::Object)]
        .offset_emu
        .map(|v| v.round() as i64)
}

#[test]
fn a_click_on_an_active_sequence_ends_the_step_and_moves_on_before_it_starts_again()
-> Result<(), eoc_show::timeline::Error> {
    let (mut timeline, id) = two_steps(AnimationBranch::Standard)?;
    let click = Trigger::Object(id);
    assert!(timeline.trigger(click, 0)?);
    assert_eq!(at(&timeline, id, 100), [100_000, 0]);
    assert!(timeline.trigger(click, 100)?);
    assert_eq!(at(&timeline, id, 200), [0, 100_000]);
    // The last step has nothing after it, so this click only takes it to its end.
    assert!(timeline.trigger(click, 200)?);
    assert_eq!(at(&timeline, id, 200), [0, 500_000]);
    assert_eq!(at(&timeline, id, 300), [0, 500_000]);
    assert!(timeline.trigger(click, 300)?);
    assert_eq!(at(&timeline, id, 400), [100_000, 0]);
    // A finished step waits, and the sequence is still active.
    assert_eq!(at(&timeline, id, 5000), [500_000, 0]);
    assert!(timeline.trigger(click, 5000)?);
    assert_eq!(at(&timeline, id, 5100), [0, 100_000]);
    // It ends by itself after 500 ms and is ready for another round.
    assert!(timeline.trigger(click, 5500)?);
    assert_eq!(at(&timeline, id, 5600), [100_000, 0]);
    Ok(())
}

#[test]
fn every_restart_and_next_value_has_its_own_course() -> Result<(), eoc_show::timeline::Error> {
    use AnimationNext::*;
    use AnimationRestart::*;
    // Clicks at 0, 100, 200 and 2000, seen 50 ms after each.
    for (restart, next, seen) in [
        (Always, Seek, [[50, 0], [0, 50], [50, 0], [0, 50]]),
        (Never, Seek, [[50, 0], [0, 50], [0, 500], [0, 500]]),
        (WhenNotActive, Keep, [[50, 0], [0, 50], [0, 150], [50, 0]]),
        (
            WhenNotActive,
            Ignore,
            [[50, 0], [150, 0], [250, 0], [0, 50]],
        ),
    ] {
        let (mut timeline, id) = two_steps(AnimationBranch::Custom { restart, next })?;
        for (now, [x, y]) in [0, 100, 200, 2000].into_iter().zip(seen) {
            assert!(timeline.trigger(Trigger::Object(id), now)?);
            assert_eq!(
                at(&timeline, id, now + 50),
                [x * 1000, y * 1000],
                "{restart:?} {next:?} {now}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_step_that_lost_its_sequence_opens_one() -> Result<(), ModelError> {
    let mut deck = deck(false)?;
    let on = AnimationStart::Object(deck.shape);
    let step = SlideAnimation {
        branch: AnimationBranch::Continued,
        ..moves(deck.shape, DOWN, on.clone())
    };
    let plain = SlideAnimation {
        branch: AnimationBranch::Custom {
            restart: AnimationRestart::WhenNotActive,
            next: AnimationNext::Seek,
        },
        ..moves(deck.shape, RIGHT, on)
    };
    let page = deck.pages[0];
    deck.model
        .set_slide_animations(page, vec![plain, step.clone()])?;
    let doc = Document::new(deck.model)?;
    let state = doc.snapshot()?;
    let items = state.model().slide_animations(page)?;
    assert_eq!(items[0].branch, AnimationBranch::Standard);
    assert_eq!(items[1], step);
    let edited = doc.edit(state.version(), |tx| tx.remove_animation(page, 0).map(drop))?;
    let items = edited.model().slide_animations(page)?;
    assert_eq!(items[0].branch, AnimationBranch::Standard);
    let main = SlideAnimation {
        start: AnimationStart::Click,
        ..step
    };
    let refused = doc.edit(edited.version(), |tx| tx.replace_animation(page, 0, main));
    assert_eq!(refused.err(), Some(ModelError::InvalidAnimation));
    Ok(())
}

fn opened(snapshot: &Snapshot, page: SlideId, video: ObjectId) -> (Show, Tracks) {
    let mut show = Show::new(snapshot, Start::Beginning, Mode::Window, SCREENS, 0).unwrap();
    let mut tracks = Tracks::new(snapshot, 0);
    tracks.follow(&mut show, 0).unwrap();
    let player = Player::open(snapshot, page, video, 300, None).unwrap();
    let status = tracks.play(player, 0).unwrap().unwrap();
    show.pass_bookmarks(&[(Voice::Object(video), status)], 0)
        .unwrap();
    (show, tracks)
}

/// Where the shape stands on the page it belongs to, also while that page is being left.
fn offset(show: &Show, id: ObjectId) -> f64 {
    let position = show.describe().unwrap().timeline.unwrap().position_ms;
    show.frame_at(position).unwrap().unwrap().layers[&(id, Part::Object)].offset_emu[0]
}

fn bookmark(deck: &Deck, branch: AnimationBranch) -> SlideAnimation {
    let start = AnimationStart::Bookmark {
        media: deck.video,
        name: "A".into(),
    };
    SlideAnimation {
        branch,
        ..moves(deck.shape, RIGHT, start)
    }
}

#[test]
fn a_looping_bookmark_follows_the_restart_rule_at_every_tick_rate() -> Result<(), Error> {
    use AnimationRestart::*;
    let ignore = |restart| AnimationBranch::Custom {
        restart,
        next: AnimationNext::Ignore,
    };
    // The bookmark is passed at 100, 400, 700 and so on, and its effect lasts 500 ms.
    for (branch, begun) in [
        (AnimationBranch::Standard, [100, 100, 700, 700, 1300, 6100]),
        (ignore(Always), [100, 400, 700, 1000, 1300, 6400]),
        (ignore(Never), [100; 6]),
    ] {
        let mut deck = deck(true)?;
        let item = bookmark(&deck, branch);
        let page = deck.pages[0];
        deck.model.set_slide_animations(page, vec![item])?;
        let snapshot = Document::new(deck.model)?.snapshot()?;
        for rate in [1, 16, 10_000] {
            for (now, begin) in [250, 450, 750, 1050, 1350, 6450].into_iter().zip(begun) {
                let (mut show, mut tracks) = opened(&snapshot, page, deck.video);
                for tick in (1..=now).filter(|tick| tick % rate == 0 || *tick == now) {
                    let reached = tracks.tick(tick).unwrap();
                    show.pass_bookmarks(&reached, tick)?;
                }
                let expected = ((now - begin).min(500) * 1000) as f64;
                let found = offset(&show, deck.shape);
                assert!((found - expected).abs() < 1., "{branch:?} {rate} {now}");
            }
        }
        // A laptop that slept for years must not replay every pass one by one.
        let (mut show, mut tracks) = opened(&snapshot, page, deck.video);
        let now = 600_000_000_000_000 + 350;
        let reached = tracks.tick(now).unwrap();
        assert!(reached[0].1.crossings[0].count > 1_000_000_000_000);
        assert!(show.pass_bookmarks(&reached, now)?);
        let expected = match branch {
            AnimationBranch::Standard => 250_000.,
            _ if branch == ignore(Always) => 250_000.,
            _ => 500_000.,
        };
        assert!((offset(&show, deck.shape) - expected).abs() < 1.);
    }
    Ok(())
}

#[test]
fn no_bookmark_is_lost_between_the_last_tick_and_a_pause_or_a_lost_display() -> Result<(), Error> {
    let mut deck = deck(false)?;
    let page = deck.pages[0];
    let item = bookmark(&deck, AnimationBranch::Standard);
    deck.model.set_slide_animations(page, vec![item])?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    for halt in [Command::Pause, Command::Detach] {
        let (mut show, mut tracks) = opened(&snapshot, page, deck.video);
        tracks.tick(90).unwrap();
        show.command(halt, 140)?;
        let turn = tracks.follow(&mut show, 140)?;
        let [(voice, status)] = &turn.passed[..] else {
            panic!("{turn:?}")
        };
        assert_eq!(*voice, Voice::Object(deck.video));
        assert_eq!(status.crossings[0].ago_ms, 40);
        assert!(show.pass_bookmarks(&turn.passed, 140)?);
        assert_eq!(
            tracks.player(deck.video).unwrap().status().state,
            State::Paused
        );
        // Everything stands still until the show goes on, and nothing is counted twice.
        assert!((offset(&show, deck.shape) - 40_000.).abs() < 1.);
        assert_eq!(tracks.follow(&mut show, 900)?.passed, []);
        show.command(Command::Bind(SCREENS), 1000)?;
        show.command(Command::Resume, 1000)?;
        assert_eq!(tracks.follow(&mut show, 1000)?.passed, []);
        show.command(Command::Tick, 1060)?;
        assert!((offset(&show, deck.shape) - 100_000.).abs() < 1.);
    }
    Ok(())
}

#[test]
fn resuming_on_a_bookmark_reports_it() -> Result<(), Error> {
    let mut deck = deck(false)?;
    let page = deck.pages[0];
    let item = bookmark(&deck, AnimationBranch::Standard);
    deck.model.set_slide_animations(page, vec![item])?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let (mut show, mut tracks) = opened(&snapshot, page, deck.video);
    show.command(Command::Pause, 50)?;
    assert_eq!(tracks.follow(&mut show, 50)?.passed, []);
    let status = tracks.command(deck.video, Play::Seek(100), 60).unwrap();
    assert!(status.crossings.is_empty());
    show.command(Command::Resume, 70)?;
    let turn = tracks.follow(&mut show, 70)?;
    assert_eq!(turn.passed.len(), 1);
    assert!(show.pass_bookmarks(&turn.passed, 70)?);
    Ok(())
}

#[test]
fn a_bookmark_passed_just_before_a_page_turn_still_counts_for_the_page_left() -> Result<(), Error> {
    let mut deck = deck(false)?;
    let [page, second] = deck.pages;
    let item = bookmark(&deck, AnimationBranch::Standard);
    deck.model.set_slide_animations(page, vec![item])?;
    deck.model.record_slide_transition(
        second,
        SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(400),
            ..Default::default()
        },
    )?;
    deck.model.set_custom_shows(vec![CustomShow {
        name: "S".into(),
        slides: vec![second],
    }])?;
    let snapshot = Document::new(deck.model)?.snapshot()?;
    let side = ShowAction::Custom {
        name: "S".into(),
        returns: true,
    };
    let (mut show, mut tracks) = opened(&snapshot, page, deck.video);
    tracks.tick(90).unwrap();
    show.command(Command::Action(&side), 150)?;
    let turn = tracks.follow(&mut show, 150)?;
    assert_eq!(turn.stopped, [Voice::Object(deck.video)]);
    // Handing the bookmark over a little later changes nothing.
    assert!(show.pass_bookmarks(&turn.passed, 150)?);
    let key = (deck.shape, Part::Object);
    let [left, _] = show.transition_frames()?.unwrap();
    assert!((left.layers[&key].offset_emu[0] - 50_000.).abs() < 1.);
    // The page that opened the custom show comes back with the effect running.
    show.command(Command::Return, 1000)?;
    assert_eq!(show.current()?, Some(page));
    assert!((offset(&show, deck.shape) - 50_000.).abs() < 1.);
    show.command(Command::Tick, 1100)?;
    assert!((offset(&show, deck.shape) - 150_000.).abs() < 1.);
    Ok(())
}
